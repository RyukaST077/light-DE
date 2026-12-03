# M-026 win32_pty

← FNC-004、FNC-029、FNC-030、FNC-032、SCR-001、SCR-006、SCR-014、SCR-018、IF-001、FR-005、FR-052、FR-055、FR-058、FR-059、FR-060、BRL-013、BRL-015、ADR-008、ASM-049、ASM-050、ASM-110、仮置き I-06、I-21、S-28、S-40 ／ → [M-020](M-020_platform.md)、M-019、M-001

## 1. 概要
IF-001 の疑似コンソール（ConPTY）・プロセス起動・ジョブオブジェクトを実装する（`Pty`・`PtyControl` トレイト）。出力の読み取り・入力の書き込みのスレッドは M-019 が持ち、このモジュールは `Read`／`Write` を実装したパイプの端と、サイズ変更・実行中判定・終了の操作を提供する。
- 単位 #12 の注記（specs/013-integrated-terminal、A-021、A-022、A-028、R-01、R-18）：`Win32Pty`（`crates/platform-win32/src/pty.rs`・`job.rs`）。スレッドは制御（`ulide-pty-ctl`）と読み取り（`ulide-pty-read`）の 2 本で、スタックは各 64 KiB。起動は `STARTF_USESTDHANDLES` と空の標準ハンドル（A-028）、シェルは Job（`KILL_ON_JOB_CLOSE`）に入れる。閉じるときは `ClosePseudoConsole` の後 3 秒待ち、残れば `TerminateJobObject`。書き込みが詰まっているときは `CancelSynchronousIo` で外す。大きさの変更は 50 ms でまとめる。`cmd.exe` は `GetSystemDirectoryW` で探す（windows crate の `Win32_System_SystemInformation`）。ウィンドウを閉じたときの待ちは `AppHandler::shutdown_terminal` ではなく、`main` のメッセージループの後の `Win32Pty::wait_active(3_500)`。測定用に `fail_next_spawn`（`WM_APP + 0x55`、`ULIDE_PERF_READY` のときだけ）。`CreateProcessW` はこのファイルだけに許す（`crates/app/tests/no_exec.rs` の例外）。

## 2. パッケージ/配置
- **Package**：`ulide-platform-win32`
- **File**：`crates/platform-win32/src/pty.rs`、`job.rs`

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
6. ウィンドウのジョブ（§4.6）へ `AssignProcessToJobObject` → `ResumeThread` → スレッドハンドルを閉じる。
7. 疑似コンソール側のパイプの端を閉じ、IDE 側の端を `PipeReader`／`PipeWriter`（`ReadFile`／`WriteFile`）として返す。
8. 途中で失敗したら作ったハンドルをすべて閉じ（ガード型）、`CreateProcessW` の失敗は `Spawn`、それ以外は `Internal`（IF-001 §4）。

### 4.3 `resize(cols, rows)`
- `ResizePseudoConsole(hpc, COORD{max(cols,20), max(rows,2)})`。呼び出しの間引き（50 ms）は M-019／M-032 が行う。

### 4.4 `process_count()` ／ `child_names(max)`
- `QueryInformationJobObject(JobObjectBasicProcessIdList)`（バッファは 64 件分、足りなければ広げて再取得）の件数。2 以上で「コマンド実行中」（BRL-015 1）。
- `child_names`：同じ一覧のうちシェル以外の PID について `OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION)` → `QueryFullProcessImageNameW` のファイル名部分を最大 `max` 件（S-40）。取れないものは飛ばす。

### 4.5 `close(wait_ms) -> CloseResult`
#### 概要
シェルと子孫の終了（IF-001 §3.4）。ワーカースレッドから呼ぶ（UI スレッドから呼ばない）。
#### 処理フロー
1. `ClosePseudoConsole(hpc)`（出力が読み切られるまで戻らない場合があるため、M-019 の読み取りスレッドは EOF まで読み続けている前提）。
2. シェルのプロセスハンドルを `WaitForSingleObject(wait_ms)`（3,000 ms：BRL-015 2）。
3. 時間切れなら `TerminateJobObject(job, 1)` で子孫を含めて終了させ、`ForceKilled` を返す（IF-001 §3.4）。ターミナルは 1 ウィンドウに 1 つ（ASM-110）なので、ジョブ内のプロセスは常にこのセッションのもの。ジョブ自体は終了後も残り、次の `spawn` で再利用する。
4. `GetExitCodeProcess` を保持し、ハンドル（プロセス・パイプ）を閉じる。

### 4.6 ウィンドウのジョブ（`WindowJob`）
- 最初の `spawn` で `CreateJobObjectW(NULL, NULL)` → `SetInformationJobObject(JobObjectExtendedLimitInformation, LimitFlags=JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE)` で作り、プロセスが終わるまで保持する（IF-001 §3.1 の手順 4）。
- `terminate_all()`：IDE の終了時（M-001）に `TerminateJobObject(job, 1)`。IDE が異常終了した場合は、ハンドルが閉じられた時点で OS が残りを終了する（ADR-008）。

## 5. 内部構造 (Struct/Member)
```rust
pub struct Win32Pty { job: OnceCell<WindowJob> }

pub struct WindowJob { handle: OwnedHandle }

pub struct Win32PtyControl {
    hpc: Option<HPCON>,            // close で None
    process: OwnedHandle,
    shell_pid: u32,
    job: HANDLE,                   // WindowJob の借用（所有は Win32Pty）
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
