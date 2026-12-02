# M-003 workers

← FNC-006、FNC-011、FNC-013、FNC-014、FNC-021、BAT-002、NFR-009、NFR-010、ADR-005、ASM-106、00_Module_Common §1.6 ／ → [M-002 controller](M-002_controller.md)、[M-009 fileio](M-009_fileio.md)、[M-011 workspace](M-011_workspace.md)、[M-014 recovery](M-014_recovery.md)、[M-021 win32_window](M-021_win32_window.md)

## 1. 概要
UI スレッドから重い処理（ファイルの読み込み・保存・列挙、名前一覧の作成、1 MB 超の検索、退避、設定の保存）を受け取り、固定 2 本のワーカースレッドで実行して、結果を `Notify` として UI スレッドへ返す。ワーカーは最初の依頼時に作る（仮置き M-03）。各ジョブは `catch_unwind` で囲み、パニックを `CoreError::Internal` に変える（ASM-106）。

## 2. パッケージ/配置
- **Package**：`ulide-app`
- **File**：`crates/app/src/workers.rs`

## 3. 依存関係 (Dependencies)
- `std::sync::mpsc`、`std::thread::Builder`（スタック 256 KiB：00_Module_Common §1.6）
- `ulide_platform::UiWaker`（M-020）：`PostMessageW(WM_APP_NOTIFY)` を送る小さなトレイト
- `ulide_core`：ジョブの本体（M-009、M-011、M-007、M-013、M-014）

## 4. 公開メソッド/関数定義
### 4.1 Workers::submit

外部変更の `StatTabs` は保存と同じ Io レーンで実行し、一覧の差分に使う `ClassifyPaths` は Scan レーンで実行する（R-04・R-09）。
#### 概要
ジョブを待ち行列に入れる。UI スレッドは待たない。
#### 引数 (Arguments)
| 引数名 | 型 | 必須 | 説明 |
| -- | -- | -- | -- |
| job | `Job` | 〇 | 実行する処理（所有権を移した値だけを持つ） |
| lane | `Lane` | 〇 | `Io`（読み込み・保存・設定・退避）／`Scan`（列挙・名前一覧・検索） |
#### 返り値 (Return Values)
| 型 | 説明 |
| -- | -- |
| `JobId` | 取り消し（`cancel`）用の番号 |
#### 処理フロー/ロジック
1. ワーカーが未作成なら 2 本作る（`ulide-worker-io`、`ulide-worker-scan`）。
2. `lane` に応じたスレッドのチャネルへ送る。`Io` と `Scan` を別スレッドにし、大きなフォルダの列挙中でも保存・退避が待たされないようにする（仮置き M-17: 2 本を用途で固定すると、保存の遅れ（データ保護）を列挙・検索が起こさない）。
3. 同じ `coalesce_key`（例：同じタブの検索、同じフォルダの列挙）を持つ未着手のジョブがあれば、古い方を捨てて新しい方だけ残す。
- 実装の注記（単位 #3）：スレッドはレーンごとに、そのレーンへの最初の依頼で作る（上の 1. のように 2 本を一度には作らない：R-06）。スタックは 256 KiB。
- 単位 #9 の注記（R-03、A-020）：作成・名前変更・ごみ箱への移動・完全削除のジョブは `Lane::Io` に送り、読み込み・保存と順に処理する。完了は `OpDone` または `RecycleDone` で UI に通知する。
- 単位 #11 の注記（specs/011-recovery-errlog、R-02、R-04、A-028）：§5 の `Job::Snapshot`・`Job::RecoveryScan` の代わりに `Job::Recovery { store: Arc<Mutex<Store>>, job: RecoveryJob }` を足す。**常に `Lane::Io`**（`Job::Recovery` が強制し、他のレーンには出せない）で、保存・削除と同じ FIFO で順に処理する。`RecoveryJob` は `SnapshotBatch { items, now_ms }`（1 回の発火で期限を過ぎた複数のタブを 1 ジョブにまとめ、内容を全部書いてから目録を 1 回だけ書く）・`Remove { tabs }`・`Finish { keep }`・`Scan`・`ReadEntry { idx, cand }`・`Discard { idx, cand }`・`Release`（と試験専用の `PerfPanic`）。`ReadEntry`／`Discard` は走査の結果の `Candidate`（`Clone`）をジョブに載せて渡し、ワーカー側に候補の一覧を持たない。結果は `Notify::Recovery(RecoveryNote)`。**目録の正本はワーカー側の `Store`**（`Arc<Mutex<Store>>`。UI の写しをジョブに入れない）で、Io のワーカーだけが触る（例外は OS のシャットダウンのときの UI スレッドでの同期の退避：M-014 §4.9）。ロックが毒された（ジョブがパニックした）場合は `into_inner` で続ける。`Scan` は `recovery\` があるときだけ出すので、跡が無い起動では Io のワーカーのスレッドも作らない。

