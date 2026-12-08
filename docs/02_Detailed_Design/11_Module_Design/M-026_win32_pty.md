# M-026 win32_pty

← FNC-004、FNC-029、FNC-030、FNC-032、SCR-001、SCR-006、SCR-014、SCR-018、SCR-019、IF-001、FR-005、FR-052、FR-055、FR-058、FR-059、FR-060、BRL-013、BRL-015、ADR-008、ASM-049、ASM-050、ASM-110、仮置き I-06、I-21、S-28、S-40 ／ → [M-020](M-020_platform.md)、M-019、M-001

## 1. 概要
IF-001 の疑似コンソール（ConPTY）・プロセス起動・ジョブオブジェクトを実装する（`Pty`・`PtyControl` トレイト）。出力の読み取り・入力の書き込みのスレッドは M-019 が持ち、このモジュールは `Read`／`Write` を実装したパイプの端と、サイズ変更・実行中判定・終了の操作を提供する。
- 単位 #12 の注記（specs/013-integrated-terminal、A-021、A-022、A-028、R-01、R-18）：`Win32Pty`（`crates/platform-win32/src/pty.rs`・`job.rs`）。スレッドは制御（`ulide-pty-ctl`）と読み取り（`ulide-pty-read`）の 2 本で、スタックは各 64 KiB。起動は `STARTF_USESTDHANDLES` と空の標準ハンドル（A-028）、シェルは Job に入れる（ウィンドウに 1 つの外側のジョブ `KILL_ON_JOB_CLOSE` と、セッションごとの内側のジョブ：単位 #19、§4.6）。閉じるときは `ClosePseudoConsole` の後 3 秒待ち、残れば `TerminateJobObject`。書き込みが詰まっているときは `CancelSynchronousIo` で外す。大きさの変更は 50 ms でまとめる。`cmd.exe` は `GetSystemDirectoryW` で探す（windows crate の `Win32_System_SystemInformation`）。ウィンドウを閉じたときの待ちは `AppHandler::shutdown_terminal` ではなく、`main` のメッセージループの後の `Win32Pty::wait_all(3_500)`（単位 #19 で `wait_active` から改めた：§4.7）。測定用に `fail_next_spawn`（`WM_APP + 0x55`、`ULIDE_PERF_READY` のときだけ）。`CreateProcessW` はこのファイルだけに許す（`crates/app/tests/no_exec.rs` の例外）。

- 単位 #19 の注記（specs/019-terminal-tabs、R-01〜R-03）：複数のターミナルを開くので、ジョブを 2 段にした。外側（`Job::kill_on_close()`）はウィンドウに 1 つで全セッションのシェルと子孫を入れ、IDE が異常終了したときの保証を担う。内側（`Job::plain()`）はセッションごとに 1 つで制限はなく、プロセスの数・名前の取得・強制終了はこちらだけを対象にする。そのため、何も実行していないターミナルは複数あっても「実行中」にならず、1 つの強制終了でほかのターミナルは終わらない。`Win32Pty` は生きているセッションを `Weak` で持ち、`wait_active` を `wait_all` にした。

## 2. パッケージ/配置
- **Package**：`ulide-platform-win32`
- **File**：`crates/platform-win32/src/pty.rs`、`job.rs`、`launcher.rs`（新しいターミナルウィンドウの起動：単位 #20、§4.8）

## 3. 依存関係 (Dependencies)
- `windows`（`Win32_System_Console`、`Win32_System_Threading`、`Win32_System_JobObjects`、`Win32_System_Pipes`、`Win32_Storage_FileSystem`、`Win32_System_Diagnostics_ToolHelp`（子プロセス名））
- M-028（ホームフォルダ：`Paths::home_dir`）

## 4. 公開メソッド/関数定義
### 4.1 `resolve_shell`
#### 概要
設定のシェル名をフルパスへ解決する（I-06、IF-001 §3.1）。
#### 引数・返り値
| 引数名 | 型 | 必須 | 説明 |
| -- | -- | -- | -- |
| shell | `&str` | 〇 | TBL-001 `terminal.shell`（前後の空白は除去済み） |

