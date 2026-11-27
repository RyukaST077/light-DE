# error_log（エラーログ）

← [FNC-008](../../01_Project_Design/05_Feature_List.md#FNC-008)、FR-009、BRL-008、ASM-025、ADR-017、03 §6.4 ／ → [IF-009](../08_Interface_Design/IF-009_ファイルシステム入出力.md)

## 1. 概要
IDE のエラー・警告・パニックの情報を記録するテキストファイル。利用者の PC 内にだけ保存し、外部へ送信しない。ファイルの内容・編集内容・検索語・ターミナルの入出力・操作履歴は記録しない（ASM-025）。

- パス：`%LOCALAPPDATA%\UltraLightIDE\logs\error.log`（現在の世代）、`error.1.log`（1 つ前の世代）
- 文字コード：UTF-8（BOM なし）、改行 LF
- 上限：各世代 512 KiB（524,288 バイト）、合計 ≤ 1 MiB（BRL-008 の 1 MB = 1,000,000 バイトに対し、2 世代 × 524,288 = 1,048,576 バイトは超過するため、**各世代 500,000 バイト** とする）（仮置き D-11 の数値を 10 進の上限に合わせて確定）

## 2. テーブル定義
1 行 = 1 記録。項目は半角スペース区切り、`key=value` 形式（先頭 3 項目は位置固定）。

| カラム名 | 論理名 | 型 | 長さ/精度 | NULL | PK | FK | Default | 備考 |
| -- | -- | -- | -- | -- | -- | -- | -- | -- |
| ts | 発生日時 | 文字列（ISO 8601 UTC、ミリ秒） | 24 文字 | No | - | - | - | 位置 1 |
| level | レベル | 列挙 | `ERROR` \| `WARN` | No | - | - | - | 位置 2。INFO / DEBUG は Release で出力しない（03 §6.4） |
| module | 発生モジュール | 文字列 | `[` + 英小文字・`_`・`:` 1〜32 文字 + `]` | No | - | - | - | 位置 3。例：`[fileio]`、`[pty]`、`[panic]` |
| event | 事象 | 文字列（`snake_case`） | 1〜48 文字 | No | - | - | - | 例：`save_failed`、`snapshot_failed`、`shell_spawn_failed`、`settings_invalid`、`watch_overflow`、`worker_panic`、`ui_panic` |
| kind | エラー種別 | 列挙 | 下表 | Yes | - | - | - | `kind=PermissionDenied` |
| code | OS のエラーコード | 16 進（`0x` + 8 桁） | 10 文字 | Yes | - | - | - | HRESULT、または Win32 エラーを `HRESULT_FROM_WIN32` で変換した値 |
| path | 関係するパス | 文字列（`"` で囲む、`"` と `\n` はエスケープ） | ≤ 1,024 バイト（超過は末尾を `…` で切る） | Yes | - | - | - | 01 付録C：パスは記録してよい |
| detail | 補足 | 文字列（`"` で囲む） | ≤ 256 バイト | Yes | - | - | - | 固定文言または数値のみ（利用者の入力・ファイル内容を入れない） |
| bt | バックトレース | 後続行（行頭 2 スペース） | ≤ 64 フレーム | Yes | - | - | - | panic 時のみ。`  #<n> <モジュール名>+0x<オフセット>`（仮置き D-12） |

- 1 記録（バックトレースを含む）の上限は 2 KiB（2,048 バイト）。超過分は切り詰め、末尾に ` truncated=1` を付ける（仮置き D-11）。

### 2.1 エラー種別（kind）
`core` の共通エラー型（→ 11_Module_Design 00_Module_Common）と一致させる。

| kind | 意味 | 主な OS エラー |
| -- | -- | -- |
| NotFound | 存在しない | ERROR_FILE_NOT_FOUND、ERROR_PATH_NOT_FOUND |
| PermissionDenied | 権限なし | ERROR_ACCESS_DENIED |
| Locked | 他プロセスが使用中 | ERROR_SHARING_VIOLATION、ERROR_LOCK_VIOLATION |
| DiskFull | 空き容量なし | ERROR_DISK_FULL、ERROR_HANDLE_DISK_FULL |
| InvalidName | 名前が不正 | ERROR_INVALID_NAME、ERROR_BAD_PATHNAME |
| AlreadyExists | 既に存在 | ERROR_ALREADY_EXISTS、ERROR_FILE_EXISTS |
| TooLarge | 上限超過 | （IDE の判定） |
| InvalidEncoding | UTF-8 でない・NUL を含む | （IDE の判定） |
| Format | 形式不正 | （IDE の判定：設定・目録） |
| Spawn | プロセスを起動できない | CreateProcessW の失敗 |
| Io | その他の I/O エラー | 上記以外 |
| Internal | 内部エラー（バグ） | panic |

### 2.2 記録例
```text
2026-11-27T01:23:45.678Z ERROR [fileio] save_failed kind=PermissionDenied code=0x80070005 path="C:\work\proj\src\main.rs"
2026-11-27T01:24:00.001Z WARN [settings] settings_invalid kind=Format detail="keys=editor.font_size"
2026-11-27T01:25:10.512Z ERROR [panic] worker_panic kind=Internal detail="thread=file_load"
  #0 ulide.exe+0x1a2b3c
  #1 ulide.exe+0x0f00aa
```

## 3. インデックス定義
該当なし（追記のみ。IDE は読み込まない）。

## 4. 制約・トリガー
- **記録の契機**：03 §10.1 の「ログレベル」列が ERROR / WARN のエラー種別の発生時。同じ `module`・`event`・`kind`・`path` の記録は、同一プロセス内で 1 分以内に繰り返す場合は 1 回だけ記録する（仮置き: 退避失敗の再試行等でログを埋め尽くさない）。
- **書き込み手順**（複数プロセス対応：仮置き D-11）：
  1. 名前付きミューテックス `Local\UltraLightIDE.ErrorLog` を最大 200 ms 待って取得する（取れなければその記録は破棄する。ログのために UI を止めない）
  2. `error.log` のサイズ + 記録のサイズ > 500,000 バイトなら、`error.1.log` を削除し、`error.log` を `error.1.log` に名前変更する
  3. `error.log` を `FILE_APPEND_DATA`、共有（読み・書き・削除）で開き、1 回の `WriteFile` で記録を書いて閉じる
  4. ミューテックスを解放する
- **書き込みスレッド**：UI スレッドからは記録をチャネルに送るだけとし、ログ専用のスレッド 1 本で行う（→ 11_Module_Design §1.6、M-015）（仮置き: ディスク I/O を UI スレッドで行わない：03 §6.2）。UI スレッドのパニック時だけは、パニックフックの中で同期的に書く。
- **書けない場合**：何もしない（ログの失敗をさらにログ・通知しない）。
- **禁止事項**：ファイルの内容、編集内容、検索語・置換語、ターミナルの入出力、クリップボードの内容、環境変数の値を `detail` を含むどの項目にも入れない。AC-013 で確認する。

## 5. 備考
- データ量：通常 0〜数十行。最大 1,000,000 バイト。
- 利用者が不具合を報告する際に、任意でこのファイルを提供する前提（自動送信しない：04 §7）。
