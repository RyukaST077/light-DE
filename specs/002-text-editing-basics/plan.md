# Implementation Plan: テキスト編集の基本（入力・カーソル・選択・Undo・行番号・Unicode／高 DPI）

**Branch**: `002-text-editing-basics` | **Date**: 2026-11-28 | **Spec**: [spec.md](spec.md)

**Input**: Feature specification from `specs/002-text-editing-basics/spec.md`

## Summary

単位 #1 の骨格（Win32 直接＋dwrite-gdi、Shell・keymap・メニュー）の上に、「無題-1」タブで実際に文字を編集できるエディタを載せる。
`crates/core`（ulide-core）を新設して rope のバッファ（M-004）・Undo（M-005）・編集操作（M-006）を OS なしの純粋なロジックとして実装し、
`crates/ui` にエディタの表示（M-030：行番号・現在行・選択・キャレット・自前のスクロールバー・見えている行だけのレイアウト）を加える。
platform には描画の外でも使える `TextShaper`（DirectWrite のクラスタ境界の x を ui へ返す）・タイマー・ホイール・文字入力・`WM_DPICHANGED` の追従を足す。
検証は core の表駆動テスト（決定表の全列）、ui の Fake による描画命令のテスト、`ulide-perf e2e`（E20〜E34）・`latency`（NFR-005、ASM-082）・`dpi`（AC-052）で行う。

## Technical Context

**Language/Version**: Rust 1.100.0（edition 2024、`rust-toolchain.toml` で固定：CON-001。単位 #1 と同じ）

**Primary Dependencies**: 単位 #1 の `windows`／`windows-core` 0.61 に加え、`ulide-core` に `ropey` 1.6.1（`default-features = false, features = ["simd"]`）と `unicode-segmentation` 1.12。どちらも ADR-006・00_Module_Common §1.1・TBL-007 で採用済み（research R-02、A-015、A-016）。`windows` の feature 追加：`Win32_UI_Input_Ime` は使わない（IME は単位 #5）。`Win32_System_DataExchange`（`WM_COPYDATA` の `COPYDATASTRUCT`、測定時のみ）を追加

**Storage**: N/A（保存は単位 #3。測定時だけ `ULIDE_PERF_INPUT_LOG` のファイルへ書く：FR-032）

**Testing**: `cargo test -p ulide-core`（決定表：contracts/core-editor.md の E01〜E44、B01〜B08、性質テスト）、`cargo test -p ulide-ui`（`FakeShaper`／`RecordingRenderer` によるエディタの表示・当たり判定・スクロール・無効化範囲）、`cargo clippy --workspace -- -D warnings`、`ulide-perf e2e --only edit`／`latency`／`dpi`／`startup`／`idle`（Release exe）

**Target Platform**: Windows 11 x86_64（`x86_64-pc-windows-msvc`、CRT 静的リンク）

**Project Type**: desktop-app（Win32 ネイティブ、単一プロセス・単一 exe）

**Performance Goals**: 入力遅延 p95 ≤ 16.7 ms（NFR-005、区間は ASM-082。Phase 0 の同方式で p95 1.3 ms）。NFR-001〜004 を後退させない（コールド起動 ≤ 100 ms、アイドル PWS ≤ 30 MB、exe ≤ 10 MB、アイドル CPU ≤ 0.1%）

**Constraints**: 入力経路で I/O・全体の再レイアウト・内容全体の走査をしない（03 §6.2、FR-031）。アイドル時のタイマー 0（自動スクロールのタイマーはドラッグでエディタ外にいる間だけ）。キャレットは点滅しない。`unsafe` は platform-win32 と perf のみ。core は OS・GUI に依存しない

**Scale/Scope**: 1 タブ（無題-1）、1 行 50 MB まで編集可能（開く上限は単位 #3）、Undo 10,000 操作、表示行 ± 64 行のレイアウトキャッシュ、決定表のテスト約 60 ケース、E2E 15 ステップ

## Constitution Check

*GATE: Must pass before Phase 0 research. Re-check after Phase 1 design.*

