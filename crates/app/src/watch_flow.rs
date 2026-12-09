//! 監視するフォルダーの管理と変更通知の振り分け。

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ulide_core::external_change::{
    SelfChanges, SelfKind, WatchSet, diff, excluded, wanted_folders,
};
use ulide_core::git::{is_dot_git_trigger, is_git_dir_trigger_path};
use ulide_core::tabs::{TabId, Tabs};
use ulide_core::workspace::ExcludeRules;
use ulide_platform::PlatformError;
use ulide_platform::fs::Paths;
use ulide_platform::watch::{Change, FsWatch, WatchFilter, WatchId, WatchSink};

use crate::workers::{Notify, Workers};

const TAB_DIFF_MAX: usize = 2_000;

/// 最初の監視の依頼で `FsWatch` を作る（本番は `Win32FsWatch`、テストは `FakeWatch`、測定用の OFF／FAIL：A-021）
pub(crate) type WatchFactory = Box<dyn Fn(WatchSink, WatchFilter) -> Box<dyn FsWatch>>;

/// ワークスペースと開いているタブから OS の監視対象を管理する（M-012、R-06）。
#[derive(Default)]
pub(crate) struct WatchFlow {
    pub(crate) watch: Option<Box<dyn FsWatch>>,
    pub(crate) set: WatchSet,
    pub(crate) git_dir: Option<(WatchId, PathBuf)>,
    pub(crate) git_active: bool,
    pub(crate) registration_errors: Vec<(bool, PlatformError)>,
    pub(crate) force_overflow: bool,
    pub(crate) batches: u64,
    pub(crate) overflows: u64,
    pub(crate) stat_jobs: u64,
    pub(crate) reloads: u64,
    pub(crate) dir_reloads: u64,
    warned_root: Option<u64>,
    warned_external: bool,
    own_changes: SelfChanges,
    factory: Option<WatchFactory>,
}

impl WatchFlow {
    pub(crate) fn set_factory(&mut self, factory: WatchFactory) {
        self.factory = Some(factory);
    }

    pub(crate) fn enabled(&self) -> bool {
        self.factory.is_some()
    }

    pub(crate) fn record(&mut self, path: &Path, kind: SelfKind) {
        if self.watch.is_some() {
            self.own_changes
                .record(path.to_path_buf(), kind, std::time::Instant::now());
        }
    }

