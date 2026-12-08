# Contract: 起動（`platform`・`platform-win32`・`app::startup`）

## 1. 引数

| ID | 条件 | 期待 |
| -- | -- | -- |
| ST01 | data-model §1 の全行 | 表のとおり |
| ST02 | 空白・日本語・`&`・`%`・末尾の `\`・`C:\`・`\\server\share` のフォルダ | 組み立て → OS の分解 → `parse` で元と同じ |
| ST03 | フォルダ名が `--terminal-window` や `/c` に見える | フォルダとして扱う |

## 2. `Win32Launcher`

| ID | 条件 | 期待 |
| -- | -- | -- |
| LA01 | 実行ファイル | 自分の絶対パスを `lpApplicationName` に渡す。検索パスを使わない |
| LA02 | 継承 | ハンドルを継承しない。プロセス・スレッドのハンドルを閉じる |
| LA03 | 起動できない | `done(Err)` が 1 回。種類と OS のコードが入る |
| LA04 | 呼び出し | UI スレッドで待たない。終わった後にスレッドが残らない |

- `crates/app/tests/no_exec.rs`：`launcher.rs` の `CreateProcess` を、決まった数だけ許す。実行ファイルを引数で受け取る口を作らない。

## 3. E-302

- 文言：「新しいターミナルウィンドウを開けませんでした。」と原因。［OK］だけ。tag 21。ログ ERROR（種類・コードだけ。作業フォルダは書かない）。
