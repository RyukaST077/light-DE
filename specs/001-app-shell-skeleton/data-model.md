# Data Model: 起動・画面構成・キー操作の骨格

永続化するデータは無い（パネルの状態・ウィンドウの位置は保存しない：ASM-107）。以下はすべて UI スレッドのメモリ上の状態。
単位は DIP（96 DPI 換算）。物理ピクセルへの換算は `platform-win32` だけが行う。

## 1. PanelState（ui::shell、M-029 §5）

| フィールド | 型 | 初期値 | 規則 |
| -- | -- | -- | -- |
| `tree_visible` | bool | true | FR-001 |
| `tree_width` | f32 | 240 | 表示時に `clamp(tree_width, 120, client.w × 0.6)` |
| `term_visible` | bool | false | FR-001（起動時は非表示） |
| `term_height` | Option<f32> | None | None＝初回表示時にクライアント高さ（メニューバー・ステータスバーを除いた本体）の 30%。表示時に `clamp(h, 80, client_h × 0.8)` |

- 非表示にしても `tree_width`・`term_height` は保持する（再表示で直前の大きさ：FR-019）。
- ウィンドウのリサイズでは値（DIP）を変えず、レイアウト計算時に範囲へ収める。範囲に収めた結果を `tree_width` に書き戻すのはドラッグ・キー操作で変更したときだけ。

## 2. Layout（ui::shell、M-029 §4.1）

`Shell::layout(client: SizeDip, panels: &PanelState) -> Layout` の純関数で求める。

| 領域 | 位置・大きさ |
| -- | -- |
| `menu` | (0, 0, client.w, 26) |
| `status` | (0, client.h − 24, client.w, 24) |
| `tree` | 表示時 (0, 26, tw, body_h)。tw＝`clamp(tree_width, 120, client.w × 0.6)`、body_h＝client.h − 26 − 24 |
| `tree_splitter` | 表示時 (tw, 26, 4, body_h) |
| `tabbar` | (ex, 26, ew, 30)。ex＝表示時 tw + 4、非表示時 0。ew＝client.w − ex |
| `editor` | (ex, 56, ew, body_h − 30 − (表示時 th + 4)) |
| `term_splitter` | 表示時 (ex, editor 下端, ew, 4) |
| `term_header` | 表示時 (ex, splitter 下端, ew, 22) |
| `terminal` | 表示時 (ex, header 下端, ew, th − 22)。th＝`clamp(term_height.unwrap_or(body_h × 0.3), 80, client.h × 0.8)` |

- 最小ウィンドウ 480 × 320 DIP（M-021 の `WM_GETMINMAXINFO`）。それより小さいクライアント領域は来ない前提だが、各値は 0 未満にしない（`max(0)`）。
- ターミナルの範囲（80〜80%）とツリーの範囲（120〜60%）が同時に満たせない場合、エディタの高さ・幅を 0 まで縮める（エラーにしない）。
- 競合バー（SCR-010）の 32 DIP は単位 #10 で `Layout` に追加する。

## 3. Area とフォーカス（ui::shell）

```text
Area = Tree | Editor | Terminal | MenuBar
```

- 初期値：`Editor`。
- `ViewFocusNext`：表示中の [Tree, Editor, Terminal] を順に巡回（非表示の領域は飛ばす）。`ViewFocusPrev` は逆順。
- パネルを非表示にしたとき、フォーカスがそのパネルなら `Editor` へ（FR-019）。
- `ViewToggleTerminal` で表示したとき `Terminal` へ移す。`ViewToggleTree` で表示したときは動かさない（A-011）。
- クリック：`tree`／`editor`（`tabbar` を含む）／`term_header`・`terminal` の矩形内なら、その領域へ（A-009）。
- `MenuBar` は §4 の状態遷移で出入りする。`MenuBar` に入る直前の領域を `return_focus` に保持する。
- フォーカス枠：フォーカス中の領域（Tree／Editor／Terminal）の矩形の内側に 1 DIP の `focus_border` 色の枠。

## 4. MenuBarState（ui::shell::menu）

| 状態 | 入る契機 | 出る契機 |
| -- | -- | -- |
| `Inactive` | 初期。Esc、項目の実行、メニューの外のクリック | — |
| `Focused { index, underline: true }` | Alt 単独の押下→離し（間に他のキーなし）、F10 | ←→ で index を移動（端で折り返す）、↓／Enter → `Open`、Esc → `Inactive`（`return_focus` へ） |
| `Open { index }` | `Focused` から ↓／Enter、Alt＋アクセスキー（F／E／W／V／T）、メニュー見出しのクリック | ポップアップの結果：コマンド選択 → 実行して `Inactive`／取り消し（Esc）→ `Focused`／←→（MSGF_MENU フック）→ 隣の `Open` |

- アクセスキーの下線は `Focused`／`Open` の間、または Alt キーを押している間だけ描く（M-029 §4.2）。
- `Open` の間は `PopupMenu` を `Window::track_popup_menu` に渡す（後回しの処理：research R-07）。

