//! 疑似コンソール（ConPTY）の抽象（単位 #12：specs/013-integrated-terminal/contracts/platform-pty.md §1）。
//!
//! 型は data-model.md §3。実装は platform-win32、試験用の偽実装は `fake::FakePty`（`fake` 機能）。

use crate::PlatformError;
use std::path::PathBuf;

/// 起動の指定。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PtySpec {
    pub shell: String,
    pub cwd: PathBuf,
    pub cols: u16,
    pub rows: u16,
}

/// 起動の成功の情報。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpawnInfo {
    pub shell_pid: u32,
    pub shell_name: String,
}

/// 終了の理由。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EndReason {
    Exited,
    ForceKilled,
    Closed,
    ReadError,
    Panic,
}

/// 終了の知らせ。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PtyEnd {
    pub reason: EndReason,
    pub code: Option<u32>,
}

/// pty からの通知の受け手（読み取り・制御のスレッドから呼ばれる）。
pub trait PtySink: Send {
    /// 起動の結果（必ず 1 回：P2）。
    fn spawned(&mut self, r: Result<SpawnInfo, PlatformError>);
    /// 出力。`reply` は入力の待ち行列へ積まれる。
    fn output(&mut self, bytes: &[u8], reply: &mut Vec<u8>);
    /// 終了（最後に 1 回：P3）。
    fn ended(&mut self, e: PtyEnd);
}

/// 起動した pty の操作。
pub trait PtyControl: Send {
    /// 待ち行列へ積むだけ（FR-008）。
    fn write(&self, bytes: Vec<u8>);
    /// 50 ms のまとめは実装側（R-06）。
    fn resize(&self, cols: u16, rows: u16);
    /// ジョブ内のプロセス数（BRL-015 1）。取れなければ `None`。
    fn process_count(&self) -> Option<usize>;
    /// 子プロセスの名前（最大 `max` 個：S-40）。
    fn child_names(&self, max: usize) -> Vec<String>;
    /// 非同期（R-04）。
    fn close(&self);
    /// 終了まで最大 `timeout_ms` 待つ。IDE の終了のときだけ。
    fn wait(&self, timeout_ms: u32) -> bool;
    /// `ended` の後に呼ぶ（待たない）。
    fn join(self: Box<Self>);
}

/// pty の起動口。`FsOps` と同じく `Arc<dyn Pty>` で渡す。
pub trait Pty: Send + Sync {
    /// 測定用（`ULIDE_PERF_READY` のときだけ app が呼ぶ：A-008）：次の `start` を起動の失敗にする。既定は何もしない。
    fn perf_fail_next(&self) {}

    fn start(
        &self,
        spec: PtySpec,
        sink: Box<dyn PtySink>,
    ) -> Result<Box<dyn PtyControl>, PlatformError>;
}

#[cfg(all(test, feature = "fake"))]
mod tests {
    use crate::fake::{FakePty, FakePtyHandle};
    use crate::pty::*;
    use crate::{ErrorKind, PlatformError};
    use std::sync::{Arc, Mutex};

    #[derive(Clone, Debug, PartialEq)]
    enum Ev {
        Spawned(Result<SpawnInfo, ErrorKind>),
        Output(Vec<u8>),
        Ended(PtyEnd),
    }

    struct Rec {
        log: Arc<Mutex<Vec<Ev>>>,
        reply: Vec<u8>,
        /// output の中で handle を触る（デッドロックしないことの確認）
        probe: Option<FakePtyHandle>,
    }

    impl PtySink for Rec {
        fn spawned(&mut self, r: Result<SpawnInfo, PlatformError>) {
            self.log
                .lock()
                .unwrap()
                .push(Ev::Spawned(r.map_err(|e| e.kind)));
        }
        fn output(&mut self, bytes: &[u8], reply: &mut Vec<u8>) {
            if let Some(h) = &self.probe {
                let _ = h.writes();
            }
            self.log.lock().unwrap().push(Ev::Output(bytes.to_vec()));
            reply.extend_from_slice(&self.reply);
        }
        fn ended(&mut self, e: PtyEnd) {
            if let Some(h) = &self.probe {
                let _ = h.writes();
            }
            self.log.lock().unwrap().push(Ev::Ended(e));
        }
    }

    fn spec() -> PtySpec {
        PtySpec {
            shell: "cmd.exe".into(),
            cwd: "C:/w".into(),
            cols: 80,
            rows: 24,
        }
    }

