# 外部インターフェース設計共通

## 0. ドキュメント情報
| 項目 | 内容 |
| -- | -- |
| システム名 | 超軽量 Rust IDE（仮称：Ultra Lightweight IDE） |
| 対象範囲 | 外部インターフェース（IF-001〜009） |
| バージョン | 1.1 |
| 作成日 | 2026-11-27 |
| 作成者 | Claude（ドラフト） |
| 承認者 | PO |
| 上位設計 | ← [05 §5A](../../01_Project_Design/05_Feature_List.md)、← [04 §6](../../01_Project_Design/04_Basic_Design.md)、← 03 ADR-002〜005、ADR-008〜010、ADR-013、ADR-016、03 §12.5、RSK-101 |

### 0.1 Web 向けテンプレートからの読み替え
本製品の外部 IF は、ネットワーク上のシステムではなく OS の API（IF-001〜005、IF-007〜009）と開発用リポジトリ（IF-006）である（IDE 自身は外部通信をしない：NFR-013、NFR-014）。

| テンプレートの項目 | 本書での扱い |
| -- | -- |
| 接続先システム・Endpoint | 呼び出す OS 部品・DLL・API 名 |
| Method / Protocol | 呼び出し方式（同期呼び出し、ウィンドウメッセージ、オーバーラップ I/O、COM） |
| 認証情報 | 実行時の権限（OS ユーザーの権限で動き、昇格しない：`asInvoker`）。IF-006 のみ CI のトークン |
| リクエスト・レスポンス | 引数・戻り値・通知の内容 |
| HTTP ステータス・エラーコード | Win32 エラーコード・`HRESULT` と、IDE のエラー種別（kind：TBL-004 §2.1）への変換（§2.3） |
| タイムアウト・リトライ | API ごとの待ち時間・再試行（§2.2） |

## 1. インターフェース一覧
| IF ID | 連携先 | 名称 | 方式 | プロトコル（API） | 方向 | 頻度 | 実装場所（→ 11_Module_Design） |
| -- | -- | -- | -- | -- | -- | -- | -- |
| [IF-001](IF-001_シェル連携.md) | シェル（既定 `cmd.exe`）と子プロセス | シェル連携 | 疑似コンソール、パイプ、ジョブオブジェクト | ConPTY（`CreatePseudoConsole` 等）、`CreateProcessW`、Job Object | 双方向 | ターミナルを開く〜閉じる | platform-win32::pty |
| [IF-002](IF-002_ファイル変更通知.md) | OS（ファイルシステム） | ファイル変更通知 | オーバーラップ I/O ＋ I/O 完了ポート | `ReadDirectoryChangesW` | OS → IDE | 常時（ワークスペースと開いているファイル） | platform-win32::fswatch |
| [IF-003](IF-003_クリップボード.md) | OS（クリップボード） | クリップボード | 同期呼び出し | `OpenClipboard`、`GetClipboardData`／`SetClipboardData`（`CF_UNICODETEXT`） | 双方向 | コピー・貼り付けの都度 | platform-win32::clipboard |
| [IF-004](IF-004_ゴミ箱.md) | OS（シェル） | ゴミ箱 | COM（STA のワーカースレッド） | `IFileOperation`、`IFileOperationProgressSink`、`SHQueryRecycleBinW` | IDE → OS | 削除の都度 | platform-win32::fsops |
| [IF-005](IF-005_IME.md) | OS（IME） | IME | ウィンドウメッセージ | IMM32（`WM_IME_*`、`ImmGetCompositionStringW` 等） | OS ⇄ IDE | 文字入力の都度 | platform-win32::ime |
| [IF-006](IF-006_測定記録の追記.md) | 開発リポジトリ（GitHub） | 測定記録の追記 | Git コマンド | `git`（fetch／commit／push）、HTTPS | 測定環境 → リポジトリ | BAT-001・BAT-005 の完了ごと | perf（開発専用、配布物に含めない） |
| [IF-007](IF-007_ファイル・フォルダ選択.md) | OS（シェル） | ファイル・フォルダ選択 | COM（UI スレッド、STA） | `IFileOpenDialog`、`IFileSaveDialog` | OS ⇄ IDE | 開く・保存・設定の参照の都度 | platform-win32::dialogs |
| [IF-008](IF-008_表示設定.md) | OS（表示） | 表示設定 | ウィンドウメッセージ、同期呼び出し | `GetDpiForWindow`、`WM_DPICHANGED`、`RegGetValueW`（読み取りのみ）、DirectWrite のフォント列挙、`DwmSetWindowAttribute` | OS → IDE | 起動時、DPI 変更時、設定画面の表示時 | platform-win32::window、render |
| [IF-009](IF-009_ファイルシステム入出力.md) | OS（ファイルシステム） | ファイルシステム入出力 | 同期呼び出し（ワーカースレッド） | Win32 ファイル API、`MoveFileExW`、`FindFirstFileExW`、`SHGetKnownFolderPath` | 双方向 | 開く・保存・ファイル操作・退避・ログ・設定の都度 | platform-win32::fsio、paths |

