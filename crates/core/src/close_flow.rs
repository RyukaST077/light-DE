//! M-016 の部分集合（単位 #4：タブを閉じる流れ。data-model §4、contracts/core-tabs.md §3）。
//!
//! 1 つのタブを閉じるときの確認 → 保存 → 閉じる、の状態機械。OS・GUI に触れず、次にすることを `Step` で返す。
//! 状態と合わない入力は `Abort`（防御）。
//!
//! 単位 #14（M-016 §4.1〜§4.4）：アプリ終了の流れ `ExitFlow`（未保存の確認 C-001 → 全タブ保存 →
//! 実行中コマンドの確認 C-002 → 終了）。次にすることを `ExitStep` で返し、不正な入力は `Abort`。

use std::collections::VecDeque;

use crate::tabs::TabId;

/// 呼び出し側（controller）が次にすること。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// 「保存して閉じますか」（C-004）を出す
    AskTabClose(TabId),
    /// 保存を始める（結果は `Saved`／`SaveFailed`／`SaveCancelled` で返す）
    SaveTab(TabId),
    /// タブを閉じる
    CloseNow(TabId),
    /// 閉じるのをやめる
    Abort,
}

/// 呼び出し側からの応答。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    /// C-004：保存して閉じる
    SaveAnd,
    /// C-004：保存せずに閉じる
    DiscardAnd,
    /// C-004：キャンセル
    Cancel,
    /// 保存が完了した。`still_dirty` は保存中の編集が残っているか
    Saved { still_dirty: bool },
    /// 保存に失敗した
    SaveFailed,
    /// 保存をキャンセルした（保存先の選択・上書き・外部変更の確認など：S-21）
    SaveCancelled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Asking,
    Saving,
    Done,
}

/// 1 つのタブを閉じる流れ。同時に 1 つだけ（M-32）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TabCloseFlow {
    tab: TabId,
    phase: Phase,
}

impl TabCloseFlow {
    /// 開始する。確認が要らなければ即 `CloseNow`（Done）、要れば `AskTabClose`（Asking）。
    pub fn start(tab: TabId, needs_confirm: bool) -> (TabCloseFlow, Step) {
        if needs_confirm {
            let f = TabCloseFlow {
                tab,
                phase: Phase::Asking,
            };
            (f, Step::AskTabClose(tab))
        } else {
            let f = TabCloseFlow {
                tab,
                phase: Phase::Done,
            };
            (f, Step::CloseNow(tab))
        }
    }

    /// 応答を受けて次の `Step` を返す。状態と合わない入力は `Abort` にして終了する。
    pub fn on_answer(&mut self, a: Answer) -> Step {
        let (phase, step) = match (self.phase, a) {
            (Phase::Asking, Answer::SaveAnd) => (Phase::Saving, Step::SaveTab(self.tab)),
            (Phase::Asking, Answer::DiscardAnd) => (Phase::Done, Step::CloseNow(self.tab)),
            (Phase::Asking, Answer::Cancel) => (Phase::Done, Step::Abort),
            (Phase::Saving, Answer::Saved { still_dirty: false }) => {
                (Phase::Done, Step::CloseNow(self.tab))
            }
            // 保存中の編集を守る（閉じない）
            (Phase::Saving, Answer::Saved { still_dirty: true }) => (Phase::Done, Step::Abort),
            (Phase::Saving, Answer::SaveFailed | Answer::SaveCancelled) => {
                (Phase::Done, Step::Abort)
            }
            _ => (Phase::Done, Step::Abort),
        };
        self.phase = phase;
        step
    }

    /// 終わったか。
    pub fn is_done(&self) -> bool {
        self.phase == Phase::Done
    }

    /// 対象のタブ。
    pub fn tab(&self) -> TabId {
        self.tab
    }
}

