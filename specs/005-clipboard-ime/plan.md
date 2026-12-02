# Implementation Plan: クリップボードと日本語 IME 入力

**Branch**: `005-clipboard-ime` | **Date**: 2026-11-28 | **Spec**: [spec.md](spec.md)

**Input**: Feature specification from `specs/005-clipboard-ime/spec.md`

## Summary

エディタのコピー・切り取り・貼り付け（FNC-017）と、日本語 IME の変換中の文字列のインライン表示・候補一覧の位置合わせ・確定文字列の挿入（FNC-023）を、単位 #1〜#4 の上に足す。
OS との接続は platform-win32 に閉じ込める：クリップボードは `clipboard.rs`（M-024、`CF_UNICODETEXT`、10 ms × 3 回の再試行、`Drop` で必ず閉じる）、IME は `ime.rs`（M-023、phase0 で 30 回とも成功した IMM32 の実装を移植）。ui・app へは `Window::clipboard()`／`Window::ime()` と `WindowHandler::ime`／`ime_char_rect`／`focus_changed` のトレイトで渡す。
改行のそろえ（I-11、M-44）・確定文字列の整え（A-012）・貼り付け／切り取りの Undo（A-007）は core の純関数とメソッドで、表駆動テストで網羅する。
変換中の文字列は ui の `EditorView` が「持ち主のタブ」付きで持ち（R-08）、キャレットの行を 1 回だけ整形して下線付きで描き、`IMR_QUERYCHARPOSITION` にはその整形結果を引いて答える（再整形しない：Phase 0 の遅延の原因を避ける）。
変換中のクリック・タブの切り替え・メニュー・フォーカスの喪失では、platform がハンドラーを呼ぶ前に `CPS_COMPLETE` で確定させる（I-22、R-07）。
検証は core・ui・app・platform-win32 の表駆動テスト、`ulide-perf e2e --only clip`（E80〜E90）・`--only ime`（E91〜E99）、`ulide-perf ime`（phase0 `ime.rs` の移植）で行う。

## Technical Context

**Language/Version**: Rust 1.100.0（edition 2024、`rust-toolchain.toml` で固定：CON-001。単位 #1〜#4 と同じ）

**Primary Dependencies**: 新しい crate は追加しない（ASSUMPTION A-013）。`windows` 0.61 の feature を platform-win32 に `Win32_UI_Input_Ime`・`Win32_Globalization`・`Win32_System_DataExchange`（単位 #2 で追加済みなら不要）・`Win32_System_Memory`・`Win32_System_Ole`、perf に `Win32_System_DataExchange`・`Win32_System_Memory`・`Win32_System_Ole` を足す（research R-01）

**Storage**: なし（クリップボードの内容も IDE 内に保持しない：FR-026）

**Testing**: `cargo test -p ulide-core`（P01〜P15、I01〜I06、N・S）、`cargo test -p ulide-ui`（U01〜U14、K01）、`cargo test -p ulide-app`（G01〜G18）、`cargo test -p ulide-platform-win32`（W01〜W06）、`cargo clippy --workspace -- -D warnings`、`ulide-perf e2e --only clip`／`--only ime`／`ime --cycles 30`／`startup`／`idle`（Release exe）

**Target Platform**: Windows 11 x86_64（`x86_64-pc-windows-msvc`、CRT 静的リンク）、Windows 11 標準の日本語 IME（AC-050）

**Project Type**: desktop-app（Win32 ネイティブ、単一プロセス・単一 exe）

**Performance Goals**: 変換中の文字列の更新から表示まで p95 ≤ 16.7 ms（NFR-005、アプリ内の区間：ASM-082。Phase 0 で 7.1 ms、再整形をやめて下がる見込み）。1 MB のコピー・貼り付け ≤ 500 ms（A-008）。IME を 30 回使った後の PWS 増加 ≤ 1 MB、アイドル CPU ≤ 0.1%（SC-005）。NFR-001〜003 を後退させない

**Constraints**: スレッド・常駐の処理・タイマーを足さない。入力経路で I/O・全体の再レイアウトをしない（変換中はキャレットの行だけ）。クリップボードは UI スレッドで同期（開けないときの待ちは最大 30 ms：I-03）。`unsafe` は platform-win32 と perf のみ。core は OS・GUI に依存しない

**Scale/Scope**: 対象はエディタとタブの「パスのコピー」（1 行入力・ターミナルは後続単位：A-001）。表駆動テスト約 70 ケース、E2E 20 ステップ、測定 1 種

