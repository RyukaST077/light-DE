# M-001 app_main

← FNC-001、FNC-003、FNC-004、FNC-005、FNC-007、FNC-008、FR-001、FR-003〜005、FR-069、NFR-001、NFR-011、BRL-006、BRL-015、ADR-001、ADR-005、ADR-015、ASM-106、ASM-108、SCR-001、SCR-007、IF-008 ／ → [M-002 controller](M-002_controller.md)、[M-021 win32_window](M-021_win32_window.md)、[M-013 settings](M-013_settings.md)、[M-014 recovery](M-014_recovery.md)、[M-015 errlog](M-015_errlog.md)、[M-016 close_flow](M-016_close_flow.md)

## 1. 概要
実行ファイル `ulide.exe` のエントリポイント。起動時に OS の安全設定・設定の読み込み・ウィンドウと描画の初期化・初回描画までを 03 §6.2 の起動予算の順で行い、編集可能状態（NFR-001 の終点）に入った後で退避フォルダの走査を依頼する（ASM-108）。終了時は M-016 の手順が完了した後に資源を解放してプロセスを終える。`platform-win32` の実装を `platform` のトレイトとして `ui`・`core` へ注入するのもここだけ（ADR-001）。

## 2. パッケージ/配置
- **Package**：`ulide-app`（bin、実行ファイル名 `ulide.exe`：仮置き M-01）
- **File**：`crates/app/src/main.rs`
- **リンカ設定**：`build.rs` でマニフェスト（`asInvoker`、PerMonitorV2、comctl32 v6、`activeCodePage=UTF-8`）とバージョン情報を埋め込む。`/SUBSYSTEM:WINDOWS`、`/DELAYLOAD:shell32.dll;ole32.dll;comdlg32.dll;propsys.dll`（03 §6.2）。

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
なし。環境変数 `ULIDE_PERF_READY` があるときだけ、測定用の `ULIDE_PERF_WORKSPACE`／`ULIDE_PERF_OPEN`（仮置き M-54）も読む（`ULIDE_PERF_RENDER` は v1.1 で廃止：M-55）（無ければ読まない）。コマンドライン引数は MVP では解釈しない（仮置き M-14: 01 に起動引数でファイルを開く要件が無い。引数があっても無視する）。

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

### 4.2 shutdown（内部関数）
#### 概要
M-016 の終了手順で「終了可」となり `PostQuitMessage` された後の後片付け。

#### 処理フロー/ロジック
1. ターミナルが実行中なら M-019 の `close`（3 秒で強制終了、BRL-015）の完了を待つ（ウィンドウは非表示のまま：仮置き S-41）。
2. 監視スレッド（M-027）・ワーカー（M-003）に終了を伝え、最大 1 秒待つ（仮置き M-15: 保存はすでに完了しているため、残る処理は列挙等の捨ててよいものだけ。終了を遅らせない）。
3. `recovery::Instance::remove`：`lock` を閉じて自フォルダを削除（TBL-002 §4 正常終了）。
4. ログワーカーの書き込み待ちを最大 200 ms（TBL-004 のミューテックス待ちと同じ上限）。
5. M-026 の `WindowJob::terminate_all()` を呼んでからプロセス終了。呼べなかった場合も、ジョブオブジェクトのハンドルはプロセス終了で閉じられ、残った子プロセスを OS が終了する（ADR-008）。

### 4.3 panic_hook（内部関数）
#### 概要
UI スレッドのパニックを記録して終了する（00_Module_Common §1.3）。

#### 処理フロー/ロジック
1. `std::panic::set_hook` で登録。スレッド名がワーカー等の場合は何もしない（各スレッドの `catch_unwind` が処理する）。
2. UI スレッドの場合：`errlog::write_sync(Level::Error, "app", "panic", 位置, バックトレース)`（M-015。ログワーカーを経由せず同期で書く）。
3. `std::process::abort()`。退避フォルダは残るため、次回起動時に SCR-007 で復元できる（NFR-011）。

## 5. 内部構造 (Struct/Member)
```rust
/// 起動時に保持し、初回描画後にステータスバーへ出す警告
struct StartupNotices {
    settings: Vec<MessageId>,      // W-001 / W-002（項目名つき）
    recovery_disabled: bool,       // W-101
}

const PERF_READY_ENV: &str = "ULIDE_PERF_READY";   // 仮置き M-06
```

## 6. エラーハンドリング
- ウィンドウ・描画デバイス・DirectWrite を作れない：`MessageBoxW` で E-901 の文言を示して終了コード 1（仮置き I-23）。エラーログに ERROR で記録。
- 設定の読み込み失敗：起動を止めない（BRL-016 C1〜C3、W-001／W-002）。
- 退避フォルダを作れない：起動を止めない（W-101）。
- `ULIDE_PERF_READY` のイベントを開けない：無視する（測定側が待ち時間切れで判定不能にする：M-037）。