- すべての IF は `platform` crate のトレイト（抽象）として定義し、`platform-win32` crate が実装する（ADR-001）。`core`・`term`・`ui` はトレイトだけを使い、単体テストでは偽の実装に差し替える。`unsafe` は `platform-win32` だけに置く。
- IF-006 だけは IDE 本体ではなく、開発用の測定ハーネス（`perf` crate）が使う。

## 2. 共通仕様
### 2.1 セキュリティ
| 観点 | 規則 |
| -- | -- |
| 通信 | IDE 本体はネットワーク通信をしない（ネットワーク系 crate は cargo-deny で禁止：ADR-014）。IF-006 の HTTPS は CI 環境の `git` が行う |
| 権限 | OS ユーザーの権限で動く（マニフェスト `asInvoker`）。昇格・権限の付与・ACL の変更をしない（保存時の DACL は、元のファイルが保護された DACL または明示的な ACE を持つときだけ IDE が元のファイルから一時ファイルへ写す。継承だけなら同じフォルダの一時ファイルが同じ ACL を継承する。所有者・SACL は引き継がない：IF-009 §3.3） |
| 実行 | ファイルを開く操作で `ShellExecuteW` 等の実行・関連付け起動 API を呼ばない（FR-068、BRL-017）。プロセスを起動するのは IF-001 だけ（設定されたシェル：§3.1。利用者が「新しいターミナルウィンドウ」を操作したときの、動いている製品自身：§3.5） |
| 実行ファイルの探索 | IF-001 のシェルは IDE が自分でフルパスに解決してから、新しいターミナルウィンドウは `GetModuleFileNameW` の絶対パスだけで起動する（カレントフォルダ・ワークスペース内の同名ファイルを拾わない：IF-001 §3） |
| DLL の読み込み | 起動直後に `SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32)` を呼び、遅延読み込みの DLL もシステムフォルダからだけ読む（仮置き I-01: 作業フォルダ・ワークスペースに置かれた同名 DLL の読み込みを防ぐ） |
| 外部からの入力 | シェルの出力（IF-001）・クリップボード（IF-003）・ファイルの内容と名前（IF-009）・変更通知（IF-002）は信頼しない入力として扱う。長さの上限を設け、解釈できないものは捨てる（各 IF §5） |
| ハンドルの継承 | `CreateProcessW` は `bInheritHandles = FALSE`。シェルに渡すのは疑似コンソールだけ、新しいターミナルウィンドウには何も渡さない（IF-001） |
| 再解析ポイント（シンボリックリンク・ジャンクション） | 再帰処理（ツリー・名前一覧・完全削除）では再解析ポイントの中へ進まない（IF-009 §3.4、IF-004）。循環とワークスペース外への波及を防ぐ |
| レジストリ | 書き込まない（NFR-017）。読み取りは IF-008 のアプリモード 1 か所のみ（仮置き I-02）。`RegSet*`・`RegCreate*`・`RegDelete*` 等の書き込み系 API の使用を CI のソース検査で禁止する（BAT-003） |
| OS 部品による書き込み | OS 標準ダイアログ（IF-007）・シェルのファイル操作（IF-004）が OS の仕組みとして行うレジストリ書き込みは RSK-101 として扱う（Phase 0 で確認）。IDE 側は `FOS_DONTADDTORECENT` を指定し、`SetClientGuid` を呼ばない |

