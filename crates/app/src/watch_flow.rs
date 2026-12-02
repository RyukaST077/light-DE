//! 監視するフォルダーの管理と変更通知の振り分け。

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ulide_core::external_change::{
    SelfChanges, SelfKind, WatchSet, diff, excluded, wanted_folders,
};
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
        if let (Some((id, _)), Some((_, rules))) = (&self.set.root, root) {
            let root_id = *id;
            let rules = Arc::clone(rules);
            watch.set_filter(Arc::new(move |id, rel| {
                id != root_id || !excluded(rel, &rules)
            }));
        } else {
            watch.set_filter(Arc::new(|_, _| true));
        }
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
        for id in remove {
            watch.unwatch(id);
            self.set.folders.retain(|(_, held)| *held != id);
        }
    }

    pub(crate) fn shutdown(&mut self) {
        if let Some(mut watch) = self.watch.take() {
            watch.shutdown();
        }
        self.set = WatchSet::default();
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
    use super::*;
    use ulide_core::buffer::Buffer;
    use ulide_core::fileio::Loaded;
    use ulide_platform::fake::FakePaths;
    use ulide_platform::fs::Baseline;
    use ulide_platform::watch::ChangeKind;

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
}
