//! 開いているタブへの外部変更の反映。

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use ulide_core::buffer::Eol;
use ulide_core::error::CoreError;
use ulide_core::external_change::{Decision, StatResult, TabFacts, decide};
use ulide_core::fileio::Loaded;
use ulide_core::tabs::{Tab, TabId, Tabs};
use ulide_platform::ErrorKind;
use ulide_platform::fs::{Baseline, FileStat};

use crate::workers::Job;

const EXTERNAL_REQ_BASE: u64 = 1 << 59;

#[derive(Debug)]
pub(crate) enum XEffect {
    Job(Job),
    ApplyReload(TabId, Box<Loaded>),
    Conflict(TabId),
    Missing(TabId),
    ClearMissing(TabId),
    SetBaselineOnly(TabId, Baseline),
    KeepMine(TabId, Baseline),
    Notice(String),
    Progress(String, u32),
    ClearProgress,
    Error(String, CoreError),
    DiscardRecovery(TabId),
    Invalidate,
}

struct Reloading {
    req: u64,
    path: PathBuf,
    state_id: u64,
    revision: u64,
    baseline: Option<Baseline>,
    stat: Baseline,
    notice_group: u64,
    from_bar: bool,
    recheck: bool,
    progress: bool,
}

#[derive(Default)]
struct NoticeGroup {
    awaiting: usize,
    successful: Vec<(TabId, String)>,
}

/// UI スレッド上で要求と応答を照合する。ディスクへのアクセスはジョブで返す（M-012）。
#[derive(Default)]
pub(crate) struct ExternalFlow {
    seq: u64,
    stats: HashMap<u64, Vec<(TabId, PathBuf)>>,
    reloads: HashMap<TabId, Reloading>,
    latest: HashMap<TabId, Baseline>,
    groups: HashMap<u64, NoticeGroup>,
}

impl ExternalFlow {
    fn next_req(&mut self) -> u64 {
        self.seq += 1;
        EXTERNAL_REQ_BASE + self.seq
    }

    pub(crate) fn owns_reload(req: u64) -> bool {
        (EXTERNAL_REQ_BASE..(1 << 60)).contains(&req)
    }

    pub(crate) fn busy(&self, id: TabId) -> bool {
        self.reloads
            .get(&id)
            .is_some_and(|pending| pending.from_bar)
    }

    pub(crate) fn fs_tabs(&mut self, tabs: &Tabs, ids: Vec<TabId>) -> Vec<XEffect> {
        let mut seen = HashSet::new();
        let items: Vec<_> = ids
            .into_iter()
            .filter(|id| seen.insert(*id))
            .filter_map(|id| Some((id, tabs.get(id)?.path.clone()?)))
            .collect();
        if items.is_empty() {
            return Vec::new();
        }
        let req = self.next_req();
        let job = Job::StatTabs {
            req,
            items: items
                .iter()
                .map(|(id, path)| (id.0, path.clone()))
                .collect(),
        };
        self.stats.insert(req, items);
        vec![XEffect::Job(job)]
    }

    pub(crate) fn stat_done(
        &mut self,
        tabs: &Tabs,
        req: u64,
        results: Vec<(u32, Result<FileStat, ErrorKind>)>,
    ) -> Vec<XEffect> {
        let Some(items) = self.stats.remove(&req) else {
            return Vec::new();
        };
        let mut effects = Vec::new();
        for ((id, path), (returned, result)) in items.into_iter().zip(results) {
            if id.0 != returned {
                continue;
            }
            let Some(tab) = tabs.get(id).filter(|tab| tab.path.as_ref() == Some(&path)) else {
                continue;
            };
            let stat = match result {
                Ok(stat) => {
                    if stat.exists && !stat.is_dir {
                        self.latest.insert(id, stat.baseline());
                    } else {
                        self.latest.remove(&id);
                    }
                    StatResult::Ok(stat)
                }
                Err(kind) => StatResult::Err(kind),
            };
            let facts = TabFacts {
                dirty: tab.is_dirty(),
                conflict: tab.conflict,
                missing: tab.missing,
                reloading: self.reloads.contains_key(&id),
                baseline: tab.baseline,
                ack: tab.ack,
            };
            match decide(&facts, &stat) {
                Decision::Nothing => {}
                Decision::Reload => {
                    if let StatResult::Ok(stat) = stat {
                        effects.extend(self.queue_reload(tab, stat.baseline(), req, false));
                    }
                }
                Decision::Conflict => effects.push(XEffect::Conflict(id)),
                Decision::MarkMissing => effects.push(XEffect::Missing(id)),
                Decision::ClearMissing => effects.push(XEffect::ClearMissing(id)),
                Decision::Defer => {
                    if let Some(pending) = self.reloads.get_mut(&id) {
                        pending.recheck = true;
                    }
                }
            }
        }
        effects
    }

