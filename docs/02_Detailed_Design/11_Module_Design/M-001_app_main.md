# M-001 app_main

← FNC-001、FNC-003、FNC-004、FNC-005、FNC-007、FNC-008、FR-001、FR-003〜005、FR-069、NFR-001、NFR-011、BRL-006、BRL-015、ADR-001、ADR-005、ADR-015、ASM-106、ASM-108、SCR-001、SCR-007、SCR-019、IF-008 ／ → [M-002 controller](M-002_controller.md)、[M-021 win32_window](M-021_win32_window.md)、[M-013 settings](M-013_settings.md)、[M-014 recovery](M-014_recovery.md)、[M-015 errlog](M-015_errlog.md)、[M-016 close_flow](M-016_close_flow.md)

## 1. 概要
実行ファイル `ulide.exe` のエントリポイント。起動時に OS の安全設定・設定の読み込み・ウィンドウと描画の初期化・初回描画までを 03 §6.2 の起動予算の順で行い、編集可能状態（NFR-001 の終点）に入った後で退避フォルダの走査を依頼する（ASM-108）。終了時は M-016 の手順が完了した後に資源を解放してプロセスを終える。`platform-win32` の実装を `platform` のトレイトとして `ui`・`core` へ注入するのもここだけ（ADR-001）。

## 2. パッケージ/配置
- **Package**：`ulide-app`（bin、実行ファイル名 `ulide.exe`：仮置き M-01）
- **File**：`crates/app/src/main.rs`
- **リンカ設定**：`build.rs` でマニフェスト（`asInvoker`、PerMonitorV2、comctl32 v6、`activeCodePage=UTF-8`）とバージョン情報を埋め込む。`/SUBSYSTEM:WINDOWS`、`/DELAYLOAD:shell32.dll;ole32.dll;comdlg32.dll;propsys.dll`（03 §6.2）。
- 調査項目の修正の注記（2026-12-04、PWS の増加）：マニフェストに `heapType=SegmentHeap` を加え、既定のヒープをセグメントヒープにする。従来のヒープは使用中の量が一定でも確保済みの量が操作の繰り返しで増え続け（1 周あたり約 11 KB）、長時間試験 L1（NFR-012：比 ≤ 1.10）を超えた。`HeapCompact` では戻らない。
- 実装の注記（単位 #3）：遅延ロードに `comctl32.dll`・`bcrypt.dll` を加える。`/DELAYLOAD` は `windows` crate の raw-dylib でも効いたため、A-014 の手動解決は不要（R-09）。

## 3. 依存関係 (Dependencies)
- `ulide_platform_win32::Win32Platform`：OS 実装一式の生成（M-021〜M-028）
- `ulide_core::settings`（M-013）：設定の読み込み・検証
- `ulide_core::recovery`（M-014）：自インスタンスの退避フォルダとロックの作成、異常終了の走査
- `ulide_core::errlog`（M-015）：パニックフックからの記録
- `controller::Controller`（M-002）：コマンド配送と AppState
- `ulide_ui::shell::Shell`（M-029）：画面の構成

## 4. 公開メソッド/関数定義
### 4.1 main
#### 概要
プロセスの起動から終了までを行う。

#### 引数 (Arguments)
なし。環境変数 `ULIDE_PERF_READY` があるときだけ、測定用の `ULIDE_PERF_WORKSPACE`／`ULIDE_PERF_OPEN`（仮置き M-54）も読む（`ULIDE_PERF_RENDER` は v1.1 で廃止：M-55）（無ければ読まない）。コマンドライン引数は、先頭が `--terminal-window` のときだけ `startup::parse` で解釈する（単位 #20、§4.1 の注記）。それ以外は MVP のとおり解釈しない（仮置き M-14: 01 に起動引数でファイルを開く要件が無い。引数があっても無視する）。

#### 返り値 (Return Values)
| 型 | 説明 |
| -- | -- |
| `()` | 終了コード 0（正常）。初期化失敗時は `std::process::exit(1)` |

