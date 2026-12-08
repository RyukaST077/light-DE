//! `ulide-perf e2e --only keys`：E300〜E316（AC-076・AC-105 の補い。specs/backlog.md「MVP リリースまでの残り」）。
//!
//! ASM-059 のショートカットのうち、ほかの群の E2E が実際には押していなかったキー（Ctrl+Shift+Z・Ctrl+H・Ctrl+Shift+S・
//! Shift+F6・Ctrl+Shift+←・Ctrl+@）と、マウスを使わずに 5 つのメニュー・文脈メニューを開けること（AC-105）を実アプリで確かめる。
//! ほかのキーと、その E2E の番号の対応は specs/backlog.md から参照する試験記録（`docs/test-records/AC-076_AC-105.md`）に書く。
//! 判定は probe（本文の長さ・ハッシュ、検索バー、ツリーの幅・フォーカス、ターミナル）と、ダイアログ・メニューの窓の有無。

use std::path::Path;
use std::thread::sleep;
use std::time::Duration;

use windows::Win32::UI::Input::KeyboardAndMouse::*;

use crate::dialog;
use crate::e2e::Step;
use crate::e2e_ctx::{Ed, R, WAIT_MS, h};
use crate::e2e_term::{close_all_terminals, menu_item};
use crate::input::{self, Mods};
use crate::probe::Full;

/// この群のステップ（17 個。E307〜E316 は 0.2.0 の VS Code 揃えのキー：specs/017-vscode-keybindings）
#[allow(dead_code)] // 単体テストが番号を確かめる
pub const STEP_IDS: [&str; 17] = [
    "E300", "E301", "E302", "E303", "E304", "E305", "E306", "E307", "E308", "E309", "E310", "E311",
    "E312", "E313", "E314", "E315", "E316",
];

/// メニューのアクセスキー（ui の `messages::MENU_ACCESS`：ファイル・編集・ワークスペース・表示・ターミナル）
const MENU_KEYS: [(char, VIRTUAL_KEY); 5] = [
    ('F', VK_F),
    ('E', VK_E),
    ('W', VK_W),
    ('V', VK_V),
    ('T', VK_T),
];

/// パネルの幅を 1 回で変える量（M-034：`ViewResizePanel(±16)`）
const RESIZE_STEP: f64 = 16.0;

fn ensure(cond: bool, msg: impl FnOnce() -> String) -> Result<(), String> {
    if cond { Ok(()) } else { Err(msg()) }
}

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() < 0.6
}

/// E300：Ctrl+Shift+Z（やり直しの 2 つ目のキー）
fn e300(ed: &mut Ed) -> R {
    let f0 = ed.new_tab()?;
    let len0 = f0.p.len;
    let typed = ed.type_in("abc", |f| f.p.len == len0 + 3)?;
    let (len1, hash1) = (typed.p.len, typed.p.hash);
    input::chord(Mods::CTRL, VK_Z);
    let undone = ed.wait("Ctrl+Z undoes", WAIT_MS, |f| f.p.len < len1)?;
    input::chord(Mods::CTRL_SHIFT, VK_Z);
    ed.wait("Ctrl+Shift+Z redoes", WAIT_MS, |f| {
        f.p.len == len1 && f.p.hash == hash1
    })?;
    Ok(format!(
        "len {len1} -> {} (Ctrl+Z) -> {len1} (Ctrl+Shift+Z), hash restored",
        undone.p.len
    ))
}

/// E301：Ctrl+H（置換バーを開く）→ Esc で閉じる
fn e301(ed: &mut Ed) -> R {
    ed.fg()?;
    input::chord(Mods::CTRL, VK_H);
    let f = ed.wait("Ctrl+H opens the replace bar", WAIT_MS, |f| {
        f.find.as_ref().is_some_and(|b| b.open && b.replace_mode)
    })?;
    let focus = f.find.as_ref().map(|b| b.focus.clone()).unwrap_or_default();
    input::tap(VK_ESCAPE);
    ed.wait("Esc closes the bar", WAIT_MS, |f| {
        f.find.as_ref().is_none_or(|b| !b.open)
    })?;
    Ok(format!("replace bar opened (focus {focus}), Esc closed it"))
}