## Constitution Check

*GATE: Must pass before Phase 0 research. Re-check after Phase 1 design.*

| # | 確認項目（憲章「開発フローと品質ゲート」） | 結果 | 根拠 |
| -- | -- | -- | -- |
| 1 | 使う性能予算の枠と見積もり（原則 I） | PASS | 起動：新しい初期化なし（`ImeState` は値の初期化だけ、`ImmGetContext` は IME のメッセージが来たときだけ。`imm32.dll` は起動時から読み込み済み：Phase 0 第 4 回）。03 §6.2 の起動予算の枠を使わない。メモリ：IME 使用で約 0.65 MB → 03 §6.2「予備 13 MB」（設計書に記載済み）。変換中の行のレイアウト 1 つは単位 #2 の LRU 上限 4 MB を共有。クリップボードの内容は保持しない（操作中だけ一時的に確保）。入力経路：変換中の更新ごとにキャレットの行の整形 1 回（単位 #2 のキー入力と同じ費用）、`IMR_QUERYCHARPOSITION` は保持した `stops` を引くだけ（R-09）。exe：+約 30〜60 KB（R-15） |
| 2 | 追加する依存と判定記録（原則 II） | PASS | 新しい外部 crate なし。`windows` の feature の追加だけ（同じ crate、ADR-004 の IMM32、IF-003 の API）。auto モードの規則で A-013 に「依存なし」を含む代替案（`clipboard-win`・`arboard`）を記録。非同期・GUI・ネットワーク系なし |
| 3 | 起動時・アイドル時に新たに動くものがないこと（原則 III） | PASS | スレッド・タイマー・ポーリングを足さない。キャレットは点滅しない（変換中も）。クリップボードの監視（`AddClipboardFormatListener`）をしない（貼り付けのときだけ読む）。アイドル時の描画なし（G18、`ime` の `idle_cpu_pct`） |
| 4 | crate の依存方向と `unsafe` の位置（原則 IV） | PASS | `normalize_eol`・`sanitize_ime`・`paste`・`cut_commit`・`commit_ime` は `ulide-core`（OS なし）。`Clipboard`・`ImeControl`・`ImeEvent` は `ulide-platform`（std のみ、`forbid(unsafe_code)`）。IMM32・クリップボードの呼び出しは `ulide-platform-win32` だけ（`unsafe` はここと perf のみ）。編集バッファの操作（NFR-019 の対象）の追加分（貼り付け・切り取り・確定）は contracts §2 の決定表を全列テスト |
| 5 | 通信・書き込み先・常駐物の追加がないこと（原則 V） | PASS | 通信なし。書き込み先の追加なし（クリップボードは利用者の操作で置くだけ）。レジストリなし。probe は変換中の文字列のハッシュと長さだけを返し、文字列・クリップボードの内容を返さない。E2E は終了時にクリップボードと IME の状態を元に戻す |
| 6 | 引用する設計書の ID（原則 VI） | PASS | FNC-017・023、FR-023・039・040・041、NFR-002・004・005・019、AC-030・050、ASM-059・060・063・082、ADR-004・018、BRL-002、RSK-105、IF-003・IF-005、M-006・020・021・023・024・029・030・034・037、SCR-001（No.5、§4.3、§4.4）、00_Screen_Common §3.6・§3.7・§3.8・I-006、00_Interface_Common 仮置き I-03・I-11・I-14・I-22、00_Module_Common 仮置き M-44、S-27・S-31、03 §6.2、Phase 0 第 4 回 |

**設計書との差分（原則 VI。要件と食い違うものは無い。実装と同じ変更で設計書に注記する）**：
- `copy_text` は生の文字列を返し、CRLF へのそろえは `set_text` だけで行う（M-006 §4.2 の記述を M-44 にそろえる：R-03、A-018）。
- 変換中の文字列を core の `EditorState.composition`（M-006 §4.5、M-030 §4.1）ではなく ui の `EditorView.ime`（持ち主のタブ付き）に置く（R-08、A-014）。
- 変換中の確定（I-22）を、controller が `complete()` を呼ぶ形ではなく、platform-win32 がマウスの押下・`WM_KILLFOCUS` の前に行う。`complete()` は後回しの処理（M-023 §4.2、M-021 §4.3：R-07、A-015）。
- `WindowHandler::ime_char_rect`・`focus_changed` と `Window::clipboard()`／`ime()` の追加（M-020 §4.1 の `Clipboard`／`ImeControl` を `Window` から取り出す形に具体化：R-02、R-10、R-12）。
- エディタの右クリックメニューの項目（SCR-001 §4.4 に追記：A-003）、`LayoutKey.owner = 3`（変換中の行：R-09）。
- 測定用の `WM_APP + 0x52`（IME のオン／戻す）と probe の `ime`（M-037 §3、M-021 §4.3：A-017。番号は単位 #2 の DPI の模擬の 0x51 と重なるため 0x52：ASSUMPTION A-019）。