#### 処理フロー/ロジック
| 順 | 処理 | 予算（03 §6.2） |
| -- | -- | -- |
| 1 | `SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32)`（仮置き I-01）。パニックフックの登録（§4.3） | プロセス生成〜main 25 ms に含む |
| 2 | `Win32Platform::new()`：パス解決（データ領域）だけを行う。COM・ワーカーは初期化しない（仮置き I-04、M-03） | 〃 |
| 3 | `settings::load(&fs, &paths)`（M-013）。結果の警告（W-001／W-002）は保持して手順 7 で表示 | 3 ms |
| 4 | `instance_id` の生成（00_Data_Common §3.4）、`recovery::Instance::create`（自フォルダと `lock`）。失敗時は退避を無効にして W-101 を保持（TBL-002 §4） | 3 ms に含む |
| 5 | `Win32Platform::create_main_window(&settings)`：ウィンドウクラス登録・生成（M-021） | 10 ms |
| 6 | 描画の初期化（DirectWrite と画面 1 枚分のメモリ DC、既定フォント 1 書体：M-022）、テーマ決定（M-035、I-16） | 5 ms |
| 7 | `Controller::new` → `Shell::new` → 「無題-1」タブ（仮置き S-04）→ 1 枚目をメモリ DC に描画 → `ShowWindow`（アクティブ化）→ `BitBlt`（M-021 §4.2、仮置き M-38）。`ULIDE_PERF_READY` のイベントは M-021 §4.2 が最初の `WM_PAINT` の直後に立てる（仮置き M-06。本モジュールでは扱わない）。測定用の変数があれば、続けてフォルダ・ファイルを開く命令を `controller.post` する（`OpenFrom::Perf`、M-54）。保持していた W-101／W-001／W-002 をステータスバーへ | 1 枚目の描画 10 ms ＋ 表示・アクティブ化 35 ms |
| 8 | `controller.post(Command::RecoveryScan)`：ワーカーで他インスタンスのフォルダを走査（ASM-108。起動予算の外） | — |
| 9 | `window.run_message_loop()`（M-021）。`WM_QUIT` まで戻らない | — |
| 10 | 終了処理（§4.2） | — |

- 単位 #11 の注記（specs/011-recovery-errlog、R-03、R-04、A-002、A-003、A-008）：手順 4 の `instance_id` の生成・自フォルダ `recovery\<instance_id>\`・`lock` の作成は起動時には行わず、**最初の退避**（ワーカーの `Store::ensure_dir`）で作る。一度も編集しない起動ではデータ領域に何も書かず、手順 4 の予算（3 ms）も使わない。W-101 は起動時ではなく最初の退避の機会（作れなかったとき）に出し、以後も次の退避の機会に作り直す。手順 8 は最初の描画の後（`fire_perf_open` と同じ位置）に `<データ領域>\recovery` の有無を `stat` で 1 回だけ調べ、**あるときだけ** `Job::Recovery`（走査）を `Lane::Io` に出す（無ければワーカーのスレッドも作らない）。

- 単位 #20 の注記（specs/020-terminal-window、R-01・R-06・R-10、data-model §1）：手順 1 の直後に引数を 1 回だけ読む（`startup::parse(args_os().skip(1))`、純関数）。`--terminal-window <絶対パス>` なら `StartMode::TerminalWindow { cwd }`（フォルダが無い・相対パス・空は `cwd` が空＝ホーム）、それ以外は `Ide`。2 つ目より後の引数は見ない。`TerminalWindow` のときは、手順 5 を `Win32Window::create_terminal_window`（M-021）にし、手順 7 の `AppHandler` を `with_terminal_window(cwd)`（エディタのタブは空、`Shell::new_terminal_only`）にする。測定用の入口（`ULIDE_PERF_OPEN`・`ULIDE_PERF_WORKSPACE`）は読まず、ファイルの監視も作らない。「無題-1」は作らず、最初のターミナルは最初の `resized`（初回描画の前）で起動する（M-002）。手順 8（`RecoveryScan`）は呼ばない（退避に触れない）。どちらの起動でも `Win32Launcher`（M-026）を `AppHandler::with_launcher` で渡す（新しいターミナルウィンドウの起動口）。終了処理（§4.2）は同じで、専用ウィンドウが閉じたあと、シェルを `wait_all(3_500)` で待ってから終了する。

### 4.2 shutdown（内部関数）
#### 概要
M-016 の終了手順で「終了可」となり `PostQuitMessage` された後の後片付け。

#### 処理フロー/ロジック
1. ターミナルが実行中なら M-019 の `close`（3 秒で強制終了、BRL-015）の完了を待つ（ウィンドウは非表示のまま：仮置き S-41）。
2. 監視スレッド（M-027）・ワーカー（M-003）に終了を伝え、最大 1 秒待つ（仮置き M-15: 保存はすでに完了しているため、残る処理は列挙等の捨ててよいものだけ。終了を遅らせない）。
3. `recovery::Instance::remove`：`lock` を閉じて自フォルダを削除（TBL-002 §4 正常終了）。
4. ログワーカーの書き込み待ちを最大 200 ms（TBL-004 のミューテックス待ちと同じ上限）。
5. M-026 の外側のジョブ（`Job`）は、プロセス終了でハンドルが閉じられ、残った子プロセスを OS が終了する（ADR-008）。ターミナルの終了待ちは、`main` のループの後の `Win32Pty::wait_all(3_500)`（全ターミナルを 1 つの期限で待つ：単位 #19）。

