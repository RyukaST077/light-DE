//! 重ねて描く部品（M-033 の部分集合：単位 #7）。
//!
//! - [`text_input::TextInput`]：1 行の入力欄（IME・クリップボード対応）。単位 #8（ファイル名検索）・#9（ツリーの名前入力）でも使う。
//! - [`find_bar::FindBar`]：検索・置換バー（SCR-003）。
//! - [`quick_open::QuickOpen`]：ファイル名検索（Ctrl+P：SCR-002、単位 #8）。
//!
//! - [`goto_line::GotoLine`]：行へ移動（Ctrl+G、単位 #17）。
//! - [`branch_picker::BranchPicker`]：ブランチ切替・作成（Ctrl+Shift+B、単位 #23）。
//! - [`stash_picker::StashPicker`]：Stash 保存／一覧（単位 #24）。
//!
//! 起動時には何も作らない（`AppState.find` は `None`：原則 III）。

pub mod branch_picker;
pub mod conflict_bar;
pub mod find_bar;
pub mod goto_line;
pub mod quick_open;
pub mod stash_picker;
pub mod text_input;

pub use branch_picker::{BranchPicker, BranchPickerAction, BranchPickerProbe};
pub use stash_picker::{StashPicker, StashPickerAction, StashPickerProbe};

use ulide_core::search::MatchRange;
use ulide_platform::ui::{TimerId, layout_owner};

/// 検索語の入力欄の `LayoutKey.owner`（A-021。値は `layout_owner::FIND_INPUT`）。
pub const OWNER_FIND_QUERY: u32 = layout_owner::FIND_INPUT;
/// 置換語の入力欄の `LayoutKey.owner`（A-021。値は `layout_owner::REPLACE_INPUT`）。
pub const OWNER_FIND_REPLACE: u32 = layout_owner::REPLACE_INPUT;

/// 1 MB 超の入力中のデバウンス（150 ms の一度だけ：A-020）。
/// 1＝自動スクロール、2＝通知、3＝構文ハイライト（単位 #6）と重ならない。
pub const FIND_TIMER: TimerId = 5;

/// `EditorView::paint` に渡す一致の強調（R-09）。
#[derive(Clone, Copy, Debug)]
pub struct FindHighlights<'a> {
    /// 昇順・重ならない一致（バイト）
    pub ranges: &'a [MatchRange],
    /// 現在の一致の添字（`ranges` の中）
    pub current: Option<usize>,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// FIND_TIMER は既存のタイマー ID（自動スクロール・通知・構文）と重ならない。
    #[test]
    fn find_timer_is_distinct_from_the_other_timers() {
        assert_eq!(FIND_TIMER, 5);
        assert_ne!(FIND_TIMER, crate::editor_view::AUTOSCROLL_TIMER);
        assert_ne!(FIND_TIMER, crate::shell::NOTICE_TIMER);
        assert_ne!(FIND_TIMER, crate::editor_view::TIMER_SYNTAX);
    }

    /// 退避のタイマー（`TIMER_SNAPSHOT`、app の `recovery_flow.rs` に定義。ui は app に依存しないので
    /// 値 4 をここに書く）は 1・2・3・5 と重ならない。
    #[test]
    fn snapshot_timer_id_4_is_distinct_from_the_other_timers() {
        const TIMER_SNAPSHOT: TimerId = 4;
        let others = [
            crate::editor_view::AUTOSCROLL_TIMER,
            crate::shell::NOTICE_TIMER,
            crate::editor_view::TIMER_SYNTAX,
            FIND_TIMER,
        ];
        assert_eq!(others, [1, 2, 3, 5]);
        assert!(!others.contains(&TIMER_SNAPSHOT));
    }
}