    pub(crate) fn external_names<'a>(
        &mut self,
        paths: &dyn Paths,
        root: &Path,
        changes: &'a [Change],
    ) -> Cow<'a, [Change]> {
        let now = std::time::Instant::now();
        self.own_changes.prune(now);
        if self.own_changes.is_empty() {
            return Cow::Borrowed(changes);
        }
        Cow::Owned(
            changes
                .iter()
                .filter(|change| {
                    !self.own_changes.take_matching(
                        &root.join(&change.rel),
                        change.kind,
                        now,
                        paths,
                    )
                })
                .cloned()
                .collect(),
        )
    }

    pub(crate) fn sync(
        &mut self,
        root: Option<(&Path, &Arc<ExcludeRules>)>,
        tabs: &Tabs,
        paths: &dyn Paths,
        workers: &Workers,
    ) {
        let Some(factory) = &self.factory else { return };
        let wanted = wanted_folders(
            root.map(|(path, _)| path),
            root.map(|(_, rules)| rules.as_ref()),
            tabs,
            paths,
        );
        if root.is_none() && wanted.is_empty() && self.watch.is_none() {
            self.git_active = false;
            return;
        }
        let watch = self.watch.get_or_insert_with(|| {
            let (tx, waker) = workers.notifier();
            let sink = Arc::new(move |event| {
                if tx.send(Notify::FsChanged(event)).is_ok() {
                    waker.wake();
                }
            });
            factory(sink, Arc::new(|_, _| true))
        });
        self.registration_errors.clear();
        let root_changed = match (root, self.set.root.as_ref()) {
            (Some((dir, _)), Some((_, current))) => !paths.same_path(dir, current),
            (None, None) => false,
            _ => true,
        };
        let previous_git = if root_changed || root.is_none() {
            self.git_active = false;
            self.git_dir.take()
        } else {
            None
        };
        let previous_root = if root_changed {
            let previous = self.set.root.take();
            if let Some((dir, _)) = root {
                match watch.watch(dir, true) {
                    Ok(id) => self.set.root = Some((id, dir.to_path_buf())),
                    Err(error) => self.registration_errors.push((true, error)),
                }
            }
            previous
        } else {
            None
        };
        let root_filter = match (&self.set.root, root) {
            (Some((id, _)), Some((_, rules))) => Some((*id, Arc::clone(rules))),
            _ => None,
        };
        let git_dir_id = self.git_dir.as_ref().map(|(id, _)| *id);
        watch.set_filter(build_filter(root_filter, git_dir_id, self.git_active));
        let (add, remove) = diff(&self.set.folders, &wanted, paths);
        for folder in add {
            match watch.watch(&folder, false) {
                Ok(id) => self.set.folders.push((folder, id)),
                Err(error) => self.registration_errors.push((false, error)),
            }
        }
        if let Some((id, _)) = previous_root {
            watch.unwatch(id);
        }
        if let Some((id, _)) = previous_git {
            watch.unwatch(id);
        }
        for id in remove {
            watch.unwatch(id);
            self.set.folders.retain(|(_, held)| *held != id);
        }
    }

    /// Git 状態監視の有効／無効と、ワークスペース外の `git_dir` 補助監視を切り替える（単位 #21、R-05）。
    pub(crate) fn set_git_watch(
        &mut self,
        active: bool,
        external_git_dir: Option<&Path>,
        root: Option<(&Path, &Arc<ExcludeRules>)>,
        paths: &dyn Paths,
    ) {
        self.git_active = active;
        let Some(watch) = self.watch.as_mut() else {
            self.git_dir = None;
            return;
        };
        let wanted = active.then_some(external_git_dir).flatten();
        let git_dir_changed = match (wanted, self.git_dir.as_ref()) {
            (Some(dir), Some((_, current))) => !paths.same_path(dir, current),
            (None, None) => false,
            _ => true,
        };
        let previous_git = if git_dir_changed {
            let previous = self.git_dir.take();
            if let Some(dir) = wanted
                && let Ok(id) = watch.watch(dir, true)
            {
                self.git_dir = Some((id, dir.to_path_buf()));
            }
            previous
        } else {
            None
        };
        let root_filter = match (&self.set.root, root) {
            (Some((id, _)), Some((_, rules))) => Some((*id, Arc::clone(rules))),
            _ => None,
        };
        let git_dir_id = self.git_dir.as_ref().map(|(id, _)| *id);
        watch.set_filter(build_filter(root_filter, git_dir_id, self.git_active));
        if let Some((id, _)) = previous_git {
            watch.unwatch(id);
        }
    }

    /// 外部 `git_dir` 補助監視の ID かどうかを返す。
    pub(crate) fn is_git_dir_watch(&self, id: WatchId) -> bool {
        self.git_dir.as_ref().is_some_and(|(git, _)| *git == id)
    }

    /// 現在登録されている OS 監視対象の総数（プローブ用）。
    pub(crate) fn target_count(&self) -> u32 {
        (self.set.folders.len()
            + usize::from(self.set.root.is_some())
            + usize::from(self.git_dir.is_some())) as u32
    }

    pub(crate) fn shutdown(&mut self) {
        if let Some(mut watch) = self.watch.take() {
            if let Some((id, _)) = self.git_dir.take() {
                watch.unwatch(id);
            }
            watch.shutdown();
        }
        self.set = WatchSet::default();
        self.git_dir = None;
        self.git_active = false;
        self.registration_errors.clear();
    }

    pub(crate) fn target_path(&self, id: WatchId) -> Option<(PathBuf, bool)> {
        if let Some((root_id, path)) = &self.set.root
            && *root_id == id
        {
            return Some((path.clone(), true));
        }
        self.set
            .folders
            .iter()
            .find(|(_, held)| *held == id)
            .map(|(path, _)| (path.clone(), false))
    }

    /// 使えなくなった監視の登録を外す（M-012、R-14）。
    pub(crate) fn retire(&mut self, id: WatchId) {
        if self.set.root.as_ref().is_some_and(|(root, _)| *root == id) {
            self.set.root = None;
        } else if self.git_dir.as_ref().is_some_and(|(git, _)| *git == id) {
            self.git_dir = None;
        } else {
            self.set.folders.retain(|(_, held)| *held != id);
        }
        if let Some(watch) = self.watch.as_mut() {
            watch.unwatch(id);
        }
    }

    /// ワークスペースごと・起動ごとの警告の重複を抑える（A-012）。
    pub(crate) fn should_warn(&mut self, workspace_rev: Option<u64>) -> bool {
        match workspace_rev {
            Some(rev) if self.warned_root == Some(rev) => false,
            Some(rev) => {
                self.warned_root = Some(rev);
                true
            }
            None => !std::mem::replace(&mut self.warned_external, true),
        }
    }
}

