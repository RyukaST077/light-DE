//! 開いているファイルに対する IDE 外部の変更の判定。

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ulide_platform::ErrorKind;
use ulide_platform::fs::{Baseline, FileStat, Paths};
use ulide_platform::watch::{ChangeKind, WatchId};

use crate::tabs::Tabs;
use crate::workspace::exclude::ExcludeRules;

/// BRL-005 の判定で参照するタブ状態（M-012 §4.1）。
#[derive(Clone, Copy, Debug, Default)]
pub struct TabFacts {
    pub dirty: bool,
    pub conflict: bool,
    pub missing: bool,
    pub reloading: bool,
    pub baseline: Option<Baseline>,
    pub ack: Option<Baseline>,
}

/// ワーカーが取得したディスクの状態（M-012 §4.1）。
#[derive(Clone, Copy, Debug)]
pub enum StatResult {
    Ok(FileStat),
    Err(ErrorKind),
}

/// 外部変更に対するタブの遷移（BRL-005、R-05）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Nothing,
    Reload,
    Conflict,
    MarkMissing,
    ClearMissing,
    Defer,
}

/// BRL-005 の条件を上から順に適用する。編集・ディスクへの書き込みは行わない。
pub fn decide(facts: &TabFacts, stat: &StatResult) -> Decision {
    use Decision::*;
    let value = match stat {
        StatResult::Ok(stat) if stat.exists && !stat.is_dir => stat.baseline(),
        StatResult::Ok(_) | StatResult::Err(ErrorKind::NotFound) => {
            return if facts.missing { Nothing } else { MarkMissing };
        }
        StatResult::Err(_) => return Nothing,
    };
    if facts.reloading {
        Defer
    } else if facts.baseline == Some(value) {
        if facts.missing { ClearMissing } else { Nothing }
    } else if facts.ack == Some(value) || facts.conflict {
        Nothing
    } else if facts.dirty {
        Conflict
    } else {
        Reload
    }
}

/// 再帰監視が受け持たないタブの親フォルダ（R-06、M-012）。
pub fn wanted_folders(
    root: Option<&Path>,
    rules: Option<&ExcludeRules>,
    tabs: &Tabs,
    paths: &dyn Paths,
) -> Vec<PathBuf> {
    let mut wanted: Vec<PathBuf> = Vec::new();
    for file in tabs.iter().filter_map(|tab| tab.path.as_deref()) {
        let Some(parent) = file.parent() else {
            continue;
        };
        let covered = root.is_some_and(|root| {
            file.ancestors()
                .skip(1)
                .find(|ancestor| paths.same_path(ancestor, root))
                .and_then(|ancestor| file.strip_prefix(ancestor).ok())
                .is_some_and(|relative| !rules.is_some_and(|rules| excluded(relative, rules)))
        });
        if !covered && !wanted.iter().any(|folder| paths.same_path(folder, parent)) {
            wanted.push(parent.to_path_buf());
        }
    }
    wanted
}

/// 相対パス自身か、その途中のディレクトリが除外されるか（IF-002 §3）。
pub fn excluded(relative: &Path, rules: &ExcludeRules) -> bool {
    let mut directory = String::new();
    for component in relative.components() {
        let name = component.as_os_str().to_string_lossy();
        if rules.is_excluded(&directory, &name) {
            return true;
        }
        if !directory.is_empty() {
            directory.push('/');
        }
        directory.push_str(&name);
    }
    false
}

/// 現在登録済みの再帰ルートと非再帰フォルダ（R-06、M-012）。
#[derive(Debug, Default)]
pub struct WatchSet {
    pub root: Option<(WatchId, PathBuf)>,
    pub folders: Vec<(PathBuf, WatchId)>,
}

/// 追加すべきフォルダと削除すべき監視の差分（R-06）。
pub fn diff(
    current: &[(PathBuf, WatchId)],
    wanted: &[PathBuf],
    paths: &dyn Paths,
) -> (Vec<PathBuf>, Vec<WatchId>) {
    let add = wanted
        .iter()
        .filter(|folder| !current.iter().any(|(old, _)| paths.same_path(old, folder)))
        .cloned()
        .collect();
    let remove = current
        .iter()
        .filter(|(folder, _)| !wanted.iter().any(|new| paths.same_path(new, folder)))
        .map(|(_, id)| *id)
        .collect();
    (add, remove)
}

