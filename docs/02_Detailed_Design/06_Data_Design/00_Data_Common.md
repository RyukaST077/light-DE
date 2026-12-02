# データ設計共通

## 0. ドキュメント情報
| 項目 | 内容 |
| -- | -- |
| システム名 | 超軽量 Rust IDE（仮称：Ultra Lightweight IDE） |
| 対象範囲 | 永続化データ（IDE データ領域のファイル、開発運用の記録、配布物の文書）の形式と、メモリ上の主要データ構造の一覧 |
| バージョン | 1.3 |
| 作成日 | 2026-11-27 |
| 作成者 | Claude（ドラフト） |
| 承認者 | PO |
| 上位設計 | ← [04_Basic_Design §4.5](../../01_Project_Design/04_Basic_Design.md)、← [05_Feature_List §7.4](../../01_Project_Design/05_Feature_List.md)、← [03_Architecture ADR-009/011/012/013/017](../../01_Project_Design/03_Architecture.md) |

## 1. データモデル設計方針
### 1.1 基本方針
- **DBMS**：使用しない（03 §2.3）。永続化はすべてファイルで行い、本書の「テーブル（TBL）」は **永続化ファイルの形式定義** を指す（詳細設計ゲート0で合意）。
- **正規化**：ファイル単位で自己完結させる（ファイル間の参照は退避の目録 → 退避内容の 1 か所のみ）。
- **文字コード**：IDE が書くファイルはすべて UTF-8（BOM なし）、改行は LF。利用者のファイル（USER_FILE）は BRL-002 に従い、開いたときの BOM・改行を維持する（本書の対象外。→ M 設計の fileio）。
- **書き込み方式**：

| 方式 | 内容 | 適用 |
| -- | -- | -- |
| 原子的置換 | 同じフォルダに `<名前>.tmp-<乱数8桁>` を作成 → 全量書き込み → `FlushFileBuffers` → `MoveFileExW(MOVEFILE_REPLACE_EXISTING \| MOVEFILE_WRITE_THROUGH)`（既存あり：単一の名前変更。既存なしは `MOVEFILE_WRITE_THROUGH` のみ。PO 判断 2026-11-29）（ADR-009） | TBL-001、TBL-002、TBL-003 |
| 追記 | `FILE_APPEND_DATA` で開き、1 記録を 1 回の `WriteFile` で書く | TBL-004 |
| Git 追記 | ファイル末尾に行を追加してコミット（既存行を変更しない：SOD-003） | TBL-005 |
| 新規ファイル | 1 判定 = 1 ファイルを新規作成（既存ファイルを変更しない） | TBL-006 |
| 生成物 | ビルド時に生成し配布物に含める | TBL-007 |