/// E302：Ctrl+Shift+S（名前を付けて保存のダイアログ）→ 取り消し。本文は変わらない
fn e302(ed: &mut Ed) -> R {
    let before = ed.full()?.p;
    ed.fg()?;
    input::chord(Mods::CTRL_SHIFT, VK_S);
    let dlg = dialog::wait_file_dialog(&ed.ide, Duration::from_millis(5000))
        .ok_or("Ctrl+Shift+S did not open the save dialog")?;
    let class = dialog::class_of(dlg);
    ensure(dialog::cancel_file_dialog(&ed.ide), || {
        "could not cancel the save dialog".into()
    })?;
    let after = ed.wait("the dialog closed", WAIT_MS, |f| f.dialog.is_none())?;
    ensure(
        after.p.len == before.len && after.p.hash == before.hash,
        || "the text changed after cancelling".into(),
    )?;
    Ok(format!(
        "save dialog ({class}) opened and was cancelled, text unchanged"
    ))
}

/// F6 でツリーへフォーカスを移す（ターミナルを開いていないので エディタ → ツリー。ワークスペースを開いた IDE で使う）
fn focus_tree(ed: &Ed) -> Result<f64, String> {
    ed.fg()?;
    input::tap(VK_F6);
    let f = ed.wait("F6 moves the focus to the tree", WAIT_MS, |f| {
        f.tree.as_ref().is_some_and(|t| t.focus)
    })?;
    Ok(f.tree.map_or(0.0, |t| t.rect[2]))
}

/// E303：Shift+F6（前の領域へ）。ツリー → エディタに戻り、文字がエディタに入る
fn e303(ed: &mut Ed) -> R {
    focus_tree(ed)?;
    input::chord(Mods::SHIFT, VK_F6);
    let f = ed.wait("Shift+F6 moves the focus back", WAIT_MS, |f| {
        f.tree.as_ref().is_none_or(|t| !t.focus)
    })?;
    let len = f.p.len;
    ed.type_in("z", |f| f.p.len == len + 1)?;
    Ok("F6 -> tree, Shift+F6 -> editor (typed text lands in the editor)".into())
}

/// E304：Ctrl+Shift+→／← でツリーの幅を ±16 DIP
fn e304(ed: &mut Ed) -> R {
    let w0 = focus_tree(ed)?;
    input::chord(Mods::CTRL_SHIFT, VK_RIGHT);
    let wider = ed.wait("Ctrl+Shift+Right widens the tree", WAIT_MS, |f| {
        f.tree
            .as_ref()
            .is_some_and(|t| near(t.rect[2], w0 + RESIZE_STEP))
    })?;
    input::chord(Mods::CTRL_SHIFT, VK_LEFT);
    ed.wait("Ctrl+Shift+Left narrows the tree", WAIT_MS, |f| {
        f.tree.as_ref().is_some_and(|t| near(t.rect[2], w0))
    })?;
    input::chord(Mods::SHIFT, VK_F6);
    ed.wait("back to the editor", WAIT_MS, |f| {
        f.tree.as_ref().is_none_or(|t| !t.focus)
    })?;
    Ok(format!(
        "tree width {w0:.0} -> {:.0} (Ctrl+Shift+Right) -> {w0:.0} (Ctrl+Shift+Left)",
        wider.tree.map_or(0.0, |t| t.rect[2])
    ))
}

/// E305：マウスなしで 5 つのメニュー（Alt+アクセスキー）とエディタの文脈メニュー（Shift+F10）を開いて Esc で閉じる（AC-105）
fn e305(ed: &mut Ed) -> R {
    let mut opened = Vec::new();
    for (c, vk) in MENU_KEYS {
        ed.fg()?;
        input::chord(Mods::ALT, vk);
        ensure(ed.wait_popup(true, 3000), || {
            format!("Alt+{c} did not open its menu (opened so far: {opened:?})")
        })?;
        input::tap(VK_ESCAPE);
        ensure(ed.wait_popup(false, 3000), || {
            format!("Esc did not close the Alt+{c} menu")
        })?;
        // Alt の後の Esc でメニューバーに残る選択を外す
        input::tap(VK_ESCAPE);
        sleep(Duration::from_millis(150));
        opened.push(c);
    }
    ed.fg()?;
    input::chord(Mods::SHIFT, VK_F10);
    ensure(ed.wait_popup(true, 3000), || {
        "Shift+F10 did not open the editor context menu".into()
    })?;
    input::tap(VK_ESCAPE);
    ensure(ed.wait_popup(false, 3000), || {
        "Esc did not close the context menu".into()
    })?;
    Ok(format!(
        "menus opened by Alt+{opened:?} and the context menu by Shift+F10, all closed by Esc"
    ))
}

