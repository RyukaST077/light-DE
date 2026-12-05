# measurement_record（測定記録）

← [FNC-037](../../01_Project_Design/05_Feature_List.md#FNC-037)、[FNC-038](../../01_Project_Design/05_Feature_List.md#FNC-038)、[RPT-001](../../01_Project_Design/05_Feature_List.md#RPT-001)、[RPT-002](../../01_Project_Design/05_Feature_List.md#RPT-002)、[BAT-001](../../01_Project_Design/05_Feature_List.md#BAT-001)、[BAT-005](../../01_Project_Design/05_Feature_List.md#BAT-005)、FR-070、FR-071、NFR-001〜012、BRL-018、SOD-002、SOD-003、ASM-105 ／ → [IF-006](../08_Interface_Design/IF-006_測定記録の追記.md)

## 1. 概要
性能測定の結果を 1 行 1 記録の JSON（JSON Lines）で追記する記録（RPT-002 の正本）。自動測定（BAT-001、BAT-005）と PO の正式測定の両方が追記する。既存の行は変更・削除しない（SOD-003）。基準値は PO が `baseline` 行を追記して確定する（SOD-002）。

- 場所：同じリポジトリの追記専用ブランチ `perf-records` の `records/measurements.jsonl`（ASM-105）
- 文字コード：UTF-8（BOM なし）、改行 LF、1 行 ≤ 64 KiB
- 書き込み：測定ハーネス（`perf` crate）が行を末尾に追加してコミットする（→ IF-006）

## 2. テーブル定義
### 2.1 共通項目（全 type）
| カラム名 | 論理名 | 型 | 長さ/精度 | NULL | PK | FK | Default | 備考 |
| -- | -- | -- | -- | -- | -- | -- | -- | -- |
| schema_version | 形式の版 | integer | 1 | No | - | - | 1 | |
| type | 記録の種類 | string | `measurement` \| `baseline` \| `correction` | No | - | - | - | 仮置き D-13 |
| id | 記録 ID | string | `<種別>-<yyyyMMddTHHmmssZ>-<乱数8桁16進>`。種別は measurement=`MR`、baseline=`BL`、correction=`CR` | No | Yes | - | - | |
| ts | 記録日時 | string | ISO 8601 UTC | No | - | - | - | |
| recorded_by | 記録者 | string | `auto`（ROLE-003） \| `po`（ROLE-002） | No | - | - | - | |

### 2.2 type = measurement
| カラム名 | 論理名 | 型 | 長さ/精度 | NULL | PK | FK | Default | 備考 |
| -- | -- | -- | -- | -- | -- | -- | -- | -- |
| kind | 測定の区分 | string | `auto`（自動測定） \| `formal`（基準機での正式測定） \| `soak`（長時間試験） | No | - | - | - | BAT-001 / BP-103 / BAT-005 |
| app_version | 対象の版 | string | SemVer | No | - | - | - | |
| commit | 対象のコミット | string | 40 桁 16 進 | No | - | - | - | |
| env.machine_id | 測定機の識別名 | string | ≤ 64 文字 | No | - | - | - | 例：`perf-runner-01` |
| env.is_reference | 基準機か | boolean | | No | - | - | - | true のみ合否判定に使う（ASM-014） |
| env.os_build | OS のビルド | string | 例：`10.0.26100.2314` | No | - | - | - | |
| env.cpu / env.ram_mb / env.storage | CPU・RAM・ストレージ | string / integer / string | | No | - | - | - | 01 §8.2 |
| env.display | 画面 | object | `{width, height, refresh_hz, scale_pct}` | No | - | - | - | |
| env.render_backend | 描画バックエンド | string | `dwrite_gdi` | No | - | - | - | ADR-019 の描画方式（M-022、仮置き M-40）。将来、描画方式を加えたときに記録を区別するため残す（v1.1 で値を改訂。旧：`d2d_hw` \| `d2d_sw`） |
| build.profile / build.rustc / build.target | ビルド設定 | string | | No | - | - | - | `release` / rustc の版 / `x86_64-pc-windows-msvc` |
| metrics | 指標ごとの測定値 | array of object | §2.5 | No | - | - | - | |
| verdict.overall | 全体の判定 | string | `pass` \| `over_budget` \| `regression` \| `indeterminate` | No | - | - | - | BRL-018（指標の最も悪い結果） |
| verdict.baseline_id | 比較した基準値 | string | baseline 行の id | Yes | - | Yes | - | 初回は null（基準目標との比較のみ） |

### 2.3 type = baseline
| カラム名 | 論理名 | 型 | 長さ/精度 | NULL | PK | FK | Default | 備考 |
| -- | -- | -- | -- | -- | -- | -- | -- | -- |
| source_id | 基準値とする測定 | string | measurement 行の id | No | - | Yes | - | verdict.overall が `pass` の行に限る（BRL-018 C4）。`source_ids` があるときはその先頭 |
| source_ids | 基準値とする測定（複数） | string[] | measurement 行の id | Yes | - | Yes | - | 2 つ以上のときだけ書く。基準値は指標ごとの各値の中央値（標準は時間をおいた 3 回の正式測定：ASM-051、2026/12/05 PO）。1 つでも無効化されたらこの baseline は使わない |
| machine_id | 対象の測定機 | string | | No | - | - | - | 基準値は測定機ごとに持つ |
| reason | 理由 | string | ≤ 512 文字 | No | - | - | - | 例：「v0.2.0 正式測定」「ランナー構成変更による取り直し」 |

### 2.4 type = correction
| カラム名 | 論理名 | 型 | 長さ/精度 | NULL | PK | FK | Default | 備考 |
| -- | -- | -- | -- | -- | -- | -- | -- | -- |
| target_id | 訂正する記録 | string | 既存の id | No | - | Yes | - | |
| action | 訂正の内容 | string | `invalidate`（無効にする） | No | - | - | - | 値の書き換えは行わず、無効化 ＋ 再測定の追記で扱う |
| reason | 理由 | string | ≤ 512 文字 | No | - | - | - | 必須（SOD-003） |

### 2.5 metrics の要素
| カラム名 | 論理名 | 型 | 長さ/精度 | NULL | 備考 |
| -- | -- | -- | -- | -- | -- |
| metric | 指標名 | string | §2.6 | No | |
| scenario | シナリオ | string | `S1`〜`S4`、`H1`、`H2`、`L1`、`-`（サイズ系） | No | 01 §8.2、§2.7 |
| unit | 単位 | string | `ms` \| `mb` \| `pct` \| `bytes` \| `ratio` | No | MB は 10 進（01 用語） |
| n | 試行回数 | integer | ≥ 1 | No | 時間系は ≥ 20 |
| failures | 失敗回数 | integer | ≥ 0 | No | 1 以上で判定不能（ASM-052） |
| median / p95 / max | 統計値 | number | 小数 3 桁 | 一部 Yes | 時間系は median・p95 必須。メモリ・CPU は max（または平均を median に格納しない：§2.6 の「値」列） |
| value | 値 | number | | Yes | サイズ系・平均系の単一値 |
| result | 指標の判定 | string | `pass` \| `over_budget` \| `regression` \| `indeterminate` \| `recorded` | No | `recorded` は記録のみの指標 |
| budget | 基準目標 | number | | Yes | 記録のみの指標は null |
| baseline | 前回の基準値 | number | | Yes | |
| delta_pct | 基準値からの変化率 | number | 小数 1 桁 | Yes | `(測定値 − 基準値) / 基準値 × 100` |

### 2.6 指標の定義
| metric | 対象 | シナリオ | 判定に使う値 | 基準目標 | 関連 |
| -- | -- | -- | -- | -- | -- |
| startup_cold_ms | コールドスタート → 編集可能状態 | S1 | median（p95 は回帰判定のみ） | ≤ 100 | NFR-001 |
| startup_warm_ms | ウォームスタート | S1 | — | 記録のみ | NFR-001 |
| idle_private_ws_mb | IDE 本体のプライベートワーキングセット（アイドル 60 秒の最大） | S1、S2 | max | ≤ 30 | NFR-002 |
| idle_commit_mb | コミットサイズ | S1、S2 | — | 記録のみ | NFR-002 |
| gpu_mem_mb | GPU メモリ（専用＋共有） | S1、S2 | — | 記録のみ。NFR-002 の判定には使わない（判定は `pws_mb`。内蔵 GPU では GPU 共有メモリが PWS に含まれる：ASM-069） | NFR-002 |
| exe_size_bytes | 実行ファイルのサイズ | - | value | ≤ 10,000,000 | NFR-003 |
| idle_cpu_pct | アイドル 60 秒の平均 CPU（全論理 CPU 比） | S1、S2、S2D | value | ≤ 0.1 | NFR-004（S2D＝S2 で未保存タブあり） |
| input_latency_ms | キー入力の最初のメッセージ（WM_KEYDOWN）の受信 → 画面への転送完了（ASM-082） | S2 | p95 | ≤ 16.7 | NFR-005 |
| input_latency_e2e_ms | SendInput → 画面表示（Desktop Duplication の LastPresentTime） | S2 | — | 記録のみ（ASM-082） | NFR-005 |
| install_size_bytes | 展開後の合計サイズ | - | value | ≤ 20,000,000 | NFR-006 |
| open_10mb_ms | 10 MB ファイルを開く → 編集可能 | S3 | median | ≤ 500 | NFR-007 |
| terminal_mem_delta_mb | ターミナル起動による本体メモリの増加 | S4 | value | ≤ 10 | NFR-008 |
| shell_mem_mb | シェル（子プロセス）のメモリ | S4 | — | 記録のみ | NFR-008 |
| heavy_input_latency_ms | 重い処理中のキー入力 → 画面表示（SendInput → LastPresentTime） | H1、H2 | p95 | ≤ 100 | NFR-009 |
| not_responding_count | 「応答なし」になった回数 | H1、H2 | value | = 0 | NFR-009 |
| total_mem_mb | IDE 本体＋子プロセスの合計 | S1〜S4 | — | 記録のみ | 01 §8.2（総リソースを分けて記録） |
| soak_mem_ratio | 8 時間後 ÷ 開始時のアイドル時メモリ | L1 | value | ≤ 1.10 | NFR-012 |

### 2.7 追加シナリオ（01 §8.2 の S1〜S4 に加えて本書で定義）
| シナリオ | 内容 | 関連 |
| -- | -- | -- |
| S2D | S2 の状態で、表示中のタブに 1 文字入力して未保存にし、退避（5 秒）完了後に測定開始 | NFR-004、RSK-006 |
| H1 | 50,000,000 バイトのファイルを開いている間に、別のタブで文字入力 100 回 | NFR-009 |
| H2 | ターミナルで 1〜100,000 の連番を出力している間に、エディタで文字入力 100 回 | NFR-009 |
| L1 | S2 で開く・編集・保存・閉じる、ターミナルでコマンド実行・閉じるを 8 時間繰り返す | NFR-012 |

### 2.8 記録例
```json
{"schema_version":1,"type":"measurement","id":"MR-20261127T020000Z-1a2b3c4d","ts":"2026-11-27T02:00:00.000Z","recorded_by":"auto","kind":"auto","app_version":"0.1.0","commit":"f587ad6…","env":{"machine_id":"perf-runner-01","is_reference":false,"os_build":"10.0.26100.2314","cpu":"…","ram_mb":16384,"storage":"NVMe SSD","display":{"width":1920,"height":1080,"refresh_hz":60,"scale_pct":100},"render_backend":"dwrite_gdi"},"build":{"profile":"release","rustc":"1.9x.0","target":"x86_64-pc-windows-msvc"},"metrics":[{"metric":"startup_cold_ms","scenario":"S1","unit":"ms","n":20,"failures":0,"median":61.2,"p95":74.9,"max":80.1,"result":"pass","budget":100,"baseline":59.8,"delta_pct":2.3}],"verdict":{"overall":"pass","baseline_id":"BL-20261120T000000Z-00aa11bb"}}
{"schema_version":1,"type":"baseline","id":"BL-20261127T030000Z-5e6f7a8b","ts":"2026-11-27T03:00:00.000Z","recorded_by":"po","source_id":"MR-20261127T020000Z-1a2b3c4d","machine_id":"perf-runner-01","reason":"v0.1.0 基準値"}
```

## 3. インデックス定義
| インデックス名 | 種類 | 対象カラム | 備考 |
| -- | -- | -- | -- |
| PRIMARY | Primary | id | 全行で一意 |
| （論理）最新の基準値 | 検索 | type=baseline、machine_id、ts の最大 | ハーネスがファイル全体を読んで求める（行数は年間数百〜数千行の想定で十分） |

## 4. 制約・トリガー
- **追記のみ**：ハーネスは既存行を読み込み、末尾に 1 行追加したファイルをコミットする。コミット前に「既存部分のバイト列が変わっていない」ことを検査し、変わっていればコミットしない（SOD-003、AC-085）。
- **判定（BRL-018）**：指標ごとに次の順で判定し、最も悪い結果を `verdict.overall` にする（悪い順：indeterminate ＞ over_budget ＞ regression ＞ pass。`recorded` は全体の判定に影響しない）。
  1. `failures ≥ 1`、または時間系で `p95 > median × 2` → `indeterminate`（例外：H1 の `heavy_input_latency_ms` には p95 の条件を適用しない。2026/12/04 PO）
  2. 判定に使う値 ＞ `budget` → `over_budget`（`env.is_reference=false` の自動測定でも判定は出すが、合否の正式判定は `formal` のみ：ASM-014）
  3. 基準値あり、かつ `(値 − 基準値) / 基準値 > 0.10`（時間系は median と p95 の両方で判定し、どちらかが超えたら。ただし `n` が 100 未満、または H1 の `heavy_input_latency_ms` なら median だけ：2026/12/05 PO）→ `regression`（ASM-051）。回帰になった指標のシナリオは M-037 が 1 回測り直し、2 回とも超えたときだけ `regression`（記録する値は 2 回目。2026/12/04 PO）
  4. それ以外 → `pass`
- **基準値の選択**：同じ `machine_id` の `baseline` 行のうち最新のもの。その `source_id`（`source_ids` があればそのどれか）の測定行が `correction(invalidate)` されている場合は、その 1 つ前の baseline を使う。`source_ids` が複数なら、`metric` と `scenario` の組ごとに median・p95・max・value をそれぞれ中央値にしたものを基準値とする。
- **判定不能の扱い**：`indeterminate` の行は基準値にできない（`baseline.source_id` に指定できない）。
- **RPT-001（自動測定結果サマリ）**：measurement 行 1 件から生成する派生ビュー（Markdown）。GitHub Actions のジョブサマリーに出力し、正本ではない。形式は次のとおり。

```markdown
## 性能測定結果: <verdict.overall>（<commit 先頭 7 桁>、<machine_id>）
| 指標 | シナリオ | 値 | 基準目標 | 基準値 | 変化率 | 判定 |
| -- | -- | --: | --: | --: | --: | -- |
| startup_cold_ms (median) | S1 | 61.2 | 100 | 59.8 | +2.3% | pass |
```

## 5. 備考
- データ量：main への取り込み 1 回で 1 行（約 3〜5 KiB）。年間数百行。
- パーティショニング：なし（年 1 回の分割は必要になってから判断）。
- 入力遅延・起動の測定方法は測定ハーネスのモジュール設計で定める（03 §12.5 の測定方法の未決事項は、M 設計の仮置きで扱う）。

## 6. 実装の注記（単位 #15：specs/016-perf-ci-package）
- §2.5 `unit`：`not_responding_count` のために `count` を足す。
- §2.2：measurement に `quick`（真偽、`kind` の直後）を足す。試行数を減らした手元の確認用の測定は `true` で、`baseline.source_id` に指定できない（A-013）。
- §2.3：`source_ids`（2 つ以上の測定から基準値を作るとき。2026/12/05 PO）を足す。
