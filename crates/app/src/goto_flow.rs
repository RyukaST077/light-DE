//! 行へ移動（Ctrl+G：specs/017-vscode-keybindings R-05）の app 側の配線。
//!
//! `GotoLine` は Ctrl+G で作り、閉じたら捨てる（起動時は `AppState.goto = None`：原則 III）。
//! 表示中はキー・文字・IME・マウスをこの部品が先に受ける（`workspace_flow` のファイル名検索と同じ形）。

use ulide_core::editor::EditCmd;
use ulide_platform::ui::{ImeEvent, KeyEvent, MouseEvent, Window};
use ulide_ui::{Area, GotoAction, GotoLine};

use crate::controller::AppHandler;

/// Ctrl+G：表示中なら閉じる。タブが無ければ何もしない。
pub(crate) fn toggle(h: &mut AppHandler, win: &dyn Window) {
    if h.state.goto.is_some() {
        close(h, win, true);
        return;
    }
    let Some(tab) = h.state.tabs.active() else {
        return;
    };
    let buf = &tab.editor.buffer;
    let (cur, total) = (buf.line_of(tab.editor.sel.head) + 1, buf.line_count());
    if h.state.view.is_composing() {
        win.ime().complete();
    }
    let mut g = GotoLine::open(h.state.shell.focus(), cur, total);
    layout(h, &mut g, win);
    h.state.goto = Some(g);
    win.invalidate(None);
}

fn layout(h: &AppHandler, g: &mut GotoLine, win: &dyn Window) {
    let top = h.state.shell.current_layout().editor.y;
    g.layout(win.client_size(), top);
}

/// 閉じる。`restore` なら開いたときの領域へフォーカスを戻す。
pub(crate) fn close(h: &mut AppHandler, win: &dyn Window, restore: bool) {
    let Some(g) = h.state.goto.take() else {
        return;
    };
    if restore {
        h.state.shell.set_focus(g.prev_area());
    }
    win.invalidate(None);
}

/// 画面の大きさが変わったときの配置し直し。
pub(crate) fn relayout(h: &mut AppHandler, win: &dyn Window) {
    if let Some(mut g) = h.state.goto.take() {
        layout(h, &mut g, win);
        h.state.goto = Some(g);
    }
}

fn invalidate(h: &AppHandler, win: &dyn Window) {
    if let Some(g) = h.state.goto.as_ref() {
        win.invalidate(Some(g.rect()));
    }
}

/// 動作を実行する。`CloseAndPass` なら true（同じイベントを従来の経路へ）。
fn run(h: &mut AppHandler, win: &dyn Window, a: GotoAction) -> bool {
    match a {
        GotoAction::Go { line, col } => {
            close(h, win, false);
            h.state.shell.set_focus(Area::Editor);
            // 移動後のキャレットが見える位置へ（`EditorView::apply` がスクロールする）
            h.edit(EditCmd::GotoLine { line, col }, win);
        }
        GotoAction::Close => close(h, win, true),
        GotoAction::CloseAndPass => {
            close(h, win, true);
            return true;
        }
    }
    false
}

/// キー：表示中はこの画面が受ける（Alt+F4・F6 だけ従来へ）。処理したら true。
pub(crate) fn on_key(h: &mut AppHandler, win: &dyn Window, e: &KeyEvent) -> bool {
    const F4: u16 = 0x73;
    const F6: u16 = 0x75;
    if (e.alt && e.vk == F4) || e.vk == F6 {
        return false;
    }
    let Some(g) = h.state.goto.as_mut() else {
        return false;
    };
    let a = g.on_key(e, win.clipboard());
    invalidate(h, win);
    if let Some(a) = a {
        run(h, win, a);
    }
    true
}

/// 文字：表示中は入力欄へ。
pub(crate) fn on_char(h: &mut AppHandler, win: &dyn Window, text: &str) -> bool {
    let Some(g) = h.state.goto.as_mut() else {
        return false;
    };
    g.on_char(text);
    invalidate(h, win);
    true
}

/// IME：表示中は入力欄へ。
pub(crate) fn on_ime(h: &mut AppHandler, win: &dyn Window, ev: &ImeEvent) -> bool {
    let Some(g) = h.state.goto.as_mut() else {
        return false;
    };
    g.on_ime(ev);
    invalidate(h, win);
    true
}

/// マウス：画面の上・入力欄のドラッグ中はこの画面。画面の外の押下は閉じてから従来の経路へ（false を返す）。
pub(crate) fn on_mouse(h: &mut AppHandler, win: &dyn Window, e: &MouseEvent) -> bool {
    let Some(g) = h.state.goto.as_mut() else {
        return false;
    };
    let inside = g.contains(e.pos) || g.is_dragging();
    match g.on_mouse(e, win.shaper()) {
        Some(a) => {
            invalidate(h, win);
            !run(h, win, a)
        }
        None => {
            if inside {
                invalidate(h, win);
            }
            inside
        }
    }
}
