//! 外部変更をワークスペースのツリーと名前一覧に反映する計画。

use std::collections::{HashMap, HashSet};
use std::path::Path;

use ulide_platform::watch::{Change, ChangeKind};

use super::IndexState;
use super::tree::{DirState, NodeId, ROOT, Tree};

/// 1 回のまとまりでこの件数を超えたら名前一覧は差分で直さず作り直しの扱いにする（R-08、A-009）
pub const INDEX_DIFF_MAX: usize = 2_000;

/// 読み込み済みツリーの再列挙（M-011 §4.8、R-07）。
#[derive(Debug, Default, PartialEq, Eq)]
pub struct TreePlan {
    pub reload: Vec<NodeId>,
    pub root_gone: bool,
}

/// 名前の構成が変わった範囲だけを再列挙する。あふれは読み込み済みの範囲を再確認する。
pub fn plan_tree(tree: &Tree, changes: &[Change], overflow: bool) -> TreePlan {
    if changes
        .iter()
        .any(|change| change.rel.as_os_str().is_empty() && removal(change.kind))
    {
        return TreePlan {
            root_gone: true,
            ..TreePlan::default()
        };
    }
    let mut reload = Vec::new();
    if overflow {
        let mut todo = vec![ROOT];
        while let Some(node) = todo.pop() {
            if reloadable(tree.state(node)) {
                reload.push(node);
                todo.extend(tree.children(node).iter().rev());
            }
        }
    } else {
        let mut parents = HashMap::new();
        let mut seen = HashSet::new();
        for change in changes
            .iter()
            .filter(|change| change.kind != ChangeKind::Modified)
        {
            let Some(parent) = change.rel.parent() else {
                continue;
            };
            let Some(id) = *parents
                .entry(parent)
                .or_insert_with(|| tree.node_by_path(&tree.root_path().join(parent)))
            else {
                continue;
            };
            if !reloadable(tree.state(id)) || seen.contains(&id) {
                continue;
            }
            if tree.state(id) == DirState::Loading
                || tree
                    .node_by_path(&tree.root_path().join(&change.rel))
                    .is_some()
                    == removal(change.kind)
            {
                seen.insert(id);
                reload.push(id);
            }
        }
    }
    TreePlan {
        reload,
        root_gone: false,
    }
}

fn reloadable(state: DirState) -> bool {
    matches!(state, DirState::Loaded | DirState::Loading)
}

fn removal(kind: ChangeKind) -> bool {
    matches!(kind, ChangeKind::Removed | ChangeKind::RenamedFrom)
}

/// 名前一覧に適用する差分（M-011 §4.8、R-09）。
#[derive(Debug, Default, PartialEq, Eq)]
pub struct IndexPlan {
    pub remove: Vec<(String, String)>,
    pub remove_dirs: Vec<String>,
    pub classify: Vec<String>,
    pub rebuild: bool,
    pub stale_after_build: bool,
}

/// 一覧の構築状態に応じて、差分、再構築、または構築完了後の再確認を選ぶ。
pub fn plan_index(state: Option<IndexState>, changes: &[Change], overflow: bool) -> IndexPlan {
    let mut plan = IndexPlan::default();
    let Some(state) = state else {
        return plan;
    };
    if state == IndexState::Building {
        plan.stale_after_build = overflow
            || changes
                .iter()
                .any(|change| change.kind != ChangeKind::Modified);
        return plan;
    }
    if overflow || changes.len() > INDEX_DIFF_MAX {
        plan.rebuild = true;
        return plan;
    }
    if changes
        .iter()
        .any(|change| change.kind != ChangeKind::Modified && change.rel.to_str().is_none())
    {
        plan.rebuild = true;
        return plan;
    }
    for change in changes
        .iter()
        .filter(|change| change.kind != ChangeKind::Modified)
    {
        let Some(name) = change.rel.file_name() else {
            continue;
        };
        let relative = slash_path(&change.rel);
        if removal(change.kind) {
            plan.remove.push((
                slash_path(change.rel.parent().unwrap_or(Path::new(""))),
                name.to_string_lossy().into_owned(),
            ));
            plan.remove_dirs.push(relative);
        } else {
            plan.classify.push(relative);
        }
    }
    plan
}

