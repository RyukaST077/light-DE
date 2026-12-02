# Implementation Plan: 構文ハイライト

**Branch**: `006-syntax-highlight` | **Date**: 2026-11-28 | **Spec**: [spec.md](spec.md)

**Input**: Feature specification from `specs/006-syntax-highlight/spec.md`

## Summary

拡張子 `.rs` のタブで、キーワード・文字列・文字・コメント・数値の 5 種類を色分けする（FNC-020、FR-027、AC-035）。
ADR-007 のとおり、外部の部品を使わない手書きの字句解析器（`ulide-core::syntax`、M-008）と「各行の開始状態（4 バイト）」のキャッシュで、表示に必要な行だけを UI スレッドで解析し、編集では変わった行から開始状態が変わらなくなる行までだけを解析し直す。
1 回の描画の解析は 4 ms までで、残りは `PostMessageW(WM_APP_NOTIFY)`（入力が待っている間は一度だけのタイマー）で続きを予約し、入力をふさがない（M-20、NFR-009）。
色は単位 #2 で用意した `draw_shaped` の `runs` に渡し、platform-win32 が `SetDrawingEffect` と色オブジェクトで範囲ごとに色を付ける（M-022 §4.3）。
検証は core の表駆動テストとランダム編集の性質テスト（全体の再解析との一致）、ui のフェイクでのテスト、`ulide-perf e2e --only syntax`（E100〜E114）、`latency --file s2_1000.rs`・`open --file s3_10mb.rs`・`synmem` で行う。

## Technical Context

**Language/Version**: Rust 1.100.0（edition 2024、`rust-toolchain.toml` で固定：CON-001。単位 #1〜#5 と同じ）

**Primary Dependencies**: 新しい crate は追加しない（字句解析・性質テスト・SmallVec も自前または std：R-05、R-07、R-13、ASSUMPTION A-013）。`windows` 0.61 の feature も追加しない（`SetDrawingEffect` は既存の `Win32_Graphics_DirectWrite`、`GetQueueStatus` は既存の `Win32_UI_WindowsAndMessaging`）。色オブジェクトは既存の `windows-core` の `#[interface]`／`#[implement]`

**Storage**: なし（解析の結果はメモリだけ。保存しない）

**Testing**: `cargo test -p ulide-core`（P01〜P05、L01〜L45、C01〜C12、V01）、`cargo test -p ulide-ui`（V10〜V22）、`cargo clippy --workspace -- -D warnings`、`ulide-perf e2e --only syntax`（E100〜E114）／`latency --file`／`open --file s3_10mb.rs`／`synmem`／`startup`／`idle`（Release exe）

**Target Platform**: Windows 11 x86_64（`x86_64-pc-windows-msvc`、CRT 静的リンク）

**Project Type**: desktop-app（Win32 ネイティブ、単一プロセス・単一 exe）

**Performance Goals**: 1,000 行の .rs で入力遅延 p95 ≤ 16.7 ms（NFR-005、SC-004）。10 MB の .rs を開くまで中央値 ≤ 500 ms で .txt と同等（NFR-007、SC-005）。10 MB の末尾へ飛んだ直後の入力で応答なし 0 回・p95 ≤ 100 ms、1 秒以内に色分け（NFR-009、SC-006）。NFR-001〜004 を後退させない（SC-008）

**Constraints**: 1 回の描画の解析 ≤ 4 ms、編集直後の境界の解析 ≤ 1 ms（R-10）。表示行より後ろを解析しない。開いた時点・アイドル時に解析しない（CON-004、CON-005）。1 行の解析は 10,000 バイトまで（A-003）。解析の状態は 1 行 4 バイト、Plain のタブは状態なし（M-008 §5）。スレッドを増やさない。`unsafe` は platform-win32 のみ

**Scale/Scope**: 対象は Rust だけ（ASM-057）。〜20 万行（S3）。表駆動テスト約 70 ケース＋ランダム編集 1,000 列、ui のテスト 13、E2E 15 ステップ、測定 3 種

## Constitution Check

*GATE: Must pass before Phase 0 research. Re-check after Phase 1 design.*

