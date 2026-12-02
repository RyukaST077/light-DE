//! ファイルシステム変更通知の OS 抽象。

use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::PlatformError;

/// 監視サービス内で一意の監視 ID（M-020 §4）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct WatchId(pub u32);

/// 監視しているフォルダ内の変更種別（IF-002）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChangeKind {
    Added,
    Removed,
    Modified,
    RenamedFrom,
    RenamedTo,
}

/// 監視対象のフォルダからの相対パスと変更種別（IF-002）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub rel: PathBuf,
    pub kind: ChangeKind,
}

/// 監視スレッドから渡す通知（IF-002）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WatchEvent {
    Changed {
        id: WatchId,
        changes: Vec<Change>,
        overflow: bool,
    },
    Gone(WatchId),
    Failed(WatchId, PlatformError),
}

/// 監視のスレッドから 150 ms ごとのまとまりを受け取る口（M-027 §4.1 の `tx`＋`waker` の一般化：R-03）
pub type WatchSink = Arc<dyn Fn(WatchEvent) + Send + Sync>;
/// true の変更を監視のスレッドで捨てる（除外対象・`.git`：I-10）
pub type WatchFilter = Arc<dyn Fn(WatchId, &Path) -> bool + Send + Sync>;

/// OS のファイルシステム監視（M-020 §4）。
pub trait FsWatch: Send {
    fn watch(&mut self, dir: &Path, recursive: bool) -> Result<WatchId, PlatformError>;
    fn unwatch(&mut self, id: WatchId);
    fn set_filter(&mut self, filter: WatchFilter);
    fn shutdown(&mut self);
    fn thread_running(&self) -> bool;
}
