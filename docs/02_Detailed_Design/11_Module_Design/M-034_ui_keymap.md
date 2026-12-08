# M-034 ui_keymap

← FNC-034、SCR-001、SCR-002、SCR-003、SCR-004、SCR-019、FR-063、NFR-020、ASM-059、AC-076、AC-105 ／ 画面 → [00_Screen_Common](../07_Screen_Design/00_Screen_Common.md) §3.6（キー）、§3.7（メニュー）、§5（内部コマンド） ／ → M-002、M-029〜M-033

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
| Ctrl+K → Ctrl+O（2 段、§4.6） | `FileOpenFolder` | 全体（ターミナル以外） |
| Ctrl+Shift+T | `TabReopenClosed`（`tab.reopen_closed`） | 全体（ターミナルでも） |
| Ctrl+G | `EditGotoLine`（`edit.goto_line`） | エディタ・ツリー |
| Ctrl+/ | `EditToggleComment`（`edit.toggle_comment`。キーは `EditCmd::ToggleComment`） | エディタ |
| Alt+↑／↓、Shift+Alt+↑／↓、Ctrl+Shift+K、Ctrl+L、Ctrl+Enter／Ctrl+Shift+Enter、Ctrl+]／Ctrl+[ | `EditCmd`（`Command` にしない。M-030 §4.3） | エディタ |
| Ctrl+↑／↓ | `ViewScrollLine(-1／+1)`（`view.scroll_line`） | エディタ |
| Ctrl+, | `AppSettings` | 全体（ターミナルでも） |
| Ctrl+P | `FileQuickOpen` | 全体 |
| Ctrl+S ／ Ctrl+Shift+S | `FileSave` ／ `FileSaveAs` | 全体 |
| Ctrl+W | `TabClose` | 全体 |
| Ctrl+Tab ／ Ctrl+Shift+Tab | `TabNext` ／ `TabPrev` | 全体（ターミナルでも） |
| Ctrl+PageDown ／ Ctrl+PageUp | `TabNext` ／ `TabPrev` | 全体 |
| Ctrl+PageDown ／ Ctrl+PageUp | `TerminalNext` ／ `TerminalPrev`（`terminal.next` ／ `terminal.prev`。端で反対の端へ回る。ターミナルが 1 つのときは何もせず、シェルにも渡さない） | ターミナル（全体より先に当たる。2026-12-07：specs/019） |
| Ctrl+Z ／ Ctrl+Y・Ctrl+Shift+Z | `EditUndo` ／ `EditRedo` | エディタ |
| Ctrl+X ／ Ctrl+C ／ Ctrl+V ／ Ctrl+A | `EditCut` ／ `EditCopy` ／ `EditPaste` ／ `EditSelectAll` | エディタ |
| Ctrl+F ／ Ctrl+H | `EditFind` ／ `EditReplace` | 全体 |
| Ctrl+`VK_OEM_3`（JIS の @） | `ViewToggleTerminal` | 全体（仮置き S-05） |
| Ctrl+J（Ctrl+@ の代替） | `ViewToggleTerminal` | 全体（ターミナルでも。PO 判断 2026-11-28 の代替キーを、2026-12-06 の Ctrl+Shift+@ から 2026-12-07 に Ctrl+J へ変更：specs/019。表示は Ctrl+@ のまま） |
| Ctrl+Shift+`VK_OEM_3`（Ctrl+Shift+@、US 配列では Ctrl+Shift+`） | `TerminalNew`（`terminal.new`。旧 `TerminalOpen`） | 全体（ターミナルでも。メニュー［新しいターミナル(N)］の横に表示する） |
| Ctrl+Alt+Shift+`VK_OEM_3`（Ctrl+Alt+Shift+@、US 配列では Ctrl+Alt+Shift+`） | `TerminalNewWindow`（`terminal.new_window`。単位 #20） | 全体（ターミナルでも。メニュー［新しいターミナルウィンドウ(W)］の横に表示する。`terminal_keeps` に含め、シェルへ渡さない） |
| Ctrl+B | `ViewToggleTree` | 全体 |
| Ctrl+Shift+C ／ Ctrl+Shift+V | `TerminalCopy` ／ `TerminalPaste` | ターミナル |
| （キーなし：タブの操作） | `TerminalActivate(id)`（`terminal.activate`：タブのクリック）、`TerminalCloseId(id)`（`terminal.close_id`：× ・中クリック） | — |
| F6 ／ Shift+F6 | `ViewFocusNext` ／ `ViewFocusPrev` | 全体 |
| Ctrl+Shift+← ／ → | `ViewResizePanel(-16)` ／ `ViewResizePanel(+16)` | ツリー・ターミナル |
| F2 ／ Delete | `TreeRename` ／ `TreeDelete` | ツリー |
| Ctrl+Alt+N ／ Ctrl+Alt+Shift+N | `TreeNewFile` ／ `TreeNewFolder` | ツリー |
| Alt+K ／ Alt+R | `ConflictKeep` ／ `ConflictReload` | エディタ（競合タブのとき） |
| Alt+F4 | `AppExit` | 全体 |
| Alt、F10、Alt＋英字、Shift+F10、アプリケーションキー | メニュー・コンテキストメニュー（M-029 が処理） | 全体 |

- 修飾の判定は完全一致（Ctrl+Shift+S は Ctrl+S に一致しない）。Ctrl+Y と Ctrl+Shift+Z は同じコマンド（ASM-059）。
- 受入（AC-076）のため、§4.2 の全行を表駆動の単体テストで確認する。
- 実装の注記（単位 #1）：Ctrl+@ は JIS 配列の `VK_OEM_3`（'@' キー）を前提とする。101 配列＋日本語 IME では `VK_OEM_3`（'`' キー）が IME により半角/全角（VK 0xF3／0xF4）に変換されて IDE に届かない（単位 #1 の E2E で確認）。代替キーとして Ctrl+Shift+T を追加した（PO 判断 2026-11-28）が、VS Code では Ctrl+Shift+T が「閉じたタブを開き直す」のため、2026-12-06 に Ctrl+Shift+@（US 配列では Ctrl+Shift+`）へ変更した（specs/017）。メニューのショートカット表示は先頭の Ctrl+@ のまま。2026-12-07 に、Ctrl+Shift+@ は「新しいターミナル」に、パネルの開閉の代わりは VS Code と同じ Ctrl+J に変更した（specs/019、PO 判断。2026-12-06 の Ctrl+J の不採用を改める）。基準機（101 配列＋日本語 IME）は `VK_OEM_3` を送れない（DEC-0003）ため、Ctrl+Shift+@ は表駆動の単体テストとメニューの経路で、Ctrl+J は実際のキーで確かめる。
- 実装の注記（単位 #5：specs/005-clipboard-ime、A-003）：エディタのコンテキストメニューは、フォーカスがエディタで変換中でないとき、Shift+F10 とアプリケーションキー（`VK_APPS`）で開く（項目と有効／無効は SCR-001 §4.4）。エディタの右クリックでも開く（カーソルは動かさない）。

### 4.3 ターミナルにフォーカスがあるとき IDE が処理するキー
Ctrl+`VK_OEM_3`、Ctrl+J、Ctrl+Shift+`VK_OEM_3`、Ctrl+Alt+Shift+`VK_OEM_3`、Ctrl+Shift+T、Ctrl+PageUp／PageDown（前／次のターミナル）、Ctrl+,、Ctrl+Tab／Ctrl+Shift+Tab、Ctrl+Shift+C／V、F6／Shift+F6、Alt・F10・Alt＋英字、Alt+F4、Ctrl+Shift+←→（07 共通 §3.6）。これ以外（Ctrl+K、Ctrl+G、Ctrl+L、Ctrl+/ など）はシェルへ渡す。

### 4.3.1 2 段のキー（Ctrl+K → 第 2 キー）
- 第 2 キーの表 `CHORD2`：`Ctrl+O` → `FileOpenFolder`（現在はこの 1 行だけ）。Ctrl+K を押す側は `Shell.chord_pending: bool` で持つ。
- Ctrl+K（ターミナル以外、変換中でない）で `chord_pending = true` にし、ステータスバーに待ちの表示を出す。修飾キー単独は待ちを保つ。
- 第 2 キーが `CHORD2` にあれば `Run`。無ければそのキーを捨て（文字も入れない）、待ちを終えて「割り当てなし」を 5 秒表示する。Ctrl+K をもう一度押した場合も同じ。
- Esc、フォーカスの移動、マウスの押下、IME の開始、ウィンドウの非アクティブ化で待ちを取り消す（表示を消す）。待つ時間の期限は無い。
- ターミナルにフォーカスがあるときの Ctrl+K は `PassToShell`（待ちにしない）。

### 4.3.2 ターミナル専用のウィンドウのキー（単位 #20：specs/020-terminal-window、R-05）
- `keymap::term_window_lookup(chord, composing) -> KeyAction`：専用ウィンドウ（`Shell::term_only`：M-029）では `lookup` の代わりにこれだけを引く。変換中は `PassToView`、表 `TERM_WINDOW_BINDINGS` に一致すれば `Run`、**それ以外はすべて `PassToShell`**（後で IDE に束縛を足しても専用ウィンドウへ漏れない：specs/020 の FR-007）。Alt・F10・Alt+T・Alt+F4 は表より前に `Shell` が処理する。
- `TERM_WINDOW_BINDINGS`（8 件）：

| KeyChord | Command |
| -- | -- |
| Ctrl+Shift+`VK_OEM_3` | `TerminalNew` |
| Ctrl+Alt+Shift+`VK_OEM_3` | `TerminalNewWindow` |
| Ctrl+PageDown ／ Ctrl+Tab | `TerminalNext` |
| Ctrl+PageUp ／ Ctrl+Shift+Tab | `TerminalPrev` |
| Ctrl+Shift+C ／ Ctrl+Shift+V | `TerminalCopy` ／ `TerminalPaste` |

- Ctrl+@・Ctrl+J・Ctrl+W・Ctrl+K・F6・Ctrl+Shift+←→・Ctrl+B・Ctrl+, などは表に無いので、シェルへの入力として渡る。
- 押し続け：`KeyEvent::repeat` が立った `TerminalNewWindow` は、`Shell` が処理済みにするだけでコマンドを出さない（IDE と専用ウィンドウの両方。ほかのキーの押し続けは変えない）。
- 試験：KW01（IDE の全領域で新しいキーが `TerminalNewWindow`。変換中は実行しない）、KW02（`BINDINGS` の全部のキーを専用ウィンドウで引くと、上の表にあるものだけがコマンドで、残りは `PassToShell`）、KW03（押し続け）、KW04（Ctrl+K・F6・Ctrl+Shift+←→ がシェルへ渡り、待機の表示も出ない）。

### 4.4 `menus`
#### 返り値
| 型 | 説明 |
| -- | -- |
| `&'static [MenuDef]` | 07 共通 §3.7 の 5 メニュー（ファイル(F)・編集(E)・ワークスペース(W)・表示(V)・ターミナル(T)。ターミナル(T) は［新しいターミナル(N)］［新しいターミナルウィンドウ(W)］［ターミナルを閉じる(C)］［コピー(Y)］［貼り付け(P)］）。ターミナル専用のウィンドウ用に `TERM_WINDOW_MENUS`（［ターミナル(T)］の 1 つだけ：［新しいターミナル(N)］［新しいターミナルウィンドウ(W)］［ターミナルを閉じる(C)］［ウィンドウを閉じる(X) Alt+F4］［コピー(Y)］［貼り付け(P)］。単位 #20）。各項目は表示名（アクセスキー付き）・ショートカットの表示文字列・`Command`・区切り線 |

- ショートカットの表示文字列は §4.2 の表から作る（「Ctrl+@」の表示は JIS 配列の刻印に合わせる）。

### 4.5 `Command::is_enabled`
| 条件 | 無効になるコマンド |
| -- | -- |
| タブが 0 個 | `FileSave`、`FileSaveAs`、`TabClose`、`TabNext`、`TabPrev`、`Edit*`（Find・Replace を含む） |
| アクティブなタブが読み取り専用 | `FileSave`、`EditCut`、`EditPaste`、`EditUndo`、`EditRedo`（`FileSaveAs` は有効） |
| ワークスペース未選択、またはツリーで何も選択していない | `TreeNewFile`、`TreeNewFolder`、`TreeRename`、`TreeDelete`（ルート選択時は `TreeRename`・`TreeDelete` も無効） |
| ターミナルが 1 つも無い | `TerminalClose`、`TerminalCopy`、`TerminalPaste`、`TerminalActivate`、`TerminalCloseId`、`TerminalNext`、`TerminalPrev` |
| ターミナルが 1 つ以下 | `TerminalNext`、`TerminalPrev` |
| 前面のターミナルが終了済み | `TerminalPaste` |
| （常に有効） | `TerminalNew`、`TerminalNewWindow` |

- 実装の注記（単位 #1：A-018）：`is_enabled` は `&AppState` ではなく、ui の `CommandContext`（`has_tabs`・`active_read_only`・`workspace_open`・`tree_selection`・`terminal_running`）で判定する。結果は `Command::is_available()`（中身のあるコマンドだけ true）との論理積とする。
- 単位 #9 では `CommandContext.tree_busy` が `true` の間、作成・名前変更・削除を無効にする。`tree_selection_is_file` は `TreeOpen` の可否判定に使う（R-10、R-11、A-001）。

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
    TerminalNew, TerminalNewWindow, TerminalClose, TerminalActivate(u32), TerminalCloseId(u32), TerminalNext, TerminalPrev,
    TerminalInput(Vec<u8>), TerminalPaste, TerminalCopy,
    TerminalResize(u16, u16), TerminalScroll(i32),
    ConflictKeep(TabId), ConflictReload(TabId),
    RecoveryRestore(EntryId), RecoveryDiscard(EntryId), RecoveryLater,
}
// 注記（単位 #2、2026-11-28）：EditorInput／EditorMouse は Command に入れず、EditorView が入力を
// ulide_core::EditCmd に変換し controller が直接 EditorState::apply を呼ぶ（Command は Copy + Eq を保つ。
// specs/002-text-editing-basics/assumptions.md A-024）。
pub enum OpenFrom { Tree, QuickOpen, Dialog, Recovery, Perf }
pub struct KeyChord { pub vk: u16, pub ctrl: bool, pub shift: bool, pub alt: bool }
pub enum KeyAction { Run(Command), PassToView, PassToShell }
pub struct MenuDef { pub title: &'static str, pub access: char, pub items: &'static [MenuItem] }
pub enum MenuItem { Item { label: &'static str, shortcut: Option<&'static str>, cmd: CommandId }, Separator }
```
- 内部コマンド名（07 共通 §5 の `file.open` 等）と列挙子の対応は `Command::name()` で返す（ログ・試験の表示用）。
- 単位 #9 のツリーメニューは `TreeOpen`（`tree.open`）と `TreeCopyPath`（`tree.copy_path`）を使う。名前入力の確定は `TreeAction::CommitName` で app に渡す（M-031 §4.2）。

## 6. エラーハンドリング
- 未定義のキーは `PassToView`（エラーにしない）。
- 無効なコマンドがメニュー以外（キー）から来た場合は M-002 が何もせずに捨てる（読み取り専用の編集は I-006：仮置き S-27）。

## 改訂履歴
| バージョン | 日付 | 変更内容 | 承認者 |
| -- | -- | -- | -- |
| 1.1 | 2026-11-28 | 単位 #1（001-app-shell-skeleton）の実装に合わせて具体化を注記（is_enabled の CommandContext A-018、Ctrl+@ の前提） | — |
| 1.2 | 2026-11-29 | 単位 #5（specs/005-clipboard-ime）の実装に合わせて注記（エディタのコンテキストメニューを Shift+F10・アプリケーションキー・右クリックで開く A-003） | — |
| 1.3 | 2026-12-06 | specs/017-vscode-keybindings：VS Code に揃える（Ctrl+K Ctrl+O の 2 段のキー §4.3.1、Ctrl+Shift+@、Ctrl+Shift+T、行の編集・Ctrl+G・Ctrl+/・Ctrl+↑↓・Ctrl+PageUp／PageDown・Ctrl+,）。PO 判断 2026-12-06 | — |
| 1.4 | 2026-12-07 | 単位 #19（specs/019-terminal-tabs）：`TerminalOpen` を `TerminalNew` に改名し Ctrl+Shift+@ に、Ctrl+J をパネルの開閉の代わりに、ターミナルでの Ctrl+PageUp／PageDown を `TerminalNext`／`TerminalPrev` に、`TerminalActivate`・`TerminalCloseId` を追加。`is_enabled` の条件を改める | PO（2026-12-07、キーの割り当て） |
| 1.5 | 2026-12-08 | 単位 #20（specs/020-terminal-window）：`TerminalNewWindow`（Ctrl+Alt+Shift+@）、専用ウィンドウのキー表 `TERM_WINDOW_BINDINGS` と `term_window_lookup`（§4.3.2）、メニュー［新しいターミナルウィンドウ(W)］と `TERM_WINDOW_MENUS`（§4.4） | PO（2026-12-08、specs/020 の承認） |
