# Contract: 確認の文言（ui::messages）と controller の終了（app）

## 1. `ui::messages`（M-036、00_Screen_Common §3.2）

| 定数・関数 | 値 |
| -- | -- |
| `EXIT_UNSAVED_TAG` | 19（C-001） |
| `EXIT_RUNNING_TAG` | 20（C-002） |
| `BTN_SAVE_EXIT` / `BTN_DISCARD_EXIT` / `BTN_EXIT` | 141 / 142 / 143（キャンセルは既存の `BTN_CANCEL` 103） |
| `C001_MAIN` | 「保存されていない変更があります。終了する前に保存しますか？」 |
| `C002_MAIN` / `C002_SUB` | 「ターミナルでコマンドが実行中です。」／「終了すると実行中のコマンドも終了します。」 |
| `exit_unsaved_lines(rows: &[(String, Option<String>)]) -> String` | 1 行 1 タブ：`{name} — {parent}`（parent が None なら `{name}`）、最大 10 行、11 件以上は最後に `ほか {n} 件`。名前は既存の `escape_display` を通す |
| `c001_task(rows) -> TaskSpec` | 警告アイコン、ボタン［保存して終了(&S)］［保存せずに終了(&N)］［キャンセル］、既定＝保存して終了、Esc・× はキャンセル |
| `c002_task(names) -> TaskSpec` | 警告アイコン、補足に `C002_SUB` と `c009_running(names)` の行（空なら省く）、［終了する(&E)］［キャンセル］、既定＝キャンセル |

単体テスト（MS-xx）：0・1・10・11・12 件の一覧、新規（親なし）の行、制御文字・改行を含む名前のエスケープ、C-002 の名前 0・3・4 件、既定ボタン。

## 2. controller（M-002）

| 入口 | 動作 |
| -- | -- |
| `Command::AppExit`・`close_requested` | `start_exit(win)`：次のときは何もしない ― `exit_flow`・`close_flow` が動いている／`state.dialogs` が空でない／設定画面が開いている。それ以外は `ExitFlow::start(unsaved, running_now())` の Step を実行 |
| `dialog_done(EXIT_UNSAVED_TAG, r)` | `Button(BTN_SAVE_EXIT)`→`SaveAnd`、`Button(BTN_DISCARD_EXIT)`→`DiscardAnd`、他（取り消し・失敗）→`Cancel` |
| `dialog_done(EXIT_RUNNING_TAG, r)` | `Button(BTN_EXIT)`→`Proceed`、他→`Cancel` |
| `on_save_finished(tab, outcome)` | `exit_flow.saving() == Some(tab)` なら `Saved{still_dirty}`／`SaveFailed`／`SaveCancelled` を渡す（`close_flow` の処理より先に判定） |
| `ExitStep::Terminate{discard}` | `self.close(win, discard)`（既存の手順：監視停止 → ターミナルへ終了要求 → 退避の後始末 → ワーカー停止 → `win.close()` → ログを書き終える） |
| 入力（`key_down`・`key_up`・`char_input`・`mouse`・`menu_result`・`ime`） | `exit_flow` が `Saving` の間は捨てる |

- `running_now()`：ターミナルのセッションが Running なら `is_running().unwrap_or(true)`、それ以外は false（R-07）。C-002 の名前は `running_children()`。
- C-001 の行：`needs_close_confirm` のタブを並び順に、`display_names()` の名前と、パスがあれば親フォルダのフルパス。
- probe：`dialog` に `C-001`／`C-002`、`TabsProbe.exiting`（0〜3）。
- `RecoveryFlow::before_close(tabs, workers, now_ms, discard)`：`discard` なら `SnapshotBatch` を作らず `Finish{keep:false}`。

単体テスト（EF-xx、フェイクのウィンドウ）：C1 で確認なしに `close` が 1 回／C-001 の表示と行／保存して終了で 2 タブを順に保存して閉じる／保存失敗で閉じない（タブ dirty のまま、退避のフォルダが残る）／保存せずに終了で `Finish{keep:false}`・フォルダが消える／キャンセルで何も変わらない／C-002（実行中の偽セッション）→キャンセル・終了する／C4 の順序とキャンセル後の退避の維持／流れの最中の 2 回目の終了の指示を無視（ダイアログ 1 つ）／保存中のキー入力を捨てる／タブを閉じる流れの最中の終了の指示を無視／セッションの終了（`session_ending`）で確認を出さない。
