# M-019 session

← FNC-029、FNC-030、FNC-031、FNC-032、FNC-004、SCR-001、SCR-006、SCR-014、SCR-018、IF-001、FR-005、FR-052〜060、BRL-013、BRL-015、EX-024〜027、ADR-008、ASM-110、NFR-008〜010 ／ → [M-026 win32_pty](M-026_win32_pty.md)、[M-017 vt](M-017_vt.md)、[M-018 grid](M-018_grid.md)、[M-032 ui_terminal_view](M-032_ui_terminal_view.md)、[M-016 close_flow](M-016_close_flow.md)

## 1. 概要
1 ウィンドウに 1 つのターミナルセッション（ASM-110）の状態（未起動／実行中／終了済み：02 §7.3）を管理する。シェルの起動・入力・サイズ変更・終了は `platform::Pty`（IF-001）に依頼し、出力の解釈と画面モデルの更新は読み取りスレッドで行う（仮置き I-07）。
- 単位 #12 の注記（specs/013-integrated-terminal、A-021、A-022、A-024、R-01、R-03）：読み取り・制御のスレッドは `term` ではなく platform-win32（M-026）に置き、`Pty::start(spec, sink) -> PtyControl`（`Pty: Send + Sync`）で受け取る。`Session`（`crates/term/src/session.rs`）は `Arc<Shared>`（モデルの `Mutex`・出力の時刻など）を持ち、読み取りスレッドが `PtySink::output` の中で解析まで行う（UI スレッドは解析しない：TF31）。UI への知らせは `Signal`（Idle／Posted／Held）で 1 件にまとめ、16 ms のまとめは UI の一回限りのタイマー（ID 6）で行う（A-024）。終了の状態（終了コード）は `Model` ではなく `Session` が持ち、I-301 は `Model::append_notice` で最終行に足す。§4.5 の `terminate` は `close()`、§4.6 の `reopen` は Closing 中の `open` が `Ended` の後に行う。シェルの終了の検知はプロセスのハンドルの待ち（ConPTY は Close まで EOF を出さない：R-01）。

## 2. パッケージ/配置
- **Package**: `ulide-term`
- **File**: `crates/term/src/session.rs`

## 3. 依存関係
- `platform::Pty`（M-020、実装 M-026）：`spawn` → `PtyParts { reader, writer, control }`。`control`（`PtyControl`）の `resize`、`process_count`、`child_names`、`close(wait_ms)`（終了要求 → 待機 → 強制終了まで行い `Exited`／`ForceKilled` を返す）、`exit_code`
- `vt::Vt`（M-017）、`grid::Grid`（M-018）
- `mpsc::Sender<Notify>` ＋ `platform::UiWaker::wake()`（M-020）：`TerminalDirty`／`TerminalExited` の送信

## 4. 公開メソッド/関数定義
### 4.1 `Session::open(pty, req) -> Result<Session, CoreError>`
#### 概要
`terminal.open`（SCR-001 §4.5）。ワーカーで呼ぶ。
#### 引数
| 引数名 | 型 | 必須 | 説明 |
| -- | -- | -- | -- |
| pty | `Arc<dyn Pty>` | 〇 | IF-001 の実装 |
| req | `OpenRequest { shell, cwd, cols, rows }` | 〇 | shell は TBL-001 `terminal.shell`、cwd は BRL-013 2（ワークスペース、無ければホーム。ワークスペースのフォルダが無ければホーム） |
#### 処理フロー
1. `pty.spawn(req)`（パス解決・ジョブへの登録は IF-001 §3.1、仮置き I-06）。失敗なら `CoreError::Platform(kind=Spawn／Internal)` → E-301。別のシェルへ切り替えない（BRL-013 3）。
2. `Grid::new(cols, rows)`、状態を「実行中」。
3. 読み取りスレッドを起動：`loop { n = reader.read(buf64k); vt.feed(&buf[..n], &mut grid) → reply があれば書き込みスレッド経由で writer へ }`。グリッドは `Arc<Mutex<TermModel>>` で UI と共有し、ロックは 1 回の `feed` の間だけ取る（仮置き M-37: 描画と解釈の衝突をロック 1 つで単純に防ぐ。ロック保持は 64 KiB の解釈 1 回分で短い）。
4. 変更があれば、前回の通知から 16 ms 以上経っていれば `TerminalDirty` を送り、経っていなければ次の読み取り後または 16 ms 後に送る（出力が止まれば通知も止まる：CON-004）。
5. EOF・読み取りエラー → `control.exit_code()` の終了コードで `TerminalExited(code)`、状態を「終了済み」（FR-060、EX-026）。