/// ワークスペース監視・外部 `git_dir` 監視・タブ親フォルダ監視のフィルタを構築する。
fn build_filter(
    root_filter: Option<(WatchId, Arc<ExcludeRules>)>,
    git_dir_id: Option<WatchId>,
    git_active: bool,
) -> WatchFilter {
    match (root_filter, git_dir_id) {
        (Some((root_id, rules)), Some(git_id)) => Arc::new(move |id, rel| {
            if id == root_id {
                !excluded(rel, &rules) || (git_active && is_dot_git_trigger(&rel.to_string_lossy()))
            } else if id == git_id {
                is_git_dir_trigger_path(&rel.to_string_lossy())
            } else {
                true
            }
        }),
        (Some((root_id, rules)), None) => Arc::new(move |id, rel| {
            if id == root_id {
                !excluded(rel, &rules) || (git_active && is_dot_git_trigger(&rel.to_string_lossy()))
            } else {
                true
            }
        }),
        (None, Some(git_id)) => Arc::new(move |id, rel| {
            if id == git_id {
                is_git_dir_trigger_path(&rel.to_string_lossy())
            } else {
                true
            }
        }),
        (None, None) => Arc::new(|_, _| true),
    }
}

/// ワークスペース監視の変更通知から除外対象（`.git` を含む）を取り除き、
/// ツリー／タブ向けの非除外変更と Git 状態再取得トリガー有無へ分離する（単位 #21、R-05）。
pub(crate) fn split_git_changes(changes: &[Change], rules: &ExcludeRules) -> (Vec<Change>, bool) {
    let mut non_excluded = Vec::new();
    let mut git_trigger = false;
    for change in changes {
        if !excluded(&change.rel, rules) {
            git_trigger = true;
            non_excluded.push(change.clone());
        } else if !git_trigger && is_dot_git_trigger(&change.rel.to_string_lossy()) {
            git_trigger = true;
        }
    }
    (non_excluded, git_trigger)
}

/// 受入試験用の監視開始失敗（A-021）。
pub(crate) struct UnavailableWatch;

impl FsWatch for UnavailableWatch {
    fn watch(&mut self, dir: &Path, _: bool) -> Result<WatchId, PlatformError> {
        Err(PlatformError::new(
            ulide_platform::ErrorKind::PermissionDenied,
            5,
            Some(dir.to_path_buf()),
        ))
    }
    fn unwatch(&mut self, _: WatchId) {}
    fn set_filter(&mut self, _: WatchFilter) {}
    fn shutdown(&mut self) {}
    fn thread_running(&self) -> bool {
        false
    }
}

