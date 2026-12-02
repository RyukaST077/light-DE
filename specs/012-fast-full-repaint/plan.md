# Implementation Plan: 全画面の描き直しの高速化

**Branch**: `012-fast-full-repaint` | **Date**: 2026-11-30 | **Spec**: [spec.md](spec.md)

**Input**: Feature specification from `specs/012-fast-full-repaint/spec.md`（backlog の単位 #16）

## Summary

エディタ全体が変わる 3 つの操作（検索語の入力、PageDown／PageUp、タブの切り替え）の遅延の p95 を 16.7 ms 以下にする（NFR-005 を PO 判断 2026-11-30 で全画面の描き直しに当てる）。今は全画面の描き直しが速い標本で 4〜6 ms、遅い標本で 20〜45 ms かかり、遅い標本では全段階が 3〜7 倍遅い。原因は推測（CPU のアイドル復帰）のままなので、**先に Phase 0 で原因を測定で特定し、効くと示された対策だけを軽い順に入れる**（A-001）。

1. **Phase 0（必ず行う）**：測定モードだけで動く段階別の記録 `PaintProf`（`ULIDE_PERF_PAINT_LOG`、platform-win32 だけ）と、`ulide-perf paintprof`（速い・遅い標本の段階別の集計、`--warm pin|sibling|other`・`--gap`・`--no-dup`）を足し、9 つの仮説（research.md R-02）を判定する。CPU のアイドル復帰は「同じ物理コアのもう 1 つの論理 CPU を測定ツールが空回しする」条件と較正のループ・CPU で動いていた割合で確かめる（製品には入れない）。
2. **対策（Phase 0 の数値で入れるかを決める）**：F1 1 回の描き直しにつき 1 回の準備（帯ごとの重複の処理をなくす）、F2 帯の境目を行の境目に合わせる（メモリ DC の大きさは同じ）、F3 カラーでないフォントでは色の層の分解を省く、F4 背景の二重塗りをなくす、F5 色の範囲の設定を減らす、F6 レイアウトの作り直しを減らす、F8 ブラシ・ペンのキャッシュ（research.md R-08 の順位）。帯の大きさの変更（F7）は ADR-019 の変更なので PO の判断を経る。
3. **確認**：見た目は「操作の直後」と「強制的な全体の描き直しの後」の画素の一致（E233〜E242）と既存の E2E の全合格、性能は既存のコマンド（`findperf`・`latency --page`・`latency --tab-switch`）を条件を変えずに 3 回ずつ。後退は Phase 0 の基準値と比べる。

## Technical Context

**Language/Version**: Rust 1.100.0（edition 2024、`rust-toolchain.toml` で固定：CON-001）

**Primary Dependencies**: 新しい crate は追加しない。`windows` の feature も追加しない（確認済み：`QueryThreadCycleTime`・`GetGuiResources`・`SetProcessAffinityMask` は `Win32_System_Threading`、`GetLogicalProcessorInformationEx` は `Win32_System_SystemInformation`。platform-win32 は `Win32_System_Threading`・`Win32_System_Performance`、perf は `Win32_System_Threading`・`Win32_System_SystemInformation` を既に有効にしている。`IDWriteFontFace2::IsColorFont` は `Win32_Graphics_DirectWrite`）

**Storage**: なし（測定モードの記録は測定ツールの一時フォルダ。製品の書き込み先は増えない）