### 4.2 `input(bytes)` / `paste(text)`
- 状態が「実行中」でなければ捨てる（SCR-001 §4.5：終了済みのキー入力は無視）。
- `paste`：改行（CRLF・LF）を CR に変換、ブラケットペーストモードなら `ESC[200~`／`ESC[201~` で囲む、1 MiB を超える分は捨てる（IF-001 §3.2、仮置き I-21）。
- 書き込みは書き込みスレッドへのチャネル経由（UI を止めない）。入力時に `view_offset = 0`（最下部へ戻す）。

### 4.3 `resize(cols, rows)`
最小 20 × 2 に丸め（仮置き S-28）、`grid.resize` の後、50 ms 待って最後の値だけ `control.resize`（IF-001 §3.3）。

### 4.4 `is_running() -> bool` / `running_children() -> Vec<String>`
- `control.process_count() >= 2`（シェル＋子孫）で「コマンド実行中」（BRL-015 1、ASM-049）。状態が実行中でなければ false。
- `running_children`：シェル直下の子プロセスの実行ファイル名（最大 3 件、取得できなければ空：仮置き S-40）。

### 4.5 `terminate() -> JoinHandle`
#### 概要
「ターミナルを閉じる」（SCR-014）と IDE の終了（SCR-006、M-016）。
#### 処理フロー
1. ワーカーで `control.close(3000)`（`ClosePseudoConsole` でシェルへ終了要求。読み取りスレッドは EOF まで読み続ける：IF-001 §3.4 2）。
2. `close` はシェルのプロセスを最大 3 秒待ち、終わらなければ `TerminateJobObject` して `ForceKilled` を返す。`ForceKilled` なら WARN `terminal.force_kill`（kind=Internal）を記録（BRL-015 2、FR-005）。
3. スレッド・ハンドルを片付け、スクロールバックを破棄して状態を「未起動」。
4. 終了待ちの間に「ターミナルを開く」が来たら、完了後に新しいセッションを起動する（SCR-014 §5）。

### 4.6 `reopen()`
「ターミナルを開く」で状態が終了済みのとき（仮置き S-26）：スクロールバックを破棄して資源を解放し、`open` を行う。

## 5. 内部構造
```rust
pub enum SessionState { NotStarted, Running, Exited(i32) }
pub struct Session {
    state: SessionState,
    model: Arc<Mutex<TermModel>>,
    pty: Arc<dyn Pty>,
    writer_tx: Sender<Vec<u8>>,
    reader: Option<JoinHandle<()>>,
    writer: Option<JoinHandle<()>>,
    pending_resize: Option<(u16, u16, Instant)>,
}
pub struct TermModel { grid: Grid, vt: Vt, bracketed_paste: bool, last_notify: Instant }
const NOTIFY_INTERVAL: Duration = Duration::from_millis(16);
const TERMINATE_WAIT: Duration = Duration::from_secs(3);
const PASTE_MAX: usize = 1 << 20;
```

## 6. エラーハンドリング
- 起動失敗：`CoreError`（Spawn／Internal）→ E-301。作成済みのハンドルは M-026 が閉じる。
- 読み取り・書き込みスレッドのパニック：`catch_unwind` で捕捉し、`TerminalExited` として扱い、ERROR `worker_panic` を記録（NFR-010：IDE 本体と他のタブに影響させない）。
- 書き込みの `ERROR_BROKEN_PIPE`／`ERROR_NO_DATA`：捨てる（終了通知で「終了済み」になる：IF-001 §4）。
- IDE の異常終了時は、ジョブオブジェクトの `KILL_ON_JOB_CLOSE` で OS が子プロセスを終了する（BRL-015 3）。

## 改訂履歴
| バージョン | 日付 | 変更内容 | 承認者 |
| -- | -- | -- | -- |
| 1.1 | 2026-12-03 | 単位 #12：スレッドは platform-win32、`Signal` のまとめ・タイマー 6、終了状態は `Session`（A-021・A-022・A-024） | — |