fn slash_path(path: &Path) -> String {
    path.components()
        .map(|component| component.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

/// 進行中の再列挙につき追加依頼を一回まで保持する（M-011 §4.8）。
#[derive(Debug, Default)]
pub struct DirReloadState {
    running: HashSet<NodeId>,
    again: HashSet<NodeId>,
}

impl DirReloadState {
    /// そのフォルダの読み直しが実行中か（US6、FR-024）
    pub fn is_running(&self, node: NodeId) -> bool {
        self.running.contains(&node)
    }

    /// 読み直しを依頼する。true なら今すぐ `ListDir` を出す。実行中なら追加の 1 回だけを予約して false（実行中 1 ＋ 追加 1）
    pub fn request(&mut self, node: NodeId, already_loading: bool) -> bool {
        if already_loading || self.running.contains(&node) {
            self.running.insert(node);
            self.again.insert(node);
            false
        } else {
            self.running.insert(node);
            true
        }
    }

    /// 読み直しの完了。true なら予約されていた追加の 1 回を出す
    pub fn finish(&mut self, node: NodeId) -> bool {
        self.running.remove(&node);
        self.again.remove(&node)
    }

    /// ツリーの作り直しでノードの番号が変わったときに付け替える
    pub fn remap(&mut self, map: &[NodeId]) {
        for set in [&mut self.running, &mut self.again] {
            *set = set
                .drain()
                .filter_map(|id| map.get(id as usize).copied().filter(|&id| id != u32::MAX))
                .collect();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use ulide_platform::fs::DirEntry;

    fn load(tree: &mut Tree, node: NodeId, children: &[(&str, bool)]) {
        if tree.state(node) != DirState::Loading {
            assert!(tree.begin_load(node));
        }
        tree.append_sorted(
            node,
            children
                .iter()
                .map(|(name, is_dir)| {
                    (
                        DirEntry {
                            name: (*name).into(),
                            is_dir: *is_dir,
                            is_reparse: false,
                        },
                        (*name).into(),
                    )
                })
                .collect(),
        );
        let _ = tree.finish_load(node, Ok(()));
    }

    fn sample() -> (Tree, NodeId, NodeId, NodeId) {
        let mut tree = Tree::new(PathBuf::from("C:/ws"));
        load(&mut tree, ROOT, &[("docs", true), ("src", true)]);
        let docs = tree.node_by_path(Path::new("C:/ws/docs")).unwrap();
        let src = tree.node_by_path(Path::new("C:/ws/src")).unwrap();
        load(&mut tree, src, &[("deep", true), ("a.rs", false)]);
        let deep = tree.node_by_path(Path::new("C:/ws/src/deep")).unwrap();
        load(&mut tree, deep, &[]);
        (tree, docs, src, deep)
    }

    fn change(path: &str, kind: ChangeKind) -> Change {
        Change {
            rel: PathBuf::from(path),
            kind,
        }
    }

    use ChangeKind::*;

    macro_rules! tree_cases {
        ($($name:ident, $dirs:ident, $src:ident, $deep:ident; $changes:expr; $overflow:expr => $want:expr;)*) => {
            $(#[test] fn $name() {
                let (tree, $dirs, $src, $deep) = sample();
                let want: Vec<NodeId> = $want;
                assert_eq!(plan_tree(&tree, &$changes, $overflow).reload, want);
            })*
        };
    }

    tree_cases! {
        tp01_addition_reloads_parent, _docs, src, _deep; [change("src/b.rs", Added)]; false => vec![src];
        tp02_existing_addition_is_idempotent, _docs, _src, _deep; [change("src/a.rs", Added)]; false => vec![];
        tp03_absent_removal_is_idempotent, _docs, _src, _deep; [change("src/zz.rs", Removed)]; false => vec![];
        tp04_removal_reloads_parent, _docs, src, _deep; [change("src/a.rs", Removed)]; false => vec![src];
        tp05_rename_reloads_parent_once, _docs, src, _deep; [change("src/a.rs", RenamedFrom), change("src/c.rs", RenamedTo)]; false => vec![src];
        tp06_unloaded_parent_is_ignored, _docs, _src, _deep; [change("docs/x.md", Added)]; false => vec![];
        tp08_contents_do_not_change_tree, _docs, _src, _deep; [change("src/a.rs", Modified)]; false => vec![];
        tp09_unknown_parent_is_ignored, _docs, _src, _deep; [change("src/deep/x/y.rs", Added)]; false => vec![];
        tp10_root_addition_reloads_root, _docs, _src, _deep; [change("new.txt", Added)]; false => vec![ROOT];
        tp11_overflow_reloads_all_loaded_directories, _docs, src, deep; []; true => vec![ROOT, src, deep];
    }

    #[test]
    fn tp07_loaded_but_collapsed_directory_is_refreshed() {
        let (mut tree, docs, _, _) = sample();
        load(&mut tree, docs, &[]);
        tree.set_expanded(docs, false);
        assert_eq!(
            plan_tree(&tree, &[change("docs/x.md", Added)], false).reload,
            [docs]
        );
    }

    #[test]
    fn tp12_empty_removed_path_marks_root_gone() {
        let (tree, _, _, _) = sample();
        assert!(plan_tree(&tree, &[change("", Removed)], false).root_gone);
    }

    #[test]
    fn tp13_two_waiting_notifications_coalesce_into_one_followup() {
        let mut state = DirReloadState::default();
        let node = 1;
        assert!(state.request(node, false));
        assert!(!state.request(node, true));
        assert!(!state.request(node, true));
        assert!(state.finish(node));
        assert!(state.request(node, false));
        assert!(!state.finish(node));
    }

    #[test]
    fn tp14_many_files_in_one_parent_produce_one_plan_entry() {
        let (tree, _, src, _) = sample();
        let changes: Vec<_> = (0..10_000)
            .map(|n| change(&format!("src/new{n}.txt"), Added))
            .collect();
        let start = std::time::Instant::now();
        assert_eq!(plan_tree(&tree, &changes, false).reload, [src]);
        if !cfg!(debug_assertions) {
            assert!(
                start.elapsed() <= std::time::Duration::from_millis(5),
                "{:?}",
                start.elapsed()
            );
        }
    }

    #[test]
    fn ip01_remove_considers_both_a_file_and_a_subtree() {
        let plan = plan_index(
            Some(IndexState::Complete),
            &[change("src/a.rs", Removed)],
            false,
        );
        assert_eq!(plan.remove, [("src".into(), "a.rs".into())]);
        assert_eq!(plan.remove_dirs, ["src/a.rs"]);
    }

    #[test]
    fn ip02_addition_is_classified() {
        let plan = plan_index(
            Some(IndexState::Complete),
            &[change("src/b.rs", Added)],
            false,
        );
        assert_eq!(plan.classify, ["src/b.rs"]);
    }

    #[test]
    fn ip03_rename_removes_old_and_classifies_new() {
        let plan = plan_index(
            Some(IndexState::Complete),
            &[change("a.rs", RenamedFrom), change("b.rs", RenamedTo)],
            false,
        );
        assert_eq!(plan.remove, [("".into(), "a.rs".into())]);
        assert_eq!(plan.classify, ["b.rs"]);
    }

    #[test]
    fn ip04_modified_file_is_not_a_name_change() {
        assert_eq!(
            plan_index(
                Some(IndexState::Complete),
                &[change("src/a.rs", Modified)],
                false
            ),
            IndexPlan::default()
        );
    }

    #[test]
    fn ip05_overflow_rebuilds_the_index() {
        assert!(plan_index(Some(IndexState::Complete), &[], true).rebuild);
    }

    #[test]
    fn ip06_many_changes_rebuild_the_index() {
        let many = vec![change("file.txt", Added); INDEX_DIFF_MAX + 1];
        assert!(plan_index(Some(IndexState::Complete), &many, false).rebuild);
    }

    #[test]
    fn ip07_index_being_built_is_marked_stale() {
        let plan = plan_index(Some(IndexState::Building), &[change("x.rs", Added)], false);
        assert!(plan.stale_after_build && !plan.rebuild && plan.classify.is_empty());
    }

    #[test]
    fn ip08_unbuilt_index_does_not_start_for_changes() {
        assert_eq!(
            plan_index(None, &[change("x.rs", Added)], true),
            IndexPlan::default()
        );
    }

    #[test]
    fn ip10_truncated_index_still_accepts_removals() {
        let plan = plan_index(
            Some(IndexState::Truncated),
            &[change("x.rs", Removed)],
            false,
        );
        assert_eq!(plan.remove, [("".into(), "x.rs".into())]);
        assert!(!plan.rebuild);
    }
}
