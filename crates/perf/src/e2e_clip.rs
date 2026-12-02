//! `ulide-perf e2e --only clip`：E80〜E90（specs/005-clipboard-ime/contracts/perf-cli.md §2）。
//!
//! 「他のアプリ」の役は perf 自身（clip.rs の `clip_set_text` ほか）。開始時に `ClipRestore` を作り、終了時（失敗時も）
//! 利用者のクリップボードのテキストを戻す。クリップボードの内容は表示せず、長さ・ハッシュ・一致の可否だけを detail に書く（原則 V）。
//! 内容は `KEYEVENTF_UNICODE` で入力し、各操作の後は probe が期待の状態になるまで最大 5 秒待つ。
//! E90 の貼り付け・コピーの時間は QPC で測る（キーを押した瞬間から、`lines` が揃う／`clip_seq()` が変わるまで）。

use std::path::Path;
use std::thread::sleep;
use std::time::{Duration, Instant};

use windows::Win32::UI::Input::KeyboardAndMouse::*;

use crate::clip::{self, ClipRestore};
use crate::e2e::Step;
use crate::e2e_ctx::{Ed, R, WAIT_MS, brief, h};
use crate::input::{self, Button, Mods};
use crate::probe::fnv1a;
use crate::proc;

/// E90 の貼り付け・コピーそれぞれの上限（ms。SC-004）
pub const E90_BUDGET_MS: f64 = 500.0;
/// E85：`clip_hold` の間の probe の応答の上限（ms）
const E85_PROBE_MS: u128 = 200;

const E80_TEXT: &str = "日本語 abc 😀\nline2\nline3";
const E80_CLIP: &str = "日本語 abc 😀\r\nline2\r\nline3";
const E81_CLIP: &str = "メモ帳から\r\n2行目\r\n";
const E81_ADD: &str = "メモ帳から\n2行目\n";
const FIRST_LINE: &str = "日本語 abc 😀";

fn shift() -> Mods {
    Mods {
        shift: true,
        ..Mods::default()
    }
}

/// クリップボードのテキストが `want` になるまで最大 `ms` 待つ（内容は出さない）
fn wait_clip(what: &str, want: &str, ms: u64) -> Result<(), String> {
    let end = Instant::now() + Duration::from_millis(ms);
    let mut last: Option<usize> = None;
    loop {
        let got = clip::clip_get_text();
        if got.as_deref() == Some(want) {
            return Ok(());
        }
        last = got.map(|s| s.len()).or(last);
        if Instant::now() >= end {
            return Err(format!(
                "{what}: clipboard is not the expected text within {ms} ms (want {}; last read {} bytes)",
                brief(want),
                last.map_or("none".to_string(), |n| n.to_string())
            ));
        }
        sleep(Duration::from_millis(40));
    }
}

/// 1 MB 前後の貼り付け用の文字列：日本語混じり 20,000 行、各行 CRLF
pub fn big_text() -> String {
    let mut s = String::with_capacity(1_100_000);
    for i in 1..=20_000u32 {
        s.push_str(&format!("行{i:05} 日本語のテキスト abcdefghijklmnop\r\n"));
    }
    s
}

/// 「改行を LF にそろえた」内容（IDE のバッファの内容：A-008）
pub fn normalize_eol(s: &str) -> String {
    s.replace("\r\n", "\n")
}

/// 修飾キーを押して、`vk` を押した瞬間の QPC を返す（キーはまだ押したまま：後で `release` を呼ぶ）
fn press_timed(mods: Mods, vk: VIRTUAL_KEY) -> (i64, Vec<VIRTUAL_KEY>) {
    let m = mods.keys();
    for &k in &m {
        input::key_down(k);
        sleep(Duration::from_millis(30));
    }
    let t0 = proc::qpc();
    input::key_down(vk);
    (t0, m)
}