| # | 確認項目（憲章「開発フローと品質ゲート」） | 結果 | 根拠 |
| -- | -- | -- | -- |
| 1 | 使う性能予算の枠と見積もり（原則 I） | PASS | 起動：03 §6.2 の「DWrite の初期化、フォント取得 5 ms」（エディタのテキスト形式 1 つを追加。Phase 0 で DWrite 初期化全体 1.0 ms）、「1 枚目の描画 10 ms」（行番号「1」とキャレットのみ）。メモリ：「フォント・テキストレイアウト 4 MB」（LRU 上限 4 MB、通常 < 0.5 MB）、「UI 状態 2 MB」（LineCache は表示行 ± 64 行）、「テキスト 1 MB」（1,000 行で < 0.2 MB）。入力経路：03 §6.2 の「core で同期編集 → 変更行だけレイアウト → 無効化領域だけ描画」。exe：+約 0.2〜0.3 MB（R-02） |
| 2 | 追加する依存と判定記録（原則 II） | PASS | `ropey`（MIT）・`unicode-segmentation`（MIT OR Apache-2.0）。ADR-006・00_Module_Common §1.1・03 §8・TBL-007 で採用済みのため新しい BP-102 の判定記録は不要。auto モードの規則で A-015・A-016 に代替案（依存なしを含む）を記録。非同期・GUI・ネットワーク系なし |
| 3 | 起動時・アイドル時に新たに動くものがないこと（原則 III） | PASS | スレッドの追加なし。タイマーは自動スクロール中だけ（R-09）。キャレットの点滅なし。起動時にファイルを読まない（エディタは空）。描画は無効化された行だけ（R-10） |
| 4 | crate の依存方向と `unsafe` の位置（原則 IV） | PASS | `app → ui → core`、`app → core`、`ui → platform`、`app → platform-win32 → platform`。`core` は std・ropey・unicode-segmentation のみで OS・GUI に依存しない、`#![forbid(unsafe_code)]`。`unsafe` は platform-win32 と perf のみ。編集バッファの操作（NFR-019 の対象）は contracts/core-editor.md の決定表を全列テスト |
| 5 | 通信・書き込み先・常駐物の追加がないこと（原則 V） | PASS | 通信なし。書き込みは測定時（`ULIDE_PERF_READY` と `ULIDE_PERF_INPUT_LOG` の両方がある時）の入力ログだけ（M-037 で定義済み）。測定用の `EditorProbe` は内容そのものを外へ出さず、ハッシュと位置だけ（A-017）。常駐物なし |
| 6 | 引用する設計書の ID（原則 VI） | PASS | FNC-016・018・019・024、FR-021・022・024〜026・040・041、NFR-005・012・021、AC-028・029・031〜034・051・052・090、BRL-002・008、EX-016、ASM-041・056・060・063・067・082、ADR-006・019、M-004〜006・020〜022・030・034・035・037、00_Screen_Common §3.3・§3.4・§3.6・§3.8、SCR-001 §2.3・§4.1・§4.4、仮置き S-06・S-08・S-09・S-25・M-05・M-07・M-11・M-49 |

**設計書との差分（原則 VI。PO 承認が要る食い違いはなし。実装と同じ変更で設計書に注記する）**：
- `TextShaper` を `Window::shaper()` で描画の外にも公開し、`stops`（クラスタ境界の x）を ui へ返す（M-020 の `Renderer::layout`／`hit_test_*` の具体化：R-05、A-019）。
- `preferred_col`（M-006）を表示上の x（DIP）で持つ（全角・絵文字で桁がずれないため：data-model §3）。
- 長い行の窓の左端 x を文字数 × 半角幅で近似（M-49 の具体化：R-06、A-014）。
- 測定用の `EditorProbe`（`ULIDE.EditorProbe`、`WM_APP + 0x50`）を M-037・M-021 に追記（A-017）。
- 単語境界の移動先の規則（R-03）を M-004 §4.5 に追記。

**Post-design re-check（Phase 1 後）**：data-model・contracts・quickstart の内容で 1〜6 を再確認し、すべて PASS。新しい常駐物・スレッド・通信・書き込み先は増えていない。Complexity Tracking は不要。

## Project Structure

### Documentation (this feature)

```text
specs/002-text-editing-basics/
├── spec.md
├── plan.md              # このファイル
├── research.md          # Phase 0（R-01〜R-14）
├── data-model.md        # Phase 1
├── quickstart.md        # Phase 1（確認手順）
├── contracts/
│   ├── core-editor.md       # ulide-core の API と決定表（表駆動テストの正）
│   ├── platform-ui-ext.md   # 単位 #1 の platform-ui 契約への追加（TextShaper、タイマー、ホイール、DPI、文字入力）
│   └── perf-cli.md          # ulide-perf への追加（e2e E20〜E34、latency、dpi、EditorProbe）
├── assumptions.md
├── checklists/requirements.md
└── tasks.md             # /feature-tasks で作成
```

### Source Code (repository root)

単位 #1 の構成（`specs/001-app-shell-skeleton/plan.md`）に、次を **追加・変更** する。

