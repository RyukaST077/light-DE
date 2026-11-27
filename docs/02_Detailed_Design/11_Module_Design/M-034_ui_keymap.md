# M-034 ui_keymap

← FNC-034、SCR-001、SCR-002、SCR-003、SCR-004、FR-063、NFR-020、ASM-059、AC-076、AC-105 ／ 画面 → [00_Screen_Common](../07_Screen_Design/00_Screen_Common.md) §3.6（キー）、§3.7（メニュー）、§5（内部コマンド） ／ → M-002、M-029〜M-033

## 1. 概要
内部コマンドの列挙型 `Command`、キーの組み合わせ（`KeyChord`）からコマンドへの対応表（領域ごと）、メニュー定義を持つ。07 共通 §3.6・§3.7・§5 をコードの定数として一か所に集める。キーの変更機能は P1（ASM-059）のため、対応表は静的な定数とする。

## 2. パッケージ/配置
- **Package**: `ulide-ui`
- **File**: `crates/ui/src/keymap.rs`（`Command` は `crates/ui/src/command.rs`）

## 3. 依存関係
- なし（データのみ）。`Command::is_enabled` は `AppState` の読み取り専用の参照を受け取る。

## 4. 公開メソッド/関数定義
### 4.1 `lookup`
#### 引数
| 引数名 | 型 | 必須 | 説明 |
| -- | -- | -- | -- |
| area | `Area` | 〇 | フォーカス中の領域（Tree／Editor／Terminal／Overlay／MenuBar） |
| chord | `KeyChord` | 〇 | 仮想キー＋修飾（Ctrl／Shift／Alt） |
| composing | `bool` | 〇 | IME 変換中か |

#### 返り値
| 型 | 説明 |
| -- | -- |
| `KeyAction` | `Run(Command)`／`PassToView`（ビューの入力として処理）／`PassToShell`（ターミナルへ送る） |

#### 処理フロー
1. `composing` なら `PassToView`（IME に任せる）。
2. `area == Terminal` の場合：§4.3 の「ターミナルでも IDE が処理するキー」に一致すれば `Run`、それ以外の Ctrl＋英字・その他は `PassToShell`（仮置き S-07）。
3. 領域の表（§4.2 の「対象」が該当領域のもの）→ 全体の表の順に探し、一致すれば `Run`。
4. 一致しなければ `PassToView`。

### 4.2 キー対応表（07 共通 §3.6）
| KeyChord | Command | 対象 |
| -- | -- | -- |
| Ctrl+N | `FileNew` | 全体 |
| Ctrl+O | `FileOpen` | 全体 |
| Ctrl+Shift+O | `FileOpenFolder` | 全体 |
| Ctrl+P | `FileQuickOpen` | 全体 |
| Ctrl+S ／ Ctrl+Shift+S | `FileSave` ／ `FileSaveAs` | 全体 |
| Ctrl+W | `TabClose` | 全体 |
| Ctrl+Tab ／ Ctrl+Shift+Tab | `TabNext` ／ `TabPrev` | 全体 |
| Ctrl+Z ／ Ctrl+Y・Ctrl+Shift+Z | `EditUndo` ／ `EditRedo` | エディタ |
| Ctrl+X ／ Ctrl+C ／ Ctrl+V ／ Ctrl+A | `EditCut` ／ `EditCopy` ／ `EditPaste` ／ `EditSelectAll` | エディタ |
| Ctrl+F ／ Ctrl+H | `EditFind` ／ `EditReplace` | 全体 |
| Ctrl+`VK_OEM_3`（JIS の @） | `ViewToggleTerminal` | 全体（仮置き S-05） |
| Ctrl+B | `ViewToggleTree` | 全体 |
| Ctrl+Shift+C ／ Ctrl+Shift+V | `TerminalCopy` ／ `TerminalPaste` | ターミナル |
| F6 ／ Shift+F6 | `ViewFocusNext` ／ `ViewFocusPrev` | 全体 |
| Ctrl+Shift+← ／ → | `ViewResizePanel(-16)` ／ `ViewResizePanel(+16)` | ツリー・ターミナル |
| F2 ／ Delete | `TreeRename` ／ `TreeDelete` | ツリー |
| Ctrl+Alt+N ／ Ctrl+Alt+Shift+N | `TreeNewFile` ／ `TreeNewFolder` | ツリー |
| Alt+K ／ Alt+R | `ConflictKeep` ／ `ConflictReload` | エディタ（競合タブのとき） |
| Alt+F4 | `AppExit` | 全体 |
| Alt、F10、Alt＋英字、Shift+F10、アプリケーションキー | メニュー・コンテキストメニュー（M-029 が処理） | 全体 |

