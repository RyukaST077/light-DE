# M-031 ui_tree_view

← SCR-001（ファイルツリー）、SCR-012、SCR-016、SCR-018、FNC-009、FNC-010、FNC-013、FNC-025、FNC-026、FNC-027、FNC-028、FNC-036、FR-010〜014、FR-042〜048、FR-068、BRL-009、BRL-011 ／ 画面 → [SCR-001](../07_Screen_Design/SCR-001_メインウィンドウ.md) §2.1、§4.2、[00_Screen_Common](../07_Screen_Design/00_Screen_Common.md) §3.13 ／ → M-011、M-029、M-033（`TextInput`）、M-034、M-035

## 1. 概要
ワークスペースのツリー（M-011 の `TreeModel`）を、表示行だけ描画する仮想化リストとして表示する。選択・展開・開く・作成・名前変更・削除の操作を `tree.*`／`file.open_path` コマンドに変換する。名前の入力は M-033 の `TextInput` をノード行に重ねて使う。

## 2. パッケージ/配置
- **Package**: `ulide-ui`
- **File**: `crates/ui/src/tree_view.rs`

## 3. 依存関係
- M-011 workspace：`TreeModel`（展開済みノード、並び順、読み取り不可・読み込み中の印）
- M-033 overlays：`TextInput`（名前入力）
- M-034 keymap：ツリー領域のキー
- M-035 theme：`chrome_bg`、`tree_selected_bg`、`chrome_hover`

## 4. 公開メソッド/関数定義
### 4.1 `TreeView::paint`
#### 引数
| 引数名 | 型 | 必須 | 説明 |
| -- | -- | -- | -- |
| r | `&mut dyn Renderer` | 〇 | 描画先 |
| model | `Option<&TreeModel>` | 〇 | ワークスペース未選択なら `None` |
| rect | `RectDip` | 〇 | ツリー領域 |

#### 処理フロー
1. `None` なら案内文「フォルダが開かれていません（Ctrl+K Ctrl+O）」を描く（07 共通 §3.5）。クリックで `file.open_folder`。
2. 表示中のノード列（展開済みを深さ優先で平らにした `visible_rows`）のうち、`scroll_top .. + rect.h / 22` 行だけ描く。行の高さ 22 DIP（仮置き M-50: Segoe UI 9 pt の行高に上下 3 DIP の余白。エクスプローラーの既定に近い）。
3. 行：インデント 16 DIP × 深さ、フォルダは `▸`／`▾`、名前。名前の制御文字・双方向制御文字は `\u{XXXX}` に置き換えて描く（仮置き S-13）。
4. 読み取り不可のフォルダは「（読み取り不可）」を付けてグレー（FR-014）。列挙中のフォルダの下に「読み込み中…」、削除中の行に「削除中…」。
5. ルート行はワークスペースのフォルダ名（消えていれば「（ディスク上に無し）」：IF-002 §4）。
6. 名前入力中は該当行に `TextInput` を重ねる。

### 4.2 `TreeView::on_input`
#### 返り値
| 型 | 説明 |
| -- | -- |
| `Vec<Command>` | 下表 |

#### 処理フロー
| 入力 | コマンド |
| -- | -- |
| クリック、↑↓、Home、End、PageUp、PageDown | `tree.select(node)` |
| ▸▾ のクリック、フォルダのダブルクリック、→、Enter（フォルダ） | `tree.expand(node)`（展開済みなら → は最初の子へ） |
| ← | 展開中なら `tree.collapse(node)`、折りたたみ済みなら親を `tree.select` |
| ファイルのダブルクリック、Enter（ファイル） | `file.open_path { path, from: Tree }`（実行しない：FR-068） |
| F2 | 名前入力を開始（初期値＝現在の名前、拡張子の前までを選択） |
| Ctrl+Alt+N ／ Ctrl+Alt+Shift+N | 選択中のフォルダ（ファイル選択時は親）の先頭に空の名前入力を挿入 |
| 名前入力で Enter・フォーカス喪失 | `tree.new_file`／`tree.new_folder`／`tree.rename { node, name }` |
| 名前入力で Esc | 名前入力を閉じる（何もしない） |
| Delete | `tree.delete(node)`（ルートは無効） |
| 右クリック、Shift+F10、アプリケーションキー | コンテキストメニュー：開く（ファイルのみ）／新しいファイル／新しいフォルダ／名前の変更／削除／パスのコピー（仮置き S-31） |
| 文字キー（名前入力中でない） | 先頭文字が一致する次の兄弟以降の行へ選択を移す（仮置き M-51: エクスプローラーと同じ頭文字ジャンプ。キーボード操作（NFR-020）の補助） |

- 単位 #8 の注記（specs/008-workspace-file-tree、R-08、A-016）：`on_input` は `on_key`・`on_char`（頭文字ジャンプ）・`on_mouse` に分け、`Vec<Command>` ではなく `TreeInput { handled, action: Option<TreeAction> }` を返す。`select`・`reveal`・`row_rect` は単位 #9 から使える公開の関数。
- 単位 #9 では `TreeAction` に `CommitName`・`CancelName`・`ContextMenu` を追加した。名前入力中は入力欄でキー・文字・IME・入力欄上のクリックを処理し、ツリーのメニュー・展開・折りたたみ・ファイルを開く操作を抑止する（R-09、R-10）。

### 4.3 `TreeView::name_error`
- M-002 から E-202 を受けたら、SCR-018 を閉じた後に名前入力へ戻し、入力を保持する（SCR-001 §2.1 No.6）。成功時は名前入力を閉じ、作成・変更後のノードを選択する。新しいファイルはタブで開く（仮置き S-30。M-002 が `file.open_path` を続けて発行）。

### 4.4 `TreeView::reveal`
- 指定ノードが見えるようにスクロールする（選択の移動、作成直後）。

## 5. 内部構造
```rust
pub struct TreeView {
    scroll_top: usize,
    selected: Option<NodeId>,
    hover: Option<NodeId>,
    editing: Option<NameEdit>,
    visible_rows: Vec<RowRef>,     // TreeModel の変更通知で作り直す
}
struct NameEdit { target: EditTarget, input: TextInput }
enum EditTarget { NewFile { parent: NodeId }, NewFolder { parent: NodeId }, Rename(NodeId) }
struct RowRef { node: NodeId, depth: u16 }
```
- 単一選択のみ（仮置き S-45）。

- 単位 #8 の注記（specs/008-workspace-file-tree、R-08）：表示行は `rows`（展開済みを深さ優先で平らにしたもの）を持ち、列挙の塊が届いたフォルダの範囲だけ `rebuild_range` で差し替える。行 22 DIP・字下げ 16 DIP。
- 単位 #9 の `NameEdit` は対象・`TextInput`・元の名前を保持する。新規作成は `RowRef` の `F_EDIT` で示す仮の行に、名前変更は対象の行に入力欄を描く（R-09）。

## 6. エラーハンドリング
- 名前の検証エラー（E-202）・OS の拒否（E-203）は M-011 が返し、表示は M-036／M-025。ツリーは M-011 の再列挙結果で実際の状態を表示する（FR-047）。
- 存在しなくなったノードへの操作は、M-011 の `NotFound` を受けて E-203 を表示し、選択を親へ移す。