/// ターミナルのセッションの状態（閉じる判定に必要な分だけ。M-016 §4.6）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TermCloseState {
    /// 未起動（セッションなし）
    NotStarted,
    /// 起動中（シェルの生成を待っている）
    Starting,
    /// 実行中
    Running,
    /// シェルが終了済み（スクロールバックだけが残っている）
    Exited,
    /// 閉じている最中
    Closing,
}

/// ターミナルを閉じる指示への次の動作。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TermCloseStep {
    /// 何もしない（未起動・既に閉じている最中）
    Nothing,
    /// 確認なしで閉じる
    CloseNow,
    /// 確認（SCR-014／C-009）を出す
    Ask,
}

/// 「ターミナルを閉じる」の判定（M-016 §4.6、BRL-006・BRL-015 1）。
///
/// - 未起動・閉じている最中 → `Nothing`
/// - 起動中・終了済み → `CloseNow`（起動は取り消す／スクロールバックを破棄する）
/// - 実行中：シェルが子プロセスを持たない（`Some(false)`）→ `CloseNow`、持つ（`Some(true)`）→ `Ask`。
///   `running` が `None`（判定の失敗）は安全側に倒して `Ask`。
///
/// 確認のあと「閉じる」が押された時点でシェルが終了済みなら、呼び出し側は再判定せずに閉じる
/// （`Exited` を渡せば `CloseNow`）。
pub fn terminal_close(state: TermCloseState, running: Option<bool>) -> TermCloseStep {
    match state {
        TermCloseState::NotStarted | TermCloseState::Closing => TermCloseStep::Nothing,
        TermCloseState::Starting | TermCloseState::Exited => TermCloseStep::CloseNow,
        TermCloseState::Running => match running {
            Some(false) => TermCloseStep::CloseNow,
            Some(true) | None => TermCloseStep::Ask,
        },
    }
}

/// アプリ終了の流れで、呼び出し側（controller）が次にすること（M-016 §4.1〜§4.4、単位 #14）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExitStep {
    /// 「未保存の変更があります」（C-001）を出す。対象はタブバー順
    AskUnsaved(Vec<TabId>),
    /// 1 タブの保存を始める（結果は `Saved`／`SaveFailed`／`SaveCancelled` で返す）
    SaveTab(TabId),
    /// 「実行中のコマンドがあります」（C-002）を出す
    AskRunning,
    /// 終了する。`discard` は未保存の変更を破棄して終了するか
    Terminate { discard: bool },
    /// 終了をやめる
    Abort,
}

/// 呼び出し側からの応答。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExitAnswer {
    /// C-001：すべて保存して終了
    SaveAnd,
    /// C-001：保存せずに終了
    DiscardAnd,
    /// C-002：終了する
    Proceed,
    /// C-001／C-002：キャンセル
    Cancel,
    /// 保存が完了した。`still_dirty` は保存中の編集が残っているか
    Saved { still_dirty: bool },
    /// 保存に失敗した
    SaveFailed,
    /// 保存をキャンセルした（保存先の選択・上書き・外部変更の確認など）
    SaveCancelled,
}

/// 終了の流れの段階。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExitPhase {
    /// C-001 の応答待ち
    AskingUnsaved,
    /// 1 タブを保存中
    Saving,
    /// C-002 の応答待ち
    AskingRunning,
    /// 終わった
    Done,
}

/// アプリ終了の流れ（BRL-006 C1〜C4）。同時に 1 つだけ。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExitFlow {
    phase: ExitPhase,
    /// まだ保存していないタブ（タブバー順）
    pending: VecDeque<TabId>,
    /// 保存中のタブ
    current: Option<TabId>,
    /// 保存せずに終了する指定を覚えておく（`AskingRunning` → `Proceed` で使う）
    discard: bool,
}

