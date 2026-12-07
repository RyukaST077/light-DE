# M-016 close_flow

← FNC-003、FNC-004、FNC-022、FNC-032、SCR-005、SCR-006、SCR-008、SCR-011、SCR-014、SCR-017、FR-003〜005、FR-038、FR-058、BRL-006、BRL-007、BRL-015、EX-001、EX-004、EX-011、EX-012、EX-025 ／ → [M-010 tabs](M-010_tabs.md)、[M-019 session](M-019_session.md)、[M-014 recovery](M-014_recovery.md)、[M-002 controller](M-002_controller.md)、[M-025 win32_dialogs](M-025_win32_dialogs.md)

## 1. 概要
「タブを閉じる」「ターミナルを閉じる」「IDE の終了」の確認と処理の順序（BRL-006）を、ダイアログの応答と保存の完了を待つ状態機械として実装する。ダイアログの表示・保存の実行は M-002 が行い、本モジュールは「次に何をするか」を決める。

## 2. パッケージ/配置
- **Package**: `ulide-core`
- **File**: `crates/core/src/close_flow.rs`

## 3. 依存関係
- `tabs`（M-010）：未保存・競合タブの一覧、タブの破棄
- `term::session`（M-019）：`is_running()`（BRL-015 1）、`running_count()`、`terminate()`（ターミナルが複数あるので、終了の流れは全ターミナルの `Session` を対象にする：単位 #19）
- `recovery`（M-014）：退避内容の削除、正常終了時のフォルダ削除

## 4. 公開メソッド/関数定義
### 4.1 `ExitFlow::start(tabs, terminal) -> (ExitFlow, Step)`
#### 概要
`app.exit`（タイトルバーの ×、Alt+F4、メニュー［終了］）。BRL-006 の決定表（IDE の終了）を実装する。
#### 処理フロー
| 条件 | 未保存のタブ | 実行中のターミナル | 最初の Step |
| -- | -- | -- | -- |
| C1 | なし | なし | `Terminate` |
| C2 | あり | なし | `AskUnsaved(list)`（SCR-005） |
| C3 | なし | あり | `AskRunning(procs)`（SCR-006） |
| C4 | あり | あり | `AskUnsaved(list)` → 続行なら `AskRunning` |

- 「未保存」は状態が未保存・競合のタブ（ディスク上に無しで未保存のものを含む）。一覧はタブバーの並び順（SCR-005 §2）。

### 4.2 `ExitFlow::on_answer(answer) -> Step`
| 現在の Step | 応答 | 次の Step |
| -- | -- | -- |
| `AskUnsaved` | 保存して終了 | 未保存タブを並び順に 1 つずつ `SaveTab(id)`（新規は SCR-017、競合保持後・外部変更ありは SCR-011 を M-002 が経由） |
| `AskUnsaved` | 保存せずに終了 | 全タブに `discard_on_exit = true` を付け、実行中のターミナルを **その時点で再判定** して `AskRunning` または `Terminate`（SCR-006 §4） |
| `AskUnsaved`／`AskRunning` | キャンセル | `Abort` |
| `SaveTab` | 保存成功 | 次の未保存タブの `SaveTab`、無くなれば実行中の再判定へ |
| `SaveTab` | 保存失敗（E-104）・保存先選択のキャンセル・上書き確認のキャンセル | `Abort`（保存済みになったタブはそのまま：BRL-006、仮置き S-21） |
| `AskRunning` | 終了する | `Terminate` |

### 4.3 `Terminate` の処理（M-002 が実行）
1. ウィンドウを非表示にする（仮置き S-41）。
2. ターミナルがあれば、全ターミナルの `session.terminate()` を同時に出す（終了要求 → 3 秒待ち → 強制終了：BRL-015 2、FR-005。待ちは全体で 3 秒）。
3. 監視・ワーカーを止め、`ErrLog::flush`、`Recovery::shutdown_clean()`（自フォルダの削除）。
4. プロセスを終了する。

### 4.4 `Abort` の処理
フローを破棄し、何も変更しない。`discard_on_exit` を外す（「保存せずに終了」の後に SCR-006 でキャンセルされた場合、タブは未保存のまま、退避内容も残す：SCR-006 §4）。

### 4.5 `TabCloseFlow::start(tab) -> Step`
- 保存済み・読み取り専用・（未保存でない）ディスク上に無し → `CloseNow`。
- 未保存・競合 → `AskTabClose`（SCR-008）。
- 応答：保存して閉じる → `SaveTab`（成功で `CloseNow`、失敗・キャンセルで `Abort`）／保存せずに閉じる → `CloseNow` ＋ `Recovery::remove_entry`／キャンセル → `Abort`。
- 閉じた後のアクティブなタブは右隣、無ければ左隣（SCR-001 §4.3）。
- 実装の注記（単位 #4：specs/004-tab-management A-002）：`TabCloseFlow` は `ulide-core::close_flow` に実装し、未保存・競合のタブだけを扱う。「ディスク上に無し」の確認（M-22、M-010 §4.7・SCR-008・C-004 v1.1）は、その状態を加える単位 #10 で行い、このとき上の「ディスク上に無し → `CloseNow`」の行を直す。