| 型 | 説明 |
| -- | -- |
| `Result<PathBuf, PlatformError>` | 見つからなければ `Spawn`（code=`ERROR_FILE_NOT_FOUND`） |
#### 処理フロー
1. 絶対パス（`X:\`、`\\`）ならそのまま存在を確認。
2. それ以外は `GetSystemDirectoryW` → `PATH` の絶対パスの要素の順に `<要素>\<shell>` を探す。拡張子が無ければ `.exe` を補う。相対・空の要素は飛ばす。

### 4.2 `spawn(&PtySpec) -> Result<PtyParts, PlatformError>`
#### 処理フロー（IF-001 §3.1 の手順 1〜6）
1. `resolve_shell`。
2. `CreatePipe` ×2（`SECURITY_ATTRIBUTES` なし＝継承しない）。
3. `CreatePseudoConsole(COORD{max(cols,20), max(rows,2)}, 入力の読み側, 出力の書き側, 0)`（S-28）。
4. `InitializeProcThreadAttributeList` → `UpdateProcThreadAttribute(PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, hpc)`。
5. `CreateProcessW(フルパス, "\"フルパス\"", bInheritHandles=FALSE, EXTENDED_STARTUPINFO_PRESENT | CREATE_SUSPENDED | CREATE_UNICODE_ENVIRONMENT, NULL, cwd)`。
6. 外側のウィンドウのジョブ、続けて内側のセッションのジョブ（§4.6）へ `AssignProcessToJobObject` → `ResumeThread` → スレッドハンドルを閉じる（シェルが子プロセスを作る前に、両方へ入れる）。
7. 疑似コンソール側のパイプの端を閉じ、IDE 側の端を `PipeReader`／`PipeWriter`（`ReadFile`／`WriteFile`）として返す。
8. 途中で失敗したら作ったハンドルをすべて閉じ（ガード型）、`CreateProcessW` の失敗は `Spawn`、それ以外は `Internal`（IF-001 §4）。

### 4.3 `resize(cols, rows)`
- `ResizePseudoConsole(hpc, COORD{max(cols,20), max(rows,2)})`。呼び出しの間引き（50 ms）は M-019／M-032 が行う。

### 4.4 `process_count()` ／ `child_names(max)`
- そのセッションの内側のジョブに対する `QueryInformationJobObject(JobObjectBasicProcessIdList)`（バッファは 64 件分、足りなければ広げて再取得）の件数。2 以上で「コマンド実行中」（BRL-015 1）。ほかのセッションのプロセスは含まれない。
- `child_names`：同じ一覧のうちシェル以外の PID について `OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION)` → `QueryFullProcessImageNameW` のファイル名部分を最大 `max` 件（S-40）。取れないものは飛ばす。

### 4.5 `close(wait_ms) -> CloseResult`
#### 概要
シェルと子孫の終了（IF-001 §3.4）。ワーカースレッドから呼ぶ（UI スレッドから呼ばない）。
#### 処理フロー
1. `ClosePseudoConsole(hpc)`（出力が読み切られるまで戻らない場合があるため、M-019 の読み取りスレッドは EOF まで読み続けている前提）。
2. シェルのプロセスハンドルを `WaitForSingleObject(wait_ms)`（3,000 ms：BRL-015 2）。
3. 時間切れなら、内側のジョブに `TerminateJobObject(job, 1)` をして子孫を含めて終了させ、`ForceKilled` を返す（IF-001 §3.4）。内側のジョブはセッションごとなので、ほかのターミナルには影響しない（ASM-110：1 ウィンドウに複数）。
   - 利用者が閉じた場合と IDE の終了（`drain`）だけ、シェルが 3 秒以内に終わった後も、同じ期限の中で内側のジョブが空になるのを 50 ms ごとに数えて待つ（閉じている間だけ。アイドル時のポーリングではない）。残っていれば `TerminateJobObject` して `ForceKilled` にする（単位 #19、R-02）。数えられないときは、期限まで空でないものとして扱う。シェルが自分で終了した場合（`exit`）は、残った子に触れない。
4. `GetExitCodeProcess` を保持し、ハンドル（プロセス・パイプ）を閉じる。

### 4.6 ジョブ（`Job`：外側のウィンドウと内側のセッション）
- `Job`（旧 `WindowJob`）は 2 通りに作る。外側は `Job::kill_on_close()`：最初の `spawn` で `CreateJobObjectW(NULL, NULL)` → `SetInformationJobObject(JobObjectExtendedLimitInformation, LimitFlags=JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE)` で作り、プロセスが終わるまで保持する（IF-001 §3.1 の手順 4）。内側は `Job::plain()`：セッションごとに `CreateJobObjectW` だけで作る（制限なし。ハンドルを閉じても中のプロセスは終わらない）。
- 入れ子のジョブ（Windows 8 以降。対象の Windows 11 で使える）。`CREATE_SUSPENDED` で作ったシェルを外側 → 内側の順に `AssignProcessToJobObject` で入れてから `ResumeThread` する。
- IDE が異常終了した場合は、外側のハンドルが閉じられた時点で OS が全ターミナルの残りを終了する（ADR-008、NFR-018）。

### 4.7 `wait_all(ms) -> bool`
- IDE の終了のとき（M-001）、全セッションに `close` を出した後で呼ぶ。生きているセッションの `done` を、1 つの期限（合計で最大 `ms`）の中で順に待つ。無ければすぐ `true`。片付けは各セッションの制御スレッドで並行して進むので、全体の時間は最も遅い 1 つ分で、ターミナルの数に比例して延びない。時間切れでも、外側のジョブが残りを終わらせる。
- `start` のたびに、消えたセッションの `Weak` を一覧から除く（終わったセッションのメモリを持ち続けない）。

### 4.8 `Win32Launcher`（新しいターミナルウィンドウの起動：単位 #20）
#### 概要
`WindowLauncher`（M-020）の Win32 実装（`launcher.rs`）。利用者が「新しいターミナルウィンドウ」を操作したときに、動いている製品自身を `--terminal-window "<作業フォルダ>"` つきで別のプロセスとして起動する（BRL-017・ASM-031 の例外：PO 承認 2026-12-08。specs/020 R-02・R-03、contracts/launch.md §2）。製品が `CreateProcessW` を呼ぶのは、ここと `pty.rs` だけ（`crates/app/tests/no_exec.rs` が許す数を固定する。実行ファイルを引数で受け取る口は作らない）。
#### 処理フロー
1. `open_terminal_window(cwd, done)`：`GetModuleFileNameW(None)` で自分の実行ファイルの絶対パスを得る（バッファは 512 文字から、足りなければ倍にして 65,536 文字まで）。得られなければ `done(Err(Spawn, OS のコード))`。
2. 小さなスレッド `ulide-launch`（スタック 64 KiB）を 1 つ作り、UI スレッドでは待たない。作れなければ `done(Err)`。
3. スレッドで `CreateProcessW` を呼ぶ。`lpApplicationName` は手順 1 の絶対パスだけ（検索パスを使わないので、ワークスペースの中の同名の実行ファイルを実行しない：BRL-017）。コマンドラインは UTF-16 のまま `"<exe>" --terminal-window "<フォルダ>"`。フォルダの末尾の連続する `\` は閉じの `"` を打ち消すので 2 倍にする（`C:\`、`\server\share` も往復する）。フォルダが空なら引数ごと省く。受け側は `args_os` で読む（日本語・空白・不正なサロゲートも保つ：M-001）。
4. `bInheritHandles = false`、標準ハンドルなし、`CREATE_UNICODE_ENVIRONMENT`。環境変数と現在のフォルダは引き継ぐ（作業フォルダは引数で渡す。現在のフォルダで渡すと、そのプロセスがフォルダをつかみ続けて名前の変更・削除を妨げる）。プロセス・スレッドのハンドルはすぐ閉じる。ジョブには入れない（開いた後のつながりを残さない：IDE のジョブに入っているのはシェルだけ）。
5. 結果を `done` へ 1 回だけ渡してスレッドを終える（終わればスレッドもメモリも残らない）。失敗は `PlatformError { kind: Spawn, code }`（フォルダは載せない）で、app が E-302（M-036）にする。
- 制限：IDE 自体がジョブの中にある場合（例：IDE のターミナルから別の IDE を起動した）は、専用ウィンドウも同じジョブに入り、外側の IDE の終了で終わる。ターミナルから起動したプログラムの今の扱いと同じ。
- 単体試験：LA01〜LA04（絶対パスだけを使う、継承しない、失敗で `done(Err)` が 1 回、UI スレッドで待たず終了後にスレッドが残らない）、ST02（空白・日本語・`&`・`%`・末尾の `\`・`C:\`・`\server\share`・不正なサロゲートが、OS の分解（`CommandLineToArgvW`）を通して元に戻る）。

## 5. 内部構造 (Struct/Member)
```rust
pub struct Win32Pty {
    job: Arc<OnceLock<Job>>,              // 外側（ウィンドウ）。KILL_ON_JOB_CLOSE。最初の起動で作る
    sessions: Mutex<Vec<Weak<Shared>>>,   // 生きているセッション（wait_all 用）
}

