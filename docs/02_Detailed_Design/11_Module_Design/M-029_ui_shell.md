# M-029 ui_shell

← SCR-001、SCR-005、SCR-006、SCR-018、SCR-019、FNC-001、FNC-002、FNC-022、FNC-034、FR-001、FR-002、FR-031、NFR-004、NFR-020、ADR-018、ASM-107 ／ 画面 → [00_Screen_Common](../07_Screen_Design/00_Screen_Common.md) §3.1、§3.3、§3.5、§3.7、§3.9、[SCR-001](../07_Screen_Design/SCR-001_メインウィンドウ.md) ／ → M-002、M-030〜M-036、M-020（`Renderer`、`Window`）

## 1. 概要
メインウィンドウ（SCR-001）の枠を受け持つ。領域の配置（レイアウト）、メニューバー、タブバー、ステータスバー、分割線、フォーカスの移動、パネルの開閉、通知（W-／I-）の表示時間を管理し、各領域の描画・入力を子のビュー（M-030〜M-033）へ振り分ける。状態は M-002 の `AppState` を読むだけで、変更は `Command`（M-034）を返して M-002 に依頼する。

## 2. パッケージ/配置
- **Package**: `ulide-ui`
- **File**: `crates/ui/src/shell.rs`（メニューは `crates/ui/src/shell/menu.rs`、タブバーは `shell/tabbar.rs`、ターミナルの見出しのタブは `shell/termbar.rs`、ステータスバーは `shell/statusbar.rs`）

## 3. 依存関係
- `ulide_platform::{Renderer, Window}`（M-020）：描画、無効化、タイマー、ポップアップメニュー、カーソル形状
- M-034 keymap：キー → `Command`、メニュー定義
- M-035 theme：配色・UI フォント
- M-036 messages：通知・タイトルの文言
- M-030〜M-033：各領域のビュー

## 4. 公開メソッド/関数定義
### 4.1 `Shell::layout`

競合中のアクティブなタブでは、タブバー直下に高さ 32 DIP の帯を確保し、エディタの上端を下げる。監視失敗の W-201 は条件の解消か次の W- まで残し、タイマーは足さない（原則 III）。
#### 概要
クライアント領域の大きさと DPI から各領域の矩形を求める（07 共通 §3.1）。

#### 引数
| 引数名 | 型 | 必須 | 説明 |
| -- | -- | -- | -- |
| client | `SizeDip` | 〇 | クライアント領域（DIP） |
| panels | `&PanelState` | 〇 | ツリー・ターミナルの表示有無と大きさ |
| conflict_bar | `bool` | 〇 | アクティブなタブが競合状態か（SCR-010） |

#### 返り値
| 型 | 説明 |
| -- | -- |
| `Layout` | 各領域の矩形（DIP） |

#### 処理フロー
1. 上端からメニューバー 26、下端からステータスバー 24 を取る。
2. ツリー表示中なら左から幅 `clamp(tree_width, 120, client.w × 0.6)`、続けて分割線 4。
3. ターミナル表示中なら残りの下側に高さ `clamp(term_height, 80, client_h × 0.8)`（初回は 30%）、その上に分割線 4、見出し 22 はターミナル領域の先頭（見出しの右端 24 DIP は追加ボタン、残りがタブの並び：§4.2）。
4. 残りの上端にタブバー 30、競合時は競合バー 32、残りをエディタ。
5. パネルの大きさはウィンドウのリサイズで比率ではなく DIP の絶対値を保ち、範囲外になったら範囲内に収める（07 共通 §3.4）。

### 4.2 `Shell::paint`
#### 概要
`WM_PAINT` の無効化領域に交差する領域だけを描く（CON-004）。

#### 引数
| 引数名 | 型 | 必須 | 説明 |
| -- | -- | -- | -- |
| r | `&mut dyn Renderer` | 〇 | 描画先 |
| state | `&AppState` | 〇 | 表示する状態 |
| dirty | `RectPx` | 〇 | 無効化された領域 |