fn release(vk: VIRTUAL_KEY, mods: &[VIRTUAL_KEY]) {
    input::key_up(vk);
    sleep(Duration::from_millis(30));
    for &k in mods.iter().rev() {
        input::key_up(k);
        sleep(Duration::from_millis(30));
    }
}

// ---------------------------------------------------------------------------------------------
// E80〜E87

/// AC-030 前半：IDE で選択してコピー → 他のアプリ（perf）が同じ文字列を読める
fn e80(ed: &mut Ed) -> R {
    let want = h(E80_TEXT);
    ed.fg()?;
    // 起動直後の内容（ensure_editor_focus が空にしている）に打ち込む
    let f = ed.type_in(E80_TEXT, |f| f.p.hash == want)?;
    clip::clip_set_text("sentinel-e80");
    input::chord(Mods::CTRL, VK_A);
    input::chord(Mods::CTRL, VK_C);
    wait_clip("Ctrl+A, Ctrl+C", E80_CLIP, WAIT_MS)?;
    let after = ed.full()?;
    if after.p.hash != f.p.hash {
        return Err("hash changed by Ctrl+A, Ctrl+C".into());
    }
    Ok(format!(
        "clipboard == typed text with CRLF ({}), hash unchanged",
        brief(E80_CLIP)
    ))
}

/// AC-030 後半：他のアプリが置いた CRLF の文字列を貼り付け → LF で入る。末尾の行にカーソル
fn e81(ed: &mut Ed) -> R {
    clip::clip_set_text(E81_CLIP);
    ed.fg()?;
    input::chord(Mods::CTRL, VK_END);
    input::chord(Mods::CTRL, VK_V);
    let content = format!("{E80_TEXT}{E81_ADD}");
    let want = h(&content);
    let f = ed.wait("Ctrl+V of CRLF text", WAIT_MS, |f| f.p.hash == want)?;
    // 末尾が改行の貼り付けなので、カーソルは貼り付けの直後（最後の行の先頭）
    let want_line = content.matches('\n').count() as u64 + 1;
    if (f.p.line, f.p.col) != (want_line, 1) {
        return Err(format!(
            "cursor at line {} col {}, want line {want_line} col 1",
            f.p.line, f.p.col
        ));
    }
    // 画面：貼り付けた 2 行目（表示の上から数えた行）に本文の文字色の画素がある
    let row = want_line - 2 - (f.p.top - 1);
    let fg = ed.theme.fg;
    let (shot, _) = ed.capture()?;
    let g = ed.geo(&f)?;
    let r = g.text_rect(row, 0.0, 120.0);
    let n = shot.count_near(r.0, r.1, r.2, r.3, fg, 48);
    if n < 8 {
        return Err(format!(
            "only {n} fg-colored pixels in the pasted text row {row} (need >= 8)"
        ));
    }
    Ok(format!(
        "hash == h(typed + pasted with LF), cursor line {} col {}, {n} fg pixels in the pasted row",
        f.p.line, f.p.col
    ))
}

/// 切り取り → Undo で元に戻る
fn e82(ed: &mut Ed) -> R {
    let c81 = format!("{E80_TEXT}{E81_ADD}");
    ed.fg()?;
    input::chord(Mods::CTRL, VK_HOME);
    input::chord(shift(), VK_END);
    clip::clip_set_text("sentinel-e82");
    input::chord(Mods::CTRL, VK_X);
    wait_clip("Ctrl+X", FIRST_LINE, WAIT_MS)?;
    let cut = c81.strip_prefix(FIRST_LINE).unwrap_or(&c81).to_string();
    let want = h(&cut);
    ed.wait("first line removed", WAIT_MS, |f| f.p.hash == want)?;
    let f = ed.full_line(1)?;
    if f.p.line_len != 0 {
        return Err(format!("line 1 still has {} bytes", f.p.line_len));
    }
    input::chord(Mods::CTRL, VK_Z);
    let want0 = h(&c81);
    ed.wait("Ctrl+Z restores the cut text", WAIT_MS, |f| {
        f.p.hash == want0
    })?;
    Ok("Ctrl+X: clipboard == the first line, line 1 empty; Ctrl+Z: hash back to the state after E81"
        .to_string())
}

