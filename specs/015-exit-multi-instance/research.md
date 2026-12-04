# Research: 終了処理と複数起動（単位 #14）

調査は既存のコード（単位 #3・#4・#10〜#13）と設計書（M-016、SCR-005・006、BRL-006・015）を読んで行った。外部の技術の未知は無く、
決めることは「既存の部品をどうつなぐか」だけだった。

## 開始時点（2026-12-04）

- HEAD：`80b834e08f354b82e860b87bc9f97ddf1e556da5`（作業ツリーに単位 #13 の未コミットの変更を含む）
- 比較用のビルド：`baseline/unit14/release/ulide.exe`（2,424,832 B。`CARGO_TARGET_DIR=baseline/unit14 cargo build --release -p ulide-app`）
- 現状の終了：`Command::AppExit`・`close_requested` → `Controller::close` が確認なしで、ターミナルへ終了を頼み（`terminal_flow::shutdown`）、
  退避の後始末（`before_close`：未保存があれば退避して `Finish{keep:true}`＝次回に復元）、ワーカーを止め、`win.close()`。
  `main` はループの後に `pty.wait_active(3_500)` で待ってから `exit`。

## R-01 終了の流れの置き場所と形

- **Decision**: `ulide-core::close_flow` に `ExitFlow`（状態機械）を足す。`Step` は既存の `TabCloseFlow` 用と分け、`ExitStep`
  （`AskUnsaved(Vec<TabId>)`・`SaveTab(TabId)`・`AskRunning`・`Terminate { discard: bool }`・`Abort`）と `ExitAnswer` を新設する。
  実行中かどうかは呼び出し側が判定して `bool` で渡す（core は OS・ターミナルに触れない）。
- **Rationale**: M-016 §4.1・§4.2 の決定表をテーブル駆動で網羅できる（原則 IV・NFR-019）。既存の `Step` に足すと `TabCloseFlow` の
  match が全部広がり、無関係な分岐が増える。
- **Alternatives**: controller に直接書く（決定表のテストが GUI の偽物越しになり重い）／M-016 §5 の 1 つの `Step` に統合（上記の理由で不採用。設計書に注記）。

## R-02 「保存して終了」の保存

- **Decision**: 既存の `FlowIn::CmdSave(id, AfterSave::CloseFlow)` をそのまま使う。この経路は失敗・取り消し・成功のどれでも
  `SaveFinished` を返し、新規のタブでは保存先の選択のタイトルを「「{表示名}」を保存」にし、競合・外部変更ありでは C-006 を経由する
  （単位 #3・#4・#10 で実装済み）。`on_save_finished` は、終了の流れが動いていればそちらへ応答を渡す。
- **Rationale**: 新しい保存の経路を作らない（コードと exe を増やさない）。SCR-005 §4 の要件（タイトルに表示名・C-006 の経由・失敗で中止）を満たす。
- **Alternatives**: 全タブを一括で保存するジョブ（並び順の 1 つずつ・途中の中止が書きにくい）。

## R-03 確定後の終了（Terminate）

- **Decision**: 既存の `Controller::close` に `discard: bool` を渡すだけにする。`discard` のときは `before_close` が退避をせずに
  `Finish{keep:false}`（自分の退避フォルダを消す）を出す。ウィンドウは `win.close()` で破棄され（＝すぐ消える：S-41）、
  ターミナルは `session.close()`（終了要求 → 3 秒 → 強制終了：単位 #12）、`main` が最大 3.5 秒待ってから `exit`。
- **Rationale**: AC-007（4 秒後に 0 個）は単位 #12 の TM8 で実測済みの経路。終了の手順そのものは変えない。
- **Note**: C1（確認なし）は今と同じ経路で、未保存が無いので `Finish{keep:false}`。

## R-04 確認のダイアログ

- **Decision**: TaskDialog（既存の `DialogRequest::Task`）で出す。tag は 19（C-001）・20（C-002）、ボタンの ID は 141（保存して終了）・
  142（保存せずに終了）・143（終了する）、キャンセルは既存の 103。文言は `ui::messages` の `c001_task(rows, extra)`・`c002_task(names)`。
  一覧の整形（最大 10 件・「ほか n 件」・「表示名 — 親フォルダ」）は純粋な関数にして単体テストで確かめる。プロセス名の行は C-009 と同じ
  `c009_running`（最大 3 件、空なら省略）を使う。
