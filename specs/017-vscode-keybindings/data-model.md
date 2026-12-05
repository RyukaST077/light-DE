# Data Model: VS Code に揃えたショートカット

## 1. `Command`（ui、追加）

| 列挙子 | 名前（`name()`） | 有効条件 |
|---|---|---|
| `EditGotoLine` | `edit.goto_line` | タブがある |
| `EditToggleComment` | `edit.toggle_comment` | タブがあり、読み取り専用でない |
| `TabReopenClosed` | `tab.reopen_closed` | 常に（候補が無ければ何もしない） |
| `ViewScrollLine(i8)` | `view.scroll_line` | タブがある（−1 上、+1 下） |

既存の `FileOpenFolder` はキーだけ変わる。`AppSettings` に Ctrl+, が付く。`TabNext/TabPrev` に Ctrl+PageDown/PageUp が付く。

## 2. `EditCmd`（core、追加）

| 列挙子 | 内容 |
|---|---|
| `MoveLines { down: bool }` | 行の移動（FR-006） |
| `CopyLines { down: bool }` | 行の複製（FR-007） |
| `DeleteLines` | 行の削除（FR-008） |
| `SelectLine` | 行の選択（FR-009。内容を変えない：`is_edit` は false） |
| `InsertLine { above: bool }` | 行の挿入（FR-010） |
| `Indent { outdent: bool, unit: Indent }` | 字下げの増減（FR-011。`Indent` は `Tab` か `Spaces(n)`） |
| `ToggleComment { token: &'static str }` | 行コメント（FR-012。記号は app が拡張子から決めて渡す） |
| `GotoLine { line: usize, col: Option<usize> }` | 行へ移動（FR-015。内容を変えない） |

## 3. `Shell`（ui、追加のフィールド）

- `chord_pending: bool` — Ctrl+K を押して 2 つ目を待っている（R-03）。

## 4. `AppState`（app、追加のフィールド）

- `closed_tabs: Vec<ClosedTab>` — 新しいものが末尾。最大 20。
- `pending_restore: Option<ClosedTab>` — 開き直しで読み込み中のファイルの位置。
- `goto: Option<GotoLine>` — 行へ移動の欄（開いている間だけ）。

```text
ClosedTab { path: PathBuf, sel_head: usize, top_line: usize, scroll_x: f32 }
```

## 5. `OpenFrom`（app、追加）

- `Reopen` — 開いた後に `pending_restore` の位置へ戻し、エディタにフォーカスを移す。

## 6. 状態遷移：2 段階のキー

```text
Idle --Ctrl+K（ターミナル以外）--> Pending（ステータスバーに待ちの表示）
Pending --修飾キー単独--> Pending
Pending --表にある第 2 キー--> Idle（コマンドを実行）
Pending --Esc--> Idle（表示を消す）
Pending --表に無いキー--> Idle（「割り当てなし」を 5 秒。キーは捨てる）
Pending --フォーカス変更・マウス押下・IME 開始・非アクティブ化--> Idle
```