/// IDE 自身が完了させた名前の変更（R-10）。
pub enum SelfKind {
    Created,
    Removed,
    Renamed { to: PathBuf },
}

struct SelfEntry {
    path: PathBuf,
    kind: SelfKind,
    at: Instant,
    from_seen: bool,
    to_seen: bool,
}

/// 直近の IDE 自身の変更を、一度だけツリー・名前一覧の通知と照合する（M-012、R-10）。
#[derive(Default)]
pub struct SelfChanges {
    entries: VecDeque<SelfEntry>,
}

impl SelfChanges {
    const CAP: usize = 256;
    const TTL: Duration = Duration::from_secs(2);

    /// 記録が無いか
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// IDE 自身の操作を記録する（上限 256、古いものから捨てる：R-10、US5）
    pub fn record(&mut self, path: PathBuf, kind: SelfKind, at: Instant) {
        if self.entries.len() == Self::CAP {
            self.entries.pop_front();
        }
        self.entries.push_back(SelfEntry {
            path,
            kind,
            at,
            from_seen: false,
            to_seen: false,
        });
    }

    /// 2 秒より古い記録を捨てる。タイマーではなく次のまとまりの処理で呼ぶ（US8）
    pub fn prune(&mut self, now: Instant) {
        while self
            .entries
            .front()
            .is_some_and(|entry| now.saturating_duration_since(entry.at) > Self::TTL)
        {
            self.entries.pop_front();
        }
    }