**Testing**: `cargo test -p ulide-platform-win32`（DP01〜DP06、DP13・DP14、DP24〜DP28）、`cargo test -p ulide-ui`（DP07〜DP11、DP29・DP30）、`cargo test -p ulide-app`（DP12）、`cargo test -p ulide-perf`（DP15〜DP23）、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo fmt --all --check`、`ulide-perf e2e --only repaint`（E233〜E242）と既存の群、`ulide-perf paintprof`・`findperf`・`latency`・`idle`・`startup`

**Target Platform**: Windows 11 x86_64（`x86_64-pc-windows-msvc`、CRT 静的リンク）

**Project Type**: desktop-app（Win32 ネイティブ、単一プロセス・単一 exe）

**Performance Goals**: `findperf` sync p95 ≤ 16.7 ms、`latency --page` p95 ≤ 16.7 ms、`latency --tab-switch` p95 ≤ 16.7 ms（3 回とも：SC-001〜SC-003）。文字入力の p95 は基準値 + 1.0 ms 以内（SC-004）

**Constraints**: ADR-002・ADR-019（GPU なし、帯状のメモリ DC：幅 × 128 px）を変えない（FR-010）。常駐のスレッド・タイマー・定期の描画・先読みを足さない（FR-012）。アイドル PWS は基準値 + 0.2 MB 以内、exe は + 16 KB 以内（SC-005・SC-006）。受入のコマンドの条件を変えない（FR-013）。`unsafe` は platform-win32 と perf だけ。単位 #8 が並行して `crates/` を変えているので、変更は描画の経路と perf に絞り、衝突しやすい `controller.rs` の変更は `paint` の周りだけにする

**Scale/Scope**: 表示行 ≈ 40 行（768 px、行の高さ ≈ 19 px）、帯 6〜7 枚、1 MB・12,500 行（検索）、1,000 行（PageDown・タブ）。単体テスト DP01〜DP30、E2E 10 ステップ、測定 1 種（`paintprof`）

## Constitution Check

*GATE: Must pass before Phase 0 research. Re-check after Phase 1 design.*

| # | 確認項目（憲章「開発フローと品質ゲート」） | 結果 | 根拠 |
| -- | -- | -- | -- |
| 1 | 使う性能予算の枠と見積もり（原則 I） | PASS | 入力経路（03 §6.2、NFR-005）の費用を下げる単位。起動：0（記録は測定用の環境変数があるときだけ）。メモリ：F1 の準備の配列 ≈ 数 KB を「UI 状態」の枠、F3 のキャッシュ ≈ 数十バイト。描画基盤 5 MB の枠（帯のメモリ DC）は変えない。測定モードの記録 ≈ 1.5 MB は測定時だけ。exe ≤ +16 KB。基準（16.7 ms）は緩めない：届かなければ PO の判断（A-005、CON-010）。すべて quickstart で実測 |
| 2 | 追加する依存と判定記録（原則 II） | PASS | 新しい crate なし、`windows` の feature の追加もなし（Technical Context で確認）。判定記録（`docs/decisions/`）は不要 |
| 3 | 起動時・アイドル時に新たに動くものがないこと（原則 III） | PASS | 新しいタイマー・スレッド・ポーリングなし。`prepare_paint` は `WM_PAINT` の中だけ。先読み・事前の描画をしない。測定ツールの空回しは測定ツールのプロセスの中だけ。E240 で放置の CPU +0・画面更新 0 を確かめる |
| 4 | crate の依存方向と `unsafe` の位置（原則 IV） | PASS | `prepare_paint`・`band_grid`・`BandGrid` は `platform` のトレイトと型（OS に依存しない）。計測点は platform-win32 だけ（ui・app・core に時計を入れない）。依存の向きは `app → ui → core`、`app → platform-win32 → platform` のまま。`unsafe` は platform-win32（`QueryThreadCycleTime`・`IsColorFont`）と perf（affinity・空回し・`GetGuiResources`）だけ |
| 5 | 通信・書き込み先・常駐物の追加がないこと（原則 V） | PASS | 通信なし。記録は測定用の環境変数があるときだけ、測定ツールが指定した一時フォルダへ。数値だけで、本文・ファイル名・検索語を書かない（E241）。電源プランの変更は人の手順で、元に戻す |
| 6 | 引用する設計書の ID（原則 VI） | PASS | NFR-002・003・004・005、ASM-067・082、AC-090、DEP-001、CON-004・010、ADR-002・ADR-019、03 §6.2、M-020・M-021・M-022（§4.2・§4.3・§4.3.1・§4.4、M-11・M-42）・M-030（§4.1・§4.2）・M-037 |

**設計書との差分（原則 VI。要件と食い違うものは無い。入れた対策だけ、実装と同じ変更で各設計書に注記する）**：

- M-021・M-022・M-037：測定モードの段階別の記録（`ULIDE_PERF_PAINT_LOG`）と `ulide-perf paintprof`、E233〜E242 を追記（必ず）。
- M-020：`WindowHandler::prepare_paint`（F1）、`WindowHandler::band_grid`・`BandGrid`（F2）を追記（入れた場合）。
- M-022 §4.2：帯の分け方を「128 px ごと」から「高さ ≤ 128 px、エディタの行の境目に合わせる」へ（F2。メモリ DC の大きさは同じなので ADR-019 の範囲内の注記）。§4.3.1：カラーでないフォントの run は色の層の分解を省く（F3）。§4.3 の色の範囲（F5）。
- M-030 §4.1：1 回の描き直しにつき 1 回の準備（F1）、背景の塗りの省略（F4）。
- ADR-019（帯の高さ 128 px）の変更が要ると分かった場合（F7）は、設計書を変えずに blocked.md で PO に提案する（FR-010）。

**Post-design re-check（Phase 1 後）**：data-model・contracts・quickstart の内容で 1〜6 を再確認し、すべて PASS。新しい常駐物・起動時の処理・通信・書き込み先・外部依存は増えていない。Complexity Tracking は不要。

## Project Structure

### Documentation (this feature)

```text
specs/012-fast-full-repaint/
├── spec.md
├── plan.md              # このファイル
├── research.md          # Phase 0（R-01〜R-12。R-20・R-21 は実装時に追記）
├── data-model.md        # PaintRecord・PaintProfReport・FramePrep・BandGrid
├── quickstart.md        # 基準値・paintprof・受入の手順
├── contracts/
│   ├── perf-cli.md      # ULIDE_PERF_PAINT_LOG、ulide-perf paintprof、E233〜E242
│   └── render-frame.md  # 計測点、prepare_paint（F1）、band_grid（F2）、F3〜F8、DP01〜DP30
├── assumptions.md
├── checklists/requirements.md
└── tasks.md             # /feature-tasks で作成
```

### Source Code (repository root)

```text
crates/
├── platform/src/ui.rs            # WindowHandler::prepare_paint（F1）・band_grid と BandGrid（F2）。既定は今と同じ
├── platform-win32/src/
│   ├── perf.rs                   # PaintProf・PaintRecord・prof_enabled・較正・書き出し（必ず）
│   ├── window.rs                 # WM_PAINT・WM_KEYDOWN の計測点、prepare_paint の呼び出し
│   ├── render.rs                 # 段階の計測点、bands_on_grid（F2）、背景の色の受け渡し（F4）
│   └── text.rs                   # layout・effects・xlate・glyph の計測点、IsColorFont のキャッシュ（F3）
├── ui/src/
│   ├── editor_view.rs            # FramePrep・prepare（F1）、band_grid の値（F2）
│   ├── editor_view/syntax_runs.rs# 既定色の範囲を出さない・まとめる（F5）
│   └── shell.rs                  # prepare_chrome（F1）
├── app/src/controller.rs         # AppHandler::prepare_paint・band_grid・paint の背景の省略（F1・F2・F4）
└── perf/src/
    ├── paintprof.rs              # 新規：paintprof（シナリオの再利用、集計、warm、no-dup）
    ├── e2e_repaint.rs            # 新規：E233〜E242
    ├── latency.rs・findperf.rs   # シナリオの準備・入力を paintprof から呼べる形に分ける（既定の動作と判定は変えない）
    └── main.rs・e2e.rs           # paintprof の引数、--only repaint
docs/02_Detailed_Design/11_Module_Design/
└── M-020・M-021・M-022・M-030・M-037   # 入れたものだけ注記
```

**Structure Decision**: 既存の crate の構成のまま。新しいファイルは perf の 2 つだけ。製品側の変更は描画の経路（platform のトレイト 2 つの既定のメソッド、platform-win32 の 4 ファイル、ui の 3 ファイル、app の `paint` の周り）に絞る。

## 実装の順序と分岐

1. Phase 0 の基準値（変更の前のビルド）→ 計測点・`PaintProf`・`paintprof` → 3 シナリオ × 条件の測定 → R-20 に判定（ゲート G0）。
2. G0 の結果で R-08 の対策を順に入れ、そのたびに `paintprof` で測って R-21 に記録。効かなければ戻す。
3. E233〜E242 は対策の前に入れ、対策の前のビルドでも合格することを確かめておく（判定の方式の正しさの確認）。
4. 受入（quickstart §6）。届かなければ blocked.md（A-005）。H9（測定の条件）・F7（ADR-019）が要るときも blocked.md。

## Complexity Tracking

なし。