| # | 確認項目（憲章「開発フローと品質ゲート」） | 結果 | 根拠 |
| -- | -- | -- | -- |
| 1 | 使う性能予算の枠と見積もり（原則 I） | PASS | 起動：新しい初期化なし（起動時の「無題-1」は `Plain`、確保なし）。03 §6.2 の起動予算の枠を使わない。入力経路：03 §6.2 の「変更行の字句状態を再計算」の枠。1 文字の入力で境界の解析 1 行＋表示行の `spans`（≈ 2 KB の走査）＋色の再設定で 0.1 ms 未満の見積もり（R-14）。メモリ：「テキスト」の枠（文書に付随）を 4 バイト × 解析した行数（S2 で 4 KB、S3 で 0.8 MB：SC-007 の 1 MB 以内）。作業用の `Vec` 2 つ（表示行 1 行分）、色オブジェクト ≤ 10 個。レイアウトの LRU（4 MB、M-11）は増やさない（キャッシュ項目に `u64` 1 つ）。exe：+20〜40 KB 見積もり（SC-008 の 100 KB 以内）。すべて quickstart §3 で実測して記録する |
| 2 | 追加する依存と判定記録（原則 II） | PASS | 新しい外部 crate なし（`smallvec`・`unicode-ident`・`proptest`・`logos`・`syntect`・`tree-sitter` を検討して不採用：R-05、R-07、R-13、A-013）。`windows` の feature の追加もなし。判定記録（`docs/decisions/`）は追加する依存が無いので不要 |
| 3 | 起動時・アイドル時に新たに動くものがないこと（原則 III） | PASS | 解析は描画の中（表示行だけ）と、予算切れのときの続き（`PostMessageW`／入力待ちの間だけ一度だけのタイマー）。続きは表示行が求まったら止まり、アイドル時は投函・タイマー・描画が 0（FR-019、V19、E114）。開いた時点で全体を解析しない（FR-017、C01）。スレッドを作らない |
| 4 | crate の依存方向と `unsafe` の位置（原則 IV） | PASS | `syntax` は `ulide-core`（std と `buffer` だけ。OS・GUI に依存しない）。色への対応と描画の手順は `ulide-ui`、`SetDrawingEffect`・色オブジェクト・`GetQueueStatus` は `ulide-platform-win32`（`unsafe` はここだけ）。`core`・`platform`・`ui` は `#![forbid(unsafe_code)]` のまま。字句の規則（決定表に相当）は全条件を表駆動テストで網羅し（contracts/core-syntax.md §2〜§4）、増分の正しさはランダム編集で全体の再解析と比べる（FR-022） |
| 5 | 通信・書き込み先・常駐物の追加がないこと（原則 V） | PASS | 通信なし、ファイル・レジストリへの書き込みなし、常駐物なし。probe はトークン・内容を返さず `lang`・`pending` だけ（contracts/perf-cli.md §4）。`ULIDE_PERF_THEME` は `ULIDE_PERF_READY` があるときだけ読み、OS の設定を変えない |
| 6 | 引用する設計書の ID（原則 VI） | PASS | FNC-020、FR-027、ASM-057、AC-035、AC-090、NFR-001〜005・007・009、ASM-067・082・101、CON-004・005、ADR-007・019、03 §6.2、M-004・008・010・022（§4.3・§4.3.1）・030（§4.1）・035、00_Module_Common 仮置き M-09・M-11・M-20、00_Screen_Common §3.8・§3.10、SCR-001 §2 No.2 |

**設計書との差分（原則 VI。要件と食い違うものは無い。実装と同じ変更で M-008・M-020・M-022・M-030 に注記する）**：
- `Highlighter::invalidate` の引数に変更範囲の終わりと `revision` を足す（M-008 §4.2：R-03、A-007）。`spans` は呼び出し側の `&mut Vec<Span>` に書いて `bool` を返す（M-008 §4.3 の `Option<SmallVec>`：R-05、A-006）。`advance`・`settle`・`reset` を足す（R-10、R-11）。`RustCache` に `trusted`・`dirty_end`・`revision` を足す（M-008 §5：R-02）。
- 続きの予約は M-20 のとおり `PostMessageW`（既存の `WM_APP_NOTIFY`）。入力が待っている間だけ一度だけのタイマーに切り替える（M-008 §4.3 手順 3 への追記、M-030 のタイマーの用途に追加：R-11、A-010）。`Window::input_pending` を足す（M-020 §4.1）。
- 色オブジェクトは `windows-core` の `#[interface]` の 1 メソッドのインターフェース（M-022 §4.3.1 の「色オブジェクト」の具体化）。レイアウトのキャッシュ項目に色の範囲のハッシュを持つ（M-022 §4.4：R-08、A-009）。
- `Highlighter` は M-010 §5 のとおり `Tab` が持ち、`EditorView` の描画・編集後処理に引数で渡す（R-12、A-008）。

**Post-design re-check（Phase 1 後）**：data-model・contracts・quickstart の内容で 1〜6 を再確認し、すべて PASS。新しい常駐物・起動時の処理・通信・書き込み先・外部依存は増えていない。Complexity Tracking は不要。

## Project Structure

### Documentation (this feature)