    /// 通知に一致する記録を消費して true（ツリー・一覧の読み直しを省く。タブの振り分けには使わない：SE08）
    pub fn take_matching(
        &mut self,
        abs: &Path,
        change: ChangeKind,
        now: Instant,
        paths: &dyn Paths,
    ) -> bool {
        self.prune(now);
        use ChangeKind::{Added, Removed, RenamedFrom, RenamedTo};
        for (index, entry) in self.entries.iter_mut().enumerate() {
            let consumed = match (&entry.kind, change) {
                (SelfKind::Created, Added | RenamedTo) | (SelfKind::Removed, Removed)
                    if paths.same_path(abs, &entry.path) =>
                {
                    true
                }
                (SelfKind::Renamed { .. }, RenamedFrom)
                    if !entry.from_seen && paths.same_path(abs, &entry.path) =>
                {
                    entry.from_seen = true;
                    entry.to_seen
                }
                (SelfKind::Renamed { to }, RenamedTo)
                    if !entry.to_seen && paths.same_path(abs, to) =>
                {
                    entry.to_seen = true;
                    entry.from_seen
                }
                _ => continue,
            };
            if consumed {
                self.entries.remove(index);
            }
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buffer::{Buffer, Eol};
    use crate::fileio::Loaded;
    use crate::tabs::TabId;
    use ulide_platform::fake::FakePaths;
    use ulide_platform::fs::Baseline;

    #[test]
    fn se01_creation_is_consumed_once() {
        let time = Instant::now();
        let paths = FakePaths::new();
        let mut changes = SelfChanges::default();
        let path = PathBuf::from("C:/ws/a.rs");
        changes.record(path.clone(), SelfKind::Created, time);
        assert!(changes.take_matching(&path, ChangeKind::Added, time, &paths));
        assert!(!changes.take_matching(&path, ChangeKind::Added, time, &paths));
    }

    #[test]
    fn se02_deletion_is_recognized() {
        let time = Instant::now();
        let paths = FakePaths::new();
        let mut changes = SelfChanges::default();
        let path = PathBuf::from("C:/ws/a.rs");
        changes.record(path.clone(), SelfKind::Removed, time);
        assert!(changes.take_matching(&path, ChangeKind::Removed, time, &paths));
    }

    #[test]
    fn se03_both_rename_ends_are_consumed_once() {
        let time = Instant::now();
        let paths = FakePaths::new();
        let mut changes = SelfChanges::default();
        let path = PathBuf::from("C:/ws/a.rs");
        let to = PathBuf::from("C:/ws/b.rs");
        changes.record(path.clone(), SelfKind::Renamed { to: to.clone() }, time);
        assert!(changes.take_matching(&to, ChangeKind::RenamedTo, time, &paths));
        assert!(!changes.take_matching(&to, ChangeKind::RenamedTo, time, &paths));
        assert!(changes.take_matching(&path, ChangeKind::RenamedFrom, time, &paths));
        assert!(changes.is_empty());
    }

    #[test]
    fn se04_wrong_kind_is_not_consumed() {
        let time = Instant::now();
        let paths = FakePaths::new();
        let mut changes = SelfChanges::default();
        let path = PathBuf::from("C:/ws/a.rs");
        changes.record(path.clone(), SelfKind::Created, time);
        assert!(!changes.take_matching(&path, ChangeKind::Removed, time, &paths));
    }

    #[test]
    fn se05_expired_entries_are_pruned() {
        let time = Instant::now();
        let paths = FakePaths::new();
        let mut changes = SelfChanges::default();
        let path = PathBuf::from("C:/ws/a.rs");
        changes.record(path.clone(), SelfKind::Created, time);
        assert!(!changes.take_matching(
            &path,
            ChangeKind::Added,
            time + Duration::from_millis(2100),
            &paths
        ));
        assert!(changes.is_empty());
    }

    #[test]
    fn se06_capacity_evicts_oldest_entry() {
        let time = Instant::now();
        let paths = FakePaths::new();
        let mut changes = SelfChanges::default();
        let path = PathBuf::from("C:/ws/a.rs");
        changes.record(path.clone(), SelfKind::Created, time);
        for n in 0..256 {
            changes.record(
                PathBuf::from(format!("C:/ws/{n}.txt")),
                SelfKind::Created,
                time,
            );
        }
        assert_eq!(changes.entries.len(), 256);
        assert!(!changes.take_matching(&path, ChangeKind::Added, time, &paths));
    }

    #[test]
    fn se07_comparison_uses_os_case_rules() {
        let time = Instant::now();
        let paths = FakePaths::new();
        let mut changes = SelfChanges::default();
        let path = PathBuf::from("C:/ws/a.rs");
        changes.record(path, SelfKind::Created, time);
        assert!(changes.take_matching(Path::new("C:/WS/A.RS"), ChangeKind::Added, time, &paths));
    }

    #[test]
    fn se08_contents_change_is_not_suppressed() {
        let time = Instant::now();
        let paths = FakePaths::new();
        let mut changes = SelfChanges::default();
        let path = PathBuf::from("C:/ws/a.rs");
        changes.record(path.clone(), SelfKind::Created, time);
        assert!(!changes.take_matching(&path, ChangeKind::Modified, time, &paths));
    }

    const B: Baseline = Baseline { mtime: 1, size: 1 };
    const A: Baseline = Baseline { mtime: 2, size: 1 };
    const X: Baseline = Baseline { mtime: 3, size: 5 };
    const FOUND_B: StatResult = found(B);
    const FOUND_A: StatResult = found(A);
    const FOUND_X: StatResult = found(X);
    const MISSING: StatResult = StatResult::Ok(FileStat {
        exists: false,
        is_dir: false,
        readonly_attr: false,
        mtime: 0,
        size: 0,
    });

    const fn found(value: Baseline) -> StatResult {
        StatResult::Ok(FileStat {
            exists: true,
            is_dir: false,
            readonly_attr: false,
            mtime: value.mtime,
            size: value.size,
        })
    }

    fn facts() -> TabFacts {
        TabFacts {
            baseline: Some(B),
            ..TabFacts::default()
        }
    }

    macro_rules! decision_cases {
        ($($id:ident: $facts:expr, $stat:expr => $decision:ident;)*) => {
            $(#[test]
              fn $id() { assert_eq!(decide(&$facts, &$stat), Decision::$decision); })*
        }
    }

    decision_cases! {
        ec01_brl005_c1_saved_modified_reloads: facts(), FOUND_X => Reload;
        ec02_brl005_c1_read_only_reloads: facts(), StatResult::Ok(FileStat { exists: true, readonly_attr: true, mtime: X.mtime, ..FileStat::default() }) => Reload;
        ec03_brl005_c2_unsaved_modified_becomes_conflict: TabFacts { dirty: true, ..facts() }, FOUND_X => Conflict;
        ec04_brl005_c2_existing_conflict_stays: TabFacts { dirty: true, conflict: true, ..facts() }, FOUND_X => Nothing;
        ec05_brl005_c3_deleted_saved_tab_stays_open: facts(), MISSING => MarkMissing;
        ec06_brl005_c3_deleted_dirty_tab_stays_open: TabFacts { dirty: true, ..facts() }, MISSING => MarkMissing;
        ec07_brl005_c3_deleted_conflict_is_missing: TabFacts { dirty: true, conflict: true, ..facts() }, MISSING => MarkMissing;
        ec08_brl005_c3_replaced_by_directory_is_missing: facts(), StatResult::Ok(FileStat { exists: true, is_dir: true, ..FileStat::default() }) => MarkMissing;
        ec09_brl005_c3_existing_missing_stays: TabFacts { missing: true, ..facts() }, MISSING => Nothing;
        ec10_restored_exact_baseline_clears_missing: TabFacts { missing: true, ..facts() }, FOUND_B => ClearMissing;
        ec11_restored_modified_file_reloads: TabFacts { missing: true, ..facts() }, FOUND_X => Reload;
        ec12_restored_modified_file_conflicts_if_dirty: TabFacts { dirty: true, missing: true, ..facts() }, FOUND_X => Conflict;
        ec13_save_echo_is_ignored: facts(), FOUND_B => Nothing;
        ec14_unchanged_disk_does_not_conflict: TabFacts { dirty: true, ..facts() }, FOUND_B => Nothing;
        ec15_acknowledged_disk_baseline_is_ignored: TabFacts { dirty: true, ack: Some(A), ..facts() }, FOUND_A => Nothing;
        ec16_new_change_after_ack_conflicts: TabFacts { dirty: true, ack: Some(A), ..facts() }, FOUND_X => Conflict;
        ec17_in_flight_reload_defers_new_stat: TabFacts { reloading: true, ..facts() }, FOUND_X => Defer;
        ec18_permission_failure_preserves_state: facts(), StatResult::Err(ErrorKind::PermissionDenied) => Nothing;
    }

    fn open(tabs: &mut Tabs, path: &str) -> TabId {
        tabs.open_loaded(
            PathBuf::from(path),
            Loaded {
                buffer: Buffer::new_untitled(Eol::Lf),
                final_path: PathBuf::from(path),
                baseline: Baseline::default(),
                read_only: false,
            },
        )
    }

    fn tabs_with(files: &[&str]) -> Tabs {
        let mut tabs = Tabs::with_startup(Eol::Lf);
        for file in files {
            open(&mut tabs, file);
        }
        tabs
    }

    #[test]
    fn wt01_shares_one_watch_for_each_parent_folder() {
        let tabs = tabs_with(&["C:/a/x.txt", "C:/a/y.txt", "D:/b/z.txt"]);
        let folders = wanted_folders(None, None, &tabs, &FakePaths::new());
        assert_eq!(folders, [PathBuf::from("C:/a"), PathBuf::from("D:/b")]);
    }

    #[test]
    fn wt02_the_recursive_root_covers_its_descendants() {
        let tabs = tabs_with(&["C:/ws/src/m.rs"]);
        assert!(
            wanted_folders(Some(Path::new("C:/ws")), None, &tabs, &FakePaths::new()).is_empty()
        );
    }

    #[test]
    fn wt03_root_comparison_ignores_case() {
        let tabs = tabs_with(&["C:/WS/SRC/m.rs"]);
        let rules = ExcludeRules::default();
        assert!(
            wanted_folders(
                Some(Path::new("C:/ws")),
                Some(&rules),
                &tabs,
                &FakePaths::new()
            )
            .is_empty()
        );
    }

    #[test]
    fn wt04_similar_name_outside_root_needs_its_own_watch() {
        let tabs = tabs_with(&["C:/ws2/m.rs"]);
        let folders = wanted_folders(Some(Path::new("C:/ws")), None, &tabs, &FakePaths::new());
        assert_eq!(folders, [PathBuf::from("C:/ws2")]);
    }

    #[test]
    fn wt05_excluded_descendant_needs_its_own_watch() {
        let tabs = tabs_with(&["C:/WS/target/gen.rs"]);
        let rules = ExcludeRules::from_list(&["target".into()]);
        let folders = wanted_folders(
            Some(Path::new("C:/ws")),
            Some(&rules),
            &tabs,
            &FakePaths::new(),
        );
        assert_eq!(folders, [PathBuf::from("C:/WS/target")]);
    }

    #[test]
    fn wt06_git_metadata_needs_its_own_watch() {
        let tabs = tabs_with(&["C:/ws/.git/COMMIT_EDITMSG"]);
        let rules = ExcludeRules::default();
        let folders = wanted_folders(
            Some(Path::new("C:/ws")),
            Some(&rules),
            &tabs,
            &FakePaths::new(),
        );
        assert_eq!(folders, [PathBuf::from("C:/ws/.git")]);
    }

    #[test]
    fn wt07_untitled_tab_does_not_start_a_watch() {
        let tabs = tabs_with(&[]);
        assert!(wanted_folders(None, None, &tabs, &FakePaths::new()).is_empty());
    }

    #[test]
    fn wt08_closing_the_last_tab_releases_its_watch() {
        let mut tabs = Tabs::with_startup(Eol::Lf);
        let id = open(&mut tabs, "C:/a/x.txt");
        let paths = FakePaths::new();
        let current = [(PathBuf::from("C:/A"), WatchId(12))];
        assert_eq!(
            diff(&current, &wanted_folders(None, None, &tabs, &paths), &paths),
            (vec![], vec![])
        );
        tabs.close(id);
        let wanted = wanted_folders(None, None, &tabs, &paths);
        assert_eq!(diff(&current, &wanted, &paths), (vec![], vec![WatchId(12)]));
    }

    #[test]
    fn wt09_save_as_switches_the_watched_parent() {
        let mut tabs = Tabs::with_startup(Eol::Lf);
        let id = open(&mut tabs, "C:/a/x.txt");
        tabs.get_mut(id).unwrap().on_saved(
            PathBuf::from("D:/b/x.txt"),
            Baseline::default(),
            0,
            true,
        );
        let paths = FakePaths::new();
        let current = [(PathBuf::from("C:/a"), WatchId(12))];
        let wanted = wanted_folders(None, None, &tabs, &paths);
        assert_eq!(
            diff(&current, &wanted, &paths),
            (vec![PathBuf::from("D:/b")], vec![WatchId(12)])
        );
    }

    #[test]
    fn wt10_opening_a_root_releases_its_redundant_nonrecursive_watch() {
        let tabs = tabs_with(&["C:/ws/a.rs"]);
        let paths = FakePaths::new();
        let current = [(PathBuf::from("C:/ws"), WatchId(12))];
        let wanted = wanted_folders(Some(Path::new("C:/ws")), None, &tabs, &paths);
        assert_eq!(diff(&current, &wanted, &paths), (vec![], vec![WatchId(12)]));
    }

    #[test]
    fn wt11_switching_root_keeps_open_tabs_in_the_old_root_watched() {
        let tabs = tabs_with(&["C:/ws/a.rs"]);
        let paths = FakePaths::new();
        let wanted = wanted_folders(Some(Path::new("C:/other")), None, &tabs, &paths);
        assert_eq!(wanted, [PathBuf::from("C:/ws")]);
    }

    #[cfg(windows)]
    #[test]
    fn wt12_extended_paths_use_the_same_ancestor_rules() {
        let tabs = tabs_with(&[
            r"\\?\C:\WORKSPACE\long-folder-name\m.rs",
            r"\\?\C:\WORKSPACE2\long-folder-name\n.rs",
        ]);
        let folders = wanted_folders(
            Some(Path::new(r"\\?\C:\Workspace")),
            None,
            &tabs,
            &FakePaths::new(),
        );
        assert_eq!(
            folders,
            [PathBuf::from(r"\\?\C:\WORKSPACE2\long-folder-name")]
        );
    }
}