impl ExitFlow {
    /// 開始する。`unsaved` は確認が要るタブ（タブバー順）、`running` はターミナルでコマンド実行中か。
    ///
    /// - 未保存なし・実行なし → 即 `Terminate`（Done）
    /// - 未保存なし・実行あり → `AskRunning`
    /// - 未保存あり → `AskUnsaved`
    pub fn start(unsaved: Vec<TabId>, running: bool) -> (ExitFlow, ExitStep) {
        let mut f = ExitFlow {
            phase: ExitPhase::Done,
            pending: VecDeque::new(),
            current: None,
            discard: false,
        };
        let step = if !unsaved.is_empty() {
            f.phase = ExitPhase::AskingUnsaved;
            f.pending = unsaved.iter().copied().collect();
            ExitStep::AskUnsaved(unsaved)
        } else if running {
            f.phase = ExitPhase::AskingRunning;
            ExitStep::AskRunning
        } else {
            ExitStep::Terminate { discard: false }
        };
        (f, step)
    }

    /// 応答を受けて次の `ExitStep` を返す。`running` は「この応答の時点」の判定（再判定。使わない応答では無視）。
    /// 状態と合わない入力は `Abort` にして終了する。
    pub fn on_answer(&mut self, a: ExitAnswer, running: bool) -> ExitStep {
        use ExitAnswer as A;
        use ExitPhase as P;
        match (self.phase, a) {
            (P::AskingUnsaved, A::SaveAnd) => match self.pending.pop_front() {
                Some(t) => self.begin_save(t),
                None => self.finish_saving(running),
            },
            (P::AskingUnsaved, A::DiscardAnd) => {
                self.discard = true;
                self.ask_running_or_terminate(running)
            }
            (P::AskingUnsaved | P::AskingRunning, A::Cancel) => self.abort(),
            (P::Saving, A::Saved { still_dirty: false }) => {
                self.current = None;
                match self.pending.pop_front() {
                    Some(t) => self.begin_save(t),
                    None => self.finish_saving(running),
                }
            }
            // 保存中の編集を守る・失敗・キャンセルは終了しない
            (P::Saving, A::Saved { still_dirty: true } | A::SaveFailed | A::SaveCancelled) => {
                self.abort()
            }
            (P::AskingRunning, A::Proceed) => {
                self.phase = P::Done;
                ExitStep::Terminate {
                    discard: self.discard,
                }
            }
            _ => self.abort(),
        }
    }

    /// 段階。
    pub fn phase(&self) -> ExitPhase {
        self.phase
    }

    /// 終わったか。
    pub fn is_done(&self) -> bool {
        self.phase == ExitPhase::Done
    }

    /// 保存中のタブ（`Saving` のときだけ `Some`）。
    pub fn saving(&self) -> Option<TabId> {
        if self.phase == ExitPhase::Saving {
            self.current
        } else {
            None
        }
    }

    fn begin_save(&mut self, t: TabId) -> ExitStep {
        self.phase = ExitPhase::Saving;
        self.current = Some(t);
        ExitStep::SaveTab(t)
    }

    /// 全タブの保存が終わった：実行中なら C-002、でなければ終了（破棄なし）。
    fn finish_saving(&mut self, running: bool) -> ExitStep {
        self.current = None;
        self.ask_running_or_terminate(running)
    }

    fn ask_running_or_terminate(&mut self, running: bool) -> ExitStep {
        if running {
            self.phase = ExitPhase::AskingRunning;
            ExitStep::AskRunning
        } else {
            self.phase = ExitPhase::Done;
            ExitStep::Terminate {
                discard: self.discard,
            }
        }
    }