- **Rationale**: 既存の後回しのダイアログの仕組み（`request_dialog`・`dialog_done`・probe の `dialog` に ID）に乗る。E2E は probe の
  `dialog == "C-001"` と所有者で判定できる（文言は DirectUI のため外から読めない：単位 #13 と同じ制約）。

## R-05 保存中の入力の止め方

- **Decision**: 終了の流れが「保存中」の間、controller の `key_down`・`key_up`・`char_input`・`mouse`・`menu_result`・`ime` の
  入口で入力を捨てる（描画・タイマー・ワーカーの通知は通す）。ウィンドウ自体は無効化しない。
- **Rationale**: SCR-005 §5。保存中の編集で「保存したのに未保存」になる競合を防ぐ。`EnableWindow(FALSE)` は保存先の選択（モーダル）の
  親の扱いを崩すので使わない。
- **Note**: それでも保存中の編集が残った場合（ワーカーの完了の前に届いていた入力）は `still_dirty` で中止する（タブを閉じる流れの C07 と同じ）。

## R-06 フローの排他（M-32）

- **Decision**: 終了の指示は、次のときは無視する：終了の流れが動いている、タブを閉じる流れが動いている、ダイアログが要求中・表示中
  （`state.dialogs` が空でない）、設定画面が開いている。`close_requested`（×・Alt+F4・外からの `WM_CLOSE`）と `Command::AppExit` の両方の入口で同じ判定。
- **Rationale**: 確認の二重表示・保存の二重実行を防ぐ。モーダルの表示中にメインウィンドウへ届く `WM_CLOSE`（外部ツール）も無視できる。

## R-07 実行中の判定

- **Decision**: ターミナルを閉じる判定（`terminal_flow::on_close_command`）と同じ：セッションが Running なら `is_running()`、`None`（判定失敗）は実行中。
  未起動・起動中・終了済み・閉じている最中は実行中でない。判定は「未保存の確認が無い／終わった」時点で行う（SCR-006 §4 の再判定）。
  名前は `running_children()`。
- **Rationale**: BRL-015 1・ASM-049。起動中（シェルの生成待ち）は子プロセスが無い。

## R-08 退避内容（BRL-007 3）

- **Decision**: 「保存せずに終了」は流れの中では印（`discard`）を立てるだけで、何も消さない。`Terminate { discard: true }` のときだけ
  `before_close(.., discard=true)` で自分のフォルダを消す。キャンセル（`Abort`）では何もしない（A-004、SCR-006 §4）。
- **Rationale**: キャンセル後も異常終了に備えて退避が残る。

## R-09 複数起動

- **Decision**: コードの変更は見込まない（A-006）。部品は既存：プロセスごとの退避フォルダとロック・他のウィンドウのフォルダを対象外にする走査（#11）、
  `ReadDirectoryChangesW` による外部変更（#10：E206 が 2 つのウィンドウでの保存 → 再読み込みを確認済み）、設定の原子的な書き込み（#13）。
  シングルインスタンスの仕組み（ミューテックス・既存ウィンドウへの転送）は無い（確認済み：`CreateMutexW` は退避のロックだけ）。
  この単位では E2E（E297〜E298）で組み合わせ（強制終了の後も他方が動く・退避が混ざらない・正常終了が他の退避を消さない・設定は最後の保存が残る）を確かめる。
- **Rationale**: 機能を足さないのが最も軽い。

## R-10 OS のセッションの終了

- **Decision**: `session_ending`（`WM_QUERYENDSESSION`）は変えない。`WM_ENDSESSION` で破棄されるときは `close_requested` を通らない
  （win32 の既存の処理）ことを確認し、確認を出さない。
- **確認結果（T015、2026-12-04）**：`Store::scan`（`crates/core/src/recovery/store.rs`）は自分のフォルダを飛ばし、他のフォルダはロックの確保
  （`try_claim_lock`）が `InUse` なら触らない（実行中のウィンドウの退避は対象外）。正常終了の `Finish{keep:false}` が消すのは自分のフォルダと、
  空になった `recovery\` だけ（他のウィンドウのフォルダがあれば空でない）。同時に起動したウィンドウが自分のフォルダを消された場合は 1 回だけ作り直す（M-014 の注記）。
  シングルインスタンスの仕組みは無い（`CreateMutexW` は退避のロックの補助だけ）。**コードの変更は不要**。