/// E306：Ctrl+@（ターミナルの開閉）。JIS 配列のときだけ物理キーで確かめる。101 配列＋日本語 IME では VK_OEM_3 が
/// IME の切り替えに変わって IDE に届かない（M-034 §4.2）ので、代わりに同じコマンドをメニュー［表示］→［ターミナル(M)］で確かめ、
/// Ctrl+@ そのものは表駆動テスト K19 と受入試験（JIS 配列）に任せる
fn e306(ed: &mut Ed) -> R {
    let jis = input::oem3_is_jis_at();
    let before = term_visible(&ed.full()?);
    toggle_term_keys(ed, jis, false)?;
    ed.wait("the terminal panel toggles", WAIT_MS, |f| {
        term_visible(f) != before
    })?;
    // 閉じる（パネルを隠すだけ。シェルは動いたまま：FR-052）
    toggle_term_keys(ed, jis, false)?;
    ed.wait("the terminal panel toggles back", WAIT_MS, |f| {
        term_visible(f) == before
    })?;
    Ok(if jis {
        "Ctrl+@ (JIS layout) opened and hid the terminal panel".into()
    } else {
        "101 layout: Ctrl+@ cannot be sent (VK_OEM_3 is the IME toggle); the same command by the menu View>Terminal opened and hid the panel. Ctrl+@ itself: table test K19 + acceptance on a JIS keyboard".into()
    })
}

fn term_visible(f: &crate::probe::Full) -> bool {
    f.terminal.as_ref().is_some_and(|t| t.panel_visible)
}

/// ターミナルの開閉を 1 回送る。JIS 配列なら物理キー（`shift`＝Ctrl+Shift+@、でなければ Ctrl+@）、
/// 101 配列ならメニュー経由（VK_OEM_3 を送ると IME の状態まで変わるため）
fn toggle_term_keys(ed: &Ed, jis: bool, shift: bool) -> Result<(), String> {
    ed.fg()?;
    if jis {
        let m = if shift { Mods::CTRL_SHIFT } else { Mods::CTRL };
        input::chord(m, VK_OEM_3);
    } else {
        input::toggle_terminal();
    }
    Ok(())
}

/// ターミナルにフォーカスがあればエディタへ戻す（新しいキーはターミナルではシェルへ行くため。本文の 1 行目をクリック）
fn focus_editor(ed: &Ed) -> Result<(), String> {
    ed.fg()?;
    if ed
        .full()?
        .terminal
        .as_ref()
        .is_some_and(|t| t.panel_visible && t.focused)
    {
        ed.click_text(0, 4.0, input::Button::Left)?;
        sleep(Duration::from_millis(150));
    }
    Ok(())
}

/// 新しいタブを作って `text`（ASCII・LF・字下げなし）を入力し、キャレットを 1 行目の先頭に置く。（入力直後の probe, 全体の長さ）
fn fresh(ed: &Ed, text: &str) -> Result<(crate::probe::Full, u64), String> {
    let f0 = ed.new_tab()?;
    focus_editor(ed)?;
    let want = f0.p.len + text.len() as u64;
    let typed = ed.type_in(text, |f| f.p.len == want)?;
    input::chord(Mods::CTRL, VK_HOME);
    let f = ed.wait("Ctrl+Home goes to line 1", WAIT_MS, |f| f.p.line == 1)?;
    Ok((f, typed.p.len))
}

/// 開いたファイルをアクティブにして、エディタにフォーカスがある状態にする
fn open_focus(ed: &Ed, name: &str) -> Result<Full, String> {
    ed.open(name)?;
    focus_editor(ed)?;
    ed.full()
}

/// Shift+Alt
const SHIFT_ALT: Mods = Mods {
    ctrl: false,
    shift: true,
    alt: true,
};