/// 選択の置き換え（1 回の Undo で戻る）
fn e83(ed: &mut Ed) -> R {
    let c81 = format!("{E80_TEXT}{E81_ADD}");
    ed.fg()?;
    input::chord(Mods::CTRL, VK_HOME);
    for _ in 0..3 {
        input::chord(shift(), VK_RIGHT);
    }
    clip::clip_set_text("XY");
    input::chord(Mods::CTRL, VK_V);
    let pasted = c81.replacen("日本語", "XY", 1);
    let want = h(&pasted);
    ed.wait(
        "the selection is replaced by the pasted text",
        WAIT_MS,
        |f| f.p.hash == want,
    )?;
    let f1 = ed.full_line(1)?;
    if f1.p.line_hash != h("XY abc 😀") {
        return Err("line 1 is not the expected text after the paste".into());
    }
    input::chord(Mods::CTRL, VK_Z);
    let want0 = h(&c81);
    ed.wait("one Ctrl+Z undoes the paste", WAIT_MS, |f| {
        f.p.hash == want0
    })?;
    Ok("selection replaced by the pasted text; one Ctrl+Z restores the previous hash".to_string())
}

/// 不正なサロゲートは U+FFFD、途中の NUL でそこまで
fn e84(ed: &mut Ed) -> R {
    let c81 = format!("{E80_TEXT}{E81_ADD}");
    ed.fg()?;
    input::chord(Mods::CTRL, VK_END);
    clip::clip_set_raw(&[0x61, 0xD800, 0x62, 0, 0x63]);
    input::chord(Mods::CTRL, VK_V);
    let content = format!("{c81}a\u{FFFD}b");
    let want = h(&content);
    let f = ed.wait("lone surrogate and NUL handling", WAIT_MS, |f| {
        f.p.hash == want
    })?;
    let last = ed.full_line(f.p.lines as usize)?;
    if last.p.line_hash != h("a\u{FFFD}b") || last.p.line_len != 5 {
        return Err(format!(
            "last line hash/len mismatch (len {})",
            last.p.line_len
        ));
    }
    Ok("last line == a U+FFFD b; the text after the NUL was not inserted".to_string())
}

/// `clip_hold` の間の貼り付けで UI が止まらず、終わった後は貼り付けられる
fn e85(ed: &mut Ed) -> R {
    let c84 = format!("{E80_TEXT}{E81_ADD}a\u{FFFD}b");
    ed.fg()?;
    input::chord(Mods::CTRL, VK_END);
    clip::clip_set_text("H1");
    let hold = clip::clip_hold(2000);
    input::chord(Mods::CTRL, VK_V);
    let mut worst = 0u128;
    let mut notice_seen = false;
    for _ in 0..5 {
        let t = Instant::now();
        let f = ed.full()?;
        worst = worst.max(t.elapsed().as_millis());
        notice_seen |= f.notice.is_some();
        sleep(Duration::from_millis(100));
    }
    let _ = hold.join();
    let f = ed.never(
        "the hash must not change while the clipboard is held",
        400,
        |f| f.p.hash != h(&c84),
    )?;
    if worst > E85_PROBE_MS {
        return Err(format!(
            "the UI stalled: a probe took {worst} ms during the hold (limit {E85_PROBE_MS})"
        ));
    }
    if notice_seen || f.notice.is_some() {
        return Err(format!("a notice was shown ({:?})", f.notice));
    }
    input::chord(Mods::CTRL, VK_V);
    let want = h(&format!("{c84}H1"));
    ed.wait("Ctrl+V after the clipboard is released", WAIT_MS, |f| {
        f.p.hash == want
    })?;
    Ok(format!(
        "worst probe response {worst} ms during the 2 s hold (<= {E85_PROBE_MS}), hash unchanged, no notice; paste works after release"
    ))
}

