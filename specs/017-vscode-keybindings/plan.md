# Implementation Plan: VS Code に揃えたショートカット

**Branch**: `main`（ブランチは作らない） | **Date**: 2026-12-06 | **Spec**: [spec.md](spec.md)
**Input**: Feature specification from `specs/017-vscode-keybindings/spec.md`

## Summary

キー対応表（`crates/ui/src/keymap.rs` の静的な表）を VS Code（Windows）の既定に揃え、足りない行の編集・移動の操作を足す。
新しい常駐物・依存・スレッドは無い。増えるのは、静的な表の行、`Command`・`EditCmd` の列挙子、行の編集の関数（core）、
2 段階のキーの待ちの 1 フィールド、閉じたタブの履歴（最大 20 件のパスと位置。起動時は空の `Vec`）、行へ移動の小さな入力欄（開いたときに作る）。

## Technical Context

**Language/Version**: Rust 1.100（edition 2024）、既存のワークスペース
**Primary Dependencies**: 追加なし（`windows` クレートの既存の機能だけ）
**Storage**: なし（閉じたタブの履歴はメモリだけ。保存しない：FR-019）
**Testing**: `cargo test`（core の行の編集・ui のキー対応表・app の流れ）、`ulide-perf e2e --only keys`（実アプリへのキー送信。E307〜）、`cargo xtask ci`
**Target Platform**: Windows 11 x64
**Project Type**: デスクトップアプリ（既存のクレート構成：core / ui / app / platform-win32 / perf）
**Performance Goals**: 行の編集のキー → 反映の p95 ≤ 16.7 ms（10 万行。SC-004）。起動・idle・入力遅延は基準値から +10% 以内
**Constraints**: exe の増加 ≤ 64 KiB（SC-005）。起動時の確保を増やさない（原則 III）
**Scale/Scope**: キーの変更 3、新しい操作 13（メニューの項目 3 つ追加）

## Constitution Check

| 原則 | 判定 | 根拠 |
|---|---|---|
| I 軽量性 | PASS | 静的な表と小さな関数だけ。起動予算：0 ms（起動時に作るものは無い。`Vec::new()` と `bool` は確保しない）。メモリ予算：閉じたタブの履歴 ≤ 20 件 × (パス＋24 B)、行へ移動の欄は開いたときだけ。exe ≤ +64 KiB を測る |
| II 依存は最小 | PASS | 依存の追加なし |
| III 必要になるまで何もしない | PASS | 行へ移動の欄は Ctrl+G で作り、閉じたら捨てる。2 段階のキーにタイマーは使わない（期限なし：FR-002） |
| IV 層を分ける | PASS | 行の編集は core（`EditorState`、GUI なしでテスト）。キーの表・欄は ui。履歴・配線は app |
| V 利用者の環境を汚さない | PASS | 何も書き込まない |
| VI 設計書が正 | PASS | ASM-059・FR-063・M-034・M-030・M-006・SCR-001・AC-076 の記録を同じ変更で更新する（T 最終段） |

## Project Structure

### Documentation (this feature)

```text
specs/017-vscode-keybindings/
├── spec.md
├── plan.md            # このファイル
├── research.md        # 判断の記録（R-01〜R-10）
├── data-model.md      # 追加・変更する型
├── quickstart.md      # 確かめ方
├── contracts/
│   └── keymap.md      # キー対応表とメニューの差分（specs/001 の contracts/keymap.md への追補）
└── checklists/requirements.md
```

### Source Code (repository root)

```text
crates/core/src/editor.rs          # EditCmd に行の編集を追加、EditorState の実装
crates/core/src/editor/lines.rs    # 新規：行の範囲・字下げの単位・コメントの記号（純粋な関数）
crates/ui/src/command.rs           # Command の追加（EditGotoLine・TabReopenClosed・ViewScrollLine など）
crates/ui/src/keymap.rs            # BINDINGS の変更・追加、2 段階のキー、vk の追加、表示名、メニュー
crates/ui/src/shell.rs             # 2 段階のキーの待ち（Shell のフィールド）とステータスバーの表示
crates/ui/src/messages.rs          # 待ち・割り当てなし・行へ移動の文言
crates/ui/src/overlays/goto_line.rs  # 新規：行へ移動の入力欄（TextInput を使う）
crates/ui/src/editor_view.rs       # Ctrl+↑↓ のスクロール（既存のホイールの経路を使う）
crates/app/src/controller.rs       # dispatch の追加、閉じたタブの履歴、行へ移動の配線
crates/app/src/file_flow.rs        # OpenFrom::Reopen（開いた後に位置を戻す）
crates/ui/tests/keymap.rs          # 表駆動テストの更新
crates/perf/src/e2e_keys.rs        # E307〜E316 の追加
docs/…                             # 設計書の更新（FR-023）
```

**Structure Decision**: 既存の層に沿って足す。新しいクレートは作らない。

## 実装の要点（順序と注意）

1. **core の行の編集を先に**（GUI なしでテストできる：原則 IV）。各操作は「影響する行のまとまりを 1 回の `Buffer::replace` で置き換え、
   `undo.record(.., EditKind::Other, ..)` を 1 件、前後で `seal`」とし、Undo 1 回で戻る（FR-013、R-02）。選択は操作ごとに計算して設定する。
2. **キー対応表**：`BINDINGS` の配列の長さが変わる。`Ctrl+Shift+O`・`Ctrl+Shift+T`（開閉）を外し、新しい束縛を足す。
   `terminal_keeps` に `TabReopenClosed`・`AppSettings`・`TabNext/Prev`（PageUp/Down）を足す（FR-020）。
3. **2 段階のキー**：`Shell` に `chord_pending: bool`。Ctrl+K（ターミナル以外）で立て、次の `on_key_down` で第 2 キーを表で引く（R-03）。
4. **閉じたタブの履歴**：`close_tab` の `tabs.close` の前にパス・カーソル・表示位置を積む（R-06）。
5. **行へ移動の欄**：`QuickOpen` と同じ位置・見た目で 1 行の `TextInput` だけ（候補の一覧なし。R-05）。
6. **E2E と設計書**を最後に。exe の大きさ・起動・idle・入力遅延を測る（SC-005）。

## Complexity Tracking

なし（憲章の違反なし）。