- 修飾の判定は完全一致（Ctrl+Shift+S は Ctrl+S に一致しない）。Ctrl+Y と Ctrl+Shift+Z は同じコマンド（ASM-059）。
- 受入（AC-076）のため、§4.2 の全行を表駆動の単体テストで確認する。

### 4.3 ターミナルにフォーカスがあるとき IDE が処理するキー
Ctrl+`VK_OEM_3`、Ctrl+Tab／Ctrl+Shift+Tab、Ctrl+Shift+C／V、F6／Shift+F6、Alt・F10・Alt＋英字、Alt+F4、Ctrl+Shift+←→（07 共通 §3.6）。これ以外はシェルへ渡す。

### 4.4 `menus`
#### 返り値
| 型 | 説明 |
| -- | -- |
| `&'static [MenuDef]` | 07 共通 §3.7 の 5 メニュー（ファイル(F)・編集(E)・ワークスペース(W)・表示(V)・ターミナル(T)）。各項目は表示名（アクセスキー付き）・ショートカットの表示文字列・`Command`・区切り線 |

- ショートカットの表示文字列は §4.2 の表から作る（「Ctrl+@」の表示は JIS 配列の刻印に合わせる）。

### 4.5 `Command::is_enabled`
| 条件 | 無効になるコマンド |
| -- | -- |
| タブが 0 個 | `FileSave`、`FileSaveAs`、`TabClose`、`TabNext`、`TabPrev`、`Edit*`（Find・Replace を含む） |
| アクティブなタブが読み取り専用 | `FileSave`、`EditCut`、`EditPaste`、`EditUndo`、`EditRedo`（`FileSaveAs` は有効） |
| ワークスペース未選択、またはツリーで何も選択していない | `TreeNewFile`、`TreeNewFolder`、`TreeRename`、`TreeDelete`（ルート選択時は `TreeRename`・`TreeDelete` も無効） |
| ターミナルが未起動 | `TerminalClose`、`TerminalCopy`、`TerminalPaste` |

## 5. 内部構造
```rust
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    FileNew, FileOpen, FileOpenPath { path: PathBuf, from: OpenFrom }, FileOpenFolder,
    FileQuickOpen, QuickOpenBuildIndex, QuickOpenQuery(String),
    FileSave, FileSaveAs, TabActivate(TabId), TabNext, TabPrev, TabClose(Option<TabId>),
    AppExit, AppSettings, SettingsApply(SettingsInput), SettingsReset,
    EditUndo, EditRedo, EditCut, EditCopy, EditPaste, EditSelectAll,
    EditorInput(EditInput), EditorMouse(MouseInput), EditorImeComposition(Composition),
    EditFind, EditReplace, FindUpdate(FindQuery), FindNext, FindPrev,
    FindReplaceOne(String), FindReplaceAll(FindQuery, String),
    ViewToggleTree, ViewToggleTerminal, ViewFocusNext, ViewFocusPrev, ViewResizePanel(i16),
    TreeExpand(NodeId), TreeCollapse(NodeId), TreeSelect(NodeId),
    TreeNewFile, TreeNewFolder, TreeRename, TreeDelete,
    TreeCommitName { target: EditTarget, name: String }, TreeCopyPath,
    TerminalOpen, TerminalClose, TerminalInput(Vec<u8>), TerminalPaste, TerminalCopy,
    TerminalResize(u16, u16), TerminalScroll(i32),
    ConflictKeep(TabId), ConflictReload(TabId),
    RecoveryRestore(EntryId), RecoveryDiscard(EntryId), RecoveryLater,
}
pub enum OpenFrom { Tree, QuickOpen, Dialog, Recovery, Perf }
pub struct KeyChord { pub vk: u16, pub ctrl: bool, pub shift: bool, pub alt: bool }
pub enum KeyAction { Run(Command), PassToView, PassToShell }
pub struct MenuDef { pub title: &'static str, pub access: char, pub items: &'static [MenuItem] }
pub enum MenuItem { Item { label: &'static str, shortcut: Option<&'static str>, cmd: CommandId }, Separator }
```
- 内部コマンド名（07 共通 §5 の `file.open` 等）と列挙子の対応は `Command::name()` で返す（ログ・試験の表示用）。

## 6. エラーハンドリング
- 未定義のキーは `PassToView`（エラーにしない）。
- 無効なコマンドがメニュー以外（キー）から来た場合は M-002 が何もせずに捨てる（読み取り専用の編集は I-006：仮置き S-27）。