/// クリップボードにテキストが無い／選択が無い
fn e86(ed: &mut Ed) -> R {
    ed.fg()?;
    let before = ed.full()?;
    clip::clip_empty();
    input::chord(Mods::CTRL, VK_V);
    ed.never("Ctrl+V with no text on the clipboard", 600, |f| {
        f.p.hash != before.p.hash
    })?;
    // 選択なしの Ctrl+C はクリップボードを変えない
    if before.p.sel.0 != before.p.sel.1 {
        return Err("a selection exists; the no-selection case cannot be tested".into());
    }
    clip::clip_set_text("keep-e86");
    let seq = clip::clip_seq();
    input::chord(Mods::CTRL, VK_C);
    sleep(Duration::from_millis(500));
    if clip::clip_seq() != seq {
        return Err("Ctrl+C without a selection changed the clipboard".into());
    }
    Ok("Ctrl+V with an empty clipboard: hash unchanged; Ctrl+C without a selection: clip_seq unchanged"
        .to_string())
}

/// 読み取り専用：コピーはできる。切り取り・貼り付けは I-006 で内容もクリップボードも変わらない
fn e87(ed: &mut Ed) -> R {
    let f = ed.open("ro.txt")?;
    let ro_hash = fnv1a(crate::fixtures::RO_TXT.as_bytes());
    if f.p.hash != ro_hash || !f.ro() {
        return Err(format!("ro.txt was not opened read-only ({})", f.brief()));
    }
    ed.fg()?;
    input::chord(Mods::CTRL, VK_A);
    clip::clip_set_text("sentinel-e87");
    input::chord(Mods::CTRL, VK_C);
    wait_clip(
        "Ctrl+C in the read-only tab",
        &crate::fixtures::RO_TXT.replace('\n', "\r\n"),
        WAIT_MS,
    )?;
    let seq = clip::clip_seq();
    input::chord(Mods::CTRL, VK_X);
    let g = ed.wait("I-006 after Ctrl+X", 3000, |f| {
        f.notice.as_deref() == Some("I-006")
    })?;
    if g.p.hash != ro_hash {
        return Err("Ctrl+X changed the read-only content".into());
    }
    if clip::clip_seq() != seq {
        return Err("Ctrl+X in the read-only tab changed the clipboard".into());
    }
    // 通知が消えてから貼り付けて、貼り付けの拒否でも I-006 が出ることを確かめる
    ed.wait("the notice expires", 9000, |f| f.notice.is_none())?;
    clip::clip_set_text("z");
    input::chord(Mods::CTRL, VK_V);
    let g = ed.wait("I-006 after Ctrl+V", 3000, |f| {
        f.notice.as_deref() == Some("I-006")
    })?;
    if g.p.hash != ro_hash {
        return Err("Ctrl+V changed the read-only content".into());
    }
    Ok("Ctrl+C copied the content; Ctrl+X and Ctrl+V: hash unchanged, notice I-006, clipboard untouched by Ctrl+X"
        .to_string())
}

// ---------------------------------------------------------------------------------------------
// E88・E89（右クリックのメニュー）

