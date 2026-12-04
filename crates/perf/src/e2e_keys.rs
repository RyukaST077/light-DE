//! `ulide-perf e2e --only keys`：E300〜E306（AC-076・AC-105 の補い。specs/backlog.md「MVP リリースまでの残り」）。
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
use crate::e2e_ctx::{Ed, R, WAIT_MS};
use crate::input::{self, Mods};

/// この群のステップ（7 個）
#[allow(dead_code)] // 単体テストが番号を確かめる
pub const STEP_IDS: [&str; 7] = ["E300", "E301", "E302", "E303", "E304", "E305", "E306"];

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
/// IME の切り替えに変わって IDE に届かない（M-034 §4.2）ので、代わりのキー Ctrl+Shift+T で同じコマンドを確かめ、
/// Ctrl+@ そのものは表駆動テスト K19 と受入試験（JIS 配列）に任せる
fn e306(ed: &mut Ed) -> R {
    let jis = input::oem3_is_jis_at();
    let visible = |f: &crate::probe::Full| f.terminal.as_ref().is_some_and(|t| t.panel_visible);
    let before = visible(&ed.full()?);
    ed.fg()?;
    if jis {
        input::chord(Mods::CTRL, VK_OEM_3);
    } else {
        input::chord(Mods::CTRL_SHIFT, VK_T);
    }
    ed.wait("the terminal panel toggles", WAIT_MS, |f| {
        visible(f) != before
    })?;
    // 閉じる（パネルを隠すだけ。シェルは動いたまま：FR-052）
    ed.fg()?;
    if jis {
        input::chord(Mods::CTRL, VK_OEM_3);
    } else {
        input::chord(Mods::CTRL_SHIFT, VK_T);
    }
    ed.wait("the terminal panel toggles back", WAIT_MS, |f| {
        visible(f) == before
    })?;
    Ok(if jis {
        "Ctrl+@ (JIS layout) opened and hid the terminal panel".into()
    } else {
        "101 layout: Ctrl+@ cannot be sent (VK_OEM_3 is the IME toggle); the same command by Ctrl+Shift+T opened and hid the panel. Ctrl+@ itself: table test K19 + acceptance on a JIS keyboard".into()
    })
}

/// E303・E304 はツリーが要るので、一時フォルダをワークスペースとして開いた 2 つ目の IDE で行う
const WORKSPACE_ENV: &str = "ULIDE_PERF_WORKSPACE";

type StepFn = fn(&mut Ed) -> R;

pub fn run(exe: &Path, shots: Option<&Path>) -> Result<Vec<Step>, String> {
    let mut steps = Vec::with_capacity(STEP_IDS.len());

    // 1 つ目：ワークスペースなし（E300〜E302・E305・E306）
    let mut ed = Ed::launch(exe, shots)?;
    let plain: [(&'static str, StepFn); 5] = [
        ("E300", e300),
        ("E301", e301),
        ("E302", e302),
        ("E305", e305),
        ("E306", e306),
    ];
    steps.extend(plain.into_iter().map(|(id, f)| ed.step(id, f)));
    // ターミナルのシェルが動いていると終了の確認（C-002）が出るので、閉じてから終える
    if ed
        .full()
        .ok()
        .and_then(|f| f.terminal)
        .is_some_and(|t| t.state == "running")
    {
        let _ = ed.fg();
        input::chord(Mods::ALT, VK_T);
        if ed.wait_popup(true, 2000) {
            input::tap(VK_C);
            sleep(Duration::from_millis(500));
        }
    }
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
    fn step_ids_are_e300_to_e306() {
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