### 4.2 Workers::cancel
#### 概要
未着手のジョブを捨てる。実行中のジョブには取り消しフラグ（`Arc<AtomicBool>`）を立て、ジョブ側が区切り（5,000 項目、1 MiB ごと）で確認して中断する。
#### 引数 (Arguments)
| 引数名 | 型 | 必須 | 説明 |
| -- | -- | -- | -- |
| id | `JobId` | 〇 | 対象 |

- 単位 #7 の注記（specs/007-find-replace、R-03、A-020）：1 MB 超の検索は §5 の `Job::Search` の代わりに `Job::Find { req, tab, snapshot, query, limit }`（`Lane::Scan`）とし、結果は `Notify::Found`。`req` を `cancels` に登録して（今までは `Load` だけ）前の検索を `cancel` で取り消し、`try_recv` で `Found` を受けたら `req` を `cancels` から外す。
- 実装の注記：新しい「開く」操作は、読み込み中の前のジョブを取り消さない。複数の読み込みは既存の Io レーンに順に並ぶ（FR-014 の置き換え：A-005）。（単位 #4 で実装：specs/004-tab-management R-05）

- 単位 #8 の注記（specs/008-workspace-file-tree、R-01、A-013）：`Lane::Scan` に `Job::ListDir`（5,000 件ごとに `Notify::DirListed`、最後に `last: true` と結果）・`Job::IndexSlice`（100 ms ずつの区切り。続きは UI が結果を受けてから出し直す）・`Job::QueryIndex`（10 万件超の名前の検索）を足した。どれも `req` を `cancels` に登録し、最後の通知で外す。

### 4.3 worker_loop（内部関数）
#### 処理フロー/ロジック
1. チャネルからジョブを受け取る（無ければ待つ。CPU を使わない：NFR-004）。
2. `std::panic::catch_unwind(AssertUnwindSafe(|| job.run(&ctx)))`。
3. 成功：`Notify` を UI 用チャネルへ送り、`waker.wake()`（`PostMessageW`）。
4. パニック：`Notify::Error(CoreError::Internal)` を送り（E-901）、エラーログへ ERROR（M-015）。スレッドは次のジョブへ進む（NFR-010）。
5. 終了要求（`Job::Shutdown`）で抜ける。

### 4.4 Workers::shutdown
#### 概要
両スレッドへ `Shutdown` を送り、最大 1 秒待つ（仮置き M-15）。待ち切れないスレッドはそのままプロセス終了に任せる。

## 5. 内部構造 (Struct/Member)
```rust
pub struct Workers {
    io: Option<Lane_>,          // 遅延作成
    scan: Option<Lane_>,
    notify_tx: Sender<Notify>,
    waker: Arc<dyn UiWaker>,
    next_id: u64,
}
struct Lane_ { tx: Sender<Envelope>, handle: JoinHandle<()> }

pub enum Lane { Io, Scan }

pub enum Job {
    Load { tab: TabId, path: PathBuf, rev: u64 },
    Save { tab: TabId, plan: SavePlan, rev: u64 },
    ListDir { dir: PathBuf, rules: ExcludeRules },
    BuildIndex { root: PathBuf, rules: ExcludeRules },
    Search { tab: TabId, text: RopeSnapshot, query: Query, rev: u64 },
    Snapshot { tab: TabId, text: RopeSnapshot, meta: SnapshotMeta },
    SaveSettings { toml: String },
    DeletePermanently { path: PathBuf },
    RecoveryScan,
    Shutdown,
}

struct Envelope { id: JobId, job: Job, cancel: Arc<AtomicBool>, coalesce_key: Option<CoalesceKey> }
```

## 6. エラーハンドリング
- スレッドを作れない：`CoreError::Internal`（E-901）。その依頼は失敗として返す。
- UI 側チャネルの切断（終了中）：結果を捨ててループを抜ける。
- `PostMessageW` の失敗（ウィンドウ破棄後）：無視する。

## 改訂履歴
| バージョン | 日付 | 変更内容 | 承認者 |
| -- | -- | -- | -- |
| 1.1 | 2026-11-28 | 単位 #3（003-file-open-save）の実装に合わせて注記（レーンごとの遅延作成 R-06、スタック 256 KiB） | — |
| 1.2 | 2026-11-30 | 単位 #7（specs/007-find-replace）の実装に合わせて注記（`Job::Find`・`Notify::Found`・`cancels` への登録 R-03） | — |
| 1.3 | 2026-12-03 | 単位 #11（specs/011-recovery-errlog）の実装に合わせて注記（`Job::Recovery { store, job }` は常に `Lane::Io`、`ReadEntry`／`Discard` は `Candidate` を運ぶ、目録の正本はワーカー側の `Store` A-028） | — |