#### 返り値
| 型 | 説明 |
| -- | -- |
| `()` | — |

#### 処理フロー
1. メニューバー（`chrome_bg`、項目名とアクセスキーの下線は Alt 押下中のみ）。
2. タブバー：タブ幅＝表示名の幅＋40（80〜240）、状態表示（`●`、`[読み取り専用]`、`⚠`、`[ディスク上に無し]`＋取り消し線：SCR-001 §2.2）。表示名の重複時は「名前 — 親フォルダ名」（仮置き S-16）。はみ出したら `‹` `›`。
3. 各ビューの `paint` を呼ぶ。フォーカス中の領域に 1 DIP の `focus_border`。
4. ステータスバー（§4.5）。

- 実装の注記（単位 #4：specs/004-tab-management R-10）：タブバーは `shell/tabbar.rs`（純粋な配置・当たり判定・`ensure_visible`・`step`）。タブ幅は `clamp(表示名の幅 + 40, 80, 240)`、はみ出すときだけ左右の矢印（各 20 DIP）、閉じる位置は `●`／`×`。ツールチップは OS のホバー（タイマー無し）でタブの 4 DIP 下に、クライアント領域内へ自前で描く。`popup_owner { MenuBar, Tab(id) }` でタブの右クリックメニュー（閉じる／保存／名前を付けて保存／─／パスのコピー）を振り分ける。パスのコピーは単位 #5 まで無効。

- 単位 #19 の注記（specs/019-terminal-tabs、R-08、data-model §5、contracts/ui-app.md §2）：ターミナルの見出しのタブは `shell/termbar.rs` の `TermBar`（`Shell` が 1 つ持つ）が描く・当たり判定する。配置・当たり判定・`ensure_visible`・`step`・`close_rect` は `tabbar` の純関数を使う（`TabBar` を 2 つ持たない：未保存・読み取り専用・ツールチップなど、使わないものが付いてくるため）。右端 24 DIP は追加ボタン（＋）で固定し、残りにタブを並べる。合計が残りの幅を超えたときだけ両端に矢印を出し、前面のタブと追加ボタンは常に見える。タブの表示は「{番号}: {シェルのファイル名}」、終了済みは末尾に「[終了済み]」（文字の色を変える）、前面は背景の色で見分ける。見出しに渡す値は `TermTabItem { id, label, exited }` で、フォルダ・出力の内容は含めない。ツールチップ・右クリックメニュー・タイマーは持たない。並びが空のときは「ターミナル」の見出しだけを出す。
- 単位 #19 のマウス：タブの本体の左クリックは `Command::TerminalActivate(id)`（フォーカスはターミナルへ）、× の左クリックと中クリックは `Command::TerminalCloseId(id)`、追加ボタンは `Command::TerminalNew`。× と中クリックは、押した対象と離した対象が同じときだけ閉じる（外で離せば何もしない）。後ろのタブの × の押下は、前面もフォーカスも変えない。後ろのタブの表示だけが変わるときは、見出しだけを無効化し、本文は描き直さない。

### 4.3 `Shell::on_input`
#### 概要
キー・マウスを受け、ショートカット判定（M-034）→ フォーカス中のビューの順に渡す。

#### 引数
| 引数名 | 型 | 必須 | 説明 |
| -- | -- | -- | -- |
| ev | `InputEvent` | 〇 | キー（仮想キー・修飾・IME 変換中か）、文字、マウス、ホイール |

#### 返り値
| 型 | 説明 |
| -- | -- |
| `Vec<Command>` | M-002 に依頼するコマンド（空なら何もしない） |