    fn queue_reload(
        &mut self,
        tab: &Tab,
        stat: Baseline,
        notice_group: u64,
        from_bar: bool,
    ) -> Option<XEffect> {
        let path = tab.path.clone()?;
        let req = self.next_req();
        let pending = Reloading {
            req,
            path: path.clone(),
            state_id: tab.editor.undo.state_id(),
            revision: tab.editor.buffer.revision(),
            baseline: tab.baseline,
            stat,
            notice_group,
            from_bar,
            recheck: false,
            progress: false,
        };
        self.groups.entry(notice_group).or_default().awaiting += 1;
        self.reloads.insert(tab.id, pending);
        Some(XEffect::Job(Job::Load {
            req,
            path,
            new_file_eol: Eol::Lf,
        }))
    }

    pub(crate) fn keep(&self, tabs: &Tabs, id: TabId) -> Vec<XEffect> {
        if self.busy(id) || !tabs.get(id).is_some_and(|tab| tab.conflict) {
            return Vec::new();
        }
        self.latest
            .get(&id)
            .map_or_else(Vec::new, |baseline| vec![XEffect::KeepMine(id, *baseline)])
    }

    pub(crate) fn reload_from_bar(&mut self, tabs: &Tabs, id: TabId) -> Vec<XEffect> {
        let Some(tab) = tabs
            .get(id)
            .filter(|tab| tab.conflict && !self.reloads.contains_key(&id))
        else {
            return Vec::new();
        };
        let Some(baseline) = self.latest.get(&id).copied().or(tab.baseline) else {
            return Vec::new();
        };
        let group = self.next_req();
        let mut effects: Vec<_> = self
            .queue_reload(tab, baseline, group, true)
            .into_iter()
            .collect();
        effects.push(XEffect::Invalidate);
        effects
    }

    pub(crate) fn progress(
        &mut self,
        tabs: &Tabs,
        req: u64,
        done: u64,
        total: u64,
    ) -> Option<XEffect> {
        let (id, pending) = self
            .reloads
            .iter_mut()
            .find(|(_, pending)| pending.req == req)?;
        let tab = tabs.get(*id)?;
        if total <= 1_000_000 {
            return None;
        }
        pending.progress = true;
        Some(XEffect::Progress(
            tab.display().name,
            (done.saturating_mul(100) / total).min(100) as u32,
        ))
    }

    pub(crate) fn loaded(
        &mut self,
        tabs: &Tabs,
        req: u64,
        result: Result<Loaded, CoreError>,
    ) -> Vec<XEffect> {
        let Some(id) = self
            .reloads
            .iter()
            .find_map(|(id, pending)| (pending.req == req).then_some(*id))
        else {
            return Vec::new();
        };
        let pending = self.reloads.remove(&id).unwrap();
        let mut effects = Vec::new();
        if let Some(tab) = tabs.get(id) {
            if pending.progress {
                effects.push(XEffect::ClearProgress);
            }
            if tab.path.as_ref() == Some(&pending.path) {
                let edited = tab.editor.undo.state_id() != pending.state_id
                    || tab.editor.buffer.revision() != pending.revision;
                if edited {
                    effects.push(XEffect::Conflict(id));
                } else if tab.baseline == pending.baseline {
                    match result {
                        Ok(loaded) => {
                            effects.push(XEffect::ApplyReload(id, Box::new(loaded)));
                            if pending.from_bar {
                                effects.push(XEffect::DiscardRecovery(id));
                            }
                            self.groups
                                .get_mut(&pending.notice_group)
                                .unwrap()
                                .successful
                                .push((id, tab.display().name));
                        }
                        Err(error) if error.kind() == ErrorKind::NotFound => {
                            effects.push(XEffect::Missing(id))
                        }
                        Err(CoreError::Cancelled) => {}
                        Err(error) => {
                            if !pending.from_bar {
                                effects.push(XEffect::SetBaselineOnly(id, pending.stat));
                            }
                            effects.push(XEffect::Error(tab.display().name, error));
                        }
                    }
                }
                if pending.recheck || tab.baseline != pending.baseline {
                    effects.extend(self.fs_tabs(tabs, vec![id]));
                }
            }
            if pending.from_bar {
                effects.push(XEffect::Invalidate);
            }
        }
        self.finish_group(tabs, pending.notice_group, &mut effects);
        effects
    }

