# settings（設定ファイル）

← [FNC-001](../../01_Project_Design/05_Feature_List.md#FNC-001)、[FNC-033](../../01_Project_Design/05_Feature_List.md#FNC-033)、[FNC-035](../../01_Project_Design/05_Feature_List.md#FNC-035)、FR-061〜067、BRL-016、ADR-012、ASM-061、ASM-062 ／ → [SCR-004_設定](../07_Screen_Design/SCR-004_設定.md)、[IF-009](../08_Interface_Design/IF-009_ファイルシステム入出力.md)

## 1. 概要
利用者の表示・操作の設定を保持する TOML ファイル。全ウィンドウで共有する（02 §8.2）。起動時に読み込み、項目ごとに検証して、不正な項目だけ既定値で起動する（BRL-016）。IDE 上で変更・初期化したときに保存する。

- パス：`%LOCALAPPDATA%\UltraLightIDE\settings.toml`
- 文字コード：UTF-8（BOM なし。BOM 付きでも読み込める）、改行 LF
- サイズ上限：64 KiB（超過は「形式が不正」：BRL-016 C2）（仮置き D-08）

## 2. テーブル定義
TOML のキーを「カラム」として定義する。型は TOML の型。

| カラム名（キー） | 論理名 | 型 | 長さ/精度・範囲 | NULL（省略） | PK | FK | Default | 備考 |
| -- | -- | -- | -- | -- | -- | -- | -- | -- |
| schema_version | 形式の版 | integer | 1 | 可 | - | - | 1 | 1 以外は「未知の版」として全項目を既定値（C2 扱い） |
| appearance.theme | テーマ | string | `"light"` \| `"dark"` | 可 | - | - | （省略時は OS のアプリモード） | FR-061、ASM-061。省略時は起動のたびに OS 設定（IF-008）を読む |
| editor.font_family | エディタのフォント | string | 1〜64 文字、DirectWrite のシステムフォントに存在すること | 可 | - | - | `"Cascadia Mono"` | FR-062。存在しないフォントは不正（C3）として既定値。既定値も存在しなければ `"Consolas"`（仮置き D-06） |
| editor.font_size | エディタの文字サイズ | integer | 6〜72（ポイント） | 可 | - | - | 11 | FR-062、ASM-062。小数は不正（仮置き D-06） |
| editor.new_file_eol | 新規ファイルの改行コード | string | `"lf"` \| `"crlf"` | 可 | - | - | `"lf"` | FR-037、BRL-002 |
| terminal.font_family | ターミナルのフォント | string | editor.font_family と同じ | 可 | - | - | `"Cascadia Mono"` | FR-062 |
| terminal.font_size | ターミナルの文字サイズ | integer | 6〜72 | 可 | - | - | 11 | FR-062 |
| terminal.shell | 起動するシェル | string | 1〜260 文字。制御文字・`"` を含まない | 可 | - | - | `"cmd.exe"` | FR-052、ASM-045。フルパス、または PATH 上の実行ファイル名。存在の確認は起動時ではなくターミナルを開く時（EX-024） |
| workspace.exclude | 表示・検索の除外対象 | array of string | 0〜100 要素、各 1〜260 文字 | 可 | - | - | `[]` | FR-012、ASM-042。`.git` は設定に関係なく常に除外。文法は §5 |
| git.status | Git の状態表示 | boolean | `true` \| `false` | 可 | - | - | `true` | GT-01（単位 #21、specs/021）。`false` のときは Git 状態取得・`.git` 監視・表示を行わない。boolean 以外は不正（C3：`W-002`）として既定値 `true` を使用し、ファイルは書き換えない。設定画面（SCR-004）には項目を設けず、SCR-004 からの保存時は既存の `git.status` を保持する。保存時は `true`（既定）なら省略し、`false` のときのみ `[git]` テーブルに `status = false` を書き出す。初期化（FNC-035）時は `true` に戻す |

- 上記以外のキー・テーブルは「未知の項目」として無視し、不正な項目として通知する（BRL-016 C3）。
- 型違い・範囲外・未知の項目があっても、それ以外の項目は有効な値を使う。

### 2.1 ファイル例
```toml
# Ultra Lightweight IDE settings (UTF-8)
schema_version = 1

[appearance]
theme = "dark"

[editor]
font_family = "Cascadia Mono"
font_size = 12
new_file_eol = "lf"

[terminal]
font_family = "Cascadia Mono"
font_size = 11
shell = "C:\\Windows\\System32\\WindowsPowerShell\\v1.0\\powershell.exe"

[workspace]
exclude = ["target", "node_modules", "*.log", "docs/generated"]
```

- `git.status = false` を指定する場合は、末尾に `[git]` テーブル（`status = false`）を記述する（既定値 `true` のときは保存時に省略される）。

## 3. インデックス定義
該当なし（ファイル全体を起動時に 1 回読み込み、メモリ上の構造体で保持する）。

## 4. 制約・トリガー
- **読み込み時の判定（BRL-016）**：

| 状態 | 判定条件 | 結果 | 通知 |
| -- | -- | -- | -- |
| C1 存在しない | `ERROR_FILE_NOT_FOUND` / `ERROR_PATH_NOT_FOUND` | 全項目を既定値 | なし |
| C2 形式が不正 | 読み込み失敗（権限・ロック）、64 KiB 超、UTF-8 でない、TOML の構文エラー、`schema_version` が 1 以外 | 全項目を既定値。ファイルは書き換えない | ステータスバー W-001 |
| C3 一部の項目が不正 | 型違い・範囲外・未知のキー | 不正な項目だけ既定値。ファイルは書き換えない | ステータスバー W-002（不正な項目名を最大 5 件、超過分は件数） |
| 正常 | 上記以外 | ファイルの値 | なし |

- **IDE 上での変更時（BRL-016 C4）**：SCR-004 で入力値を検証し、不正なら反映せず直前の値を維持してエラー E-401（許容範囲を表示）。
- **保存**：全項目を §2.1 の順序で書き直す（コメントは先頭の 1 行のみ、利用者の追記したコメント・未知の項目は残らない）（仮置き D-07）。省略時に OS 設定に従う `appearance.theme` は、利用者が明示的に選んだときだけ書き出す。`git.status` は `false` のときだけ `[git]` セクションの `status = false` を書き出し（`true` のときは省略）、SCR-004 からの保存時も既存の `git.status` を保持する。
- **保存失敗（EX-028）**：画面への反映は維持し、エラー E-402。メモリ上の値は保存済みでない状態として保持し、次回の設定変更時に再度保存を試みる。
- **初期化（FNC-035）**：全項目を既定値にしたファイルを保存する（`appearance.theme` は書き出さず OS 設定に戻し、`git.status` は `true` に戻して省略する）。
- **複数ウィンドウ**：最後に保存したウィンドウの内容が残る（仮置き D-04）。

## 5. 備考
- **除外パターンの文法（`workspace.exclude`）**（仮置き D-06：ASM-042 の「除外対象を追加」を、実装が単純で誤解の少ない形に限定）：
  - `/` を含まない要素：ファイル名・フォルダ名との一致（大文字小文字を区別しない）。ワークスペース内のどの階層でも一致したものを除外する。例：`target`
  - `/` を含む要素：ワークスペースのルートからの相対パスとの一致。例：`docs/generated`
  - `*` は 1 階層内の 0 文字以上に一致する（`**` は使えない）。例：`*.log`
  - 先頭・末尾の `/`、`..`、`\`、制御文字を含む要素は不正（C3）としてその要素だけ無視する
  - フォルダが一致した場合は配下をすべて除外する
- **データ量**：1 ファイル、数百バイト〜数 KiB。
- **パーティショニング**：なし。
