# Data Model: 外部変更の検知・反映

型は計画の目安（名前・置き場所は research の R-番号に従う）。すべてメモリだけで、ディスクには書かない（spec FR-033）。

## 1. platform（`crates/platform/src/watch.rs`（新規）、`fs.rs`、`fake.rs`、`ui.rs`）

### 1.1 `FsWatch`（R-01〜R-03、M-020 §4、M-027 §5）

```text
pub struct WatchId(pub u32)
pub enum ChangeKind { Added, Removed, Modified, RenamedFrom, RenamedTo }
pub struct Change { pub rel: PathBuf /* 監視のルートからの相対 */, pub kind: ChangeKind }
pub enum WatchEvent {
    Changed { id: WatchId, changes: Vec<Change>, overflow: bool },   // 150 ms のまとまり（I-09）
    Gone(WatchId),                                                    // 監視のフォルダが消えた（5／NOTIFY_CLEANUP）
    Failed(WatchId, PlatformError),                                   // 次の発行の失敗・スレッドのパニック
}
pub type WatchSink   = Arc<dyn Fn(WatchEvent) + Send + Sync>;
pub type WatchFilter = Arc<dyn Fn(WatchId, &Path /* rel */) -> bool + Send + Sync>;   // false は捨てる（I-10）

pub trait FsWatch: Send {
    fn watch(&mut self, dir: &Path, recursive: bool) -> Result<WatchId, PlatformError>;
    fn unwatch(&mut self, id: WatchId);
    fn set_filter(&mut self, f: WatchFilter);
    fn shutdown(&mut self);                     // 全監視を外してスレッドを終える（最大 1 秒待つ）
    fn thread_running(&self) -> bool;           // probe・テスト用
}
```

| 定数 | 値 | 根拠 |
| -- | -- | -- |
| `BATCH_WINDOW` | 150 ms | I-09 |
| `BATCH_CAP` | 4,096 項目（まとめ表のパスの数） | 超えたら overflow（R-02、A-020） |
| `ROOT_BUFFER` | 64 KiB | IF-002 §3 |
| `FOLDER_BUFFER` | 4 KiB | R-14、A-019 |
| `WATCH_STACK` | 64 KiB | 00_Module_Common §1.6 |

- まとめ表の規則：同じ相対パスは最後の種類で上書きし、直後の `Modified` では名前の追加・削除・変更を上書きしない。`Added` の後の `Removed` は項目ごと消し、`Removed` の後の `Added` は `Modified` にする。`RenamedFrom` と `RenamedTo` はそれぞれのパスで記録する。
- 監視対象の親を開ける場合は、その直下のディレクトリ名に限った補助監視を同じ完了ポートとスレッドに登録する。監視対象の旧パスが名前変更で消失した場合は `Gone` を通知する（R-14、試作 T002）。
- `fs::is_atomic_temp_name(name: &OsStr) -> bool`：元の名前に `.tmp-` と ASCII の16進数字8桁が続く名前（既存の保存処理が生成する名前と同じ。R-10）。

### 1.2 `FakeWatch`（`feature = "fake"`）

- `watch`／`unwatch` の呼び出しを記録（`calls: Vec<(String, bool /* recursive */)>`）、`fail_next(kind)`、`emit(WatchEvent)` でシンクへ直接送る、`active() -> Vec<(WatchId, PathBuf, bool)>`。

### 1.3 測定用（`ULIDE_PERF_READY` のときだけ）

- `WatchProbe { thread: bool, targets: u32, root_ok: bool, batches: u64, overflows: u64, stat_jobs: u64, reloads: u64, dir_reloads: u64 }`、
  `ConflictBarProbe { visible: bool, busy: bool, keep: RectDip, reload: RectDip }`、`TabProbeItem` に `conflict: bool`・`confirm_next: bool`（`missing` は単位 #9）。
- `PerfMark::FsApply`（変更の反映の後の最初の描画）。`WindowHandler::probe_watch()`／`probe_conflict_bar()`（既定 `None`）。
- `WM_APP + 0x53`：wParam 1＝次のまとまりを overflow にする（`WindowHandler::perf_force_overflow`）。

## 2. core（`crates/core/src/external_change.rs`（新規）、`tabs.rs`、`fileio.rs`、`workspace/fs_apply.rs`（新規）、`workspace/index.rs`）

### 2.1 判定（R-05、BRL-005）