/// 変更を含むパスとその配下にあるタブを抽出する（R-08）。大量の変更では範囲全体を確認する。
pub(crate) fn affected_tabs(
    tabs: &Tabs,
    paths: &dyn Paths,
    root: &Path,
    changes: &[Change],
    all: bool,
) -> Vec<TabId> {
    if all || changes.len() > TAB_DIFF_MAX {
        return tabs.tabs_under(root, paths);
    }
    // タブ（少数）の祖先の表を作り、変更（多数になり得る）を 1 件ずつ引く。変更ごとの絶対パス・キーはその場で捨てる
    // （変更の数だけの表を作らない：大量の変更の後のメモリの高水位を抑える。SC-008）
    let mut ascii: HashMap<String, Vec<TabId>> = HashMap::new();
    let mut other: Vec<(&Path, TabId)> = Vec::new();
    for tab in tabs.iter() {
        for path in [tab.path.as_deref(), tab.final_path.as_deref()]
            .into_iter()
            .flatten()
        {
            for part in path.ancestors() {
                match ascii_key(part) {
                    Some(key) => ascii.entry(key).or_default().push(tab.id),
                    None => other.push((part, tab.id)),
                }
            }
        }
    }
    if ascii.is_empty() && other.is_empty() {
        return Vec::new();
    }
    let mut hit = HashSet::new();
    for change in changes {
        let changed = root.join(&change.rel);
        match ascii_key(&changed) {
            Some(key) => {
                if let Some(ids) = ascii.get(&key) {
                    hit.extend(ids.iter().copied());
                }
                hit.extend(
                    other
                        .iter()
                        .filter(|(part, _)| paths.same_path(part, &changed))
                        .map(|(_, id)| *id),
                );
            }
            None => {
                for tab in tabs.iter() {
                    let under = [tab.path.as_deref(), tab.final_path.as_deref()]
                        .into_iter()
                        .flatten()
                        .any(|path| path.ancestors().any(|part| paths.same_path(part, &changed)));
                    if under {
                        hit.insert(tab.id);
                    }
                }
            }
        }
    }
    tabs.iter()
        .map(|tab| tab.id)
        .filter(|id| hit.contains(id))
        .collect()
}