pub struct Job { handle: OwnedHandle }    // Job::kill_on_close()（外側）／Job::plain()（内側）

pub struct Win32PtyControl {
    hpc: Option<HPCON>,            // close で None
    process: OwnedHandle,
    shell_pid: u32,
    job: HANDLE,                   // 内側のセッションのジョブ（外側は Win32Pty が所有）
    exit_code: Option<u32>,
}

pub struct PipeReader(OwnedHandle);   // impl std::io::Read（ERROR_BROKEN_PIPE → Ok(0)＝EOF）
pub struct PipeWriter(OwnedHandle);   // impl std::io::Write

pub enum CloseResult { Exited(u32), ForceKilled }
```

## 6. エラーハンドリング
- 起動失敗：`Spawn`（E-301）／`Internal`（E-301 の原因文は Internal 用）。ハンドルは解放する。
- `ReadFile` の `ERROR_BROKEN_PIPE`(109) は EOF として `Ok(0)`。`WriteFile` の `ERROR_BROKEN_PIPE`・`ERROR_NO_DATA`(232) は `Io` を返し、M-019 は表示しない（IF-001 §4）。
- `TerminateJobObject` の失敗はエラーログに WARN を記録し、残りは IDE の終了時のジョブのハンドルの解放（`KILL_ON_JOB_CLOSE`）に任せる。

## 改訂履歴
| バージョン | 日付 | 変更内容 | 承認者 |
| -- | -- | -- | -- |
| 1.1 | 2026-12-03 | 単位 #12：スレッド 2 本・Job・閉じる手順・`wait_active`・測定の入口（A-021・A-022・A-028） | — |
| 1.2 | 2026-12-07 | 単位 #19（specs/019-terminal-tabs）：ジョブを外側（ウィンドウ）と内側（セッション）の 2 段に、閉じるときは残った子も終わらせる、`wait_active` を `wait_all` に（§4.4〜§4.7） | — |
| 1.3 | 2026-12-08 | 単位 #20（specs/020-terminal-window）：`Win32Launcher`（`launcher.rs`、§4.8）を足す。製品が自分自身を別プロセスとして起動する唯一の経路（BRL-017・ASM-031 の改訂） | PO（2026-12-08、specs/020 の承認） |