/// E307：Ctrl+K → Ctrl+O でフォルダ選択が開く（取り消す）。Ctrl+Shift+O は何も開かない（0.2.0：FR-001）
fn e307(ed: &mut Ed) -> R {
    ed.new_tab()?;
    focus_editor(ed)?;
    let n = ed.full()?.tabs.len();
    ed.fg()?;
    input::open_folder_keys();
    let dlg = dialog::wait_file_dialog(&ed.ide, Duration::from_millis(5000))
        .ok_or("Ctrl+K, Ctrl+O did not open the folder dialog")?;
    let class = dialog::class_of(dlg);
    ensure(dialog::cancel_file_dialog(&ed.ide), || {
        "could not cancel the folder dialog".into()
    })?;
    ed.wait("the dialog closed", WAIT_MS, |f| f.dialog.is_none())?;
    // 旧キー：何も起きない（フォルダ選択もターミナルの開閉も）
    let vis = term_visible(&ed.full()?);
    ed.fg()?;
    input::chord(Mods::CTRL_SHIFT, VK_O);
    sleep(Duration::from_millis(500));
    ensure(dialog::file_dialog(&ed.ide).is_none(), || {
        "Ctrl+Shift+O still opens a file/folder dialog".into()
    })?;
    let f = ed.full()?;
    ensure(term_visible(&f) == vis && f.tabs.len() == n, || {
        "Ctrl+Shift+O changed the terminal or the tabs".into()
    })?;
    Ok(format!(
        "Ctrl+K, Ctrl+O opened a dialog ({class}) and it was cancelled; Ctrl+Shift+O opened nothing for 500 ms. (the probe cannot tell the folder picker from the file picker, nor show the pending-key status text)"
    ))
}

/// E308：Ctrl+Shift+@（VK_OEM_3）で新しいターミナル（019：パネルの開閉から改めた。開閉は Ctrl+J：E334）。
/// JIS 配列のときだけ物理キーで確かめる（E306 と同じ理由）。101 配列では同じコマンドをメニュー［ターミナル］→［新しいターミナル(N)］で
/// 確かめる。後始末として、足したターミナルを閉じ、パネルの表示を元に戻す（あとの手順のエディタの配置を変えない）
fn e308(ed: &mut Ed) -> R {
    let jis = input::oem3_is_jis_at();
    let before = ed.full()?.terminal;
    let n0 = before.as_ref().map_or(0, |t| t.tabs.len());
    let vis0 = before.as_ref().is_some_and(|t| t.panel_visible);
    ed.fg()?;
    if jis {
        input::chord(Mods::CTRL_SHIFT, VK_OEM_3);
    } else {
        menu_item(ed, VK_N)?;
    }
    let added = ed.wait("a new terminal is added and shown", WAIT_MS, |f| {
        f.terminal
            .as_ref()
            .is_some_and(|t| t.panel_visible && t.tabs.len() == n0 + 1 && t.state == "running")
    })?;
    let t = term_of(&added)?;
    let d = format!(
        "tabs {n0} -> {} (front {}), panel shown {}",
        t.tabs.len(),
        t.active_number,
        t.panel_visible
    );
    // 後始末：足したターミナル（前面）を閉じ、パネルの表示を元に戻す
    menu_item(ed, VK_C)?;
    ed.wait("the added terminal is closed", WAIT_MS, |f| {
        f.terminal.as_ref().is_none_or(|t| t.tabs.len() == n0)
    })?;
    let now = ed.full()?.terminal.is_some_and(|t| t.panel_visible);
    if now != vis0 {
        input::toggle_terminal();
        ed.wait("the panel is back to the first state", WAIT_MS, |f| {
            term_visible(f) == vis0
        })?;
    }
    Ok(if jis {
        format!("Ctrl+Shift+@ (JIS layout) added a terminal: {d}")
    } else {
        format!(
            "101 layout: Ctrl+Shift+@ (Ctrl+Shift+VK_OEM_3) cannot be sent (it is converted to the IME toggle and would change the user's IME state); the same command by the menu Terminal>New terminal (N) added one: {d}. Ctrl+Shift+@ itself: table test + acceptance on a JIS keyboard"
        )
    })
}

fn term_of(f: &Full) -> Result<&crate::probe::TermInfo, String> {
    f.terminal
        .as_ref()
        .ok_or_else(|| "the probe's terminal is null".to_string())
}