- **時刻**：UTC、ISO 8601 拡張形式・ミリ秒・`Z` 付き（例：`2026-11-27T01:23:45.678Z`）。表示時のみローカル時刻に変換する。
- **パス**：Windows のフルパスを UTF-8 文字列で保存する。区切りは `\`。不正な UTF-16（対になっていないサロゲート）を含むパスは UTF-8 に変換できないため保存せず、該当項目を「パス不明」として扱う（仮置き: Windows でもまれで、`toml` が不正な Unicode を扱えないため。影響は退避内容の元のパスが失われる場合だけで、内容は新規タブとして復元できる）。

### 1.2 命名規約
- **ファイル名**：英小文字・`snake_case` または `kebab-case`、拡張子で形式を示す（`.toml`、`.txt`、`.log`、`.jsonl`、`.md`）。
- **キー名・カラム名**：英小文字 `snake_case`。
- **TBL-ID**：`TBL-001〜`。個別ファイル名は `TBL-xxx_<物理名>.md`。
- **列挙値**：英小文字 `snake_case` の文字列（例：`"light"`、`"over_budget"`）。

### 1.3 共通項目定義
すべてのファイルに共通カラムを付けるのではなく、形式ごとに次を付与する。

| 項目名 | 論理名 | 型 | 制約 | 説明 | 適用 |
| -- | -- | -- | -- | -- | -- |
| schema_version | 形式の版 | 整数 | 1 以上。欠落時は 1 とみなす | 将来の形式変更で旧形式を読み分けるため | TBL-001、TBL-002、TBL-005 |
| written_at / ts | 書き込み日時 | 文字列（ISO 8601 UTC） | 必須 | 記録・更新の日時 | TBL-002、TBL-004、TBL-005、TBL-006 |

楽観ロック用の version、論理削除用の deleted_at は持たない（複数プロセスが同じファイルを更新するのは TBL-001 と TBL-004 だけで、それぞれ §3 の規則で扱う）。

### 1.4 削除方針
| 対象 | 方針 | 契機 |
| -- | -- | -- |
| TBL-001 設定 | 削除しない（初期化は既定値での上書き：FNC-035） | — |
| TBL-002 / TBL-003 退避 | 物理削除（ファイルの内容は機微データ：01 付録C） | 保存成功、「保存せずに閉じる／終了」、復元確認での「破棄」、正常終了（自プロセスのフォルダ）（BRL-007） |
| TBL-004 エラーログ | 物理削除（世代の切り替えで古い世代を削除） | 合計 1 MB の上限（BRL-008） |
| TBL-005 / TBL-006 記録 | 削除しない（無期限、追記のみ：ASM-026、SOD-003）。誤りは訂正記録の追記で扱う | — |
| TBL-007 ライセンス一覧 | リリースごとに生成し直す | ビルド時 |
| 一時ファイル（`*.tmp-*`） | 起動時に、IDE データ領域内の 24 時間以上前の一時ファイルを削除する（仮置き: 原子的置換の途中で強制終了した残骸。24 時間は他プロセスが書き込み中のものを消さないための余裕） | 起動時 |

## 2. データ一覧
### 2.1 永続化データ（TBL）
| TBL-ID | 物理名 | 論理名 | 形式 | 保存場所 | 書き込み方式 | 関連（上位ID） |
| -- | -- | -- | -- | -- | -- | -- |
| TBL-001 | settings | 設定ファイル | TOML | `<データ領域>\settings.toml` | 原子的置換 | FNC-001、FNC-033、FNC-035、SCR-004、IF-009、エンティティ SETTINGS |
| TBL-002 | recovery_manifest | 退避の目録・ロック | TOML ＋ ロックファイル | `<データ領域>\recovery\<instance_id>\manifest.toml`、`lock` | 原子的置換 | FNC-001、FNC-003、FNC-006、FNC-007、SCR-007、BAT-002、エンティティ RECOVERY |
| TBL-003 | recovery_snapshot | 退避内容 | バイナリ（タブの UTF-8 バイト列そのまま） | `<データ領域>\recovery\<instance_id>\tab-<tab_id>.bin` | 原子的置換 | FNC-006、FNC-007、BAT-002、エンティティ RECOVERY |
| TBL-004 | error_log | エラーログ | テキスト（1 行 1 記録） | `<データ領域>\logs\error.log`、`error.1.log` | 追記 | FNC-008、エンティティ ERROR_LOG |
| TBL-005 | measurement_record | 測定記録 | JSON Lines | リポジトリ `perf-records` ブランチの `records/measurements.jsonl` | Git 追記 | FNC-037、FNC-038、RPT-001、RPT-002、BAT-001、BAT-005、IF-006、エンティティ MEASUREMENT_RECORD |
| TBL-006 | decision_record | 判定記録 | Markdown（先頭にメタ情報） | リポジトリ main の `docs/decisions/DEC-<4桁>_<slug>.md` | 新規ファイル | RPT-003、エンティティ DECISION_RECORD |
| TBL-007 | third_party_licenses | 第三者ライセンス一覧 | テキスト | 配布物 `THIRD_PARTY_LICENSES.txt` | 生成物 | FNC-039、FNC-040、RPT-004、BAT-004 |

- `<データ領域>` = `%LOCALAPPDATA%\UltraLightIDE`（`SHGetKnownFolderPath(FOLDERID_LocalAppData)` ＋ 製品フォルダ名）。製品フォルダ名 `UltraLightIDE` は仮置き（根拠: 正式名称は DEP-005 で決定。決定後は定数 1 か所を変えるだけ）。
- データ領域・`recovery`・`logs` フォルダは、必要になった時点で作成する（起動時に作るのは `recovery\<instance_id>` のみ）。
- 単位 #11 の注記（specs/011-recovery-errlog、R-03、R-05、A-002、A-018、A-023）：
  - `<データ領域>` は環境変数 `LOCALAPPDATA`（絶対パスのとき）に製品フォルダ名を付けた値を**先に**使い、無い・相対のときだけ `SHGetKnownFolderPath(FOLDERID_LocalAppData)` を使う（`Win32Paths::data_dir` の 1 か所に集約。結果は `OnceLock` に保持し、フォルダは作らない：M-028 §4.1）。通常の起動で遅延ロードの shell32 を読み込まないため（`LOCALAPPDATA` は OS がサインイン時に同じ既知フォルダから設定する値で、場所は変わらない）。測定・試験は起動する IDE にだけ別の `LOCALAPPDATA` を渡して、利用者の本物のデータ領域から分ける（M-56）。
  - 起動時に作る `recovery\<instance_id>` は、**最初の退避のときに作る**（一度も編集しない起動ではデータ領域に何も書かない）。起動時には作らない。

### 2.2 メモリ上の主要データ構造（永続化しない）
形式（構造体・フィールド）はモジュール設計で定義する。ここでは対応だけを示す。

| エンティティ（04 §4.5） | 主な保持内容 | 上限・解放 | 定義するモジュール設計 |
| -- | -- | -- | -- |
| WINDOW | インスタンス ID、パネル状態、DPI、テーマ | プロセス終了で解放 | app / ui（→ 11_Module_Design） |
| WORKSPACE / TREE_NODE | ルートパス、除外規則、展開済みノード | ワークスペースの置き換え・終了で解放 | core::workspace |
| NAME_INDEX | 相対パスの一覧（内容は持たない） | 初回検索時に作成、ワークスペースの置き換えで解放（ASM-104） | core::workspace |
| TAB / BUFFER / UNDO_HISTORY | パス、状態（BRL-004）、BOM・改行情報、rope、Undo 差分列 | Undo 10,000 操作（BRL-008）、タブを閉じて解放 | core::buffer、core::tabs |
| TERMINAL / SCROLLBACK | セッション状態、グリッド、圧縮行 | 10,000 行（BRL-008）、閉じて解放 | term |

## 3. 共通ルール
### 3.1 データ領域のフォルダ構成
```text
%LOCALAPPDATA%\UltraLightIDE\
├── settings.toml                 TBL-001（全ウィンドウで共有）
├── recovery\
│   └── <instance_id>\            ウィンドウ（プロセス）ごと（SC-004）
│       ├── lock                  TBL-002（所有プロセスが共有なしで開き続ける）
│       ├── manifest.toml         TBL-002
│       └── tab-<tab_id>.bin      TBL-003（未保存タブごと）
└── logs\
    ├── error.log                 TBL-004（現在の世代）
    └── error.1.log               TBL-004（1 つ前の世代）
