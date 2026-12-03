//! M-016 の部分集合（単位 #4：タブを閉じる流れ。data-model §4、contracts/core-tabs.md §3）。
//!
//! 1 つのタブを閉じるときの確認 → 保存 → 閉じる、の状態機械。OS・GUI に触れず、次にすることを `Step` で返す。
//! 状態と合わない入力は `Abort`（防御）。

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
}
