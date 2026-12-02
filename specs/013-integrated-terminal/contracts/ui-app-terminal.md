# Contract: ui（ターミナルの表示）と app（配線）

対象：`crates/ui/src/terminal_view.rs`（新規）、`shell.rs`・`command.rs`・`keymap.rs`（メニューの有効・無効）・`messages.rs`、`crates/app/src/terminal_flow.rs`（新規）・`controller.rs`・`main.rs`。テストは `FakeWindow`・`FakeRenderer`・`FakePty`（`cargo test -p ulide-ui`、`cargo test -p ulide-app`）。

## 1. 文言・番号（`messages.rs`）

| 名前 | 値 | 出典 |
| -- | -- | -- |
| `terminal_heading(name)` | 「ターミナル — {name}」 | SCR-001 §2.4 |
| `TERMINAL_EXITED_TAG` | 「[終了済み]」 | SCR-001 §2.4 No.2 |
| `i301(code)` | 「[プロセスは終了しました（終了コード {code}）]」 | 00_Screen_Common I-301 |
| `e301(shell, cause)` | 「ターミナルを開けません。シェル「{shell}」を起動できませんでした。{cause}」＋補足「設定でシェルを変更できます。」 | E-301、IF-001 §4 の {cause} |
| `C009_MAIN`・`C009_SUB`・`c009_running(names)` | 「ターミナルでコマンドが実行中です。」「閉じると実行中のコマンドも終了します。」「実行中：{names}」（名前が無ければ行を省く：S-40） | C-009、SCR-014 |
| `BTN_TERM_CLOSE` | 131「閉じる(C)」（既定はキャンセル 103） | SCR-014 §2 |
| `TERM_CLOSE_TAG` ／ `TERM_ERROR_TAG` | 16 ／ 17 | R-15 |
| `TERMINAL_FRAME_TIMER` | 6 | R-15 |
| 右クリックメニュー | 「コピー(C)」「貼り付け(P)」 | SCR-001 §4.5 |

既存の `TERMINAL_HINT`（未実装の案内）は使わなくなる（削除）。

## 2. 表示（TV01〜TV20）

| ID | 内容 |
| -- | -- |
| TV01 | `grid_size`：本体 956 × 203 DIP、セル 8 × 17 → (スクロールバーの幅を除いた桁, 11)。小さい本体 → (20, 2) |
| TV02 | 見出し：Running は「ターミナル — cmd.exe」、Exited は右端に「[終了済み]」、Starting も見出しの名前だけ |
| TV03 | 行の描画：背景が既定のセルは塗らない、連続する同じ背景は `fill_rect` 1 回 |
| TV04 | 文字色：16 色は `theme.term_ansi[i]`、256 色は xterm の表、RGB はそのまま、既定はテーマの `fg` |
| TV05 | 反転：前景・背景を入れ替える（既定の色同士でも入れ替わる） |
| TV06 | 下線：同じ属性の連続ごとに 1 物理ピクセルの `fill_rect` |
| TV07 | 太字：`shape_grid_line` の `bold` に範囲が渡る |
| TV08 | 行の描画は `shape_grid_line` を `owner = terminal_owner(0)`・`line = 行の番号` で呼ぶ（キャッシュのキー：R-10・R-11） |
| TV09 | 無効領域が 3 行分なら描く行は 3 行（`shape_grid_line` 3 回） |
| TV10 | カーソル：最新の画面・フォーカスあり → 塗りつぶし 1 セル（全角は 2）、フォーカスなし → 枠、`view_offset > 0` → 描かない、`cursor_visible = false` → 描かない |
| TV11 | カーソルの点滅のタイマーを張らない（`set_timer` の呼び出し 0：A-004） |
| TV12 | 選択（行単位の連続）は `theme.selection` で文字の下に塗る |
| TV13 | IME の変換中：カーソルの位置に `layout_owner::IME` で描き、文節の下線 |
| TV14 | スクロールバー：スクロールバックが 0 なら描かない。つまみの位置・大きさは `view_offset` とスクロールバックの長さ |
| TV15 | ホイール 1 ノッチ → 3 行（`wheel_scroll_lines`）、Shift+PageUp → 表示行数 − 1 |
| TV16 | ドラッグで選択、ダブルクリック（`double_click_ms` 内）で `word_at` |
| TV17 | 右クリック → メニュー（選択なしなら［コピー］が無効、終了済みなら［貼り付け］が無効） |
| TV18 | Exited のとき最終行の I-301 が描かれる |
| TV19 | DPI の変更でセルの大きさを測り直し、`grid_size` が変われば resize |
| TV20 | 描画は 1 回のロック（`Mutex<Model>`）の中で、表示行の `RowView` を作ってからロックの外で描く（ロックの保持は行の写しの間だけ：FR-022） |

## 3. 配線（TF01〜TF32、`FakePty`・`FakeWindow`）

