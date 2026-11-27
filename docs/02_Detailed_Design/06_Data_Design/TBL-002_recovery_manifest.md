# recovery_manifest（退避の目録・ロック）

← [FNC-006](../../01_Project_Design/05_Feature_List.md#FNC-006)、[FNC-007](../../01_Project_Design/05_Feature_List.md#FNC-007)、FNC-001、FNC-003、[BAT-002](../../01_Project_Design/05_Feature_List.md#BAT-002)、FR-006〜008、BRL-007、SC-004、ADR-011 ／ → [TBL-003_recovery_snapshot](TBL-003_recovery_snapshot.md)、[SCR-007_復元確認](../07_Screen_Design/SCR-007_復元確認.md)、[IF-009](../08_Interface_Design/IF-009_ファイルシステム入出力.md)

## 1. 概要
ウィンドウ（プロセス）ごとの退避フォルダ `recovery\<instance_id>\` に置く、次の 2 ファイル。
- **lock**：所有プロセスが起動から終了まで共有なし（share mode 0）で開き続けるファイル。他プロセスが開けるかどうかで、所有プロセスが生きているか（＝異常終了したか）を判定する。
- **manifest.toml**：そのウィンドウの退避内容（TBL-003）の目録。どのタブの退避内容が、どの元のファイルに対応するかを記録する。

## 2. テーブル定義
### 2.1 lock
| カラム名 | 論理名 | 型 | 長さ/精度 | NULL | PK | FK | Default | 備考 |
| -- | -- | -- | -- | -- | -- | -- | -- | -- |
| （内容） | 診断情報 | テキスト 1 行 | ≤ 128 バイト | 可 | - | - | - | `pid=<PID> started=<ISO8601 UTC>`。判定には使わない（診断用） |

### 2.2 manifest.toml（ルート）
| カラム名（キー） | 論理名 | 型 | 長さ/精度・範囲 | NULL | PK | FK | Default | 備考 |
| -- | -- | -- | -- | -- | -- | -- | -- | -- |
| schema_version | 形式の版 | integer | 1 | 不可 | - | - | 1 | |
| instance_id | インスタンス ID | string | §3.4（00_Data_Common）の形式 | 不可 | Yes | - | - | フォルダ名と一致すること |
| app_version | IDE の版 | string | SemVer、≤ 32 文字 | 不可 | - | - | - | 復元確認での参考表示用 |
| written_at | 目録の更新日時 | string | ISO 8601 UTC | 不可 | - | - | - | |
| snapshot | 退避エントリ | array of table | 0〜1,000 件 | 可 | - | - | `[]` | §2.3。タブ数の上限は設けないが、目録の件数上限を超える場合は古い順に退避を諦め W-102（仮置き: 異常な状態の防御） |

### 2.3 manifest.toml の `[[snapshot]]`
| カラム名（キー） | 論理名 | 型 | 長さ/精度・範囲 | NULL | PK | FK | Default | 備考 |
| -- | -- | -- | -- | -- | -- | -- | -- | -- |
| tab_id | タブ ID | integer | 1〜2^32−1 | 不可 | Yes | - | - | プロセス内の連番 |
| file | 退避内容のファイル名 | string | `tab-<tab_id>.bin` | 不可 | - | Yes | - | → TBL-003 |
| byte_len | 退避内容のバイト長 | integer | 0 以上（TBL-003 §4 のとおり編集で 50 MB を超えうる） | 不可 | - | - | - | 破損検出（仮置き D-09） |
| fnv1a64 | 退避内容のハッシュ | string | 16 桁の 16 進小文字 | 不可 | - | - | - | FNV-1a 64 ビット（仮置き D-09） |
| original_path | 元のファイルのパス | string | ≤ 32,767 文字（UTF-8） | 可 | - | - | - | 新規タブ、またはパス不明（仮置き D-01）の場合は省略 |
| display_name | 表示名 | string | ≤ 260 文字 | 不可 | - | - | - | 新規タブは `無題-<n>` |
| bom | BOM の有無 | boolean | | 不可 | - | - | false | BRL-002 |
| lf_count | 開いたときの LF の行数 | integer | ≥ 0 | 不可 | - | - | 0 | 新しい改行の決定に使う（BRL-002） |
| crlf_count | 開いたときの CRLF の行数 | integer | ≥ 0 | 不可 | - | - | 0 | 同上 |
| new_file | 新規作成のタブか | boolean | | 不可 | - | - | false | true なら改行は設定値 |
| read_only | 読み取り専用で開いたか | boolean | | 不可 | - | - | false | 復元時もこの属性を引き継ぐ |
| disk_mtime | 開いた（最後に読み込み・保存した）時点のディスク上の更新日時 | string | ISO 8601 UTC | 可 | - | - | - | 復元後の保存時の外部変更検出（ASM-109）に使う |
| disk_size | 同上のサイズ | integer | ≥ 0 | 可 | - | - | - | 同上 |
| saved_at | 退避した日時 | string | ISO 8601 UTC | 不可 | - | - | - | SCR-007 に表示 |

### 2.4 ファイル例
```toml
schema_version = 1
instance_id = "20261127T012345Z-12345-9f3a01c2"
app_version = "0.1.0"
written_at = "2026-11-27T01:30:12.004Z"

[[snapshot]]
tab_id = 3
file = "tab-3.bin"
byte_len = 18234
fnv1a64 = "a1b2c3d4e5f60718"
original_path = "C:\\work\\proj\\src\\main.rs"
display_name = "main.rs"
bom = false
lf_count = 512
crlf_count = 0
new_file = false
read_only = false
disk_mtime = "2026-11-27T01:20:00.000Z"
disk_size = 18001
saved_at = "2026-11-27T01:30:12.001Z"
```

## 3. インデックス定義
| インデックス名 | 種類 | 対象カラム | 備考 |
| -- | -- | -- | -- |
| PRIMARY | Primary | snapshot.tab_id | 目録内で一意 |

## 4. 制約・トリガー
- **作成**：起動時（FNC-001）に `recovery\<instance_id>\` を作り、`lock` を `CreateFileW(GENERIC_WRITE, share=0, CREATE_NEW)` で開いて保持する。manifest.toml は最初の退避時に作る。
- **退避時の書き込み順序**（BAT-002、BRL-007）：(1) TBL-003 を原子的置換で書く → (2) manifest.toml の該当エントリを追加・更新して原子的置換で書く。順序を守ることで、目録が指すファイルは必ず完全な内容を持つ。
- **エントリの削除**（BRL-007 3）：保存成功・「保存せずに閉じる／終了」の時に (1) manifest.toml からエントリを除いて書く → (2) TBL-003 を削除する。
- **正常終了**（FNC-003）：`lock` を閉じ、フォルダごと削除する。
- **異常終了の判定**（FNC-007）：起動時に `recovery\` の各フォルダ（自分以外）について、`lock` を `CreateFileW(GENERIC_READ, share=0, OPEN_EXISTING)` で開く。
  - 開けた、または `lock` が存在しない → 所有プロセスは終了済み（異常終了）。manifest.toml に `[[snapshot]]` が 1 件以上あれば復元確認（SCR-007）の対象。0 件ならフォルダを削除する。
  - `ERROR_SHARING_VIOLATION` → 所有プロセスは実行中。対象外（SC-004、AC-011）。
- **目録の検証**：サイズ上限 1 MiB、TOML として解釈でき、`instance_id` がフォルダ名と一致すること。`[[snapshot]]` ごとに TBL-003 の存在・`byte_len`・`fnv1a64` を確認し、一致しないエントリは復元対象から除いて W-103 を表示する（そのエントリのファイルは削除しない。利用者が手動で回収できるようにする）（仮置き: 破損した退避内容を黙って捨てない）。
- **復元時の引き継ぎ**（仮置き D-10）：「復元」を選んだエントリは、(1) 新しいタブ（未保存）として開く → (2) 直ちに自プロセスの退避フォルダへ退避する → (3) 元のエントリを削除する。「破棄」を選んだエントリは削除する。全エントリの処理が終わったら元のフォルダを削除する。
- **ロックの取得失敗**：自分のフォルダ・`lock` を作れない場合（データ領域に書けない）は、退避機能を無効にして起動を続け、ステータスバーに W-101 を表示する（編集は継続：EX-006 と同じ扱い）。

## 5. 備考
- データ量：1 ウィンドウあたり目録 1 件（数 KiB）。退避内容は TBL-003。
- 退避内容は利用者のファイル内容（機微）を含むため、ACL は OS の既定（`%LOCALAPPDATA%` の継承＝本人と SYSTEM・Administrators のみ）に任せ、独自に緩めない。
