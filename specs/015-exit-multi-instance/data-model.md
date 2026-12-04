# Data Model: 終了処理と複数起動（単位 #14）

永続化するデータは増えない（設定・退避・エラーログの形式は変えない）。増えるのはメモリ上の状態だけ。

## 1. ExitFlow（`ulide-core::close_flow`、M-016 §4.1〜§4.4・§5）

| フィールド | 型 | 意味 |
| -- | -- | -- |
| `phase` | `ExitPhase` | `AskingUnsaved`・`Saving`・`AskingRunning`・`Done` |
| `pending` | `VecDeque<TabId>` | 「保存して終了」でまだ保存していないタブ（タブバーの並び順） |
| `current` | `Option<TabId>` | いま保存しているタブ |
| `discard` | `bool` | 「保存せずに終了」を選んだ（`Terminate` に載せる） |

大きさ：タブの数 × 8 バイト程度。終了の指示から終了・中止までだけ存在する（`AppState.exit_flow: Option<ExitFlow>`）。

### 1.1 ExitStep（呼び出し側がすること）

| Step | 呼び出し側（controller）の動作 |
| -- | -- |
| `AskUnsaved(Vec<TabId>)` | C-001（tag 19）を出す。一覧はタブの表示名・親フォルダ |
| `SaveTab(TabId)` | `FlowIn::CmdSave(id, AfterSave::CloseFlow)`。結果は `SaveFinished` で戻る |
| `AskRunning` | C-002（tag 20）を出す。名前は `running_children()` |
| `Terminate { discard }` | `Controller::close(win, discard)` |
| `Abort` | 流れを捨てる。何も変えない |

### 1.2 ExitAnswer（呼び出し側からの応答）

`SaveAnd`・`DiscardAnd`・`Proceed`（C-002 の終了する）・`Cancel`・`Saved { still_dirty }`・`SaveFailed`・`SaveCancelled`。
実行中かどうかは `start(unsaved, running)` と `on_answer(answer, running)` の `running: bool` で毎回渡す（core はターミナルを知らない）。

### 1.3 状態遷移（BRL-006 の決定表 C1〜C4 と M-016 §4.2）

| 現在 | 入力 | running | 次の phase | Step |
| -- | -- | -- | -- | -- |
| start（未保存 0） | — | false | Done | `Terminate{discard:false}`（C1） |
| start（未保存 0） | — | true | AskingRunning | `AskRunning`（C3） |
| start（未保存 ≥1） | — | 任意 | AskingUnsaved | `AskUnsaved(list)`（C2・C4） |
| AskingUnsaved | `SaveAnd` | — | Saving | 先頭の `SaveTab` |
| AskingUnsaved | `DiscardAnd` | false | Done | `Terminate{discard:true}` |
| AskingUnsaved | `DiscardAnd` | true | AskingRunning | `AskRunning`（discard=true を保持） |
| AskingUnsaved／AskingRunning | `Cancel` | — | Done | `Abort` |
| Saving | `Saved{still_dirty:false}`（残りあり） | — | Saving | 次の `SaveTab` |
| Saving | `Saved{still_dirty:false}`（残りなし） | false | Done | `Terminate{discard:false}` |
| Saving | `Saved{still_dirty:false}`（残りなし） | true | AskingRunning | `AskRunning` |
| Saving | `Saved{still_dirty:true}`・`SaveFailed`・`SaveCancelled` | — | Done | `Abort` |
| AskingRunning | `Proceed` | — | Done | `Terminate{discard}` |
| その他の組み合わせ | — | — | Done | `Abort`（防御） |

- 「保存して終了」で残りが無くなった時点の `Terminate` は `discard:false`（全部保存済みなので退避は空 → `Finish{keep:false}`）。
- `Saved` は `current` のタブについての応答だけを受ける（別のタブの `SaveFinished` は controller が渡さない）。

## 2. 未保存のタブの一覧（C-001）

| 項目 | 由来 |
| -- | -- |
| 対象 | `Tabs::needs_close_confirm(id)` が真のタブ（未保存・競合・「ディスク上に無し」で未保存）。並びはタブバーの順 |
| 1 行 | 既存のファイル：`{表示名} — {親フォルダのフルパス}`、新規：`{表示名}`（「無題-n」） |
| 上限 | 10 行。11 件以上は 10 行の後に `ほか {n} 件` |

## 3. 実行中のプロセスの一覧（C-002）

`TermSession::running_children()`（シェルの直下の子プロセスの実行ファイル名）。表示は最大 3 件＋「ほか n 件」、空なら行を省く（`c009_running` を共用）。

## 4. AppState の追加

| フィールド | 型 | 意味 |
| -- | -- | -- |
| `exit_flow` | `Option<ExitFlow>` | 終了の流れ（同時に 1 つ） |

`RecoveryFlow::before_close(tabs, workers, now_ms, discard)`：`discard` が真なら未保存があっても退避せずに `Finish{keep:false}`。

## 5. probe（測定ツール向け、M-037）

既存の `dialog`（表示中のメッセージ ID：`C-001`・`C-002`）と `tabs`（各タブの dirty）で判定する。追加：`TabsProbe.exiting: u8`
（0＝なし、1＝未保存の確認、2＝保存中、3＝実行中の確認）。
