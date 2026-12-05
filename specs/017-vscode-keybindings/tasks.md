# Tasks: VS Code に揃えたショートカット

**Input**: `specs/017-vscode-keybindings/`（plan.md、spec.md、research.md、data-model.md、contracts/keymap.md）
**Tests**: 単体テストは既存の慣行どおり各タスクに含める。最終確認は Playwright ではなく `ulide-perf e2e`（Win32 のデスクトップアプリで、ブラウザーの UI が無いため。実アプリへキー入力を送って probe で確かめる）。

## Phase 1: Setup

- [X] T001 キーの定数（VK_OEM_2・OEM_4・OEM_6・OEM_COMMA・PRIOR・NEXT・K・G・L・J）と表示名を `crates/ui/src/keymap.rs` の `vk`・`key_name` に足す

## Phase 2: Foundational

- [X] T002 `Command` に `EditGotoLine`・`EditToggleComment`・`TabReopenClosed`・`ViewScrollLine(i8)` を足し、`ALL`・`name()`・`is_enabled` を更新する（`crates/ui/src/command.rs`）
- [X] T003 core に行の範囲の関数（R-09）・字下げの単位の判定（R-08）・コメントの記号の表（R-04）を `crates/core/src/editor/lines.rs` に作り、単体テストを書く

## Phase 3: US1 衝突の解消（Ctrl+K → Ctrl+O）(P1)

- [X] T004 [US1] `BINDINGS` から Ctrl+Shift+O を外し、`Shell` に `chord_pending` と第 2 キーの表 `CHORD2` を足す（`crates/ui/src/keymap.rs`、`crates/ui/src/shell.rs`）
- [X] T005 [US1] 待ち・割り当てなしのステータスバーの文言（`crates/ui/src/messages.rs`）と、フォーカス変更・マウス・IME・非アクティブ化での取り消し（`crates/ui/src/shell.rs`、`crates/app/src/controller.rs`）
- [X] T006 [US1] メニューの「フォルダを開く」の表示を「Ctrl+K Ctrl+O」にし、表駆動テストを更新（`crates/ui/src/keymap.rs`、`crates/ui/tests/keymap.rs`）

## Phase 4: US2 ターミナルの代わりのキー (P1)

- [X] T007 [US2] Ctrl+Shift+T（開閉）を外し Ctrl+Shift+@ を `ViewToggleTerminal` に割り当てる。`terminal_keeps` を更新（`crates/ui/src/keymap.rs`、`crates/ui/tests/keymap.rs`）

## Phase 5: US3 行の編集 (P1)

- [X] T008 [US3] `EditCmd` に `MoveLines`・`CopyLines`・`DeleteLines`・`SelectLine`・`InsertLine`・`Indent`・`ToggleComment` を足し、`EditorState::apply` に実装（R-02。Undo 1 回、CRLF を保つ）。単体テスト（`crates/core/src/editor.rs`）
- [X] T009 [US3] `EditorView::on_key` に Alt+↑↓・Shift+Alt+↑↓・Ctrl+Shift+K・Ctrl+L・Ctrl+Enter・Ctrl+Shift+Enter・Ctrl+]・Ctrl+[ を足す（`crates/ui/src/editor_view.rs`）。Alt+↑↓ でメニューバーに入らないことを確認（`crates/ui/src/shell.rs`）
- [X] T010 [US3] Ctrl+/ と `EditToggleComment`：app がタブのパスから記号を決めて `EditCmd::ToggleComment` を出す（`crates/app/src/controller.rs`）。編集メニューに項目を足す（`crates/ui/src/keymap.rs`、`crates/ui/src/messages.rs`）
- [X] T011 [US3] 字下げの単位を文書から決めて渡す（空白なら 4 個：設定に tab_size は無い）（`crates/app/src/controller.rs`）

## Phase 6: US4 行へ移動 (P2)

- [X] T012 [US4] `overlays/goto_line.rs` を作る（TextInput、案内、入力の検査、Enter/Esc。単体テスト）
- [X] T013 [US4] Ctrl+G の束縛、app の配線（開く・キー・文字・IME・描画・閉じる）、`EditCmd::GotoLine` とスクロール（`crates/ui/src/keymap.rs`、`crates/app/src/controller.rs`、`crates/core/src/editor.rs`）。編集メニューに項目を足す

## Phase 7: US5 タブ・画面・設定 (P2)

- [X] T014 [P] [US5] Ctrl+PageUp/PageDown → `TabPrev/TabNext`、Ctrl+, → `AppSettings`、メニューの表示（`crates/ui/src/keymap.rs`）
- [X] T015 [P] [US5] Ctrl+↑↓ → `ViewScrollLine`、`EditorView` のスクロールの関数で 1 行（`crates/ui/src/editor_view.rs`、`crates/app/src/controller.rs`）
- [X] T016 [US5] 閉じたタブの履歴（`close_tab` で積む、最大 20）と `TabReopenClosed`、`OpenFrom::Reopen` で位置を戻す。テスト（`crates/app/src/controller.rs`、`crates/app/src/file_flow.rs`）。ファイルメニューに項目を足す

## Phase 8: Polish

- [X] T017 設計書の更新：ASM-059・FR-063（01）、M-034・M-030・M-006、SCR-001、`docs/test-records/AC-076_AC-105.md`、`specs/001-app-shell-skeleton/contracts/keymap.md` に追補への参照
- [X] T018 `cargo xtask ci` 合格、exe の増加 ≤ 64 KiB（SC-005）

## Phase 9: Final Verification（`ulide-perf e2e`）

- [X] T019 [US1] E307：Ctrl+K → Ctrl+O でフォルダーの選択が開き、Ctrl+Shift+O では開かない（`crates/perf/src/e2e_keys.rs`）
- [X] T020 [US2] E308：Ctrl+Shift+@ 2 回でターミナルが開いて閉じる。E306 を Ctrl+Shift+T から書き換える
- [X] T021 [US3] E309〜E312：行の移動・複製・削除・選択・挿入・字下げ・コメントで本文のハッシュが期待どおり、Ctrl+Z で元に戻る
- [X] T022 [US4] E313：Ctrl+G → 50 → Enter でカーソルが行 50
- [X] T023 [US5] E314〜E316：Ctrl+PageDown・Ctrl+↓・Ctrl+,・Ctrl+Shift+T
- [X] T024 `ulide-perf e2e`（全群）を実行し全合格、`run --kind auto --quick` で性能の予算を確かめる

## Dependencies

Setup → Foundational → US1・US2（独立）→ US3（T003 に依存）→ US4（T008 の GotoLine）→ US5 → Polish → Final。
並列：T014・T015。US1 と US2 は別の行だが同じファイル（keymap.rs）なので順に。

## Implementation Strategy

MVP は US1＋US2（衝突の解消）。続いて US3（最もよく使う行の編集）、US4・US5。全部を 0.2.0 としてまとめて出す（PO 判断）。
