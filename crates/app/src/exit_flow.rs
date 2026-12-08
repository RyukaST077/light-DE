//! アプリの終了の確認（単位 #14：BRL-006）。未保存のタブがあれば C-001、実行中のコマンドがあれば C-002 を
//! この順に出し、どこでキャンセルしても何も変えずに戻る。判断は `ulide_core::close_flow::ExitFlow`、
//! ここは「ダイアログを出す・保存を頼む・閉じる」の配線だけ。`session_ending`（OS の終了）は通らない。

use ulide_core::close_flow::{ExitAnswer, ExitFlow, ExitPhase, ExitStep};
use ulide_core::tabs::TabId;
use ulide_platform::ui::{DialogRequest, DialogResult, Window};
use ulide_ui::messages::{self, EXIT_RUNNING_TAG, EXIT_UNSAVED_TAG};

use crate::controller::{AppHandler, AppState};
use crate::file_flow::{AfterSave, FlowIn, SaveOutcomeKind};
use crate::terminal_flow;

/// 終了を要求された（×・Alt+F4・［終了］）。確認の流れ・タブを閉じる流れ・他のダイアログが出ている間は無視する。
pub(crate) fn start(h: &mut AppHandler, win: &dyn Window) {
    let st = &h.state;
    if st.exit_flow.is_some() || st.close_flow.is_some() || st.has_any_dialog() {
        return;
    }
    let unsaved: Vec<TabId> = st
        .tabs
        .iter()
        .map(|t| t.id)
        .filter(|&id| st.tabs.needs_close_confirm(id))
        .collect();
    let (flow, step) = ExitFlow::start(unsaved, terminal_flow::running_now(st));
    h.state.exit_flow = (!flow.is_done()).then_some(flow);
    run_step(h, step, win);
}

/// `ExitStep` を実行する。続きは応答（ダイアログの答え・`SaveFinished`）が来たときに進める。
fn run_step(h: &mut AppHandler, step: ExitStep, win: &dyn Window) {
    match step {
        ExitStep::AskUnsaved(ids) => {
            let rows = rows(&h.state, &ids);
            let req = DialogRequest::Task {
                spec: messages::c001_task(&rows),
                tag: EXIT_UNSAVED_TAG,
            };
            h.request_dialog(win, req, Some("C-001"), None, "");
        }
        ExitStep::SaveTab(id) => h.flow_in(FlowIn::CmdSave(id, AfterSave::CloseFlow), win),
        ExitStep::AskRunning => {
            let req = DialogRequest::Task {
                spec: messages::c002_task(
                    &terminal_flow::running_names(&h.state),
                    terminal_flow::running_total(&h.state),
                ),
                tag: EXIT_RUNNING_TAG,
            };
            h.request_dialog(win, req, Some("C-002"), None, "");
        }
        ExitStep::Terminate { discard } => {
            h.state.exit_flow = None;
            h.close(win, discard);
        }
        ExitStep::Abort => {
            h.state.exit_flow = None;
            h.sync_doc(win, true);
            h.sync_ime(win);
        }
    }
}

/// C-001 の行：（表示名、親フォルダのフルパス。新規は無し）をタブの並びの順に。
fn rows(st: &AppState, ids: &[TabId]) -> Vec<(String, Option<String>)> {
    let names = st.tabs.display_names();
    ids.iter()
        .filter_map(|&id| {
            let i = st.tabs.iter().position(|t| t.id == id)?;
            let parent = st
                .tabs
                .get(id)?
                .path
                .as_deref()
                .and_then(|p| p.parent())
                .map(|p| p.to_string_lossy().into_owned());
            Some((names[i].clone(), parent))
        })
        .collect()
}

/// 応答を流れへ渡し、終わったら破棄して次の `Step` を実行する。
fn answer(h: &mut AppHandler, win: &dyn Window, a: ExitAnswer) {
    let running = terminal_flow::running_now(&h.state);
    let Some(f) = h.state.exit_flow.as_mut() else {
        return;
    };
    let step = f.on_answer(a, running);
    if f.is_done() {
        h.state.exit_flow = None;
    }
    run_step(h, step, win);
}

/// C-001（tag 19）・C-002（tag 20）の答え。扱ったら true。ボタン以外（取り消し・失敗）はキャンセル。
pub(crate) fn dialog_done(
    h: &mut AppHandler,
    win: &dyn Window,
    tag: u32,
    result: &DialogResult,
) -> bool {
    let a = match (tag, result) {
        (EXIT_UNSAVED_TAG, DialogResult::Button(messages::BTN_SAVE_EXIT)) => ExitAnswer::SaveAnd,
        (EXIT_UNSAVED_TAG, DialogResult::Button(messages::BTN_DISCARD_EXIT)) => {
            ExitAnswer::DiscardAnd
        }
        (EXIT_RUNNING_TAG, DialogResult::Button(messages::BTN_EXIT)) => ExitAnswer::Proceed,
        (EXIT_UNSAVED_TAG | EXIT_RUNNING_TAG, _) => ExitAnswer::Cancel,
        _ => return false,
    };
    answer(h, win, a);
    h.sync_ime(win);
    true
}

/// 「保存して終了」の 1 タブの保存が終わった。この流れの保存なら応答して true（保存中の編集が残れば閉じない）。
pub(crate) fn on_save_finished(
    h: &mut AppHandler,
    win: &dyn Window,
    tab: TabId,
    outcome: SaveOutcomeKind,
) -> bool {
    if h.state.exit_flow.as_ref().and_then(ExitFlow::saving) != Some(tab) {
        return false;
    }
    let a = match outcome {
        SaveOutcomeKind::Saved => ExitAnswer::Saved {
            still_dirty: h.state.tabs.get(tab).is_some_and(|t| t.is_dirty()),
        },
        SaveOutcomeKind::Failed => ExitAnswer::SaveFailed,
        SaveOutcomeKind::Cancelled => ExitAnswer::SaveCancelled,
    };
    answer(h, win, a);
    true
}

/// 保存中は入力を捨てる（保存の最中に内容が変わらないように）。
pub(crate) fn blocks_input(st: &AppState) -> bool {
    st.exit_flow
        .as_ref()
        .is_some_and(|f| f.phase() == ExitPhase::Saving)
}

/// probe の `exiting`：0 なし、1 C-001 待ち、2 保存中、3 C-002 待ち。
pub(crate) fn probe_code(st: &AppState) -> u8 {
    match st.exit_flow.as_ref().map(ExitFlow::phase) {
        Some(ExitPhase::AskingUnsaved) => 1,
        Some(ExitPhase::Saving) => 2,
        Some(ExitPhase::AskingRunning) => 3,
        _ => 0,
    }
}

#[cfg(test)]
mod tests;
