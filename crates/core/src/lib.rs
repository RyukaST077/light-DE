//! `ulide-core`：light-DE の編集コア（M-004 buffer、M-005 undo、M-006 editor）。
//!
//! OS・GUI に依存しない（憲章 原則 IV）。依存は `ropey`・`unicode-segmentation`・`ulide-platform`（トレイトと型のみ、std のみ：単位 #3 の R-02）・std。
//! 位置はすべて UTF-8 のバイトオフセット。座標（DIP）は ui が `ViewMetrics` 経由で渡す。

#![forbid(unsafe_code)]

pub mod buffer;
pub mod close_flow;
pub mod editor;
pub mod errlog;
pub mod error;
pub mod external_change;
pub mod fileio;
pub mod git;
pub mod recovery;
pub mod search;
pub mod settings;
pub mod syntax;
pub mod tabs;
pub mod undo;
pub mod workspace;

pub use buffer::{Buffer, BufferSnapshot, Edit, Eol, EolSummary, fnv1a, fnv1a_update};
pub use editor::*;
pub use error::CoreError;
/// ui・app が ropey に直接依存せずに `Buffer::line_text` の戻り値を名指しできるようにする。
pub use ropey::RopeSlice;
pub use undo::*;