```text
pub struct TabFacts { pub dirty: bool, pub conflict: bool, pub missing: bool, pub reloading: bool,
                      pub baseline: Option<Baseline>, pub ack: Option<Baseline> }
pub enum StatResult { Ok(FileStat), Err(ErrorKind) }      // NotFound は Ok(exists=false) で来る（FsOps::stat の約束）
pub enum Decision { Nothing, Reload, Conflict, MarkMissing, ClearMissing, Defer }
pub fn decide(f: &TabFacts, s: &StatResult) -> Decision
```

### 2.2 タブの状態（R-11、M-010 §5）

| フィールド（`Tab`） | 型 | 説明 |
| -- | -- | -- |
| `missing` | `bool` | 単位 #9（A-001）。外部の削除・名前変更でも立つ |
| `conflict` | `bool` | 競合（BRL-005 C2）。バーで選ぶか保存の成功まで |
| `confirm_on_next_save` | `bool` | 「保持」の後（02 §7.3） |
| `ack` | `Option<Baseline>` | 「保持」の時点のディスクの値（A-013） |

表示上の状態（優先順）：`missing` → `[ディスク上に無し]`＋取り消し線、`conflict` → `●` `⚠`、`is_dirty()` → `●`。`needs_close_confirm = is_dirty() || conflict || missing`。

| 操作（`Tabs`） | 遷移 |
| -- | -- |
| `mark_conflict(id)` | 未保存 → 競合（`missing` を解く） |
| `keep_mine(id, ack)` | 競合 → 未保存、`confirm_on_next_save = true`、`ack = Some(ack)` |
| `reload(id, Loaded) -> ReloadApplied { line, col }` | 保存済み・競合・無し → 保存済み（内容の置き換え、カーソル (行,列) の保持・切り詰め、選択の解除、`top_line` の切り詰め、Undo の消去、`baseline`・`saved_state`・`read_only`・`final_path`、`Highlighter` を新しく、`conflict`・`missing`・`confirm_on_next_save`・`ack` を解く） |
| `set_baseline_only(id, b)` | 状態はそのまま、`baseline = b`（M-27） |
| `mark_missing(ids)`／`clear_missing(id)` | 単位 #9。`mark_missing` は `conflict` も解く |
| `on_saved` | 既存に加えて `conflict`・`confirm_on_next_save`・`ack`・`missing` を解く |

`fileio::plan_save`：`Overwrite` かつ `confirm_on_next_save` → `SaveDecision::NeedConfirmExternal`（R-12）。

### 2.3 監視の対象（R-06）

```text
pub fn wanted_folders(root: Option<&Path>, rules: Option<&ExcludeRules>, tabs: &Tabs, paths: &dyn Paths) -> Vec<PathBuf>  // 重複なし、same_path で比較
pub struct WatchSet { pub root: Option<(WatchId, PathBuf)>, pub folders: Vec<(PathBuf, WatchId)> }
pub fn diff(current: &[(PathBuf, WatchId)], wanted: &[PathBuf], paths) -> (Vec<PathBuf> /* 足す */, Vec<WatchId> /* 外す */)
```

### 2.4 IDE 自身の変更の記録（R-10）

```text
pub enum SelfKind { Created, Removed, Renamed { to: PathBuf } }
pub struct SelfChanges { entries: Vec<(PathBuf, SelfKind, Instant)> }    // 上限 256、寿命 2 秒（次のまとまりの処理で掃除）
fn record(&mut self, path, kind, now)
fn take_matching(&mut self, abs: &Path, kind: ChangeKind, now, paths) -> bool     // 一致したら 1 回だけ消費して true
```

### 2.5 ツリー・一覧（R-07、R-09）

```text
pub struct TreePlan { pub reload: Vec<NodeId>, pub root_gone: bool }
pub fn plan_tree(tree: &Tree, changes: &[Change], overflow: bool) -> TreePlan   // 冪等：既にある作成・無い削除は空振り
pub struct DirReloadState { running: HashSet<NodeId>, again: HashSet<NodeId> }  // フォルダごとの「実行中 1 ＋ 追加 1」
pub struct IndexPlan { pub remove: Vec<(String, String)>, pub remove_dirs: Vec<String>, pub classify: Vec<String /* rel */>, pub rebuild: bool }
pub fn plan_index(index_state: IndexState, changes: &[Change], overflow: bool) -> IndexPlan   // INDEX_DIFF_MAX = 2,000 超えで rebuild
NameIndex::insert_if_absent(rel_dir, name) -> bool
```