### 2.2 運用ルール（スレッド・待ち時間・再試行）
| IF | 呼び出すスレッド | 待ち時間の上限 | 再試行 |
| -- | -- | -- | -- |
| IF-001 | 起動：ワーカー ／ 出力の読み取り：専用スレッド ／ 入力の書き込み：専用スレッド ／ 終了待ち：ワーカー | 終了要求から 3 秒で強制終了（BRL-015） | しない（起動失敗は E-301） |
| IF-002 | 監視専用スレッド（1 本、I/O 完了ポートで全監視対象を待つ） | なし（イベント待ち） | 監視の開始失敗は 1 回だけ W-201。バッファあふれは再走査（IF-002 §5） |
| IF-003 | UI スレッド | `OpenClipboard` を 10 ms 間隔で最大 3 回（合計 30 ms 以内）（仮置き I-03） | 3 回で諦め、何もしない（04 §6） |
| IF-004 | 専用の STA ワーカースレッド（必要時に作成し、処理後に終了） | なし（利用者が待つ操作。UI は応答し続ける） | しない |
| IF-005 | UI スレッド | — | — |
| IF-006 | 測定ハーネスのプロセス | `git push` 1 回 60 秒 | push の競合時は fetch ＋ 再追記を最大 3 回（IF-006 §5） |
| IF-007 | UI スレッド（モーダル。COM は初回使用時に `CoInitializeEx(COINIT_APARTMENTTHREADED)` で初期化：仮置き I-04） | なし（利用者の操作待ち） | しない |
| IF-008 | UI スレッド | — | — |
| IF-009 | ワーカースレッド（ファイルの読み込み・保存・列挙・ファイル操作・退避）。UI スレッドからは呼ばない（例外：起動時の設定ファイルの読み込み、ログの追記はログ用ワーカー） | なし（ローカルのファイル操作） | しない（利用者が操作をやり直す）。TBL-004 のミューテックスのみ 200 ms 待つ |

- UI スレッドへの結果の通知は `PostMessageW(WM_APP + n)` とチャネルで行う（ADR-005）。

### 2.3 エラーハンドリング共通
OS から返るエラーを、IDE のエラー種別（kind：TBL-004 §2.1）に変換する。画面に出す原因文は kind から決める（00_Screen_Common §3.2.3）。`HRESULT` は `HRESULT_FROM_WIN32` の形なら Win32 エラーコードに戻してから変換する。

| kind | 変換元（Win32 エラーコード／HRESULT） |
| -- | -- |
| NotFound | `ERROR_FILE_NOT_FOUND`(2)、`ERROR_PATH_NOT_FOUND`(3)、`ERROR_INVALID_DRIVE`(15)、`ERROR_BAD_NETPATH`(53)、`ERROR_BAD_NET_NAME`(67) |
| PermissionDenied | `ERROR_ACCESS_DENIED`(5)、`ERROR_WRITE_PROTECT`(19)、`ERROR_PRIVILEGE_NOT_HELD`(1314)、`E_ACCESSDENIED` |
| Locked | `ERROR_SHARING_VIOLATION`(32)、`ERROR_LOCK_VIOLATION`(33)、`ERROR_USER_MAPPED_FILE`(1224) |
| DiskFull | `ERROR_HANDLE_DISK_FULL`(39)、`ERROR_DISK_FULL`(112)、`ERROR_DISK_QUOTA_EXCEEDED`(1295) |
| InvalidName | `ERROR_INVALID_NAME`(123)、`ERROR_BAD_PATHNAME`(161)、`ERROR_FILENAME_EXCED_RANGE`(206)、`ERROR_DIRECTORY`(267) |
| AlreadyExists | `ERROR_FILE_EXISTS`(80)、`ERROR_ALREADY_EXISTS`(183) |
| TooLarge | （OS エラーではなく IDE の判定：50,000,000 バイト超：BRL-008） |
| InvalidEncoding | （IDE の判定：UTF-8 として不正、NUL を含む：BRL-001） |
| Format | （IDE の判定：TOML・目録の解釈失敗） |
| Spawn | IF-001 の `CreateProcessW` の失敗（エラーコードによらず。原因の切り分けは code に残す） |
| Internal | COM の初期化失敗、`E_UNEXPECTED`、`E_OUTOFMEMORY`、ワーカーで捕捉したパニック |
| Io | 上記以外のすべて（code をそのまま残す） |

- 変換は `platform-win32` の 1 関数に集める。kind と元のコード（`code=0x…`）とパスを `PlatformError` として返し、TBL-004 に記録する。
- 利用者の取り消し（`HRESULT_FROM_WIN32(ERROR_CANCELLED)`）はエラーではなく「キャンセル」として返す（IF-004、IF-007）。