    fn finish_group(&mut self, tabs: &Tabs, group_id: u64, effects: &mut Vec<XEffect>) {
        let group = self.groups.get_mut(&group_id).unwrap();
        group.awaiting -= 1;
        if group.awaiting > 0 {
            return;
        }
        let mut group = self.groups.remove(&group_id).unwrap();
        let active = tabs.active_id();
        let best = group
            .successful
            .iter()
            .position(|(id, _)| Some(*id) == active)
            .map(|index| group.successful.swap_remove(index))
            .or_else(|| group.successful.pop());
        if let Some((_, name)) = best {
            effects.push(XEffect::Notice(name));
        }
    }

    pub(crate) fn close_tab(&mut self, id: TabId) {
        self.latest.remove(&id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ulide_core::buffer::Buffer;
    use ulide_platform::PlatformError;

    fn loaded(text: &str, read_only: bool) -> Loaded {
        Loaded {
            buffer: Buffer::from_text(text, Eol::Lf),
            baseline: Baseline { mtime: 1, size: 1 },
            final_path: PathBuf::from("sample.txt"),
            read_only,
        }
    }

    fn changed() -> Result<FileStat, ErrorKind> {
        Ok(FileStat {
            exists: true,
            mtime: 2,
            size: 5,
            ..FileStat::default()
        })
    }

    fn opened(read_only: bool) -> (Tabs, TabId) {
        let mut tabs = Tabs::with_startup(Eol::Lf);
        let id = tabs.open_loaded(PathBuf::from("sample.txt"), loaded("a", read_only));
        (tabs, id)
    }

    fn request_stat(flow: &mut ExternalFlow, tabs: &Tabs, ids: Vec<TabId>) -> u64 {
        let effects = flow.fs_tabs(tabs, ids);
        let [XEffect::Job(Job::StatTabs { req, .. })] = effects.as_slice() else {
            panic!("expected stat request: {effects:?}")
        };
        *req
    }

    fn load_req(effects: &[XEffect]) -> u64 {
        let Some(req) = effects.iter().find_map(|effect| {
            if let XEffect::Job(Job::Load { req, .. }) = effect {
                Some(*req)
            } else {
                None
            }
        }) else {
            panic!("expected load request: {effects:?}")
        };
        req
    }

    fn start(flow: &mut ExternalFlow, tabs: &Tabs, id: TabId) -> u64 {
        let stat = request_stat(flow, tabs, vec![id]);
        load_req(&flow.stat_done(tabs, stat, vec![(id.0, changed())]))
    }

    #[test]
    fn xf01_groups_files_in_one_stat_and_ignores_repeated_ids() {
        let (mut tabs, first) = opened(false);
        let second = tabs.open_loaded(PathBuf::from("two.txt"), loaded("a", false));
        let fx = ExternalFlow::default().fs_tabs(&tabs, vec![first, second, first]);
        let [XEffect::Job(Job::StatTabs { items, .. })] = fx.as_slice() else {
            panic!()
        };
        assert_eq!(
            items,
            &[
                (first.0, PathBuf::from("sample.txt")),
                (second.0, PathBuf::from("two.txt"))
            ],
        );
    }

    #[test]
    fn xf02_modified_saved_file_starts_reload() {
        let (tabs, id) = opened(false);
        let mut flow = ExternalFlow::default();
        let req = start(&mut flow, &tabs, id);
        let pending = &flow.reloads[&id];
        assert_eq!(pending.req, req);
        assert_eq!(
            pending.state_id,
            tabs.get(id).unwrap().editor.undo.state_id()
        );
    }

    #[test]
    fn xf03_current_result_is_applied_and_announced() {
        let (tabs, id) = opened(false);
        let mut flow = ExternalFlow::default();
        let req = start(&mut flow, &tabs, id);
        let effects = flow.loaded(&tabs, req, Ok(loaded("other", false)));
        assert!(
            matches!(effects.as_slice(), [XEffect::ApplyReload(tab, _), XEffect::Notice(name)] if *tab == id && name == "sample.txt")
        );
    }

    #[test]
    fn xf04_edit_during_reload_keeps_local_contents_even_if_undo_id_matches() {
        let (mut tabs, id) = opened(false);
        let mut flow = ExternalFlow::default();
        let req = start(&mut flow, &tabs, id);
        tabs.get_mut(id).unwrap().editor.buffer.insert(1, "b");
        let effects = flow.loaded(&tabs, req, Ok(loaded("other", false)));
        assert!(matches!(effects.as_slice(), [XEffect::Conflict(tab)] if *tab == id));
    }

    #[test]
    fn xf05_bad_encoding_preserves_buffer_and_records_attempted_disk_value() {
        let (tabs, id) = opened(false);
        let mut flow = ExternalFlow::default();
        let req = start(&mut flow, &tabs, id);
        let effects = flow.loaded(&tabs, req, Err(CoreError::InvalidEncoding));
        assert!(
            matches!(effects.as_slice(), [XEffect::SetBaselineOnly(tab, baseline), XEffect::Error(_, CoreError::InvalidEncoding)] if *tab == id && *baseline == changed().unwrap().baseline())
        );
    }

    #[test]
    fn xf06_already_reported_disk_value_does_not_retry_read() {
        let (mut tabs, id) = opened(false);
        let mut flow = ExternalFlow::default();
        let req = start(&mut flow, &tabs, id);
        let effects = flow.loaded(&tabs, req, Err(CoreError::InvalidEncoding));
        let XEffect::SetBaselineOnly(_, baseline) = effects[0] else {
            panic!()
        };
        tabs.set_baseline_only(id, baseline);
        let stat = request_stat(&mut flow, &tabs, vec![id]);
        assert!(
            flow.stat_done(&tabs, stat, vec![(id.0, changed())])
                .is_empty()
        );
    }

    #[test]
    fn xf07_dirty_file_becomes_a_conflict() {
        let (mut tabs, id) = opened(false);
        tabs.get_mut(id).unwrap().saved_state = u64::MAX;
        let mut flow = ExternalFlow::default();
        let stat = request_stat(&mut flow, &tabs, vec![id]);
        let effects = flow.stat_done(&tabs, stat, vec![(id.0, changed())]);
        assert!(matches!(effects.as_slice(), [XEffect::Conflict(tab)] if *tab == id));
    }

    #[test]
    fn xf08_deleted_file_sets_missing() {
        let (tabs, id) = opened(false);
        let mut flow = ExternalFlow::default();
        let stat = request_stat(&mut flow, &tabs, vec![id]);
        let effects = flow.stat_done(&tabs, stat, vec![(id.0, Ok(FileStat::default()))]);
        assert!(matches!(effects.as_slice(), [XEffect::Missing(tab)] if *tab == id));
    }

    #[test]
    fn xf09_recheck_is_deferred_and_submitted_only_once() {
        let (tabs, id) = opened(false);
        let mut flow = ExternalFlow::default();
        let req = start(&mut flow, &tabs, id);
        for _ in 0..2 {
            let stat = request_stat(&mut flow, &tabs, vec![id]);
            assert!(
                flow.stat_done(&tabs, stat, vec![(id.0, changed())])
                    .is_empty()
            );
        }
        let effects = flow.loaded(&tabs, req, Ok(loaded("other", false)));
        assert_eq!(
            effects
                .iter()
                .filter(|fx| matches!(fx, XEffect::Job(Job::StatTabs { .. })))
                .count(),
            1
        );
    }

    fn assert_notice_for_group(with_active: bool, expected: &str) {
        let (mut tabs, first) = opened(false);
        let active = tabs.open_loaded(PathBuf::from("active.txt"), loaded("a", false));
        let last = tabs.open_loaded(PathBuf::from("last.txt"), loaded("a", false));
        tabs.activate(active);
        let mut flow = ExternalFlow::default();
        let ids = if with_active {
            vec![first, active, last]
        } else {
            vec![first, last]
        };
        let stat = request_stat(&mut flow, &tabs, ids.clone());
        let loads = flow.stat_done(
            &tabs,
            stat,
            ids.iter().map(|id| (id.0, changed())).collect(),
        );
        let notices: Vec<_> = loads
            .into_iter()
            .flat_map(|effect| {
                let XEffect::Job(Job::Load { req, .. }) = effect else {
                    panic!()
                };
                flow.loaded(&tabs, req, Ok(loaded("other", false)))
            })
            .filter_map(|effect| {
                if let XEffect::Notice(name) = effect {
                    Some(name)
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(notices, [expected]);
    }

    #[test]
    fn xf10_group_announces_active_tab_once() {
        assert_notice_for_group(true, "active.txt");
    }

    #[test]
    fn xf11_group_without_active_tab_announces_last() {
        assert_notice_for_group(false, "last.txt");
    }

    fn conflict(flow: &mut ExternalFlow, tabs: &mut Tabs, id: TabId) {
        tabs.get_mut(id).unwrap().saved_state = u64::MAX;
        let stat = request_stat(flow, tabs, vec![id]);
        flow.stat_done(tabs, stat, vec![(id.0, changed())]);
        tabs.mark_conflict(id);
    }

    #[test]
    fn xf12_keep_uses_last_verified_disk_baseline() {
        let (mut tabs, id) = opened(false);
        let mut flow = ExternalFlow::default();
        conflict(&mut flow, &mut tabs, id);
        let effects = flow.keep(&tabs, id);
        assert!(
            matches!(effects.as_slice(), [XEffect::KeepMine(tab, baseline)] if *tab == id && *baseline == changed().unwrap().baseline())
        );
    }

    #[test]
    fn xf13_explicit_reload_locks_the_bar_until_completion() {
        let (mut tabs, id) = opened(false);
        let mut flow = ExternalFlow::default();
        conflict(&mut flow, &mut tabs, id);
        let req = load_req(&flow.reload_from_bar(&tabs, id));
        assert!(flow.busy(id));
        assert!(flow.keep(&tabs, id).is_empty());
        assert!(flow.reload_from_bar(&tabs, id).is_empty());
        assert!(flow.reloads[&id].req == req && flow.reloads[&id].from_bar);
    }

    #[test]
    fn xf14_explicit_reload_applies_new_contents_and_discards_recovery() {
        let (mut tabs, id) = opened(false);
        let mut flow = ExternalFlow::default();
        conflict(&mut flow, &mut tabs, id);
        let req = load_req(&flow.reload_from_bar(&tabs, id));
        let effects = flow.loaded(&tabs, req, Ok(loaded("disk", false)));
        assert!(matches!(&effects[0], XEffect::ApplyReload(tab, _) if *tab == id));
        assert!(matches!(&effects[1], XEffect::DiscardRecovery(tab) if *tab == id));
        assert!(!flow.busy(id));
    }

    #[test]
    fn xf15_failed_explicit_reload_keeps_conflict_and_unlocks_bar() {
        let (mut tabs, id) = opened(false);
        let mut flow = ExternalFlow::default();
        conflict(&mut flow, &mut tabs, id);
        let req = load_req(&flow.reload_from_bar(&tabs, id));
        let effects = flow.loaded(&tabs, req, Err(CoreError::TooLarge { size: 60_000_000 }));
        assert!(matches!(
            &effects[0],
            XEffect::Error(_, CoreError::TooLarge { .. })
        ));
        assert!(tabs.get(id).unwrap().conflict);
        assert!(!flow.busy(id));
    }

    #[test]
    fn xf16_progress_is_cleared_on_completion_and_followed_by_notice() {
        let (tabs, id) = opened(false);
        let mut flow = ExternalFlow::default();
        let req = start(&mut flow, &tabs, id);
        assert!(flow.progress(&tabs, req, 50, 100).is_none());
        assert!(matches!(
            flow.progress(&tabs, req, 500_000, 2_000_000),
            Some(XEffect::Progress(_, 25))
        ));
        let effects = flow.loaded(&tabs, req, Ok(loaded("other", false)));
        assert!(matches!(
            effects.as_slice(),
            [
                XEffect::ClearProgress,
                XEffect::ApplyReload(_, _),
                XEffect::Notice(_)
            ]
        ));
    }

    #[test]
    fn xf17_result_for_closed_tab_does_nothing() {
        let (mut tabs, id) = opened(false);
        let mut flow = ExternalFlow::default();
        let req = start(&mut flow, &tabs, id);
        tabs.close(id);
        assert!(
            flow.loaded(&tabs, req, Ok(loaded("other", false)))
                .is_empty()
        );
        assert!(flow.groups.is_empty());
    }

    #[test]
    fn xf18_stat_for_closed_tab_does_nothing() {
        let (mut tabs, id) = opened(false);
        let mut flow = ExternalFlow::default();
        let req = request_stat(&mut flow, &tabs, vec![id]);
        tabs.close(id);
        assert!(
            flow.stat_done(&tabs, req, vec![(id.0, changed())])
                .is_empty()
        );
    }

    #[test]
    fn xf19_readonly_file_is_reloaded() {
        let (tabs, id) = opened(true);
        let mut flow = ExternalFlow::default();
        let req = start(&mut flow, &tabs, id);
        let effects = flow.loaded(&tabs, req, Ok(loaded("other", true)));
        assert!(
            matches!(&effects[0], XEffect::ApplyReload(tab, loaded) if *tab == id && loaded.read_only)
        );
    }

    #[test]
    fn xf20_file_flow_request_stays_outside_reload_namespace() {
        assert!(!ExternalFlow::owns_reload(1));
        assert!(!ExternalFlow::owns_reload(1 << 60));
        let (tabs, _) = opened(false);
        let error = PlatformError::new(ErrorKind::NotFound, 2, None).into();
        assert!(
            ExternalFlow::default()
                .loaded(&tabs, 1, Err(error))
                .is_empty()
        );
    }
}
