# decision_record（判定記録）

← [RPT-003](../../01_Project_Design/05_Feature_List.md#RPT-003)、BP-102、BP-103、BRL-019、BRL-020、BRL-021、SOD-001、SOD-003、ASM-026、ASM-030、02 §10

## 1. 概要
PO が行う機能採用判定（BP-102）、リリース判定（BP-103）、例外承認（BRL-019）の記録。システム機能ではなく、PO が手作業で作成する Markdown ファイルであり、本書はその **テンプレートと必須項目** を定める。1 判定 = 1 ファイルとし、既存ファイルは変更しない（訂正・取り消しは新しいファイルで行う）（仮置き D-14）。

- 場所：リポジトリ main ブランチの `docs/decisions/DEC-<4桁連番>_<slug>.md`（例：`DEC-0001_v0.1.0-release.md`）
- テンプレート：`docs/decisions/_template_<type>.md` を 3 種類（feature_adoption / release / exception）用意する
- 文字コード：UTF-8（BOM なし）、改行 LF

## 2. テーブル定義
先頭の `---` で囲んだメタ情報（YAML 形式）を「カラム」とする。本文は自由記述（根拠・議論）。

### 2.1 共通メタ情報
| カラム名 | 論理名 | 型 | 長さ/精度 | NULL | PK | FK | Default | 備考 |
| -- | -- | -- | -- | -- | -- | -- | -- | -- |
| id | 判定 ID | string | `DEC-0001`〜 | No | Yes | - | - | ファイル名と一致 |
| type | 判定の種類 | string | `feature_adoption` \| `release` \| `exception` \| `revocation` | No | - | - | - | revocation＝過去の判定の取り消し（02 §6.2 例外承認の取り消し） |
| date | 判定日時 | string | ISO 8601（JST 可） | No | - | - | - | 02 §10.1 |
| decided_by | 判定者 | string | `PO` | No | - | - | PO | ROLE-002 のみ |
| target | 対象 | string | ≤ 200 文字 | No | - | - | - | 機能名・版・指標 |
| result | 判定結果 | string | type ごとの列挙（§2.2〜2.4） | No | - | - | - | |
| rationale | 根拠（要約） | string | ≤ 1,000 文字 | No | - | - | - | 詳細は本文 |
| measurement_ids | 参照する測定記録 | array of string | TBL-005 の id | Yes | - | Yes | [] | |
| refs | 関連する判定 | array of string | DEC-xxxx | Yes | - | Yes | [] | revocation は必須（取り消す判定） |

### 2.2 type = feature_adoption（BP-102、BRL-020）
| カラム名 | 論理名 | 型 | 説明 |
| -- | -- | -- | -- |
| result | 判定結果 | `adopt` \| `optional` \| `redesign` \| `postpone` \| `reject` | 採用／オプション化／設計変更して再評価／延期／不採用 |
| value | 利用者にとっての価値 | string | ACT-105 |
| impact | 影響評価 | object | `startup_ms`、`memory_mb`、`cpu_pct`、`size_bytes`（変更前後の差）、`new_dependencies`（crate 名と版とライセンス）、`lazy_or_disable`（遅延起動・無効化の可否）、`maintenance`（保守コストの所見） |

### 2.3 type = release（BP-103、BRL-021）
| カラム名 | 論理名 | 型 | 説明 |
| -- | -- | -- | -- |
| result | 判定結果 | `release` \| `hold` \| `reject` | リリース可／保留／不可 |
| app_version | 版 | string | |
| open_critical_high | 未解決の Critical / High の不具合 | integer | BRL-022 |
| ac_result | 受入試験 | string | `all_pass` または不合格の AC-ID 一覧 |
| formal_measurement_id | 正式測定 | string | TBL-005 の kind=formal の id |
| exceptions | 有効な例外承認 | array of string | DEC-xxxx（type=exception） |
| deps_audit | 依存監査 | object | `cvss_ge_7`（件数）、`cvss_lt_7`（件数と次リリースでの対応予定）、`license_issues`（件数） |
| signing | コード署名 | string | `signed` \| `unsigned`（DEP-006） |

### 2.4 type = exception（BRL-019、SOD-001）
必須項目が 1 つでも欠けた承認は無効（BRL-019）。

| カラム名 | 論理名 | 型 | 説明 |
| -- | -- | -- | -- |
| result | 判定結果 | `approved` \| `denied` | |
| metric | 対象の指標 | string | TBL-005 §2.6 の metric |
| measured | 測定値 | number | |
| budget | 基準目標 | number | |
| baseline | 前回の基準値 | number \| null | |
| cause | 原因 | string | |
| approval_reason | 承認理由 | string | |
| resolve_by | 解消予定のリリース | string | 版 |
| valid_until_release | 有効期限 | string | 次の 1 リリースの版（ASM-030） |

### 2.5 ファイル例（exception）
```markdown
---
id: DEC-0003
type: exception
date: 2026-12-10T21:00:00+09:00
decided_by: PO
target: v0.2.0 idle_private_ws_mb (S2)
result: approved
rationale: フォントのフォールバック読み込みで 1.8 MB 増。v0.3.0 で遅延読み込みに変更する
measurement_ids: [MR-20261210T110000Z-0a0b0c0d]
refs: []
metric: idle_private_ws_mb
measured: 31.8
budget: 30
baseline: 29.6
cause: 日本語フォールバックフォントを起動時に読み込む変更（#42）
approval_reason: 日本語表示の不具合（High）の修正を優先するため
resolve_by: 0.3.0
valid_until_release: 0.3.0
---

## 詳細
（測定の詳細、検討した代替案）
```

## 3. インデックス定義
| インデックス名 | 種類 | 対象カラム | 備考 |
| -- | -- | -- | -- |
| PRIMARY | Primary | id | ファイル名で一意 |
| （検索） | 検索 | date、type、target（版） | 02 §10.2 の検索条件。`git log` とファイル名・メタ情報の grep で行う |

## 4. 制約・トリガー
- 既存ファイルの変更禁止：CI（BAT-003）で、`docs/decisions/DEC-*.md` の既存ファイルに対する変更・削除を含む Pull Request を失敗にする（仮置き: SOD-003 を機械的に担保）。誤字の修正も新しいファイル（type=revocation ＋ 再判定）で行う。
- exception の必須項目の検査：CI で、type=exception のファイルに §2.4 の全項目があることを検査する（仮置き: BRL-019「欠けた承認は無効」の機械検査）。
- 連番：新規作成時に既存の最大番号 + 1。

## 5. 備考
- データ量：リリースごとに数件。
- 開発運用の記録であり、配布物には含めない。