    fn abort(&mut self) -> ExitStep {
        self.phase = ExitPhase::Done;
        self.pending.clear();
        self.current = None;
        self.discard = false;
        ExitStep::Abort
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: TabId = TabId(7);

    /// (名前, 未保存か, 応答の列, Step の列（開始の Step を先頭に）, 最後に done か)
    type Case = (&'static str, bool, Vec<Answer>, Vec<Step>, bool);

    #[test]
    fn c01_to_c08_decision_table() {
        use Answer::*;
        use Step::*;
        let cases: Vec<Case> = vec![
            ("C01", false, vec![], vec![CloseNow(T)], true),
            (
                "C02",
                true,
                vec![SaveAnd, Saved { still_dirty: false }],
                vec![AskTabClose(T), SaveTab(T), CloseNow(T)],
                true,
            ),
            (
                "C03",
                true,
                vec![DiscardAnd],
                vec![AskTabClose(T), CloseNow(T)],
                true,
            ),
            ("C04", true, vec![Cancel], vec![AskTabClose(T), Abort], true),
            (
                "C05",
                true,
                vec![SaveAnd, SaveFailed],
                vec![AskTabClose(T), SaveTab(T), Abort],
                true,
            ),
            (
                "C06",
                true,
                vec![SaveAnd, SaveCancelled],
                vec![AskTabClose(T), SaveTab(T), Abort],
                true,
            ),
            (
                "C07",
                true,
                vec![SaveAnd, Saved { still_dirty: true }],
                vec![AskTabClose(T), SaveTab(T), Abort],
                true,
            ),
            (
                "C08",
                true,
                vec![Saved { still_dirty: false }],
                vec![AskTabClose(T), Abort],
                true,
            ),
        ];
        for (name, dirty, answers, want, done) in cases {
            let (mut f, first) = TabCloseFlow::start(T, dirty);
            assert_eq!(f.tab(), T, "{name}");
            let mut got = vec![first];
            // 開始直後：確認ありは未完了、なしは完了
            assert_eq!(f.is_done(), !dirty, "{name} start");
            for a in answers {
                got.push(f.on_answer(a));
            }
            assert_eq!(got, want, "{name}");
            assert_eq!(f.is_done(), done, "{name} done");
        }
    }

    #[test]
    fn c09_input_after_done_aborts_and_stays_done() {
        // 確認なしで Done → 追加入力、確認後に Done → 追加入力
        let (mut f, _) = TabCloseFlow::start(T, false);
        assert_eq!(f.on_answer(Answer::Cancel), Step::Abort);
        assert!(f.is_done());

        let (mut g, _) = TabCloseFlow::start(T, true);
        assert_eq!(g.on_answer(Answer::DiscardAnd), Step::CloseNow(T));
        assert!(g.is_done());
        assert_eq!(g.on_answer(Answer::Cancel), Step::Abort);
        assert!(g.is_done());
    }

    #[test]
    fn mismatched_inputs_abort_in_every_phase() {
        use Answer::*;
        let all = [
            SaveAnd,
            DiscardAnd,
            Cancel,
            Saved { still_dirty: false },
            Saved { still_dirty: true },
            SaveFailed,
            SaveCancelled,
        ];
        // Saving 中の C-004 の応答は不正
        for a in [SaveAnd, DiscardAnd, Cancel] {
            let (mut f, _) = TabCloseFlow::start(T, true);
            f.on_answer(SaveAnd);
            assert_eq!(f.on_answer(a), Step::Abort, "{a:?}");
            assert!(f.is_done());
        }
        // Asking 中の保存結果は不正
        for a in [
            Saved { still_dirty: false },
            Saved { still_dirty: true },
            SaveFailed,
            SaveCancelled,
        ] {
            let (mut f, _) = TabCloseFlow::start(T, true);
            assert_eq!(f.on_answer(a), Step::Abort, "{a:?}");
            assert!(f.is_done());
        }
        // Done の後はどれも Abort
        for a in all {
            let (mut f, _) = TabCloseFlow::start(T, false);
            assert_eq!(f.on_answer(a), Step::Abort, "{a:?}");
            assert!(f.is_done());
        }
    }

    #[test]
    fn tc01_to_tc08_terminal_close_table() {
        use TermCloseState::*;
        use TermCloseStep::*;
        // (ID, 状態, running, 期待)
        let cases: [(&str, TermCloseState, Option<bool>, TermCloseStep); 8] = [
            ("TC01", NotStarted, None, Nothing),
            ("TC02", Starting, None, CloseNow),
            ("TC03", Running, Some(false), CloseNow),
            ("TC04", Running, Some(true), Ask),
            ("TC05", Running, None, Ask),
            ("TC06", Exited, None, CloseNow),
            ("TC07", Closing, None, Nothing),
            // TC08：Ask の後の「閉じる」の時点で既に Exited → 再判定せず CloseNow
            ("TC08", Exited, Some(true), CloseNow),
        ];
        for (id, state, running, want) in cases {
            assert_eq!(terminal_close(state, running), want, "{id}");
        }
    }

    const A: TabId = TabId(1);
    const B: TabId = TabId(2);

    /// (名前, 未保存, 開始時 running, (応答, その時点の running) の列, ExitStep の列（開始を先頭に）)
    type XCase = (
        &'static str,
        Vec<TabId>,
        bool,
        Vec<(ExitAnswer, bool)>,
        Vec<ExitStep>,
    );

    #[test]
    fn x01_to_x15_decision_table() {
        use ExitAnswer::*;
        use ExitStep::*;
        let sv = Saved { still_dirty: false };
        let cases: Vec<XCase> = vec![
            (
                "X01",
                vec![],
                false,
                vec![],
                vec![Terminate { discard: false }],
            ),
            (
                "X02",
                vec![],
                true,
                vec![(Proceed, true)],
                vec![AskRunning, Terminate { discard: false }],
            ),
            (
                "X03",
                vec![],
                true,
                vec![(Cancel, true)],
                vec![AskRunning, Abort],
            ),
            (
                "X04",
                vec![A],
                false,
                vec![(SaveAnd, false), (sv, false)],
                vec![
                    AskUnsaved(vec![A]),
                    SaveTab(A),
                    Terminate { discard: false },
                ],
            ),
            (
                "X05",
                vec![A],
                false,
                vec![(DiscardAnd, false)],
                vec![AskUnsaved(vec![A]), Terminate { discard: true }],
            ),
            (
                "X06",
                vec![A],
                false,
                vec![(Cancel, false)],
                vec![AskUnsaved(vec![A]), Abort],
            ),
            (
                "X07",
                vec![A, B],
                false,
                vec![(SaveAnd, false), (sv, false), (sv, false)],
                vec![
                    AskUnsaved(vec![A, B]),
                    SaveTab(A),
                    SaveTab(B),
                    Terminate { discard: false },
                ],
            ),
            (
                "X08",
                vec![A, B],
                false,
                vec![(SaveAnd, false), (SaveFailed, false)],
                vec![AskUnsaved(vec![A, B]), SaveTab(A), Abort],
            ),
            (
                "X09",
                vec![A, B],
                false,
                vec![(SaveAnd, false), (sv, false), (SaveCancelled, false)],
                vec![AskUnsaved(vec![A, B]), SaveTab(A), SaveTab(B), Abort],
            ),
            (
                "X10",
                vec![A],
                false,
                vec![(SaveAnd, false), (Saved { still_dirty: true }, false)],
                vec![AskUnsaved(vec![A]), SaveTab(A), Abort],
            ),
            (
                "X11",
                vec![A],
                true,
                vec![(DiscardAnd, true), (Proceed, true)],
                vec![AskUnsaved(vec![A]), AskRunning, Terminate { discard: true }],
            ),
            (
                "X12",
                vec![A],
                true,
                vec![(DiscardAnd, true), (Cancel, true)],
                vec![AskUnsaved(vec![A]), AskRunning, Abort],
            ),
            (
                "X13",
                vec![A],
                true,
                vec![(DiscardAnd, false)],
                vec![AskUnsaved(vec![A]), Terminate { discard: true }],
            ),
            (
                "X14",
                vec![A],
                true,
                vec![(SaveAnd, true), (sv, true), (Proceed, true)],
                vec![
                    AskUnsaved(vec![A]),
                    SaveTab(A),
                    AskRunning,
                    Terminate { discard: false },
                ],
            ),
            (
                "X15",
                vec![A],
                false,
                vec![(SaveAnd, false), (sv, true)],
                vec![AskUnsaved(vec![A]), SaveTab(A), AskRunning],
            ),
        ];
        for (name, unsaved, running, answers, want) in cases {
            let (mut f, first) = ExitFlow::start(unsaved, running);
            let mut got = vec![first];
            for (a, r) in answers {
                got.push(f.on_answer(a, r));
            }
            assert_eq!(got, want, "{name}");
            // 最後の Step が AskRunning 以外の「次の入力を待つ」ものでなければ終わっている
            let waiting = matches!(
                got.last(),
                Some(ExitStep::AskRunning | ExitStep::AskUnsaved(_) | ExitStep::SaveTab(_))
            );
            assert_eq!(f.is_done(), !waiting, "{name} done");
            assert_eq!(f.phase() == ExitPhase::Done, f.is_done(), "{name} phase");
            if f.phase() != ExitPhase::Saving {
                assert_eq!(f.saving(), None, "{name} saving");
            }
        }
    }

    #[test]
    fn x07_phase_and_saving_progress() {
        let sv = ExitAnswer::Saved { still_dirty: false };
        let (mut f, _) = ExitFlow::start(vec![A, B], false);
        assert_eq!(f.phase(), ExitPhase::AskingUnsaved);
        assert_eq!(f.saving(), None);
        f.on_answer(ExitAnswer::SaveAnd, false);
        assert_eq!(f.phase(), ExitPhase::Saving);
        assert_eq!(f.saving(), Some(A));
        f.on_answer(sv, false);
        assert_eq!(f.saving(), Some(B));
        f.on_answer(sv, false);
        assert_eq!(f.phase(), ExitPhase::Done);
        assert_eq!(f.saving(), None);
        // AskingRunning
        let (g, _) = ExitFlow::start(vec![], true);
        assert_eq!(g.phase(), ExitPhase::AskingRunning);
        assert_eq!(g.saving(), None);
    }

    #[test]
    fn x16_mismatched_inputs_abort_in_every_phase() {
        use ExitAnswer::*;
        let all = [
            SaveAnd,
            DiscardAnd,
            Proceed,
            Cancel,
            Saved { still_dirty: false },
            Saved { still_dirty: true },
            SaveFailed,
            SaveCancelled,
        ];
        // (段階, 不正な応答)
        let bad: [(ExitPhase, ExitAnswer); 5] = [
            (ExitPhase::AskingUnsaved, Saved { still_dirty: false }),
            (ExitPhase::AskingUnsaved, Proceed),
            (ExitPhase::Saving, SaveAnd),
            (ExitPhase::AskingRunning, SaveAnd),
            (ExitPhase::AskingRunning, Saved { still_dirty: false }),
        ];
        for (phase, a) in bad {
            let (mut f, _) = match phase {
                ExitPhase::AskingUnsaved => ExitFlow::start(vec![A], false),
                ExitPhase::Saving => {
                    let (mut f, s) = ExitFlow::start(vec![A], false);
                    f.on_answer(SaveAnd, false);
                    (f, s)
                }
                _ => ExitFlow::start(vec![], true),
            };
            assert_eq!(f.phase(), phase);
            assert_eq!(f.on_answer(a, false), ExitStep::Abort, "{phase:?} {a:?}");
            assert!(f.is_done());
            assert_eq!(f.saving(), None);
            // Done の後はどれも Abort
            for b in all {
                assert_eq!(f.on_answer(b, true), ExitStep::Abort, "{b:?}");
                assert!(f.is_done());
            }
        }
        // 開始で Done（確認なし）の後もどれも Abort
        for b in all {
            let (mut f, _) = ExitFlow::start(vec![], false);
            assert_eq!(f.on_answer(b, false), ExitStep::Abort, "{b:?}");
            assert!(f.is_done());
        }
    }
}