| ID | 内容 |
| -- | -- |
| TF01 | 起動 → アイドル：`AppState.terminal` は `None`、`Pty::start` 0 回、`set_timer(6)` 0 回（SC-009） |
| TF02 | Ctrl+Shift+T（`ViewToggleTerminal`）→ パネル表示、フォーカスはターミナル、`Pty::start` 1 回（`shell = "cmd.exe"`、`cwd` はワークスペース、無ければホーム、`cols/rows` は `grid_size`） |
| TF03 | ワークスペースを開いていない → `cwd` はホーム（`Paths::home_dir`） |
| TF04 | Running で Ctrl+@ → パネルを隠すだけ（`close` 0 回：S-22）。もう一度 → 表示、`start` は増えない |
| TF05 | Exited で Ctrl+@ → 表示の切り替えだけ（A-005） |
| TF06 | `TerminalOpen`（Exited）→ 2 回目の `start`（S-26） |
| TF07 | `PassToShell`：↑ → `write(ESC[A])`、Ctrl+C → `write(0x03)` |
| TF08 | `char_input("a")` → `write("a")`。`char_input("\r")`・`"\x03"` は送らない（R-12） |
| TF09 | `ImeEvent::Commit("あ")` → `write("あ" の UTF-8)`、変換中のキーは `write` 0 |
| TF10 | ターミナルにフォーカス → `ime().enable(true)`、`set_caret` がカーソルのセル（値が変わったときだけ） |
| TF11 | F6 → フォーカスがツリー／エディタへ、`write` 0 |
| TF12 | Ctrl+N（ターミナル）→ `write(0x0E)`、新規タブは増えない |
| TF13 | Ctrl+Shift+C（選択あり）→ `clipboard.set_text`、選択なし → 呼ばない |
| TF14 | Ctrl+Shift+V → `clipboard.get_text` → `write(prepare(...))` |
| TF15 | 出力の知らせ（`signal = Posted`）→ 変化のあった行の矩形だけ `invalidate` |
| TF16 | 前回のターミナルの描き直しから 5 ms で知らせ → `invalidate` せず `set_timer(6, 11)`、`timer(6)` → `kill_timer(6)` ＋ `invalidate` |
| TF17 | 描き終えたら `signal = Idle`。`dirty` が残っていれば同じ `paint` の後に自分を起こす（`wake` 1） |
| TF18 | パネル非表示で知らせ → `invalidate` 0、`set_timer` 0、`signal = Held`。表示 → ターミナル全体を `invalidate` |
| TF19 | プロンプトで 60 秒（Fake の時計）何もしない → `set_timer`・`invalidate`・`wake` 0 |
| TF20 | `Spawned(Err)` → E-301 の `request_dialog`（tag 17）、パネルを閉じる、フォーカスはエディタ、ログ ERROR 1（単位 #11 があれば） |
| TF21 | `Ended(Exited(0))` → 見出しに「[終了済み]」、フォーカスは動かない、その後のキー → `write` 0 |
| TF22 | `TerminalClose`（`process_count` 1）→ 確認なしで `close` 1 回、パネル非表示、フォーカスはエディタ |
| TF23 | `TerminalClose`（`process_count` 3、`child_names` [PING.EXE]）→ `request_dialog`（tag 16、C-009、「実行中：PING.EXE」） |
| TF24 | tag 16 の `BTN_TERM_CLOSE` → `close` 1 回、パネル非表示。`BTN_CANCEL`・失敗 → 何もしない |
| TF25 | Closing 中の `TerminalOpen` → `Ended` の後に `start`（SCR-014 §5） |
| TF26 | `Ended(Closed)` → `join` 1 回、`forget_owner(terminal_owner(0))`、モデルを捨てる |
| TF27 | `Ended(ForceKilled)` → WARN `terminal.force_kill`（A-018） |
| TF28 | ウィンドウを閉じる（Running）→ `close` 1 回。`main` のループの後の `wait(3500)` の呼び出し（`AppHandler::shutdown_terminal`） |
| TF29 | メニュー［ターミナル］：未起動 → ［ターミナルを開く］だけ有効。Running → すべて有効。Exited → ［閉じる］［コピー］有効 |
| TF30 | パネルの大きさの変更（`ViewResizePanel`、分割線のドラッグ、ウィンドウの大きさ）で `grid_size` が変わると `resize` 1 回 |
| TF31 | 出力の行の解釈が `notified` の 8 ms の予算に入らない（解釈は読み取りスレッド、UI は無効化だけ） |
| TF32 | probe：`TerminalProbe` に行のハッシュは出るがテキストは出ない |

## 4. 既存のテストへの影響

- 単位 #1 の `startup_paint`・`menus`・`shell` のテストで、ターミナルの本体に `TERMINAL_HINT` を描くことを確かめているものは、未起動の本体（背景だけ）に合わせて直す。
- `command.rs` の `is_available` の表に `TerminalOpen`・`TerminalClose`・`TerminalCopy`・`TerminalPaste` を加える（`all()` の表駆動テストの期待を更新）。
- キーマップのテスト（K01〜K71）は変えない（`lookup` は変えない）。