### 2.4 パスの扱い
- 内部ではパスを UTF-16 の `Vec<u16>`（`OsString`）で持ち、表示・保存（TBL）のときだけ UTF-8 に変換する（00_Data_Common §1.1）。
- API に渡す前に `GetFullPathNameW` で絶対パスにし、260 文字以上なら `\\?\`（UNC は `\\?\UNC\`）を付けて長いパスに対応する（仮置き I-05: マニフェストの `longPathAware` は OS 設定に依存するため、プレフィックスで確実に扱う）。表示するパスからはプレフィックスを除く。
- パスの比較（タブの重複判定・配下の判定）は、`CompareStringOrdinal(..., bIgnoreCase=TRUE)` で大文字小文字を区別せずに行う。
- デバイスパス（`\\.\`、`CON` 等の予約名を含むパス）は開く・保存の対象にしない（InvalidName）。

### 2.5 試験
- `platform` のトレイトごとに偽の実装を用意し、`core` の単体テストで OS の失敗（各 kind）を再現する（→ 11_Module_Design）。
- `platform-win32` は CI（Windows ランナー）で実 OS に対する結合試験を行う（一時フォルダを使い、IF-002・IF-004・IF-009 の主要な経路を確認）（BAT-003）。

## 3. 仮置き一覧（ゲート3で一括承認）
| No | 箇所 | 仮置き内容 | 根拠 |
| -- | -- | -- | -- |
| I-01 | §2.1 | 起動直後に `SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32)` | DLL の差し替えによる攻撃を防ぐ。遅延読み込みの DLL はすべてシステム DLL |
| I-02 | §2.1、IF-008 | アプリモードの取得だけはレジストリの読み取り（`RegGetValueW`）を使う。書き込み系 API は CI で禁止 | 公開 API で最も軽い（WinRT の `UISettings` は起動時間を使う）。NFR-017 は書き込みを禁じており読み取りは対象外。03 の「レジストリ機能を無効化してビルド」は「書き込み系 API の禁止」に読み替える |
| I-03 | §2.2、IF-003 | クリップボードを開く再試行は 10 ms × 3 回 | 他アプリが一瞬開いている場合に備えつつ、UI の停止を 30 ms 以内に抑える |
| I-04 | §2.2、IF-007 | COM は最初に使うときに初期化（起動時には初期化しない） | 起動時間の予算（03 §6.2）を使わない |
| I-05 | §2.4 | 長いパスは `\\?\` プレフィックスで扱う | OS の長いパス設定に依存しない |
| I-06 | IF-001 | シェルの設定値に引数は書けない（実行ファイルのみ）。探索は System32 → `PATH` の絶対パスのみ、拡張子が無ければ `.exe` を補う | TBL-001 の定義（`"` 不可）と整合。カレントフォルダからの実行を防ぐ |
| I-07 | IF-001 | 出力の解釈は読み取りスレッドで行い、画面の更新通知は 1 フレーム（16 ms）に 1 回にまとめる | 大量出力でも UI スレッドの負荷を一定にする（NFR-009） |
| I-08 | IF-001 | 端末への問い合わせ（DSR `ESC[6n`、DA `ESC[c`）には最小限の応答を返す。OSC 52 等のクリップボード操作・タイトル変更以外の OSC は無視 | シェル・ツールが応答待ちで止まるのを防ぐ。クリップボードへの書き込みは利用者の操作に限る |
| I-09 | IF-002 | 変更通知は 150 ms まとめてから処理。内容の変更かどうかは通知ではなく、更新日時・サイズの再取得で判定 | 03 ADR-010 の 100〜200 ms。自分の保存による通知を区別できる |
| I-10 | IF-002 | `.git` 配下と設定の除外対象の通知は、監視スレッドで捨てる | 頻繁に変わる `.git` で UI を起こさない（NFR-004） |
| I-11 | IF-003 | コピー時は改行を CRLF に変換して渡し、貼り付け時は CRLF・CR・LF をタブの新しい改行コード（BRL-002）に変換 | Windows のクリップボードの慣例。混在を増やさない |
| I-12 | IF-004 | ゴミ箱へ移動できないことの検出（03 §12.5 の未決事項 4）：(1) `SHQueryRecycleBinW` がドライブのごみ箱を返さなければ移動前に SCR-013 (2) `IFileOperationProgressSink::PreDeleteItem` でごみ箱へ移動しない削除（`TSF_DELETE_RECYCLE_IF_POSSIBLE` が立っていない）を検出したら中止して SCR-013 | 確認なしの完全削除を確実に防ぐ。容量超過等の事前検査で分からない場合も 2 段目で止まる |
| I-13 | IF-004 | 完全削除はシェルを使わず IF-009 で再帰削除（再解析ポイントは中へ進まずリンク自体を削除）。読み取り専用属性のファイルは属性を外さず、拒否として E-203 | 失敗箇所と原因を確実に得る（FR-047）。利用者が付けた保護を IDE が勝手に外さない |
| I-14 | IF-005 | 再変換（`IMR_RECONVERTSTRING`）は MVP で対応しない | FR-039 の範囲外 |
| I-15 | IF-006 | 測定記録はワークツリー（`git worktree`）で `perf-records` ブランチを扱い、追記・検査・コミット・push する。push 競合時は最大 3 回まで取り直して再追記 | 測定中の作業ツリーを汚さない。並行する測定の追記を失わない |
| I-16 | IF-008 | OS のアプリモードは起動時に 1 回だけ読む（実行中の変更には追従しない：仮置き S-23）。取得できなければライト | 04 §6 の「変更通知」は DPI に限定 |
| I-17 | IF-009 | 保存の扱い（03 §12.5 の未決事項 5）：一時ファイルを作れない場所では保存失敗（PermissionDenied、E-104）。ハードリンクは切れる（保存したパスだけが新しい内容になる）。シンボリックリンク（ファイル・フォルダ）は最終的なパスに解決し、リンク先のフォルダで原子的置換を行う（リンクは残る） | BRL-003 の原子性は例外承認の対象外（ASM-055）のため、原子性を優先する。リンクは利用者の意図（リンク先の編集）を守る |
| I-18 | IF-009 | **廃止（PO 判断 2026-11-29）**。旧：`ReplaceFileW` には同じフォルダのバックアップ名を渡し、`ERROR_UNABLE_TO_MOVE_REPLACEMENT_2` のときはバックアップを元の名前に戻す。成功後にバックアップを削除。新：既存ファイルの置換は単一の名前変更 `MoveFileExW(MOVEFILE_REPLACE_EXISTING \| MOVEFILE_WRITE_THROUGH)`、バックアップは作らない | `ReplaceFileW` は内部で 2 回の名前変更を行い、その間の強制終了で保存先の名前が無くなった（実測 5/120 回、バックアップ名なしでも 2/120 回で元の内容を失う。単一の名前変更は 0/120 回：AC-044） |
| I-19 | IF-009 | 読み取り専用の判定は、読み取り専用属性、または書き込み用に開けない（`ERROR_ACCESS_DENIED`）こと。共有違反は読み取り専用とみなさない | 権限による書き込み不可（EX-035）と一時的なロック（保存時の E-104）を分ける |
| I-20 | IF-009 | ディレクトリの列挙は 1 回 5,000 項目ずつ UI に渡す。名前一覧の作成は再解析ポイントの中へ進まない（ツリーでは展開できる） | 大きなフォルダでも応答を保つ（NFR-009）。循環リンク対策 |
| I-21 | IF-001 | ターミナルへの 1 回の貼り付けは 1 MiB まで（超える分は捨てる） | 誤操作による巨大な入力の流し込みを防ぐ |
| I-22 | IF-005 | タブの切り替え・別位置のクリック等で変換中の文字列があれば確定させてから操作する | 取り消すより入力を守る |
| I-23 | IF-008 | DirectWrite のファクトリを作れない場合は `MessageBoxW` で E-901 の内容を示して終了 | 描画できない状態では TaskDialog・自前描画を使えない |

## 改訂履歴
| バージョン | 日付 | 変更内容 | 承認者 |
| -- | -- | -- | -- |
| 0.1 | 2026-11-27 | 初版ドラフト（フェーズ3） | — |
| 1.0 | 2026-11-27 | ゲート3合意（仮置き I-01〜23 を承認） | PO |
| 1.1 | 2026-11-27 | Phase 0 の結果を反映：IF-008 の参照を ADR-019 に変更 | PO（Phase 0 第 2 回の判断） |
| 1.1 | 2026-11-29 | 仮置き I-18（バックアップの戻し）を廃止し、既存ファイルの置換を `MoveFileExW` の単一の名前変更に変更（PO 判断 2026-11-29）。§1 の権限の記述と Locked の対応表から `ReplaceFileW` 関連を削除 | PO |
| 1.2 | 2026-12-08 | 単位 #20（specs/020-terminal-window）：「実行」「実行ファイルの探索」「ハンドルの継承」に、新しいターミナルウィンドウで製品自身を起動する場合（IF-001 §3.5）を足す | PO（2026-12-08、specs/020 の承認） |