fn ascii_key(path: &Path) -> Option<String> {
    let name = path.to_str()?.as_bytes();
    if !name.is_ascii() {
        return None;
    }
    let mut key = String::with_capacity(name.len());
    for &byte in name {
        key.push(char::from(if byte == b'/' {
            b'\\'
        } else {
            byte.to_ascii_lowercase()
        }));
    }
    if key.starts_with(r"\\?\unc\") {
        key.replace_range(..8, r"\\");
    } else if key.starts_with(r"\\?\") {
        key.drain(..4);
    }
    Some(key)
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::*;
    use ulide_core::buffer::Buffer;
    use ulide_core::fileio::Loaded;
    use ulide_platform::ErrorKind;
    use ulide_platform::fake::{FakeFs, FakePaths, FakeRecycle, FakeWaker, FakeWatch};
    use ulide_platform::fs::Baseline;
    use ulide_platform::watch::ChangeKind;

    type FakeWatchSlot = Rc<RefCell<Option<FakeWatch>>>;

    fn test_flow() -> (WatchFlow, FakeWatchSlot, Workers) {
        let slot: FakeWatchSlot = Rc::new(RefCell::new(None));
        let capture = slot.clone();
        let mut flow = WatchFlow::default();
        flow.set_factory(Box::new(move |sink, _| {
            let watch = FakeWatch::new(sink);
            *capture.borrow_mut() = Some(watch.clone());
            Box::new(watch)
        }));
        let fs = Arc::new(FakeFs::new());
        let workers = Workers::new(
            fs.clone(),
            Arc::new(FakeRecycle::new(fs)),
            Arc::new(FakeWaker::default()),
        );
        (flow, slot, workers)
    }

    fn open(tabs: &mut Tabs, path: &str) -> TabId {
        tabs.open_loaded(
            PathBuf::from(path),
            Loaded {
                buffer: Buffer::from_text("x", ulide_core::buffer::Eol::Lf),
                read_only: false,
                baseline: Baseline { mtime: 1, size: 1 },
                final_path: PathBuf::from(path),
            },
        )
    }

    fn change(rel: &str) -> Change {
        Change {
            rel: PathBuf::from(rel),
            kind: ChangeKind::Modified,
        }
    }

    #[test]
    fn affected_tabs_matches_files_folders_case_and_non_ascii() {
        let paths = FakePaths::new();
        let root = Path::new(r"C:\ws");
        let mut tabs = Tabs::with_startup(ulide_core::buffer::Eol::Lf);
        let a = open(&mut tabs, r"C:\ws\src\a.rs");
        let b = open(&mut tabs, r"C:\ws\docs\b.md");
        let j = open(&mut tabs, r"C:\ws\日本\メモ.txt");
        let outside = open(&mut tabs, r"C:\other\c.txt");
        let hit = |rels: &[&str]| {
            let changes: Vec<_> = rels.iter().map(|r| change(r)).collect();
            affected_tabs(&tabs, &paths, root, &changes, false)
        };
        // ファイルそのもの（大文字小文字を区別しない）
        assert_eq!(hit(&[r"SRC\A.RS"]), vec![a]);
        // フォルダの変更は配下のタブ
        assert_eq!(hit(&["docs"]), vec![b]);
        // ASCII でない名前
        assert_eq!(hit(&[r"日本\メモ.txt"]), vec![j]);
        assert_eq!(hit(&["日本"]), vec![j]);
        // 関係のない変更・ワークスペースの外のタブ
        assert!(hit(&[r"burst\b00001.txt", r"src\z.rs"]).is_empty());
        // 複数の変更は並び順で 1 回ずつ
        assert_eq!(hit(&[r"docs\b.md", "src", r"src\a.rs"]), vec![a, b]);
        // あふれは範囲内の全タブ（外のタブは含まない）
        let all = affected_tabs(&tabs, &paths, root, &[], true);
        assert!(all.contains(&a) && all.contains(&j) && !all.contains(&outside));
    }

    #[test]
    fn affected_tabs_with_only_untitled_tabs_is_empty() {
        let paths = FakePaths::new();
        let changes: Vec<_> = (0..1000)
            .map(|n| change(&format!(r"burst\b{n}.txt")))
            .collect();
        let root = Path::new(r"C:\ws");
        assert!(
            affected_tabs(
                &Tabs::with_startup(ulide_core::buffer::Eol::Lf),
                &paths,
                root,
                &changes,
                false
            )
            .is_empty()
        );
    }

    #[test]
    fn git_watch_disabled_rejects_dot_git_paths() {
        let (mut flow, slot, workers) = test_flow();
        let paths = FakePaths::new();
        let tabs = Tabs::with_startup(ulide_core::buffer::Eol::Lf);
        let root = Path::new(r"C:\ws");
        let rules = Arc::new(ExcludeRules::default());

        flow.sync(Some((root, &rules)), &tabs, &paths, &workers);
        let watch = slot.borrow().clone().unwrap();
        let root_id = flow.set.root.as_ref().unwrap().0;

        assert!(!flow.git_active);
        assert_eq!(flow.target_count(), 1);
        assert!(!watch.accepts(root_id, Path::new(".git/HEAD")));
        assert!(!watch.accepts(root_id, Path::new(".git/index")));
        assert!(watch.accepts(root_id, Path::new("src/main.rs")));
    }

    #[test]
    fn git_watch_active_allows_only_key_dot_git_paths() {
        let (mut flow, slot, workers) = test_flow();
        let paths = FakePaths::new();
        let mut tabs = Tabs::with_startup(ulide_core::buffer::Eol::Lf);
        let root = Path::new(r"C:\ws");
        let rules = Arc::new(ExcludeRules::from_list(&["target".into()]));

        flow.sync(Some((root, &rules)), &tabs, &paths, &workers);
        flow.set_git_watch(true, None, Some((root, &rules)), &paths);

        let watch = slot.borrow().clone().unwrap();
        let root_id = flow.set.root.as_ref().unwrap().0;

        assert!(flow.git_active);
        assert!(watch.accepts(root_id, Path::new(".git/HEAD")));
        assert!(watch.accepts(root_id, Path::new(r".git\HEAD")));
        assert!(watch.accepts(root_id, Path::new(".git/index")));
        assert!(watch.accepts(root_id, Path::new(".git/refs/heads/main")));
        assert!(watch.accepts(root_id, Path::new(".git/MERGE_HEAD")));
        assert!(!watch.accepts(root_id, Path::new(".git/objects/aa/bb")));
        assert!(!watch.accepts(root_id, Path::new(".git/index.lock")));
        assert!(!watch.accepts(root_id, Path::new(".git/logs/HEAD")));
        assert!(!watch.accepts(root_id, Path::new("target/debug/app.exe")));
        assert!(watch.accepts(root_id, Path::new("src/lib.rs")));

        // 同一ワークスペースで外部タブを追加して sync しても Git 監視フィルタが維持される
        open(&mut tabs, r"D:\notes\memo.txt");
        flow.sync(Some((root, &rules)), &tabs, &paths, &workers);
        assert!(flow.git_active);
        assert_eq!(flow.target_count(), 2);
        let tab_watch_id = flow.set.folders[0].1;
        assert!(watch.accepts(root_id, Path::new(".git/HEAD")));
        assert!(!watch.accepts(root_id, Path::new(".git/objects/aa/bb")));
        assert!(watch.accepts(tab_watch_id, Path::new(".git/objects/aa/bb")));
    }

    #[test]
    fn external_git_dir_watch_filter_and_lifecycle() {
        let (mut flow, slot, workers) = test_flow();
        let paths = FakePaths::new();
        let tabs = Tabs::with_startup(ulide_core::buffer::Eol::Lf);
        let sub = Path::new(r"C:\repo\sub");
        let git_dir = Path::new(r"C:\repo\.git");
        let rules = Arc::new(ExcludeRules::default());

        flow.sync(Some((sub, &rules)), &tabs, &paths, &workers);
        flow.set_git_watch(true, Some(git_dir), Some((sub, &rules)), &paths);

        let watch = slot.borrow().clone().unwrap();
        let root_id = flow.set.root.as_ref().unwrap().0;
        let git_id = flow.git_dir.as_ref().unwrap().0;

        assert!(flow.is_git_dir_watch(git_id));
        assert!(!flow.is_git_dir_watch(root_id));
        assert!(flow.target_path(git_id).is_none());
        assert_eq!(flow.target_count(), 2);
        assert!(flow.registration_errors.is_empty());

        // 補助監視は git_dir 相対の主要パスのみ通過
        assert!(watch.accepts(git_id, Path::new("HEAD")));
        assert!(watch.accepts(git_id, Path::new("refs/heads/main")));
        assert!(watch.accepts(git_id, Path::new("index")));
        assert!(!watch.accepts(git_id, Path::new("objects/aa/bb")));
        assert!(!watch.accepts(git_id, Path::new("index.lock")));

        // 同一パス（大文字小文字違い）の再指定では再登録しない
        let calls_before = watch.calls().len();
        flow.set_git_watch(
            true,
            Some(Path::new(r"c:\REPO\.git")),
            Some((sub, &rules)),
            &paths,
        );
        assert_eq!(watch.calls().len(), calls_before);

        // 同一ワークスペースの sync は外部 git_dir 監視を保持する
        flow.sync(Some((sub, &rules)), &tabs, &paths, &workers);
        assert!(flow.is_git_dir_watch(git_id));
        assert!(watch.accepts(git_id, Path::new("HEAD")));
        assert!(!watch.accepts(git_id, Path::new("objects/aa/bb")));

        // set_git_watch(false, None, ...) で補助監視を解除し、.git フィルタも無効化
        flow.set_git_watch(false, None, Some((sub, &rules)), &paths);
        assert!(!flow.git_active);
        assert!(flow.git_dir.is_none());
        assert!(!flow.is_git_dir_watch(git_id));
        assert_eq!(flow.target_count(), 1);
        assert!(watch.removed().contains(&git_id));
        assert!(!watch.accepts(root_id, Path::new(".git/HEAD")));

        // 補助監視登録が失敗しても registration_errors（W-201）へ積まない
        watch.fail_next(ErrorKind::PermissionDenied);
        flow.set_git_watch(true, Some(git_dir), Some((sub, &rules)), &paths);
        assert!(flow.git_dir.is_none());
        assert!(flow.registration_errors.is_empty());

        // ワークスペース切替で旧リポジトリの補助監視が解除され git_active もクリアされる
        flow.set_git_watch(true, Some(git_dir), Some((sub, &rules)), &paths);
        let git_id_2 = flow.git_dir.as_ref().unwrap().0;
        let other = Path::new(r"C:\other");
        flow.sync(Some((other, &rules)), &tabs, &paths, &workers);
        let new_root_id = flow.set.root.as_ref().unwrap().0;
        assert!(!flow.git_active);
        assert!(flow.git_dir.is_none());
        assert!(watch.removed().contains(&git_id_2));
        assert!(!watch.accepts(new_root_id, Path::new(".git/HEAD")));

        // retire で補助監視を個別に解除できる
        flow.set_git_watch(true, Some(git_dir), Some((other, &rules)), &paths);
        let git_id_3 = flow.git_dir.as_ref().unwrap().0;
        flow.retire(git_id_3);
        assert!(flow.git_dir.is_none());
        assert!(watch.removed().contains(&git_id_3));

        // shutdown で補助監視も含めて全解除される
        flow.set_git_watch(true, Some(git_dir), Some((other, &rules)), &paths);
        let git_id_4 = flow.git_dir.as_ref().unwrap().0;
        flow.shutdown();
        assert!(!flow.git_active);
        assert!(flow.git_dir.is_none());
        assert_eq!(flow.target_count(), 0);
        assert!(watch.removed().contains(&git_id_4));
        assert!(watch.active().is_empty());
    }

    #[test]
    fn split_git_changes_separates_non_excluded_and_git_triggers() {
        let rules = ExcludeRules::from_list(&["target".into()]);

        let (non_excluded, trigger) = split_git_changes(&[change(".git/HEAD")], &rules);
        assert!(non_excluded.is_empty());
        assert!(trigger);

        let (non_excluded, trigger) = split_git_changes(&[change(r".git\refs\heads\main")], &rules);
        assert!(non_excluded.is_empty());
        assert!(trigger);

        let (non_excluded, trigger) = split_git_changes(&[change(".git/objects/x")], &rules);
        assert!(non_excluded.is_empty());
        assert!(!trigger);

        let (non_excluded, trigger) = split_git_changes(&[change(".git/index.lock")], &rules);
        assert!(non_excluded.is_empty());
        assert!(!trigger);

        let (non_excluded, trigger) = split_git_changes(&[change("target/debug/app.exe")], &rules);
        assert!(non_excluded.is_empty());
        assert!(!trigger);

        let (non_excluded, trigger) = split_git_changes(
            &[
                change(".git/HEAD"),
                change("src/main.rs"),
                change(".git/objects/aa/bb"),
                change("target/out.bin"),
            ],
            &rules,
        );
        assert_eq!(non_excluded, vec![change("src/main.rs")]);
        assert!(trigger);

        let (non_excluded, trigger) = split_git_changes(&[], &rules);
        assert!(non_excluded.is_empty());
        assert!(!trigger);
    }
}