fn e88(ed: &mut Ed) -> R {
    ed.new_tab()?;
    ed.type_in("abc", |f| f.p.hash == h("abc"))?;
    input::chord(Mods::CTRL, VK_A);
    let sel = ed.wait("select all", 2000, |f| f.p.sel == (0, 3))?.p.sel;
    // 右クリック：行の文字より右（本文の中）
    clip::clip_set_text("sentinel-e88a");
    ed.click_text(0, 300.0, Button::Right)?;
    if !ed.wait_popup(true, 3000) {
        return Err("the editor context menu did not appear".into());
    }
    let f = ed.full()?;
    if f.p.sel != sel {
        return Err(format!(
            "the right-click moved the selection {:?} -> {:?}",
            sel, f.p.sel
        ));
    }
    input::tap(VK_C);
    wait_clip("context menu Copy (C)", "abc", WAIT_MS)?;
    ed.wait_popup(false, 2000);
    // Shift+F10 → 貼り付け(P)（選択は「abc」のまま：置き換わる）
    clip::clip_set_text("Q");
    input::chord(shift(), VK_F10);
    if !ed.wait_popup(true, 3000) {
        return Err("Shift+F10 did not open the editor context menu".into());
    }
    input::tap(VK_P);
    ed.wait("context menu Paste (P)", WAIT_MS, |f| f.p.hash == h("Q"))?;
    ed.wait_popup(false, 2000);
    // メニューバー［編集］→［コピー］
    input::chord(Mods::CTRL, VK_A);
    ed.wait("select all again", 2000, |f| f.p.sel == (0, 1))?;
    clip::clip_set_text("sentinel-e88b");
    input::chord(Mods::ALT, VK_E);
    if !ed.wait_popup(true, 3000) {
        return Err("Alt+E did not open the Edit menu".into());
    }
    input::tap(VK_C);
    wait_clip("Edit menu Copy (C)", "Q", WAIT_MS)?;
    Ok(
        "right-click kept the selection; context menu C copied, Shift+F10 P pasted, Alt+E C copied"
            .to_string(),
    )
}

fn e89(ed: &mut Ed) -> R {
    let f = ed.open("tab_a.txt")?;
    let path = ed.fx.data("tab_a.txt").to_string_lossy().into_owned();
    let _ = f;
    clip::clip_set_text("sentinel-e89");
    ed.click_tab_named("tab_a.txt", Button::Right)?;
    if !ed.wait_popup(true, 3000) {
        return Err("the tab context menu did not appear".into());
    }
    input::tap(VK_P);
    // フルパス（大文字小文字・区切りの違いは許す）
    let norm = |s: &str| s.replace('/', "\\").to_lowercase();
    let end = Instant::now() + Duration::from_millis(WAIT_MS);
    let mut ok = false;
    while Instant::now() < end {
        if clip::clip_get_text().is_some_and(|c| norm(&c) == norm(&path)) {
            ok = true;
            break;
        }
        sleep(Duration::from_millis(40));
    }
    if !ok {
        return Err(format!(
            "Copy path (P) did not put the full path on the clipboard (expected {} chars)",
            path.chars().count()
        ));
    }
    ed.wait_popup(false, 2000);
    // 新規タブ：パスが無いので項目はグレー
    let n = ed.new_tab()?;
    let seq = clip::clip_seq();
    let t = n.active_tab().cloned().ok_or("no active tab")?;
    ed.click_tab(&t, Button::Right)?;
    if !ed.wait_popup(true, 3000) {
        return Err("the tab context menu did not appear for the new tab".into());
    }
    input::tap(VK_P);
    sleep(Duration::from_millis(400));
    input::tap(VK_ESCAPE);
    ed.wait_popup(false, 2000);
    if clip::clip_seq() != seq {
        return Err(
            "Copy path on a new tab changed the clipboard (the item should be gray)".into(),
        );
    }
    Ok(
        "tab_a: Copy path (P) put the full path on the clipboard; new tab: clip_seq unchanged"
            .to_string(),
    )
}

// ---------------------------------------------------------------------------------------------
// E90