```

### 3.2 複数プロセスからの同時アクセス
| 対象 | 競合 | 規則 |
| -- | -- | -- |
| TBL-001 | 複数のウィンドウが設定を保存する | 原子的置換で破損は起きない。最後に保存したウィンドウの内容が残る。他のウィンドウは再起動まで自分のメモリ上の設定を使う（仮置き: ASM-029「各ウィンドウは独立」。設定ファイルの変更監視は行わない＝アイドル時の負荷を増やさない） |
| TBL-002 / TBL-003 | なし | 自プロセスのフォルダだけを書く。他プロセスのフォルダは、ロックが解放されている（＝異常終了した）場合だけ読み・削除する（SC-004） |
| TBL-004 | 複数のウィンドウが同時に追記・世代切り替えをする | 名前付きミューテックス `Local\UltraLightIDE.ErrorLog` を取ってから「サイズ確認 → 必要なら世代切り替え → 追記」を行う（→ TBL-004） |

### 3.3 読み込み時の防御
- IDE データ領域のファイルは利用者・他のプログラムが書き換えうる入力として扱い、サイズ上限を超えるもの・解釈できないものは読み込まない（各 TBL の「サイズ上限」）。
- 解釈できない場合の扱いは TBL ごとに定める（設定＝既定値、目録＝復元対象外として通知、ログ＝読み込まない）。

### 3.4 ID・乱数
- `instance_id`：`<起動時刻 UTC yyyyMMddTHHmmssZ>-<PID 10進>-<乱数 8桁 16進>`（例：`20261127T012345Z-12345-9f3a01c2`）。乱数は `BCryptGenRandom` で得る（仮置き: 依存 crate を増やさずに一意性を確保するため）。
  - 単位 #11 の注記（R-06、A-022）：`instance_id` の乱数は `BCryptGenRandom` ではなく、std の `RandomState`（OS の暗号論的乱数で種を作る）のハッシャーに PID と時刻を入れた結果の下位 32 ビット（16 進 8 桁）。新しい OS 呼び出しを増やさず、遅延ロードの bcrypt を読み込まない。目的は同じ秒・同じ PID の再利用による衝突の回避で、これで足りる（D-05 の「依存 crate を増やさない」は満たす）。作るのは最初の退避のとき（上の §2.1 の注記）。
- `tab_id`：プロセス内で 1 から振る連番（u32）。

## 4. ER図
永続化データの関係（メモリ上の構造は 04 §4.5 を参照）。

```mermaid
erDiagram
    DATA_AREA ||--|| SETTINGS_TOML : "TBL-001"
    DATA_AREA ||--o{ RECOVERY_FOLDER : "recovery\<instance_id>"
    RECOVERY_FOLDER ||--|| LOCK_FILE : "TBL-002 lock"
    RECOVERY_FOLDER ||--|| MANIFEST_TOML : "TBL-002"
    MANIFEST_TOML ||--o{ SNAPSHOT_ENTRY : "[[snapshot]]"
    SNAPSHOT_ENTRY ||--|| SNAPSHOT_BIN : "file = tab-<id>.bin（TBL-003）"
    DATA_AREA ||--o{ ERROR_LOG_FILE : "TBL-004（最大2世代）"
    REPOSITORY ||--|| MEASUREMENTS_JSONL : "TBL-005（perf-records ブランチ）"
    MEASUREMENTS_JSONL ||--o{ MEASUREMENT_LINE : "type=measurement"
    MEASUREMENTS_JSONL ||--o{ BASELINE_LINE : "type=baseline"
    MEASUREMENTS_JSONL ||--o{ CORRECTION_LINE : "type=correction"
    BASELINE_LINE }o--|| MEASUREMENT_LINE : "source_id"
    CORRECTION_LINE }o--|| MEASUREMENT_LINE : "target_id"
    REPOSITORY ||--o{ DECISION_MD : "TBL-006 docs/decisions"
    DECISION_MD }o--o{ MEASUREMENT_LINE : "measurement_ids"
```

## 5. 仮置き一覧（ゲート1で一括承認）
| No | 箇所 | 仮置き内容 | 根拠 |
| -- | -- | -- | -- |
| D-01 | §1.1 | 不正な UTF-16 を含むパスは保存せず「パス不明」とする | まれ、`toml` が不正な Unicode を扱えない。内容は失わない |
| D-02 | §1.4 | 24 時間以上前の一時ファイルを起動時に削除 | 強制終了の残骸の回収。書き込み中のものを消さない余裕 |
| D-03 | §2.1 | データ領域のフォルダ名 `UltraLightIDE` | 正式名称は DEP-005。定数 1 か所 |
| D-04 | §3.2 | 設定は最後に保存したウィンドウの内容が残り、他のウィンドウには再起動まで反映しない | ASM-029、アイドル時負荷を増やさない |
| D-05 | §3.4 | instance_id の形式と `BCryptGenRandom` | 依存を増やさず一意 |
| D-06 | TBL-001 | 設定項目・既定値・範囲（テーマ未指定時は OS のアプリモード、フォント既定 `Cascadia Mono` 11pt、除外パターンの文法） | ASM-061、ASM-062、Windows 11 標準フォント |
| D-07 | TBL-001 | IDE からの保存は全項目を書き直す（利用者が書いたコメント・未知の項目は残らない） | 依存を `toml` 1 つに抑える。初期化（FNC-035）と同じ書き方 |
| D-08 | TBL-001 | 設定ファイルの上限 64 KiB、超過は「形式が不正」（BRL-016 C2） | 想定項目数に対し十分。異常に大きいファイルで起動を遅らせない |
| D-09 | TBL-002/003 | 退避内容は rope のバイト列をそのまま保存し、目録にバイト長と FNV-1a 64 ビットのハッシュを記録 | 依存なしで破損を検出できる |
| D-10 | TBL-002 | 復元時は、まず自プロセスの退避フォルダに書き込んでから元の退避内容を削除する | 復元直後の再度の異常終了でも内容を失わない（BREQ-005） |
| D-11 | TBL-004 | 1 記録の上限 2 KiB、2 世代 × 500,000 バイト（合計 ≤ 1,000,000 バイト）、名前付きミューテックスで排他（最大 200 ms 待ち、取れなければ破棄） | BRL-008（合計 1 MB＝10 進）、複数起動（ASM-029）、UI を止めない |
| D-12 | TBL-004 | パニック時のスタックトレースはシンボルなしのアドレス（モジュール名＋オフセット）。PDB は CI の成果物として保管し配布しない | strip=true（ADR-015）、サイズ（NFR-003） |
| D-13 | TBL-005 | 記録の種類（measurement / baseline / correction）、指標名・単位、基準値は PO が baseline 行を追記して確定 | SOD-002（自動測定は基準値を更新しない）、SOD-003 |
| D-14 | TBL-006 | 1 判定 1 ファイル、ID は `DEC-0001` から連番、先頭に YAML 形式のメタ情報 | 追記のみ（SOD-003）、Git の差分で追跡しやすい |
| D-15 | TBL-007 | 生成ツールは cargo-about（BP-102 で正式採用を判定）、crate 名の昇順、同一ライセンス本文は 1 回だけ記載 | ADR-014、サイズ（NFR-006） |
| D-16 | TBL-002 | 目録の件数上限 1,000、超過時は古い順に退避を諦めて W-102 | 異常な状態の防御 |
| D-17 | TBL-002 | 検証に失敗した退避エントリは復元対象から除き W-103。ファイルは削除しない | 破損した退避内容を黙って捨てない |
| D-18 | TBL-003 | 退避ファイルの拡張子は `.bin` | 関連付け起動の防止 |
| D-19 | TBL-003 | 編集で 50 MB を超えたタブも退避する | データ保護を優先（BRL-001 の上限は開く時の判定） |
| D-20 | TBL-004 | 同一プロセスで同じ事象を 1 分以内に繰り返す場合は 1 回だけ記録。書き込みはワーカー経由（UI スレッドのパニック時のみ同期） | ログの埋め尽くし防止、UI スレッドで I/O しない |
| D-21 | TBL-006 | 既存の判定ファイルの変更と、exception の必須項目の欠落を CI で検出する | SOD-003、BRL-019 の機械的な担保 |
| D-22 | TBL-007 | 配布物の文書は UTF-8（BOM 付き）・CRLF | メモ帳で開く利用者向け文書 |
| D-23 | TBL-005 | 追加シナリオ S2D・H1・H2・L1 と指標名の一覧（§2.6、§2.7） | NFR-004、009、012 の測定条件を記録に落とすため |

> 上流 03 §12.5 の未決事項のうち「一時ファイルを作れない場所・リンクの保存時の扱い」は、IF-009 の設計で仮置きとして解消する（→ IF 設計）。

## 改訂履歴
| バージョン | 日付 | 変更内容 | 承認者 |
| -- | -- | -- | -- |
| 0.1 | 2026-11-27 | 初版ドラフト（フェーズ1） | — |
| 1.0 | 2026-11-27 | ゲート1合意（仮置き D-01〜23 を承認） | PO |
| 1.1 | 2026-11-27 | フェーズ4の反映：TBL-004 のログ書き込みスレッドをログ専用スレッドに訂正（11 §1.6） | PO（ゲート4） |
| 1.2 | 2026-11-27 | Phase 0 の結果を反映：TBL-005 の `env.render_backend` の値を `dwrite_gdi` に、`gpu_mem_mb` の扱いを ASM-069 の改訂に合わせて変更 | PO（Phase 0 第 2 回の判断） |
| 1.3 | 2026-11-27 | Phase 0 第 3 回の結果を反映：TBL-005 の `input_latency_ms` を ASM-082 の区間に、`input_latency_e2e_ms` を追加 | PO（Phase 0 第 3 回の判断） |
| 1.4 | 2026-12-03 | 単位 #11（specs/011-recovery-errlog）の実装に合わせて注記（§2.1：データ領域は `LOCALAPPDATA` を先に使う A-023・`recovery\<instance_id>` は最初の退避で作る A-002、§3.4：`instance_id` の乱数は std の `RandomState` A-022） | — |
