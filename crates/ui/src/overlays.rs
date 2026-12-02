//! 重ねて描く部品（M-033 の部分集合：単位 #7）。
//!
//! - [`text_input::TextInput`]：1 行の入力欄（IME・クリップボード対応）。単位 #8（ファイル名検索）・#9（ツリーの名前入力）でも使う。
//! - [`find_bar::FindBar`]：検索・置換バー（SCR-003）。
//! - [`quick_open::QuickOpen`]：ファイル名検索（Ctrl+P：SCR-002、単位 #8）。
//!
//! 起動時には何も作らない（`AppState.find` は `None`：原則 III）。

pub mod find_bar;
pub mod quick_open;
pub mod text_input;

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
}