fn e90(ed: &mut Ed) -> R {
    let big = big_text();
    let norm = normalize_eol(&big);
    let want_hash = h(&norm);
    let want_lines = norm.matches('\n').count() as u64 + 1;
    if !clip::clip_set_text(&big) {
        return Err("could not put the 1 MB text on the clipboard".into());
    }
    ed.new_tab()?;
    ed.fg()?;
    // 貼り付け：Ctrl+V を押した瞬間 → `lines` が揃うまで
    let (t0, held) = press_timed(Mods::CTRL, VK_V);
    let mut t1 = None;
    let end = Instant::now() + Duration::from_secs(10);
    while Instant::now() < end {
        if let Ok(f) = ed.full()
            && f.p.lines == want_lines
        {
            t1 = Some(proc::qpc());
            break;
        }
    }
    release(VK_V, &held);
    let paste_ms = proc::qpc_ms(
        t0,
        t1.ok_or("the 1 MB paste did not reach the expected line count in 10 s")?,
    );
    let f = ed.wait("hash after the 1 MB paste", WAIT_MS, |f| {
        f.p.hash == want_hash
    })?;
    // コピー：全選択 → Ctrl+C を押した瞬間 → clip_seq が変わるまで
    input::chord(Mods::CTRL, VK_A);
    ed.wait("select all", WAIT_MS, |f| f.p.sel.0 != f.p.sel.1)?;
    clip::clip_set_text("sentinel-e90");
    let seq = clip::clip_seq();
    let (c0, held) = press_timed(Mods::CTRL, VK_C);
    let mut c1 = None;
    let end = Instant::now() + Duration::from_secs(10);
    while Instant::now() < end {
        if clip::clip_seq() != seq {
            c1 = Some(proc::qpc());
            break;
        }
    }
    release(VK_C, &held);
    let copy_ms = proc::qpc_ms(
        c0,
        c1.ok_or("the 1 MB copy did not change the clipboard in 10 s")?,
    );
    wait_clip("the 1 MB copy content", &big, 10_000)?;
    let detail = format!(
        "{} lines, {} bytes; paste {paste_ms:.1} ms, copy {copy_ms:.1} ms (each <= {E90_BUDGET_MS}), hash == h(normalized), clipboard == original CRLF text",
        f.p.lines,
        big.len()
    );
    if paste_ms > E90_BUDGET_MS || copy_ms > E90_BUDGET_MS {
        return Err(detail);
    }
    Ok(detail)
}

/// IDE を起動して E80〜E90 を順に実行する。起動できない・最前面にできない場合は Err（終了コード 2）。
/// 開始時のクリップボードのテキストは、成功・失敗にかかわらず終了時に戻す
pub fn run(exe: &Path, shots: Option<&Path>) -> Result<Vec<Step>, String> {
    let _restore = ClipRestore::save();
    let mut ed = Ed::launch(exe, shots)?;
    type StepFn = fn(&mut Ed) -> R;
    let table: [(&'static str, StepFn); 11] = [
        ("E80", e80),
        ("E81", e81),
        ("E82", e82),
        ("E83", e83),
        ("E84", e84),
        ("E85", e85),
        ("E86", e86),
        ("E87", e87),
        ("E88", e88),
        ("E89", e89),
        ("E90", e90),
    ];
    let steps: Vec<Step> = table.into_iter().map(|(id, f)| ed.step(id, f)).collect();
    ed.finish();
    Ok(steps)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn big_text_is_about_one_mb_with_crlf_lines() {
        let t = big_text();
        assert!(
            (1_000_000..=1_100_000).contains(&t.len()),
            "{} bytes",
            t.len()
        );
        assert_eq!(t.matches("\r\n").count(), 20_000);
        assert!(t.ends_with("\r\n"));
        let n = normalize_eol(&t);
        assert_eq!(n.matches('\n').count(), 20_000);
        assert!(!n.contains('\r'));
        // 末尾が改行なので 20,001 行
        assert_eq!(n.matches('\n').count() as u64 + 1, 20_001);
    }

    #[test]
    fn normalize_eol_only_touches_crlf() {
        assert_eq!(normalize_eol("a\r\nb\nc\r"), "a\nb\nc\r");
    }

    #[test]
    fn e80_expectations_are_consistent() {
        assert_eq!(E80_CLIP.replace("\r\n", "\n"), E80_TEXT);
        assert_eq!(E81_CLIP.replace("\r\n", "\n"), E81_ADD);
        assert!(E80_TEXT.starts_with(FIRST_LINE));
        // E81 の貼り付けの後：5 行目の先頭にカーソル
        let c = format!("{E80_TEXT}{E81_ADD}");
        assert_eq!(c.matches('\n').count() + 1, 5);
    }
}
