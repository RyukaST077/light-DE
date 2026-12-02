//! ワークスペース（フォルダを開いた状態）の OS 非依存の部分（M-011 §5、FR-005）。
//!
//! 除外の規則（[`exclude`]）・自然順（[`natural`]）・ファイルツリー（[`tree`]）・ファイル名の一覧（[`index`]）・
//! 名前の検証（[`name`]）・削除の計画（[`delete`]）。
//! OS へのアクセスは `ulide_platform::fs::FsOps` 越し（テストは `FakeFs`）。

pub mod delete;
pub mod exclude;
pub mod fs_apply;
pub mod index;
pub mod name;
pub mod natural;
pub mod tree;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

pub use exclude::ExcludeRules;
pub use index::{Candidate, IndexChunk, IndexCursor, IndexState, NameIndex, QueryResult};
pub use tree::{DirState, NodeId, NodeKind, ROOT, Tree, escape_display};

/// 開いているワークスペース（M-011 §5）。置き換えのたびに `rev` が増え、古い版の結果は捨てる（FR-005）。
pub struct Workspace {
    /// 版
    pub rev: u64,
    pub tree: Tree,
    pub root_missing: bool,
    pub dir_reload: fs_apply::DirReloadState,
    pub index_stale_after_build: bool,
    /// 除外の規則（ジョブには `Arc` の複製を渡す：R-03）
    pub rules: Arc<ExcludeRules>,
    /// 名前の一覧（初回のファイル名検索で作る：ASM-104）
    pub index: Option<NameIndex>,
    /// 列挙中の依頼（`req` → フォルダ）
    pub pending: HashMap<u64, NodeId>,
}

impl Workspace {
    /// ルートだけを持つワークスペース（一覧なし・依頼なし）。
    pub fn new(root: PathBuf, rules: Arc<ExcludeRules>, rev: u64) -> Workspace {
        Workspace {
            rev,
            tree: Tree::new(root),
            root_missing: false,
            dir_reload: fs_apply::DirReloadState::default(),
            index_stale_after_build: false,
            rules,
            index: None,
            pending: HashMap::new(),
        }
    }

    /// 通知の版が今のワークスペースのものか（古ければ捨てる：W16）。
    pub fn accept(&self, rev: u64) -> bool {
        rev == self.rev
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn w16_stale_rev_is_rejected() {
        let ws = Workspace::new(
            PathBuf::from(r"C:\ws"),
            Arc::new(ExcludeRules::default()),
            7,
        );
        assert!(ws.accept(7));
        assert!(!ws.accept(6));
        assert!(!ws.accept(8));
        assert!(ws.index.is_none() && ws.pending.is_empty());
        assert_eq!(ws.tree.root_path(), PathBuf::from(r"C:\ws"));
        assert_eq!(ws.rules.len(), 1);
    }
}