/// E309：Alt+↑（行を上へ移動）。1 回の Ctrl+Z で戻る
fn e309(ed: &mut Ed) -> R {
    let (t, len0) = fresh(ed, "a\nb\nc")?;
    let hash0 = t.p.hash;
    let exact = hash0 == h("a\nb\nc");
    input::tap(VK_DOWN);
    ed.wait("caret on line 2", WAIT_MS, |f| f.p.line == 2)?;
    input::chord(Mods::ALT, VK_UP);
    let moved = ed.wait("Alt+Up moves the line up", WAIT_MS, |f| {
        f.p.len == len0 && f.p.hash != hash0 && f.p.line == 1
    })?;
    ensure(!exact || moved.p.hash == h("b\na\nc"), || {
        "the text after Alt+Up is not b/a/c".into()
    })?;
    input::chord(Mods::CTRL, VK_Z);
    ed.wait("one Ctrl+Z restores", WAIT_MS, |f| f.p.hash == hash0)?;
    Ok(format!(
        "a/b/c, caret line 2: Alt+Up -> line 1 and text changed ({}), one Ctrl+Z restored the hash",
        if exact {
            "hash == b/a/c"
        } else {
            "same len; content not hash-verified (buffer hash differs from the LF text)"
        }
    ))
}

/// E310：Shift+Alt+↓（行の複製）→ Ctrl+Shift+K（行の削除）→ Ctrl+Z を 2 回
fn e310(ed: &mut Ed) -> R {
    let (t, len0) = fresh(ed, "a\nb\nc")?;
    let hash0 = t.p.hash;
    input::chord(SHIFT_ALT, VK_DOWN);
    ed.wait("Shift+Alt+Down duplicates line 1", WAIT_MS, |f| {
        f.p.len == len0 + 2 && f.p.line == 2
    })?;
    input::chord(Mods::CTRL_SHIFT, VK_K);
    ed.wait("Ctrl+Shift+K deletes the line", WAIT_MS, |f| {
        f.p.len == len0 && f.p.hash == hash0
    })?;
    input::chord(Mods::CTRL, VK_Z);
    ed.wait("the first Ctrl+Z undoes the delete", WAIT_MS, |f| {
        f.p.len == len0 + 2
    })?;
    input::chord(Mods::CTRL, VK_Z);
    ed.wait("the second Ctrl+Z undoes the copy", WAIT_MS, |f| {
        f.p.len == len0 && f.p.hash == hash0
    })?;
    Ok(format!(
        "len {len0} -> {} (Shift+Alt+Down) -> {len0} (Ctrl+Shift+K, hash restored) -> {} (Ctrl+Z) -> {len0} (Ctrl+Z, hash restored)",
        len0 + 2,
        len0 + 2
    ))
}

/// E311：Ctrl+L（行の選択）、Ctrl+Enter／Ctrl+Shift+Enter（下／上に行を挿入）
fn e311(ed: &mut Ed) -> R {
    let (t, len0) = fresh(ed, "aaa\nbbb\nccc")?;
    let hash0 = t.p.hash;
    input::tap(VK_DOWN);
    ed.wait("caret on line 2", WAIT_MS, |f| f.p.line == 2)?;
    input::chord(Mods::CTRL, VK_L);
    ed.wait("Ctrl+L selects line 2 with its newline", WAIT_MS, |f| {
        f.p.sel.0 != f.p.sel.1 && f.p.line == 3
    })?;
    input::type_text("x");
    ed.wait("typing replaces the selected line", WAIT_MS, |f| {
        f.p.len == len0 - 4 + 1
    })?;
    input::chord(Mods::CTRL, VK_Z);
    ed.wait("Ctrl+Z restores", WAIT_MS, |f| f.p.hash == hash0)?;
    // 下に挿入（キャレットは行 2 へ）
    input::chord(Mods::CTRL, VK_HOME);
    input::tap(VK_DOWN);
    ed.wait("caret on line 2", WAIT_MS, |f| f.p.line == 2)?;
    input::chord(Mods::CTRL, VK_RETURN);
    ed.wait("Ctrl+Enter inserts a line below", WAIT_MS, |f| {
        f.p.len == len0 + 1 && f.p.line == 3
    })?;
    input::chord(Mods::CTRL, VK_Z);
    ed.wait("Ctrl+Z restores", WAIT_MS, |f| f.p.hash == hash0)?;
    // 上に挿入
    input::chord(Mods::CTRL, VK_HOME);
    input::tap(VK_DOWN);
    ed.wait("caret on line 2", WAIT_MS, |f| f.p.line == 2)?;
    input::chord(Mods::CTRL_SHIFT, VK_RETURN);
    ed.wait("Ctrl+Shift+Enter inserts a line above", WAIT_MS, |f| {
        f.p.len == len0 + 1 && f.p.line == 2
    })?;
    input::chord(Mods::CTRL, VK_Z);
    ed.wait("Ctrl+Z restores", WAIT_MS, |f| f.p.hash == hash0)?;
    Ok(format!(
        "Ctrl+L selected line 2 (caret line 3), typing x: len {len0} -> {} -> undo; Ctrl+Enter / Ctrl+Shift+Enter: len +1, caret line 3 / 2, one Ctrl+Z each restored the hash",
        len0 - 3
    ))
}