```text
specs/006-syntax-highlight/
├── spec.md
├── plan.md              # このファイル
├── research.md          # Phase 0（R-01〜R-14）
├── data-model.md        # Phase 1
├── quickstart.md        # Phase 1（確認手順）
├── contracts/
│   ├── core-syntax.md            # syntax の API、for_path・字句・キャッシュの表（表駆動テストの正）、ui の約束（V10〜V22）
│   ├── platform-render-color.md  # draw_shaped の runs の意味、色オブジェクト、Window::input_pending、TIMER_SYNTAX
│   └── perf-cli.md               # ulide-perf への追加（e2e E100〜E114、latency --file、open --file .rs、synmem、probe.syntax）
├── assumptions.md
├── checklists/requirements.md
└── tasks.md             # /feature-tasks で作成
```

### Source Code (repository root)

単位 #1〜#5 の構成（各 plan.md）に、次を **追加・変更** する。

```text
crates/
├── core/src/
│   ├── lib.rs            # pub mod syntax
│   ├── syntax.rs         # 新規：TokenKind・Span・LineState・lex_line・Budget・RustCache・Highlighter（M-008、R-01〜R-07）
│   └── tabs.rs           # Tab.highlighter（新規・開く・別名保存：R-12）
├── platform/src/
│   ├── ui.rs             # Window::input_pending（既定 false）、ColorRun の意味の文書化
│   └── fake.rs           # FakeRenderer の draw_shaped に runs の記録、FakeWindow の input_pending
├── platform-win32/src/
│   ├── text.rs           # IColorEffect・ColorEffect、DrawGlyphRun の効果の色、キャッシュ項目の runs_hash（R-08）
│   ├── render.rs         # draw_shaped の runs → SetDrawingEffect、effects のキャッシュ
│   ├── window.rs         # input_pending（GetQueueStatus）
│   └── perf.rs           # probe の syntax、ULIDE_PERF_THEME
├── ui/src/
│   ├── editor_view.rs    # paint の hl 引数・予算・color_runs、after_edit_syntax、continue_syntax、syntax_pending（R-09〜R-11）
│   ├── editor_view/syntax_runs.rs  # 新規：Span → ColorRun の変換（制御文字の記号・窓：R-09）
│   └── theme.rs          # Theme::token_color（data-model §5.1）
├── app/src/
│   ├── controller.rs     # 編集の後の after_edit_syntax、paint への highlighter、notified／timer での continue_syntax
│   └── file_flow.rs      # 開く・別名保存の完了での Highlighter の作成・作り直し（単位 #3 のファイル）
└── perf/src/
    ├── fixtures.rs       # ac035.rs/.txt、AC035.RS、edit_base.rs、s2_1000.rs、s3_10mb.rs、long_line.rs
    ├── e2e_syntax.rs     # 新規：E100〜E114
    ├── latency.rs        # --file
    └── synmem.rs         # 新規：synmem
```

**Structure Decision**: 字句の規則とキャッシュは core（M-008、OS なしでテスト）、トークンから色への対応・表示用テキストへの位置の変換・描画の予算と続きの予約は ui（M-030・M-035）、範囲ごとの色の描画と入力待ちの確認は platform-win32（M-022・M-021）、`Highlighter` の作成・作り直しは app の開く・保存の流れ（M-010 の `Tab` が所有）に分ける（00_Module_Common §2 の配置）。単位 #7（検索の一致の強調）は同じ `runs` の経路（色の範囲の後勝ち）を使える。

## 実装の要点（tasks への申し送り）

1. **core を先に**：`lex_line` と表（L01〜L45）→ キャッシュ（C01〜C12）→ ランダム編集（V01）。単位 #3・#4 の実装中でも `syntax.rs` は独立して書ける（`Buffer` だけに依存）。
2. **描画の色は platform-win32 で単独に確かめる**：`draw_shaped` に固定の `runs` を渡す小さなテスト（`TextEngine` の単体テスト：色オブジェクトの作成、`SetDrawingEffect` の成功、同じキーで `runs` だけ変えたときに作り直さないこと）を先に通す。`#[interface]` が使えなければ R-08 の代替 (2) にする。
3. **ui の接続**：`paint` の引数に `&mut Highlighter` を足すと既存のテスト（`editor_view/tests.rs`）の呼び出しも変わる。テスト用に `Highlighter::Plain` を渡す補助を用意し、単位 #2 のテストは結果が変わらないこと（V11）を確かめる。
4. **app の接続は単位 #3（と #4）の `Tab` の上に**：単位 #3 が実装中なので、`Tab.highlighter` と `file_flow` の変更は単位 #3 の `Tab`・`FileFlow` が入ってから行う。単位 #4 が入っていればアクティブなタブの `highlighter` を、入っていなければ `AppState.doc` のものを使う。
5. **最後に E2E と測定**：E100〜E114、`latency --file`、`open --file s3_10mb.rs`（と `.txt` の比較）、`synmem`、`startup`、`idle`、exe の大きさを記録し、R-14 の見積もりを実測値で直す。設計書（M-008・M-020・M-022・M-030）の注記を同じ変更で行う。

## Complexity Tracking

該当なし（Constitution Check にすべて PASS）。