```text
Cargo.toml                    # [workspace.dependencies] に ropey・unicode-segmentation・ulide-core を追加
crates/
├── core/                     # 新規：ulide-core（forbid(unsafe_code)、OS 非依存）
│   ├── Cargo.toml            # ropey 1.6.1（default-features=false, simd）、unicode-segmentation 1.12
│   └── src/
│       ├── lib.rs
│       ├── buffer.rs         # M-004（R-03 の境界、← prototype/phase0/src/open.rs の Loaded の形）
│       ├── undo.rs           # M-005（data-model §4.1 の決定表）
│       └── editor.rs         # M-006（contracts/core-editor.md §2）
├── platform/src/
│   ├── ui.rs                 # FontRole::Editor、MouseKind::Wheel、time_ms、IBeam、TimerId、FontMetrics、ShapedLine、TextShaper、
│   │                         # Window／Renderer／WindowHandler への追加（contracts/platform-ui-ext.md）
│   └── fake.rs               # FakeShaper、FakeWindow のタイマー記録、RecordingRenderer の draw_shaped
├── platform-win32/src/
│   ├── text.rs               # TextCache（Rc<RefCell>）、shape_line（GetClusterMetrics → stops）、エディタのテキスト形式（タブ位置）、font_metrics
│   ├── render.rs             # draw_shaped、set_dpi（M-022 §4.5）
│   ├── window.rs             # WM_CHAR（サロゲート結合）、WM_DPICHANGED、WM_MOUSEWHEEL／HWHEEL、WM_TIMER、WM_CAPTURECHANGED、dpi の保持
│   └── perf.rs               # 入力ログ（R-11）、EditorProbe の応答（WM_COPYDATA）
├── ui/src/
│   ├── editor_view.rs        # M-030：paint、on_key／on_char／on_mouse、ensure_visible、スクロールバー、after_edit（無効化範囲）
│   ├── editor_view/line_cache.rs   # 表示用テキスト（制御文字の記号化・位置対応）、長い行の窓、± 64 行の保持
│   ├── shell.rs              # エディタ領域を EditorView に委ねる。ステータスバーにカーソル位置、エディタ上で IBeam
│   ├── command.rs            # is_available に EditUndo・EditRedo・EditSelectAll（EditorInput／EditorMouse は追加しない：EditorView が EditCmd に変え controller が直接 apply する。ASSUMPTION A-024）
│   └── theme.rs              # （既存の全トークンを使う：selection、current_line、line_number_current、caret）
├── app/src/controller.rs     # AppState.editor（EditorState）、dispatch に Editor*／EditUndo／EditRedo／EditSelectAll
└── perf/src/
    ├── input.rs              # KEYEVENTF_UNICODE による文字列の入力（← phase0 bin/latency.rs）
    ├── probe.rs              # メッセージ専用ウィンドウと EditorProbe の要求・応答
    ├── e2e_edit.rs           # E20〜E34
    ├── latency.rs            # ← phase0 bin/latency.rs（Desktop Duplication）
    └── dpi.rs                # dpi サブコマンド
```

**Structure Decision**: 00_Module_Common §2 のとおり core を新設し、M-004〜006 を置く（R-01）。タブ（M-010）は作らず、AppState が 1 つの `EditorState` を持つ（単位 #4 で `Tab` に入れ替える）。テストは core・ui の `#[cfg(test)]`（表駆動・Fake）、E2E と性能は `ulide-perf`。

## 実装の要点（tasks への申し送り）

1. **単位 #1 の完了を待つ**：platform・ui・app・perf は単位 #1 が作成中。この単位のタスクは単位 #1 の tasks.md が完了してから始める（core だけは独立して先に作れる）。トレイトの追加はデフォルト実装付きで後方互換にする（contracts/platform-ui-ext.md）。
2. **core を先に、表駆動で**：contracts/core-editor.md の E01〜E44・B01〜B08 をテストとして先に書き、buffer → undo → editor の順に通す。時刻は `Instant` を引数で渡し、テストでは基準時刻＋オフセットを使う。
3. **TextShaper（R-05）**：`GetClusterMetrics` から `stops` を作る。UTF-16 の長さ ↔ UTF-8 オフセットの変換は shape_line の中で 1 回だけ行う。キャッシュのキーは `(owner, line, revision)`。`draw_shaped` 中にキャッシュを可変借用したままにしない。
4. **入力経路（R-08、R-10）**：`WM_CHAR` は 0x20 未満・0x7F を捨てる。Enter・Tab・BackSpace は `key_down`。編集後は `EditOutcome` から変わった行だけを無効化。行番号の桁が変わったらエディタ全体。ステータスバーは文字列が変わったときだけ。
5. **DPI（R-07）**：`WM_DPICHANGED` の手順を M-021 §4.3 の順で。行の高さは物理ピクセルに丸める。`dpi_changed` で LineCache を空にするが、先頭行・カーソル・選択は保つ。
6. **測定（R-11、R-12）**：入力ログと EditorProbe は `ULIDE_PERF_READY` が無ければ分岐 1 回だけで、メモリも確保しない。E2E の内容は `KEYEVENTF_UNICODE` で作る（A-001）。
7. **設計書の注記（原則 VI）**：M-004 §4.5（単語の移動先）、M-006 §5（`preferred_x`）、M-020 §4.1（`TextShaper`、`Window::shaper`、タイマー・ホイールの追加）、M-030 §4.2（窓の左端の近似、A-012 の横スクロールの範囲、A-013 のスクロールバー）、M-021 §4.3・M-037 §3（`EditorProbe`）に 1〜2 行ずつ追記する。
8. **完了の確認**：`ulide-perf e2e`（E01〜E34）、`latency`（p95 ≤ 16.7 ms）、`dpi`（100〜200% の 5 段階、quickstart の手順）、`startup`・`idle`（後退がないこと）を実行し、結果を `specs/002-text-editing-basics/e2e-report.md` に記録する。`quality-gate` を通す。

## Complexity Tracking

該当なし（Constitution Check に違反なし）。