/// E312：Ctrl+]／Ctrl+[（字下げの増減）と、`.rs` での Ctrl+/（行コメントの切り替え）
fn e312(ed: &mut Ed) -> R {
    let (t, len0) = fresh(ed, "a\nb\nc")?;
    let hash0 = t.p.hash;
    input::chord(Mods::CTRL, VK_OEM_6);
    ed.wait("Ctrl+] indents by one tab", WAIT_MS, |f| {
        f.p.len == len0 + 1 && f.p.hash != hash0
    })?;
    input::chord(Mods::CTRL, VK_OEM_4);
    ed.wait("Ctrl+[ outdents back", WAIT_MS, |f| {
        f.p.len == len0 && f.p.hash == hash0
    })?;
    // .rs（準備ファイル build.rs＝`fn main() {}`）
    let f = open_focus(ed, "build.rs")?;
    let (rl, rh) = (f.p.len, f.p.hash);
    input::chord(Mods::CTRL, VK_HOME);
    ed.wait("caret on line 1", WAIT_MS, |f| f.p.line == 1)?;
    input::chord(Mods::CTRL, VK_OEM_2);
    ed.wait("Ctrl+/ adds `// `", WAIT_MS, |f| f.p.len == rl + 3)?;
    input::chord(Mods::CTRL, VK_OEM_2);
    ed.wait("Ctrl+/ again removes it", WAIT_MS, |f| {
        f.p.len == rl && f.p.hash == rh
    })?;
    Ok(format!(
        "Ctrl+] len +1 (tab unit) and Ctrl+[ restored the hash; build.rs: Ctrl+/ len {rl} -> {} -> {rl} (hash restored)",
        rl + 3
    ))
}

/// E313：Ctrl+G → 行番号 → Enter でその行へ。Esc で取り消す（キャレットは動かない）
fn e313(ed: &mut Ed) -> R {
    let f = open_focus(ed, "lines100.txt")?;
    let hash0 = f.p.hash;
    input::chord(Mods::CTRL, VK_HOME);
    ed.wait("caret on line 1", WAIT_MS, |f| f.p.line == 1)?;
    input::chord(Mods::CTRL, VK_G);
    sleep(Duration::from_millis(300));
    input::type_text("50");
    sleep(Duration::from_millis(200));
    input::tap(VK_RETURN);
    let at = ed.wait(
        "Ctrl+G, 50, Enter moves the caret to line 50",
        WAIT_MS,
        |f| f.p.line == 50,
    )?;
    ensure(at.p.hash == hash0, || {
        "the digits typed into the box changed the text".into()
    })?;
    // Esc：動かない。箱が閉じていれば ↓ でキャレットが動く
    input::chord(Mods::CTRL, VK_G);
    sleep(Duration::from_millis(300));
    input::type_text("7");
    sleep(Duration::from_millis(200));
    input::tap(VK_ESCAPE);
    ed.never("Esc leaves the caret and the text", 500, |f| {
        f.p.line != 50 || f.p.hash != hash0
    })?;
    input::tap(VK_DOWN);
    ed.wait("the box is closed (Down moves the caret)", WAIT_MS, |f| {
        f.p.line == 51
    })?;
    Ok(format!(
        "lines100.txt: Ctrl+G 50 Enter -> line {} (1-based probe), text unchanged; Ctrl+G 7 Esc left line 50 and closed the box. (the box itself is not probed)",
        at.p.line
    ))
}