    fn setup(reply: &[u8]) -> (FakePtyHandle, Arc<Mutex<Vec<Ev>>>, Box<dyn PtyControl>) {
        let (pty, h) = FakePty::new();
        let log = Arc::new(Mutex::new(Vec::new()));
        let ctl = pty
            .start(
                spec(),
                Box::new(Rec {
                    log: log.clone(),
                    reply: reply.to_vec(),
                    probe: Some(h.clone()),
                }),
            )
            .unwrap();
        (h, log, ctl)
    }

    fn info() -> SpawnInfo {
        SpawnInfo {
            shell_pid: 42,
            shell_name: "cmd.exe".into(),
        }
    }

    /// PF01：start → spawn_ok → output → end の順に sink が呼ばれる。
    #[test]
    fn pf01_order() {
        let (h, log, ctl) = setup(b"R");
        assert_eq!(h.starts(), 1);
        assert_eq!(h.last_spec(), Some(spec()));
        h.spawn_ok(42, "cmd.exe");
        assert_eq!(h.output(b"hi"), b"R".to_vec());
        h.end(EndReason::Exited, Some(3));
        assert_eq!(
            *log.lock().unwrap(),
            vec![
                Ev::Spawned(Ok(info())),
                Ev::Output(b"hi".to_vec()),
                Ev::Ended(PtyEnd {
                    reason: EndReason::Exited,
                    code: Some(3)
                }),
            ]
        );
        ctl.join();
        assert_eq!(h.joins(), 1);
    }

    /// PF02：spawn_err の後は end・output が来ない（P2）。
    #[test]
    fn pf02_spawn_err_drops_the_rest() {
        let (h, log, _ctl) = setup(b"R");
        h.spawn_err(PlatformError::new(ErrorKind::Spawn, 2, None));
        assert!(h.output(b"x").is_empty());
        h.end(EndReason::Exited, Some(0));
        assert_eq!(
            *log.lock().unwrap(),
            vec![Ev::Spawned(Err(ErrorKind::Spawn))]
        );
    }

    /// PF03：end の後の output・write は捨てられる（P3・P4）。表駆動：end の理由ごと。
    #[test]
    fn pf03_after_end_dropped() {
        for (reason, code) in [
            (EndReason::Exited, Some(0)),
            (EndReason::ForceKilled, None),
            (EndReason::Closed, None),
            (EndReason::ReadError, None),
            (EndReason::Panic, None),
        ] {
            let (h, log, ctl) = setup(b"");
            h.spawn_ok(1, "cmd.exe");
            ctl.write(b"before".to_vec());
            ctl.resize(100, 30);
            h.end(reason, code);
            ctl.write(b"after".to_vec());
            assert!(h.output(b"late").is_empty(), "{reason:?}");
            h.end(EndReason::Exited, Some(9)); // 2 回目の end も来ない
            let log = log.lock().unwrap();
            assert_eq!(log.len(), 2, "{reason:?}");
            assert_eq!(log[1], Ev::Ended(PtyEnd { reason, code }));
            assert_eq!(h.writes(), vec![b"before".to_vec()], "{reason:?}");
            assert_eq!(h.resizes(), vec![(100, 30)]);
        }
    }

    #[test]
    fn records_controls_and_failures() {
        let (h, _log, ctl) = setup(b"");
        h.set_process_count(Some(3));
        h.set_children(vec!["a".into(), "b".into(), "c".into()]);
        assert_eq!(ctl.process_count(), Some(3));
        assert_eq!(ctl.child_names(2), vec!["a".to_string(), "b".to_string()]);
        assert_eq!(ctl.child_names(9).len(), 3);
        ctl.close();
        assert!(ctl.wait(500));
        assert_eq!((h.closes(), h.waits()), (1, vec![500]));
        h.set_process_count(None);
        assert_eq!(ctl.process_count(), None);

        let (pty, h) = FakePty::new();
        h.fail_start(Some(PlatformError::new(ErrorKind::Internal, 0, None)));
        let sink = Box::new(Rec {
            log: Default::default(),
            reply: vec![],
            probe: None,
        });
        assert_eq!(
            pty.start(spec(), sink).err().unwrap().kind,
            ErrorKind::Internal
        );
        assert_eq!(h.starts(), 1);
    }
}