**Post-design re-check（Phase 1 後）**：data-model・contracts・quickstart の内容で 1〜6 を再確認し、すべて PASS。新しい常駐物・起動時の処理・通信・書き込み先・外部依存は増えていない。Complexity Tracking は不要。

## Project Structure

### Documentation (this feature)

```text
specs/005-clipboard-ime/
├── spec.md
├── plan.md              # このファイル
├── research.md          # Phase 0（R-01〜R-15）
├── data-model.md        # Phase 1
├── quickstart.md        # Phase 1（確認手順）
├── contracts/
│   ├── core-ui-clipboard-ime.md   # core の API と決定表、ui・app・platform-win32 の表駆動テスト（P・I・N・S・W・U・K・G）
│   ├── platform-ime-clipboard.md  # Clipboard・ImeControl・ImeEvent、Window／WindowHandler の追加、Win32 の処理順、Fake
│   └── perf-cli.md                # e2e E80〜E99、ime サブコマンド、probe の ime、WM_APP + 0x52
├── assumptions.md
├── checklists/requirements.md
└── tasks.md             # /feature-tasks で作成
```

### Source Code (repository root)

単位 #1〜#4 の構成（各 plan.md）に、次を **追加・変更** する。

```text
crates/
├── core/src/
│   └── editor.rs         # normalize_eol、sanitize_ime、copy_text、cut_commit、paste、commit_ime（R-03〜R-05）
├── platform/src/
│   ├── ui.rs             # Clause、Composition、ImeEvent、Clipboard、ImeControl、Window::clipboard／ime、
│   │                     # WindowHandler::ime／ime_char_rect／focus_changed（contracts/platform-ime-clipboard.md）
│   └── fake.rs           # FakeClipboard、FakeIme、FakeWindow の clipboard()／ime()
├── platform-win32/
│   ├── Cargo.toml        # windows の feature 追加（R-01）
│   └── src/
│       ├── lib.rs        # mod clipboard、mod ime
│       ├── clipboard.rs  # 新規：M-024（to_crlf_utf16、utf16_until_nul、open_with_retry、ClipboardGuard）
│       ├── ime.rs        # 新規：M-023（ImeState、ImeContext、handle_message、utf16_to_utf8_offsets、clauses_from、
│       │                 #       set_caret／complete／enable、perf の ime_open） ← prototype/phase0/src/main.rs 1181〜1364・1882〜1913 行
│       ├── window.rs     # WM_IME_* の委譲、WM_SETFOCUS／KILLFOCUS、ボタン押下前の CPS_COMPLETE、KeyEvent.composing、
│       │                 # run_deferred の ime_complete、Window::clipboard／ime の実装
│       └── perf.rs       # probe の ime、入力ログの kind=1、WM_APP + 0x52
├── ui/src/
│   ├── command.rs        # is_available に EditCut／EditCopy／EditPaste／TabCopyPath
│   ├── editor_view.rs    # ImeView（owner・comp・serial・shaped）、変換中の行の描画と下線、ime_char_rect、caret_rects、A-006
│   ├── shell.rs          # PopupOwner::Editor、エディタの右クリック・Shift+F10・VK_APPS、タブの「パスのコピー」の enabled
│   └── messages.rs       # （I-006 は単位 #3 のまま。追加なし）
├── app/src/
│   └── controller.rs     # EditCopy／EditCut／EditPaste／TabCopyPath、ime(Commit) → owner、set_caret・enable の同期、
│                         # タブの切り替え・閉じる前の complete()
└── perf/
    ├── Cargo.toml        # windows の feature 追加
    └── src/
        ├── clip.rs       # 新規：perf のクリップボード操作（contracts/perf-cli.md §1）
        ├── e2e_clip.rs   # 新規：E80〜E90
        ├── e2e_ime.rs    # 新規：E91〜E99
        └── ime.rs        # 新規：ime サブコマンド ← prototype/phase0/src/bin/ime.rs（候補一覧の画素判定、PWS、遅延）
```