/// E314：Ctrl+PageDown／PageUp（タブの切り替え・端で回る）と Ctrl+↓／↑（カーソルを動かさないスクロール）
fn e314(ed: &mut Ed) -> R {
    ed.close_all()?;
    for n in ["tab_a.txt", "tab_b.txt", "tab_c.txt"] {
        open_focus(ed, n)?;
    }
    let step = |ed: &Ed, vk: VIRTUAL_KEY, to: &str, what: &str| -> Result<(), String> {
        ed.fg()?;
        input::chord(Mods::CTRL, vk);
        ed.wait(what, WAIT_MS, |f| f.is_active(to))?;
        Ok(())
    };
    step(
        ed,
        VK_NEXT,
        "tab_a.txt",
        "Ctrl+PageDown wraps from the last tab to the first",
    )?;
    step(
        ed,
        VK_NEXT,
        "tab_b.txt",
        "Ctrl+PageDown goes to the next tab",
    )?;
    step(
        ed,
        VK_PRIOR,
        "tab_a.txt",
        "Ctrl+PageUp goes to the previous tab",
    )?;
    step(
        ed,
        VK_PRIOR,
        "tab_c.txt",
        "Ctrl+PageUp wraps from the first tab to the last",
    )?;
    // スクロール（100 行：画面に入りきらなければ top が動く）
    open_focus(ed, "lines100.txt")?;
    input::chord(Mods::CTRL, VK_HOME);
    ed.wait("caret on line 1", WAIT_MS, |f| f.p.line == 1)?;
    input::repeat(VK_DOWN, 9);
    let f = ed.wait("caret on line 10", WAIT_MS, |f| f.p.line == 10)?;
    let top0 = f.p.top;
    input::chord(Mods::CTRL, VK_DOWN);
    let down = ed.wait("Ctrl+Down scrolls one line", WAIT_MS, |f| {
        f.p.top == top0 + 1 && f.p.line == 10
    })?;
    input::chord(Mods::CTRL, VK_UP);
    ed.wait("Ctrl+Up scrolls back", WAIT_MS, |f| {
        f.p.top == top0 && f.p.line == 10
    })?;
    Ok(format!(
        "tabs a>b>c: PageDown wrapped to a, b; PageUp a, wrapped to c; lines100: top {top0} -> {} (Ctrl+Down) -> {top0} (Ctrl+Up), caret stayed on line 10",
        down.p.top
    ))
}

/// E315：Ctrl+, で設定の画面が開く（Esc で閉じる）
fn e315(ed: &mut Ed) -> R {
    ed.fg()?;
    input::chord(Mods::CTRL, VK_OEM_COMMA);
    let dlg = dialog::wait_settings_dialog(&ed.ide, Duration::from_millis(3000))
        .ok_or("Ctrl+, did not open the settings dialog")?;
    input::tap(VK_ESCAPE);
    let via_esc = dialog::wait_dialog_gone(dlg, Duration::from_millis(3000));
    if !via_esc {
        ensure(dialog::click(dlg, dialog::ID_CANCEL), || {
            "could not close the settings dialog".into()
        })?;
        ensure(
            dialog::wait_dialog_gone(dlg, Duration::from_secs(5)),
            || "the settings dialog did not close".into(),
        )?;
    }
    Ok(format!(
        "Ctrl+, opened the settings dialog, closed by {}",
        if via_esc {
            "Esc"
        } else {
            "the Cancel button (Esc did not close it)"
        }
    ))
}