#### 処理フロー
1. IME 変換中のキーは IME に任せる（07 共通 §3.6）。
2. `keymap.lookup(focus, chord)`。一致すればそのコマンドを返す。ターミナルにフォーカスがある場合の素通しは M-034 の規則（仮置き S-07）。
3. Alt 単独・F10 はメニューバーにフォーカスを移す（←→ で移動、↓／Enter で開く、Esc で戻る）。Alt＋英字はアクセスキーのメニューを開く。
4. 分割線のドラッグ・Ctrl+Shift+←→（16 DIP）でパネルの大きさを変える（`view.resize_panel`）。
5. F6／Shift+F6 は表示中の領域（ツリー → エディタ → ターミナル）を巡回する。
6. それ以外はフォーカス中のビュー（またはオーバーレイ）の `on_input` に渡す。

- 実装の注記（単位 #1）：`Shell::on_key_down`／`on_key_up`／`on_menu_result` は `InputResult { commands, open_menu, repaint, handled }` を返す。app のコントローラーが `commands` を dispatch し、`open_menu` を `Window::popup_menu` に渡す。`ViewFocusNext`／`ViewFocusPrev` は Shell 内で適用し、`commands` に含めない。
- 実装の注記（単位 #1）：ポップアップ表示中の Alt の離しはメニューのループに吸われる。そのため、Alt 押下中の状態（アクセスキーの下線）は、メニューの結果を受けた時点と、Alt 修飾の無いキーを受けた時点で解除する。

### 4.4 `Shell::open_menu`
- 07 共通 §3.7 のメニューを `MenuDef`（M-034）から作り、`Window::track_popup_menu`（オーナードロー、テーマの配色）で表示する。実行できない項目はグレー（`Command::is_enabled(&AppState)`）。

### 4.5 `Shell::notify` ／ ステータスバー
| 引数名 | 型 | 必須 | 説明 |
| -- | -- | -- | -- |
| msg | `Message`（M-036） | 〇 | W- または I- の通知 |

- 左端に 1 件だけ表示する。W- が表示中なら I- では置き換えない（W- が優先：07 共通 §3.3）。W- は条件の解消（`clear_warning(id)`）か次の W- で置き換わる（仮置き S-02）。I- は 5 秒後に消すワンショットタイマー `TIMER_INFO` を設定し、表示中だけ動かす（仮置き S-03）。I-002・I-009 は完了通知まで消さない。
- 右側は右端から 行・列 → 文字コード → 改行コード → `● 未保存` → `読み取り専用`（07 共通 §3.3。列は書記素単位・1 始まり）。
- 調査項目の修正の注記（2026-12-04、PWS の増加）：行・列の文字列は打鍵ごとに変わるので文字列のレイアウトキャッシュに入れない（入れると打鍵ごとに約 8 KB ずつ UI のキャッシュが増えた）。描画の前に `Shell::shape_status(shaper)` で `LayoutKey { owner: layout_owner::STATUS_CURSOR (0xFFFF_FF05), line: 0 }` の枠 1 つに整形し、`draw_shaped` で描く（変わったときだけ整形）。検索バー・ファイル名検索の件数も同じ理由で `draw_transient_text` で描く。

### 4.6 `Shell::title_text`
- 「{表示名}{未保存なら ●} — {ワークスペース名} — Ultra Lightweight IDE」（SCR-001 §6）。変化したときだけ `SetWindowTextW` を依頼する。