### 4.6 `TerminalCloseFlow::start(session) -> Step`
- 対象（前面、またはタブで指定したターミナル。ID で持つ）が無い → 何もしない。終了済み・実行中でない → `CloseNow`（スクロールバックを破棄）。実行中（BRL-015 1）→ `AskTerminalClose`（SCR-014）。判定は対象のターミナルだけで行う（単位 #19）。
- 応答：閉じる → 対象を並びから外して `session.terminate()`（UI は待たない：SCR-014 §4）。最後の 1 つならパネルを非表示にしてフォーカスをエディタへ／キャンセル → `Abort`。確認の間に対象が無くなっていたら何もしない（別のターミナルは閉じない）。

### 4.7 フローの排他
- 同時に進むフローは 1 つ。フロー中に別の閉じる・終了の指示が来たら無視する（仮置き M-32: 確認ダイアログの多重表示と保存の二重実行を防ぐ）。保存中（`SaveTab` の完了待ち）はメインウィンドウの入力を受け付けない（SCR-005 §5）。

### 4.8 単位 #14 の実装の注記（specs/015-exit-multi-instance）
- §5 の `Step`・`Answer` は 1 つにまとめず、終了用に `ExitStep`（`AskUnsaved(Vec<TabId>)`・`SaveTab`・`AskRunning`・`Terminate { discard }`・`Abort`）と `ExitAnswer`（`SaveAnd`・`DiscardAnd`・`Proceed`・`Cancel`・`Saved { still_dirty }`・`SaveFailed`・`SaveCancelled`）を分けた。`AskUnsaved` はタブの ID だけ（C-001 の行は M-002 が作る）、`AskRunning` は引数なし（子プロセスの名前は M-002 が `running_children()` で取る）。実行中かどうかは `start(unsaved, running)`・`on_answer(answer, running)` の `running: bool` で毎回受け取る（core はターミナルを知らない：research R-01）。
- §4.2 の「全タブに `discard_on_exit = true`」は、流れの中の `discard` 1 つで持ち、`Terminate { discard: true }` のときだけ M-014 の後始末で自分の退避フォルダを消す（`before_close(.., discard)`）。キャンセル（`Abort`）では何も消さない（R-08）。
- §4.3 の「ウィンドウを非表示にする」は `win.close()`（ウィンドウの破棄）で満たし、ターミナルの終了待ちは `main` のループの後の `wait_all(3_500)`（単位 #12 の `wait_active` を単位 #19 で改めた。R-03）。`AskRunning` の実行中の名前と総数は、全ターミナルを並びの順に見て最大 3 件、総数は各セッションの `running_count` の合計（「ほか n 件」：specs/019 R-11）。
- §4.7：終了の指示は、終了の流れ・タブを閉じる流れの最中、またはダイアログ（設定画面を含む）が要求中・表示中なら無視する。保存の完了待ちの間はキー・マウス・メニュー・IME の入力を捨てる（R-05、R-06）。
- 表駆動テスト X01〜X16（contracts/core-exit.md）。

## 5. 内部構造
```rust
pub enum Step {
    AskUnsaved(Vec<TabSummary>),            // SCR-005（最大 10 件＋ほか n 件は M-036 が整形）
    AskRunning(Vec<String>),                // SCR-006（子プロセスの実行ファイル名：仮置き S-40）
    AskTabClose(TabId),                     // SCR-008
    AskTerminalClose(Vec<String>),          // SCR-014
    SaveTab(TabId),
    CloseNow,
    Terminate,
    Abort,
}
pub struct ExitFlow { pending: VecDeque<TabId>, phase: ExitPhase }
enum ExitPhase { Unsaved, Saving, Running, Done }
pub enum Answer { SaveAnd, DiscardAnd, Cancel, Proceed, Saved, SaveFailed, SaveCancelled }
```

## 6. エラーハンドリング
- 保存失敗は `Answer::SaveFailed` として受け、`Abort`（エラー表示 E-104 は M-002 が SCR-018 で出す）。
- 外部プロセスの強制終了の失敗は IDE の終了を妨げない（ジョブオブジェクトのハンドルを閉じれば OS が終了させる：ADR-008）。WARN `terminal.force_kill` を記録。
- 単体テスト：BRL-006 の C1〜C4、タブ・ターミナルを閉じる各分岐、保存失敗・キャンセルでの中止を 1 テストずつ（NFR-019）。