/// E316：閉じたタブを Ctrl+Shift+T で開き直す
fn e316(ed: &mut Ed) -> R {
    ed.close_all()?;
    open_focus(ed, "tab_a.txt")?;
    open_focus(ed, "tab_b.txt")?;
    ed.fg()?;
    input::chord(Mods::CTRL, VK_W);
    ed.wait("Ctrl+W closes tab_b", WAIT_MS, |f| {
        f.tabs.len() == 1 && f.tab("tab_b.txt").is_none()
    })?;
    let vis = term_visible(&ed.full()?);
    input::chord(Mods::CTRL_SHIFT, VK_T);
    let f = ed.wait("Ctrl+Shift+T reopens tab_b", WAIT_MS, |f| {
        f.tabs.len() == 2 && f.is_active("tab_b.txt")
    })?;
    ensure(term_visible(&f) == vis, || {
        "Ctrl+Shift+T toggled the terminal".into()
    })?;
    Ok("closed tab_b.txt with Ctrl+W, Ctrl+Shift+T reopened it (2 tabs, tab_b active, terminal unchanged). Caret/scroll restore is not checked".into())
}

/// E303・E304 はツリーが要るので、一時フォルダをワークスペースとして開いた 2 つ目の IDE で行う
const WORKSPACE_ENV: &str = "ULIDE_PERF_WORKSPACE";

type StepFn = fn(&mut Ed) -> R;

pub fn run(exe: &Path, shots: Option<&Path>) -> Result<Vec<Step>, String> {
    let mut steps = Vec::with_capacity(STEP_IDS.len());

    // 1 つ目：ワークスペースなし（E300〜E302・E305〜E316）
    let mut ed = Ed::launch(exe, shots)?;
    let plain: [(&'static str, StepFn); 15] = [
        ("E300", e300),
        ("E301", e301),
        ("E302", e302),
        ("E305", e305),
        ("E306", e306),
        ("E307", e307),
        ("E308", e308),
        ("E309", e309),
        ("E310", e310),
        ("E311", e311),
        ("E312", e312),
        ("E313", e313),
        ("E314", e314),
        ("E315", e315),
        ("E316", e316),
    ];
    steps.extend(plain.into_iter().map(|(id, f)| ed.step(id, f)));
    // ターミナルのシェルが動いていると終了の確認（C-002）が出るので、閉じてから終える（019：複数あれば全部）
    let _ = close_all_terminals(&ed);
    let _ = ed.close_all();
    ed.finish();

    // 2 つ目：ワークスペースあり（E303・E304）
    let ws = std::env::temp_dir().join(format!("ulide-keys-e2e-{}", std::process::id()));
    std::fs::create_dir_all(&ws).map_err(|e| format!("{}: {e}", ws.display()))?;
    std::fs::write(
        ws.join("a.txt"),
        "a
",
    )
    .map_err(|e| format!("ws: {e}"))?;
    let ws_s = ws.to_string_lossy().into_owned();
    let tree_steps = (|| -> Result<Vec<Step>, String> {
        let mut ed = Ed::launch_bare(exe, shots, &[(WORKSPACE_ENV, ws_s.as_str())])?;
        ed.wait("the workspace is open", 10_000, |f| f.tree.is_some())?;
        // 起動直後のフォーカスはツリー（Ctrl+N でも移らない）。F6（ツリー → エディタ）で移してから始める
        if ed.full()?.tree.as_ref().is_some_and(|t| t.focus) {
            ed.fg()?;
            input::tap(VK_F6);
            ed.wait("F6 moves the focus to the editor", WAIT_MS, |f| {
                f.tree.as_ref().is_some_and(|t| !t.focus)
            })?;
        }
        let table: [(&'static str, StepFn); 2] = [("E303", e303), ("E304", e304)];
        let out: Vec<Step> = table.into_iter().map(|(id, f)| ed.step(id, f)).collect();
        let _ = ed.close_all();
        ed.finish();
        Ok(out)
    })();
    let _ = std::fs::remove_dir_all(&ws);
    steps.extend(tree_steps?);
    steps.sort_by_key(|s| s.id);
    Ok(steps)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn step_ids_are_e300_to_e316() {
        for (i, id) in STEP_IDS.iter().enumerate() {
            assert_eq!(*id, format!("E{}", 300 + i));
        }
    }

    #[test]
    fn menu_keys_follow_the_menu_bar() {
        // ui の MENU_ACCESS と同じ並び（ファイル・編集・ワークスペース・表示・ターミナル）
        let keys: String = MENU_KEYS.iter().map(|(c, _)| *c).collect();
        assert_eq!(keys, "FEWVT");
        for (c, vk) in MENU_KEYS {
            assert_eq!(vk.0, c as u16);
        }
    }
}
