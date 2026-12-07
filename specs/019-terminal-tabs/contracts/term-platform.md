# Contract: `term`・`platform-win32`

## 1. `TermList<T>`

| 関数 | 動き |
| -- | -- |
| `push(value) -> TermId` | 末尾に加えて前面にする |
| `activate(id) -> bool` | 前面が変わったら true。無い ID・既に前面なら false |
| `activate_next()`／`activate_prev()` → `bool` | 端では反対の端へ。1 つ以下なら false |
| `remove(id) -> Option<T>` | 前面なら右隣（無ければ左隣）を前面に。後ろなら前面は不変 |
| `remove_failed(id) -> Option<T>` | 前面なら、あれば `opened_from` を前面に。無ければ `remove` と同じ |
| `active()`／`active_mut()`／`get_mut(id)`／`iter()`／`iter_mut()`／`len()` | 参照 |

| ID | 条件 | 期待 |
| -- | -- | -- |
| TL01 | 空 | `active` なし、`activate_next`・`activate_prev` は false |
| TL02 | 3 つ加える | 番号 1・2・3、前面は 3 つ目 |
| TL03 | 1・2・3 から 2 を除いて加える | 新しい番号は 2、並びは 1・3・2 |
| TL04 | 先頭・中間・末尾の前面を除く | 右隣・右隣・左隣が前面 |
| TL05 | 前面より左・右の後ろを除く | 前面の ID は不変 |
| TL06 | 最後の 1 つを除く | 空。次に加えると番号 1、ID は新しい |
| TL07 | 端で `activate_next`・`activate_prev` | 反対の端 |
| TL08 | 1 が前面のとき加えた 4 が起動に失敗 | 1 が前面に戻る（右端の 3 ではない） |
| TL09 | TL08 で戻る先が閉じている、または失敗の前に別のタブへ移っている | 前者は隣、後者は前面が不変 |
| TL10 | 無い ID の `activate`・`remove` | false・None、並びは不変 |

## 2. `Session`（変更点）

- `open` は `NotStarted` のときだけ起動する。ほかの状態では何もしない。
- `State::Closing` は値を持たない。`SessionOut::ForgetLayouts`・`pending` を消す。
- `running_count() -> Option<usize>` を加える（プロセス数 − 1。Running 以外は `Some(0)`）。
- SN13・SN13b・SN14 は「その状態の `open` は起動しない」の試験に替える。SN21 の状態表も直す。

## 3. `PtyControl`・`Win32Pty`

| # | 約束 |
| -- | -- |
| P6' | `process_count`・`child_names` は、そのセッションのシェルと子孫だけを対象にする |
| P12 | `close` は、そのセッションのシェルと子孫だけを 3 秒以内に終わらせ、残れば強制終了する。ほかのセッションに影響しない |
| P13 | シェルが自分で終わったときは、残った子に触らない |
| P14 | `wait_all(ms)` は、全セッションの `done` を合計で最大 `ms` 待つ。無ければすぐ true |
| P15 | IDE のプロセスが終われば、全セッションのプロセスが終わる（外側のジョブ） |

実際のシェルを使う試験（既存の PW と同じく直列に実行）：

| ID | 手順 | 期待 |
| -- | -- | -- |
| PW20 | 2 つ起動、どちらも待機 | 両方の `process_count` が 1 |
| PW21 | A で `ping -n 30`、B は待機 | A は 2 以上で名前に PING.EXE、B は 1 で名前なし |
| PW22 | PW21 で A を強制終了の経路（待ち 0）で閉じる | A は 0、B は動き続けて `echo` に答える |
| PW23 | A でコンソールから離れた子を起動して閉じる | 4 秒以内に子も終わり、`ForceKilled` |
| PW24 | A で同じ子を起動して `exit` | 子は残り、`Exited`。外側のジョブを閉じると終わる |
| PW25 | 3 つのうち最後の 1 つだけ閉じて `wait_all(200)` → 残りも閉じて `wait_all` | false → 1 つ分の時間で true |
| PW26 | 終わったセッションの後に起動 | `sessions` に古い項目が残らない |