- 単位 #11 の注記（specs/011-recovery-errlog、R-10、A-005）：手順 3 は `Instance::remove` ではなく、手順 2 の前に出す `Job::Recovery(Finish { keep })`（`keep` ＝未保存のタブがある）で行う（手順 2 の最大 1 秒の待ちの中で終わる）。`keep=false` はロックを閉じて自フォルダを削除し、`recovery\` が空なら `recovery\` も削除する。`keep=true`（単位 #14 の確認が入る前に未保存のまま閉じられた場合）はまだ退避していない未保存のタブを先に退避してからロックだけを閉じ、フォルダとエントリは残す（次の起動の復元確認の対象）。

### 4.3 panic_hook（内部関数）
#### 概要
UI スレッドのパニックを記録して終了する（00_Module_Common §1.3）。

#### 処理フロー/ロジック
1. `std::panic::set_hook` で登録。スレッド名がワーカー等の場合は何もしない（各スレッドの `catch_unwind` が処理する）。
2. UI スレッドの場合：`errlog::write_sync(Level::Error, "app", "panic", 位置, バックトレース)`（M-015。ログワーカーを経由せず同期で書く）。
3. `std::process::abort()`。退避フォルダは残るため、次回起動時に SCR-007 で復元できる（NFR-011）。

- 単位 #11 の注記（specs/011-recovery-errlog、R-15、A-009、A-026）：フックは `main` の最初（ウィンドウの作成の前）に登録する。手順 1 は「ログ専用スレッド（`ulide-errlog`）自身なら何もしない」（再帰の防止）とし、ワーカーのパニックも**記録だけ**する（記録は `record` で非同期。`catch_unwind` による `Internal`（E-901）への変換は M-003 のまま）。手順 2 の記録は `module=panic`、`event=ui_panic`／`worker_panic`、`kind=Internal`、`detail=Text("thread=<固定のスレッド名>")`、バックトレースは `ulide_platform_win32::capture_frames(skip=2, max=64)`（`RtlCaptureStackBackTrace`＋`GetModuleHandleExW`＋`GetModuleFileNameW` のファイル名だけ）で得た `<モジュール名>+0x<オフセット>` の列。**パニックの文言・場所（ファイル名・行）は書かない**（文言には切り出した対象の文字列＝ファイルの内容が入りうる：FR-009）。UI スレッドは `ErrLog::write_sync`（ログ専用スレッドを経由せず、重複抑止も通さず同期に書く）、それ以外は `record`。既定のフック（標準エラーへの出力）は呼ばない。

## 5. 内部構造 (Struct/Member)
```rust
/// 起動時に保持し、初回描画後にステータスバーへ出す警告
struct StartupNotices {
    settings: Vec<MessageId>,      // W-001 / W-002（項目名つき）
    recovery_disabled: bool,       // W-101
}

const PERF_READY_ENV: &str = "ULIDE_PERF_READY";   // 仮置き M-06

// startup.rs（単位 #20）：引数だけで決まる純関数
enum StartMode { Ide, TerminalWindow { cwd: PathBuf } }
fn parse(args: impl Iterator<Item = OsString>) -> StartMode;
```

## 6. エラーハンドリング
- ウィンドウ・描画デバイス・DirectWrite を作れない：`MessageBoxW` で E-901 の文言を示して終了コード 1（仮置き I-23）。エラーログに ERROR で記録。
- 設定の読み込み失敗：起動を止めない（BRL-016 C1〜C3、W-001／W-002）。
- 退避フォルダを作れない：起動を止めない（W-101）。単位 #11 の注記：作れるかどうかは最初の退避のときに分かる（A-002、A-008）。
- `ULIDE_PERF_READY` のイベントを開けない：無視する（測定側が待ち時間切れで判定不能にする：M-037）。

## 改訂履歴
| バージョン | 日付 | 変更内容 | 承認者 |
| -- | -- | -- | -- |
| 1.1 | 2026-11-28 | 単位 #3（003-file-open-save）の実装に合わせて注記（遅延ロードに comctl32.dll・bcrypt.dll を追加 R-09） | — |
| 1.2 | 2026-12-03 | 単位 #11（specs/011-recovery-errlog）の実装に合わせて注記（§4.1：退避フォルダ・ロックは最初の退避で作る・走査は `recovery\` があるときだけ A-002・A-003、§4.2：終了は `Finish { keep }` A-005、§4.3：パニックフックの記録の内容 A-009・A-026） | — |
| 1.3 | 2026-12-07 | 単位 #19（specs/019-terminal-tabs）：§4.2 手順 5 を、外側のジョブと `wait_all` に合わせて改める | — |
| 1.4 | 2026-12-08 | 単位 #20（specs/020-terminal-window）：引数 `--terminal-window` の解釈（`startup::parse`）とターミナル専用のウィンドウの起動の分岐を足す（§4.1 の注記、§5）。M-14 は専用の引数だけ例外 | PO（2026-12-08、specs/020 の承認） |