### 4.7 単位 #20 の注記：ターミナル専用のウィンドウ（`term_only`：specs/020-terminal-window、R-01・R-04・R-05）
- `Shell::new_terminal_only(theme)` で作る（`Shell::new` は `term_only = false`）。`term_only` は作るときに決め、変わらない。不変条件：`panels.tree_visible == false`、`panels.term_visible == true`、`focus ∈ {Terminal, MenuBar}`。IDE の形（レイアウト・描画・キー）は変えない（SW04）。
- **レイアウト**（`layout_term_only`）：上からメニューバー（高さ 26）、ターミナルの見出し（高さ 22）、本体（残り全部）。ツリー・分割線・競合バーは `None`、タブバー・エディタ・ステータスバーは大きさ 0。クライアントが小さくても矩形は負にならない。
- **描画**：メニュー・見出し・本体だけ。エディタの案内文・ステータスの文字・ツリーの文字は描かない。全面に塗り残しがない（本体は app がターミナルの画面を描く）。
- **フォーカス**：どこをクリックしても、ターミナルかメニューバー。`Editor`・`Tree` を指定しても `Terminal` になる。メニューバーを出ると `Terminal` へ戻る。`ViewToggleTree`・`ViewToggleTerminal`・`ViewResizePanel`・`ViewFocusNext`／`Prev` は何もしない。
- **キー**：`keymap::term_window_lookup`（M-034）だけを引く。表に無いキー（Ctrl+K・F6・Ctrl+Shift+←→・Ctrl+J など）はシェルへ渡り、Ctrl+K の 2 段のキーの待機も起こさない。Alt・F10・Alt+T・Alt+F4 は表より前の今の経路で働く。`KeyEvent::repeat` が立った `TerminalNewWindow` は処理済みにするだけでコマンドを出さない（押し続けで開き続けない）。
- **メニュー**：`menus()` と `menu_labels()` が `term_only` で切り替わる（IDE は 5 つ、専用は［ターミナル(T)］の 1 つ。`←→` でも同じ見出し）。アクセスキーは Alt+T だけで、Alt+F・E・W・V ではメニューが開かない。
- **ターミナルの見出しのタブ**（`termbar`）は IDE と同じ部品を使う。

## 5. 内部構造
```rust
pub struct Shell {
    layout: Layout,
    panels: PanelState,
    focus: Area,                 // Tree | Editor | Terminal | MenuBar | Overlay
    menu_focus: Option<usize>,   // メニューバーの選択位置
    tab_scroll: f32,             // タブバーの横スクロール（DIP）
    termbar: TermBar,            // ターミナルの見出しのタブ（単位 #19）
    status: StatusSlot,          // 左端の通知
    drag: Option<SplitterDrag>,
    term_only: bool,            // ターミナル専用のウィンドウ（単位 #20。作るときに決め、変わらない）
}
pub struct PanelState { pub tree_visible: bool, pub tree_width: f32,
                        pub term_visible: bool, pub term_height: Option<f32> } // None＝初回は 30%
pub struct Layout { pub menu: RectDip, pub tree: Option<RectDip>, pub tabbar: RectDip,
                    pub conflict: Option<RectDip>, pub editor: RectDip,
                    pub term_header: Option<RectDip>, pub terminal: Option<RectDip>, pub status: RectDip }
enum StatusSlot { Empty, Warning(Message), Info { msg: Message, sticky: bool } }
```
- パネルの状態は実行中だけ保持し、保存しない（ASM-107）。

## 6. エラーハンドリング
- 描画の失敗（デバイス喪失）は M-022 が処理し、本モジュールは全体を無効化して再描画する。
- 範囲外のパネルの大きさは範囲内に収める（エラーにしない）。最小ウィンドウ 480 × 320 は M-021 が `WM_GETMINMAXINFO` で守る。

## 改訂履歴
| バージョン | 日付 | 変更内容 | 承認者 |
| -- | -- | -- | -- |
| 1.1 | 2026-11-28 | 単位 #1（001-app-shell-skeleton）の実装に合わせて具体化を注記（InputResult、Alt 押下状態の解除） | — |
| 1.2 | 2026-12-07 | 単位 #19（specs/019-terminal-tabs）：ターミナルの見出しのタブ（`shell/termbar.rs`、追加ボタン、× ・中クリック）を注記 | — |
| 1.3 | 2026-12-08 | 単位 #20（specs/020-terminal-window）：`term_only`（専用のレイアウト・描画・フォーカス・キー・メニューバー）を注記（§4.7） | PO（2026-12-08、specs/020 の承認） |