`Workspace` に `root_missing: bool`、`dir_reload: DirReloadState`、`index_stale_after_build: bool` を足す。

## 3. ui（`crates/ui/src/overlays/conflict_bar.rs`（新規）、`shell.rs`、`shell/tabbar.rs`、`command.rs`、`keymap.rs`、`messages.rs`）

| 追加 | 内容 |
| -- | -- |
| `ConflictBar { busy: bool, hover: Option<ConflictBtn> }` | `layout(rect, measure) -> ConflictLayout { text, keep, reload }`、`paint`、`hit(pt) -> Option<ConflictBtn>`。高さ `CONFLICT_BAR_H = 32.0` |
| `Shell` のレイアウト | `conflict: Option<RectDip>`（`conflict_bar = true` のとき） |
| `TabItem.conflict` | `⚠`（warning 色）。`TabItem.missing` は単位 #9 |
| `Command::ConflictKeep`／`ConflictReload` | Alt+K／Alt+R（エディタ領域、`ctx.active_conflict && !ctx.conflict_busy`） |
| `CommandContext.active_conflict`・`conflict_busy` | |
| `messages` | `C010_TEXT`、`BTN_KEEP`「IDE の内容を保持(K)」、`BTN_RELOAD`「ディスクから再読み込み(R)」、`NOTICE_W201`、`i001(name)`、ルートの「（ディスク上に無し）」 |
| `Notice` | `warning: bool` を足す（W- は時間で消さない：S-02。I-001 は `NOTICE_MS`） |

## 4. app（`crates/app/src/external_flow.rs`（新規）、`watch_flow.rs`（新規）、`workers.rs`、`controller.rs`、`main.rs`）

### 4.1 ジョブと通知

| Job | Lane | Notify |
| -- | -- | -- |
| `StatTabs { req, items: Vec<(u32 /* TabId */, PathBuf)> }` | Io | `TabsStat { req, results: Vec<(u32, Result<FileStat, ErrorKind>)> }` |
| `Load { req, path, … }`（既存） | Io | `Loaded`（`external_flow` の `req` なら再読み込み） |
| `ClassifyPaths { req, rev, root, rels: Vec<String> }` | Scan | `Classified { req, rev, files: Vec<(String, String)>, dirs: Vec<String> }` |
| `ListDir`・`IndexSlice`（単位 #8） | Scan | 既存 |
| — | （監視スレッド） | `FsChanged(WatchEvent)` |

`Workers::notifier() -> (Sender<Notify>, Arc<dyn UiWaker>)`（シンクの作成用）。

### 4.2 `ExternalFlow`（副作用なしの状態機械、R-11）

| フィールド | 型 | 説明 |
| -- | -- | -- |
| `stat_req` | `HashMap<u64, Vec<u32>>` | 出した `StatTabs` |
| `reloads` | `HashMap<TabId, Reloading { req, state_id: u64, from_bar: bool, stat: Baseline, recheck: bool }>` | タブごとに 1 つ（A-015） |
| `pending_notice` | `Option<(TabId, String)>` | 同じ処理で再読み込みしたタブの I-001（A-008） |

入力：`FsTabs(Vec<TabId>)`・`TabsStat`・`Loaded`・`ConflictKeep(id)`・`ConflictReload(id)`。出力（`XEffect`）：`SubmitStat`・`SubmitLoad`・`ApplyReload`・`MarkConflict`・
`MarkMissing`・`ClearMissing`・`SetBaselineOnly`・`ShowError`・`ShowProgress`・`Notice(I-001)`・`Invalidate`。

### 4.3 `WatchFlow`（R-06〜R-10、R-14）

| フィールド | 型 | 説明 |
| -- | -- | -- |
| `watch` | `Option<Box<dyn FsWatch>>` | 最初の監視で作る |
| `set` | `WatchSet` | 現在の監視 |
| `self_changes` | `SelfChanges` | R-10 |
| `w201_root_shown`・`w201_folder_shown` | `bool` | A-012 |
| `force_overflow` | `bool` | 測定用（`WM_APP + 0x53`） |
| `stats` | `WatchProbe` の計数 | probe 用 |

`AppState` に `watch: WatchFlow`、`external: ExternalFlow` を足す。