## 5. Command / CommandId（ui::command、M-034 §5）

この単位で定義する列挙子（引数を持つもの・後続単位専用のものは各単位で追加する）：

```text
FileNew, FileOpen, FileOpenFolder, FileQuickOpen, FileSave, FileSaveAs,
TabClose, TabNext, TabPrev, AppExit, AppSettings,
EditUndo, EditRedo, EditCut, EditCopy, EditPaste, EditSelectAll, EditFind, EditReplace,
ViewToggleTree, ViewToggleTerminal, ViewFocusNext, ViewFocusPrev, ViewResizePanel(i16),
TreeNewFile, TreeNewFolder, TreeRename, TreeDelete,
TerminalOpen, TerminalClose, TerminalCopy, TerminalPaste
```

| 属性 | 内容 |
| -- | -- |
| `name()` | 07 共通 §5 の内部コマンド名（例 `view.toggle_tree`、`file.new`）。ログ・テスト表示用 |
| `is_available()` | この単位では `ViewToggleTree`・`ViewToggleTerminal`・`ViewFocusNext`・`ViewFocusPrev`・`ViewResizePanel`・`AppExit` のみ true（A-018） |
| `is_enabled(&CommandContext)` | `is_available()` かつ M-034 §4.5 の条件 |

`CommandContext`（ui）：`has_tabs: bool`（この単位では true：「無題-1」）、`active_read_only: bool`（false）、`workspace_open: bool`（false）、`tree_selection: TreeSel`（None）、`terminal_running: bool`（false）。

## 6. KeyChord / KeyAction（ui::keymap、M-034 §4）

| 型 | フィールド |
| -- | -- |
| `KeyChord` | `vk: u16`、`ctrl: bool`、`shift: bool`、`alt: bool`（完全一致で比較） |
| `Scope` | `Global`、`Editor`、`Tree`、`Terminal`、`TreeOrTerminal` |
| `KeyBinding` | `chord: KeyChord`、`cmd: Command`、`scope: Scope`（静的な配列 `BINDINGS`） |
| `KeyAction` | `Run(Command)`、`PassToView`、`PassToShell` |

判定（`lookup(area, chord, composing)`）：
1. `composing` → `PassToView`。
2. `area == Terminal`：ターミナルでも IDE が処理するキー（M-034 §4.3）に一致 → `Run`、それ以外の Ctrl＋英字・その他 → `PassToShell`。
3. 領域専用の束縛 → 全体の束縛の順に探し、一致 → `Run`。
4. それ以外 → `PassToView`。

- Alt・F10・Alt＋英字・Alt+F4 は `Shell::on_input` が先に処理する（メニュー、`AppExit`）。Alt+F4 は M-034 §4.2 の表にあるので `BINDINGS` にも入れ、表駆動テストの対象にする。

## 7. MenuDef（ui::keymap、M-034 §4.4）

| 型 | フィールド |
| -- | -- |
| `MenuDef` | `title: &'static str`（例「ファイル」）、`access: char`（'F'）、`items: &'static [MenuItem]` |
| `MenuItem` | `Item { label, access, shortcut: Option<&'static str>, cmd: Command }` ／ `Separator` |

- 5 メニュー・項目・区切り線は 00_Screen_Common §3.7 のとおり。ショートカットの表示文字列は `BINDINGS` から作る（「Ctrl+@」表記）。
- ポップアップ表示時に `PopupMenu`（platform）へ変換：`items: Vec<PopupItem { id: u32, label: String, shortcut: String, enabled: bool }>` と区切り線。`id` はコマンドの通し番号（1 始まり、0＝取り消し）。

## 8. Theme（ui::theme、M-035 §5）

- `LIGHT`／`DARK` の静的定数。トークンは 00_Screen_Common §3.10（この単位で使うのは `bg`、`fg`、`chrome_bg`、`chrome_fg`、`chrome_hover`、`tab_active_bg`、`focus_border`、`line_number`）。全トークンを定数として持つ（後続単位で使う）。
- `resolve_theme(setting: Option<ThemeSetting>, os_light: impl FnOnce() -> Option<bool>) -> &'static Theme`：この単位では setting は常に None（A-001）。取得できなければライト。
- 起動時に 1 回だけ決め、実行中は変えない（S-23）。

## 9. AppState（app::controller、M-002 の部分集合）

| フィールド | 内容 |
| -- | -- |
| `shell: ulide_ui::Shell` | パネル・フォーカス・メニューバー・レイアウト |
| `theme: &'static Theme` | 起動時に決定 |
| `title: String` | 「無題-1 — Ultra Lightweight IDE」 |
| `tabs` | この単位では表示名「無題-1」だけ（単位 #4 で core::tabs に置き換え） |

`dispatch(cmd)`：`View*` → `shell` の状態変更 ＋ 全体の無効化。`AppExit` → `Window::close()`（後回しの `DestroyWindow`）。それ以外 → 何もしない（FR-027）。