**Structure Decision**: 00_Module_Common §2 の配置どおり、OS の呼び出しは platform-win32（M-023 `ime.rs`・M-024 `clipboard.rs`）、OS の抽象は platform（M-020）、規則は core（M-006）、表示は ui（M-030）、流れは app（M-002）に分ける。phase0 の IMM32 の実装と `ime.rs` の測定方式をそのまま移植し、新しい技術的な試作は要らない（R-07 の `CPS_COMPLETE` の同期性だけは実装の最初に E2E で確かめる）。

## 実装の要点（tasks への申し送り）

1. **単位 #2〜#4 の完了を待つ**：この単位は `EditorState`（単位 #2）、`Tab`・`I-006` の通知（単位 #3）、`Tabs`・`TabId`・`PopupOwner`・`TabCopyPath`（単位 #4）の上に足す。core の純関数（`normalize_eol`・`sanitize_ime`）と platform-win32 の純関数（`to_crlf_utf16` 等）は先に書ける。
2. **表駆動を先に**：contracts/core-ui-clipboard-ime.md の N・S・P・I・W をテストとして先に書き、core → platform-win32（純関数）→ platform のトレイト → ui → app の順に通す。
3. **IMM32 の移植（R-06）**：`prototype/phase0/src/main.rs` の `ImeContext`（1181 行〜）、`ime_set_windows`（1219 行〜）、`on_ime_composition`（1257 行〜）、`ime_query_char_position`（1317 行〜）、`ime_open`（1351 行〜）、`WM_IME_*` の振り分け（1882〜1913 行）を `ImeState` の形に移す。phase0 の `with_app` 呼び出しは `WindowHandler::ime`／`ime_char_rect` に置き換える。phase0 の `qpc` 記録は perf の入力ログ（`kind=1`）に置き換える。
4. **確定のタイミング（R-07）を最初に確かめる**：`ime.rs` と window.rs のボタン押下前・`WM_KILLFOCUS` の `CPS_COMPLETE` を実装したら、E94・E97 を先に通して、確定文字列が同期で届くことを確かめる。届かない場合は R-07 の代替（フォーカスの喪失では表示を消すだけ）にし、A-004 を Rejected として e2e-report.md と assumptions.md の Status に書く。
5. **再入に注意**：`ImmNotifyIME` はハンドラーの借用中に呼ばない（単位 #1 の `with_handler` は再入時に何もしない）。`ImeControl::complete()` は `run_deferred` で、popup・close より先に実行する。
6. **変換中の行（R-09）**：`shape_line(LayoutKey{owner:3, line, revision:serial})` は `Composition` を受けたときだけ。`ime_char_rect` と描画は `ImeView.shaped` を使う。下線は `fill_rect`、色は `fg`、高さ 1／2 DIP（物理ピクセルで最低 1）。
7. **クリップボード（R-02）**：`ClipboardGuard` の `Drop` で必ず `CloseClipboard`。`SetClipboardData` が失敗したら `GlobalFree`。`get_text` は `GlobalSize` を超えて読まない。
8. **controller（data-model §7）**：`EditCut` は read_only を先に判定してクリップボードに触れない（A-002）。`ime(Commit)` は `owner` のタブへ。フォーカス・タブ数の変化で `enable`、キャレットの矩形の変化で `set_caret`。
9. **E2E（R-14）**：perf の `clip.rs` は開始時のクリップボードのテキストを保存し、終了時（失敗時も）に戻す。IME は最初に `WM_APP + 0x52`(1)、最後に (0)。101 配列では `VK_OEM_3` を送らない。
10. **設計書の注記（原則 VI）**：上の「設計書との差分」を M-006 §4.2・§4.5、M-020 §4.1、M-021 §4.3、M-023 §4.1・§4.2、M-030 §4.1、M-034（Shift+F10・アプリケーションキーのエディタのメニュー）、M-037 §3、SCR-001 §4.4 に 1〜2 行ずつ追記する。R-07 の確認結果を M-023 §4.2 に書く。
11. **完了の確認**：`cargo test --workspace`、`ulide-perf e2e`（E01〜E99）、`ime --cycles 30`、`startup`・`idle`・exe サイズ（後退なし）、quickstart §4 の手動確認を行い、`specs/005-clipboard-ime/e2e-report.md` に記録する。`quality-gate` を通す。

## Complexity Tracking

該当なし（Constitution Check に違反なし）。
