//! `ulide-perf e2e --only ime`：E91〜E99（specs/005-clipboard-ime/contracts/perf-cli.md §3）。
//!
//! 前提：日本語 IME（キーボード配列 0x0411）。無ければ Err（終了コード 2、`"error":"no Japanese IME"`）。IME のオン／オフは
//! IDE への `WM_APP + 0x52`（ime.rs の `ime_open`：wParam 1＝オン、0＝元に戻す）で行い、最後に（失敗の経路でも）元に戻す。
//! ローマ字は実際の仮想キーで入力し（`KEYEVENTF_UNICODE` では IME に届かない）、平文は IME を戻してから `KEYEVENTF_UNICODE` で
//! 入力する。入力は「nihongo」とその変換に限る（IME の学習を避ける）。`VK_OEM_3` は送らない。
//! 変換中の文字列・確定した文字列は表示せず、長さ・ハッシュ・一致の可否だけを detail に書く（原則 V）。
//! E94・E97 は R-07（`CPS_COMPLETE` の確定文字列が `WM_KILLFOCUS`・マウス押下の処理の中で同期に届くか）の確認（A-004）。

use std::path::Path;
use std::thread::sleep;
use std::time::Duration;

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows_core::w;

use crate::dialog::class_of;
use crate::e2e::Step;
use crate::e2e_ctx::{Ed, R, WAIT_MS, h};
use crate::e2e_edit::DIGIT_W_100;
use crate::fixtures;
use crate::ime::{
    self, CAND_DEPTH_PX, ImeGuard, NIHONGO_YOMI, check_candidate, ide_colors, longest_run,
    run_from, type_romaji,
};
use crate::input::{self, Button, Mods};
use crate::probe::{Full, fnv1a};

/// 取り込みの判定を取り直す回数と間隔（再描画の遅れ対策）
const ATTEMPTS: usize = 6;
const RETRY_GAP: Duration = Duration::from_millis(150);

fn shift() -> Mods {
    Mods {
        shift: true,
        ..Mods::default()
    }
}

/// ステップをまたぐ状態
struct St {
    guard: ImeGuard,
    /// E91 で作った新規タブの `TabId`
    tab: Option<u64>,
    /// 新規タブの今の内容（E94 以降。変換中の文字列・確定した文字列そのものは出力しない）
    doc: String,
    /// 変換を始める直前のキャレットの x（クライアントの px）
    x0: i32,
}

/// 画面の取り込みで判定する：300 ms 待ち、失敗なら 150 ms 間隔で最大 6 回取り直す。最後の画像は `--shots` に保存する
fn settle(ed: &Ed, id: &str, mut f: impl FnMut(&crate::capture::Shot, &Full, f32) -> R) -> R {
    sleep(Duration::from_millis(300));
    let mut last = String::from("no capture");
    for attempt in 0..ATTEMPTS {
        if attempt > 0 {
            sleep(RETRY_GAP);
        }
        let (Ok((shot, sc)), Ok(full)) = (ed.capture(), ed.full()) else {
            last = "screen capture or probe failed".into();
            continue;
        };
        let r = f(&shot, &full, sc);
        if r.is_ok() || attempt == ATTEMPTS - 1 {
            ed.save_shot(id, &shot);
        }
        match r {
            Ok(d) => return Ok(d),
            Err(e) => last = e,
        }
    }
    Err(last)
}

/// IME をオンにして「nihongo」を入力し、変換中（`にほんご`）になるまで待つ。変換前の probe を返す
fn start_composing(ed: &Ed, st: &mut St) -> Result<Full, String> {
    ed.fg()?;
    if !st.guard.turn_on() {
        return Err("the IDE refused WM_APP+0x52 (not started with ULIDE_PERF_READY?)".into());
    }
    let before = ed.full()?;
    type_romaji("nihongo");
    ed.wait("composing にほんご", WAIT_MS, |f| {
        f.ime.composing && f.ime.comp_hash == h(NIHONGO_YOMI)
    })?;
    Ok(before)
}

/// IME を元に戻す（平文を `KEYEVENTF_UNICODE` で入力する前）
fn plain(st: &mut St) -> Result<(), String> {
    if st.guard.restore() {
        Ok(())
    } else {
        Err("the IDE could not restore the IME state (WM_APP+0x52 with wParam 0)".into())
    }
}

/// IDE のプロセスが持つ「IME の標準の変換ウィンドウ」（`MSCTFIME Composition`・`IME` など）で表示中のもののクラス名
fn ime_windows(ed: &Ed) -> Vec<String> {
    ed.ide
        .windows()
        .into_iter()
        .filter(|w| w.visible && w.hwnd != ed.ide.hwnd)
        .map(|w| w.class)
        .filter(|c| c.starts_with("MSCTFIME") || c == "IME" || c.starts_with("Ime"))
        .collect()
}

// ---------------------------------------------------------------------------------------------
// E91〜E93

/// 変換中の表示：本文は変わらず、キャレットの位置に下線つきで描かれる。IME 標準の変換ウィンドウは出ない
fn e91(ed: &mut Ed, st: &mut St) -> R {
    plain(st)?;
    let t = ed.new_tab()?;
    st.tab = t.active;
    ed.type_in("ab", |f| f.p.hash == h("ab"))?;
    input::tap(VK_HOME);
    input::tap(VK_RIGHT);
    let before = ed.wait("cursor between a and b", WAIT_MS, |f| f.p.sel == (1, 1))?;
    let dirty0 = before.dirty();
    ed.fg()?;
    if !st.guard.turn_on() {
        return Err("the IDE refused WM_APP+0x52 (not started with ULIDE_PERF_READY?)".into());
    }
    sleep(Duration::from_millis(200));
    let pre = ed.full()?;
    let g = ed.geo(&pre)?;
    st.x0 = if pre.ime.caret[0] > 0 {
        pre.ime.caret[0]
    } else {
        g.px(pre.p.text_left + DIGIT_W_100)
    };
    type_romaji("nihongo");
    let f = ed.wait("composing にほんご", WAIT_MS, |f| {
        f.ime.composing && f.ime.comp_hash == h(NIHONGO_YOMI) && f.p.hash == h("ab")
    })?;
    if f.dirty() != dirty0 {
        return Err("doc.dirty changed while composing".into());
    }
    let (x0, fg) = (st.x0, ed.theme.fg);
    let detail = settle(ed, "E91", |shot, f, sc| {
        let line = f.ime.line;
        let bottom = line[1] + line[3];
        let min_run = (40.0 * f64::from(sc)) as i32;
        // 下線：行の下端から 2〜3 px 上の横線が、変換中の文字列の左端から続く
        let runs: Vec<i32> = [bottom - 3, bottom - 2]
            .iter()
            .map(|&y| run_from(shot, y, x0, x0 + min_run * 4, fg, 64))
            .collect();
        let best = runs.iter().copied().max().unwrap_or(0);
        // 文字：変換中の文字列の位置（「a」の右）に本文の文字色の画素が続く
        let ink = shot.count_near(x0, line[1], x0 + min_run * 2, bottom - 4, fg, 64);
        let wins = ime_windows(ed);
        if best < min_run {
            return Err(format!(
                "no underline from x={x0}: runs {runs:?} px on rows {}/{} (need >= {min_run}); line {line:?}",
                bottom - 3,
                bottom - 2
            ));
        }
        if ink < 20 {
            return Err(format!("only {ink} fg pixels right of 'a' (need >= 20)"));
        }
        if !wins.is_empty() {
            return Err(format!("the standard IME window is visible: {wins:?}"));
        }
        Ok(format!(
            "composing (comp_len {}), hash == h(\"ab\") unchanged, dirty unchanged; underline run {best} px (need >= {min_run}) at x={x0}, {ink} fg pixels, no visible IME window",
            f.ime.comp_len
        ))
    })?;
    Ok(detail)
}

/// 候補の一覧（Space を 2 回）はキャレットの行の下に出て行に重ならない。確定は 1 回
fn e92(ed: &mut Ed, st: &mut St) -> R {
    ed.fg()?;
    // ステップの間の `recover()` は変換中なら Esc で取り消すので、E91 の変換が残っていなければ入力し直す
    if !ed.full()?.ime.composing {
        start_composing(ed, st)?;
    }
    input::tap(VK_SPACE);
    sleep(Duration::from_millis(400));
    input::tap(VK_SPACE);
    sleep(Duration::from_millis(700));
    let f = ed.full()?;
    let (shot, _) = ed.capture()?;
    ed.save_shot("E92", &shot);
    let colors = ide_colors(ed.theme);
    let k = check_candidate(&shot, &f, &colors, ed.theme.fg);
    let cand_detail = match k.band {
        Some(b) => format!(
            "candidate band top {} (line bottom {}, limit +{CAND_DEPTH_PX}), x {}..{} (caret x {}), line edges clean {}",
            b.top,
            f.ime.line[1] + f.ime.line[3],
            b.left,
            b.right,
            f.ime.caret[0],
            k.line_clean
        ),
        None => format!(
            "no candidate band within {CAND_DEPTH_PX} px below the line (line {:?}, caret {:?}, line edges clean {})",
            f.ime.line, f.ime.caret, k.line_clean
        ),
    };
    // 確定まで進める（判定の失敗でも後のステップのため）
    input::tap(VK_1);
    sleep(Duration::from_millis(300));
    input::tap(VK_RETURN);
    let want = h("a日本語b");
    let after = ed.wait("commit", WAIT_MS, |f| f.p.hash == want && !f.ime.composing)?;
    st.doc = "a日本語b".to_string();
    if after.p.sel != (10, 10) {
        return Err(format!(
            "the cursor is at {:?}, want just after the committed text (10, 10); {cand_detail}",
            after.p.sel
        ));
    }
    if !k.below {
        return Err(cand_detail);
    }
    Ok(format!(
        "{cand_detail}; committed once: hash == h(\"a\" + 日本語 + \"b\"), composing false, cursor right after the commit"
    ))
}

/// 選択が変換の確定で置き換わる。確定は 1 回
fn e93(ed: &mut Ed, st: &mut St) -> R {
    ed.fg()?;
    for _ in 0..3 {
        input::tap(VK_BACK);
    }
    ed.wait("BackSpace x3", WAIT_MS, |f| f.p.hash == h("ab"))?;
    input::chord(shift(), VK_RIGHT);
    ed.wait("b selected", 2000, |f| f.p.sel == (1, 2))?;
    start_composing(ed, st)?;
    input::tap(VK_SPACE);
    sleep(Duration::from_millis(400));
    input::tap(VK_RETURN);
    let want = h("a日本語");
    ed.wait("commit replaces the selection", WAIT_MS, |f| {
        f.p.hash == want && !f.ime.composing
    })?;
    st.doc = "a日本語".to_string();
    // 1 回だけ：少し待っても内容が変わらない
    ed.never("a second commit", 500, |f| f.p.hash != want)?;
    Ok(
        "selection replaced: hash == h(\"a\" + 日本語), committed once, composing false"
            .to_string(),
    )
}

// ---------------------------------------------------------------------------------------------
// E94〜E97（変換中の入力の保護：I-22。R-07）

/// 変換中に別の行をクリック → 元の位置に確定してから、カーソルがクリックした位置へ
fn e94(ed: &mut Ed, st: &mut St) -> R {
    plain(st)?;
    ed.fg()?;
    input::tap(VK_RETURN);
    ed.wait("Enter", WAIT_MS, |f| f.p.lines == 2)?;
    input::type_text("x");
    st.doc.push_str("\nx");
    let want0 = h(&st.doc);
    ed.wait("x on line 2", WAIT_MS, |f| f.p.hash == want0)?;
    input::tap(VK_UP);
    ed.wait("cursor on line 1", WAIT_MS, |f| f.p.line == 1)?;
    start_composing(ed, st)?;
    // 変換中に 2 行目の本文をクリック。IME の予測候補の窓が変換中の文字列の直下（＝2 行目）に重なるので、
    // `WindowFromPoint` が IDE のウィンドウを返す位置を選ぶ（重なった位置を押すと IME の窓に入って IDE に届かない）
    let f = ed.full()?;
    let row = 2u64.saturating_sub(f.p.top);
    let g = ed.geo(&f)?;
    let width = g.text_right() - g.p.text_left;
    let mut covered = Vec::new();
    let x = [60.0, width - 40.0, width / 2.0, 4.0]
        .into_iter()
        .find(|&x| {
            let (sx, sy) = g.screen(g.p.text_left + x, g.row_mid(row));
            // SAFETY: 引数は値の POINT だけ。戻りの HWND は比較と表示に使うだけ
            let hit =
                unsafe { WindowFromPoint(windows::Win32::Foundation::POINT { x: sx, y: sy }) };
            if hit == ed.ide.hwnd {
                return true;
            }
            covered.push(format!("x {x:.0} DIP covered by {}", class_of(hit)));
            false
        })
        .ok_or_else(|| {
            format!(
                "line 2 is covered at every probe point: {}",
                covered.join(", ")
            )
        })?;
    ed.click_text(row, x, Button::Left)?;
    // 確定した文字列は元の位置（「a」の右）に入る。カーソルは 2 行目のクリックした位置
    let committed = format!("a{NIHONGO_YOMI}{}", &st.doc["a".len()..]);
    let want = h(&committed);
    let g = ed
        .wait(
            "the composition is committed before the click is handled",
            WAIT_MS,
            |f| f.p.hash == want && !f.ime.composing && f.p.line == 2,
        )
        .map_err(|e| {
            let now = ed.full().map_or("probe did not answer".into(), |f| {
                format!(
                    "now: composing {}, comp == yomi {}, cursor ({},{})",
                    f.ime.composing,
                    f.ime.comp_hash == h(NIHONGO_YOMI),
                    f.p.line,
                    f.p.col
                )
            });
            format!(
                "{e}; {now}; R-07: CPS_COMPLETE did NOT arrive synchronously (A-004 to be rejected)"
            )
        })?;
    st.doc = committed;
    Ok(format!(
        "committed at the original position (hash == h(expected)), cursor line {} col {}, composing false; R-07: CPS_COMPLETE arrived synchronously before the click (clicked x {x:.0} DIP on line 2{})",
        g.p.line,
        g.p.col,
        if covered.is_empty() {
            String::new()
        } else {
            format!("; skipped: {}", covered.join(", "))
        }
    ))
}

/// 変換中に別のタブをクリック → 元のタブに確定、切り替え先は不変
fn e95(ed: &mut Ed, st: &mut St) -> R {
    plain(st)?;
    let a = ed.open("tab_a.txt")?;
    let a_hash = fnv1a(fixtures::tab_text('a').as_bytes());
    if a.p.hash != a_hash {
        return Err("tab_a.txt content is not the fixture".into());
    }
    let id = st.tab.ok_or("no new tab from E91")?;
    let tab = a.tab_by_id(id).cloned().ok_or("the new tab is gone")?;
    ed.click_tab(&tab, Button::Left)?;
    ed.wait("new tab active", WAIT_MS, |f| {
        f.active == Some(id) && !f.busy()
    })?;
    ed.fg()?;
    input::chord(Mods::CTRL, VK_END);
    let want0 = h(&st.doc);
    ed.wait("cursor at the end of the new tab", 2000, |f| {
        f.p.hash == want0 && f.p.sel == (st.doc.len() as u64, st.doc.len() as u64)
    })?;
    start_composing(ed, st)?;
    // 変換中に tab_a のタブをクリック
    let f = ed.full()?;
    let ta = f.tab("tab_a.txt").cloned().ok_or("tab_a tab not found")?;
    let ta_id = ta.id;
    ed.click_tab(&ta, Button::Left)?;
    let g = ed
        .wait(
            "tab_a active, the composition committed to the old tab",
            WAIT_MS,
            |f| f.active == Some(ta_id) && !f.ime.composing,
        )
        .map_err(|e| {
            format!("{e}; R-07: CPS_COMPLETE did NOT arrive synchronously (A-004 to be rejected)")
        })?;
    if g.p.hash != a_hash {
        return Err("tab_a's content changed (the composition leaked into it)".into());
    }
    // 元のタブに「にほんご」が入っている
    let new_tab = g.tab_by_id(id).cloned().ok_or("the new tab is gone")?;
    ed.click_tab(&new_tab, Button::Left)?;
    st.doc.push_str(NIHONGO_YOMI);
    let want = h(&st.doc);
    ed.wait("the old tab holds the committed text", WAIT_MS, |f| {
        f.active == Some(id) && f.p.hash == want
    })?;
    Ok("active == tab_a with hash unchanged right after the click; the new tab got the committed text exactly once; R-07: synchronous commit on tab switch".to_string())
}

/// Esc で変換を取り消す（本文は変わらない）
fn e96(ed: &mut Ed, st: &mut St) -> R {
    // E94・E95 の結果に依存しないよう、新しい空のタブで行う（E97 も続けてこのタブを使う）
    plain(st)?;
    ed.new_tab()?;
    st.doc.clear();
    let want = h(&st.doc);
    start_composing(ed, st)?;
    let mut presses = 0;
    for _ in 0..3 {
        input::tap(VK_ESCAPE);
        presses += 1;
        let (ok, _) = crate::dialog::wait_probe(&ed.win, &ed.ide, 800, |f| !f.ime.composing);
        if ok {
            break;
        }
    }
    let f = ed.wait("composition cancelled", 2000, |f| !f.ime.composing)?;
    if f.p.hash != want {
        return Err("the content changed after Esc".into());
    }
    Ok(format!(
        "composing false after {presses} Esc, hash unchanged"
    ))
}

/// perf 自身の見えるウィンドウ（フォーカスを奪って戻す試験用）
struct FgWindow(HWND);

impl FgWindow {
    fn create() -> Option<FgWindow> {
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW,
                w!("STATIC"),
                w!("ulide-perf focus"),
                WS_POPUP | WS_VISIBLE,
                80,
                80,
                200,
                80,
                None,
                None,
                None,
                None,
            )
        }
        .ok()?;
        Some(FgWindow(hwnd))
    }
}

impl Drop for FgWindow {
    fn drop(&mut self) {
        let _ = unsafe { DestroyWindow(self.0) };
    }
}

/// 変換中に他のウィンドウが前面になる（WM_KILLFOCUS）→ 確定してインライン表示が消える
fn e97(ed: &mut Ed, st: &mut St) -> R {
    start_composing(ed, st)?;
    {
        let other = FgWindow::create().ok_or("cannot create perf's own window")?;
        if !input::ensure_foreground(other.0) {
            return Err("could not bring perf's own window to the foreground".into());
        }
        sleep(Duration::from_secs(1));
    }
    ed.fg()?;
    st.doc.push_str(NIHONGO_YOMI);
    let want = h(&st.doc);
    let f = ed
        .wait(
            "the composition is committed on WM_KILLFOCUS",
            WAIT_MS,
            |f| f.p.hash == want && !f.ime.composing,
        )
        .map_err(|e| {
            format!("{e}; R-07: CPS_COMPLETE did NOT arrive on WM_KILLFOCUS (A-004 to be rejected)")
        })?;
    // 画面：変換中の下線が残っていない
    let fg = ed.theme.fg;
    let sc_text = settle(ed, "E97", |shot, p, sc| {
        let g = ed.geo(p)?;
        let row = p.p.line.saturating_sub(p.p.top);
        let top = g.px(g.row_top(row));
        let bottom = g.px(g.row_top(row + 1));
        let (x0, x1) = (g.px(p.p.text_left), g.px(g.r));
        let runs: Vec<i32> = [bottom - 3, bottom - 2]
            .iter()
            .map(|&y| longest_run(shot, y, x0, x1, fg, 64))
            .collect();
        let limit = (20.0 * f64::from(sc)) as i32;
        if runs.iter().any(|&r| r >= limit) {
            return Err(format!(
                "an underline remains on the caret line (y {top}..{bottom}): runs {runs:?} px (limit < {limit})"
            ));
        }
        Ok(format!("no underline left (runs {runs:?} px < {limit})"))
    })?;
    Ok(format!(
        "committed once (hash == h(expected)), composing false (cursor {:?}); {sc_text}; R-07: CPS_COMPLETE arrived on WM_KILLFOCUS",
        f.p.sel
    ))
}

// ---------------------------------------------------------------------------------------------
// E98・E99

/// 読み取り専用：変換して Enter しても内容は変わらず I-006
fn e98(ed: &mut Ed, st: &mut St) -> R {
    // ファイルのダイアログでパスを平文で入力するため、IME を元に戻してから開く
    plain(st)?;
    let f = ed.open("ro.txt")?;
    let ro_hash = fnv1a(fixtures::RO_TXT.as_bytes());
    if f.p.hash != ro_hash || !f.ro() {
        return Err(format!("ro.txt was not opened read-only ({})", f.brief()));
    }
    ed.fg()?;
    if !st.guard.turn_on() {
        return Err("the IDE refused WM_APP+0x52".into());
    }
    type_romaji("nihongo");
    sleep(Duration::from_millis(300));
    input::tap(VK_RETURN);
    let g = ed.wait("I-006", WAIT_MS, |f| f.notice.as_deref() == Some("I-006"))?;
    if g.p.hash != ro_hash {
        return Err("the read-only content changed".into());
    }
    // 変換が残っていれば取り消す
    for _ in 0..2 {
        if ed.full()?.ime.composing {
            input::tap(VK_ESCAPE);
            sleep(Duration::from_millis(200));
        }
    }
    let after = ed.never("the content must not change", 500, |f| f.p.hash != ro_hash)?;
    Ok(format!(
        "hash unchanged, notice I-006 (composing {})",
        after.ime.composing
    ))
}

/// F6・タブ 0 個で IME が無効になる
fn e99(ed: &mut Ed, st: &mut St) -> R {
    let _ = st;
    ed.fg()?;
    let mut seen = Vec::new();
    input::tap(VK_F6);
    seen.push(
        ed.wait("F6 to the tree", 3000, |f| !f.ime.enabled)?
            .ime
            .enabled,
    );
    input::tap(VK_F6);
    seen.push(
        ed.wait("F6 back to the editor", 3000, |f| f.ime.enabled)?
            .ime
            .enabled,
    );
    ed.close_all()?;
    seen.push(
        ed.wait("all tabs closed", 5000, |f| {
            f.tabs.is_empty() && !f.ime.enabled
        })?
        .ime
        .enabled,
    );
    input::chord(Mods::CTRL, VK_N);
    seen.push(
        ed.wait("Ctrl+N", 5000, |f| !f.tabs.is_empty() && f.ime.enabled)?
            .ime
            .enabled,
    );
    Ok(format!(
        "ime.enabled after F6 / F6 / close all tabs / Ctrl+N: {seen:?} (expected [false, true, false, true])"
    ))
}

/// IDE を起動して E91〜E99 を順に実行する。日本語 IME が無い・起動できない・最前面にできない場合は Err（終了コード 2）。
/// 終了時（失敗の経路でも）IME を元に戻す
pub fn run(exe: &Path, shots: Option<&Path>) -> Result<Vec<Step>, String> {
    if !ime::has_japanese_ime() {
        return Err("no Japanese IME".into());
    }
    let mut ed = Ed::launch(exe, shots)?;
    let mut st = St {
        guard: ImeGuard::new(ed.ide.hwnd),
        tab: None,
        doc: String::new(),
        x0: 0,
    };
    let mut steps = Vec::new();
    type StepFn = fn(&mut Ed, &mut St) -> R;
    let table: [(&'static str, StepFn); 9] = [
        ("E91", e91),
        ("E92", e92),
        ("E93", e93),
        ("E94", e94),
        ("E95", e95),
        ("E96", e96),
        ("E97", e97),
        ("E98", e98),
        ("E99", e99),
    ];
    // 開発用：`ULIDE_PERF_IME_STEPS=E91,E92` で一部のステップだけ実行する（前のステップに依存するものは先に含めること）
    let only = std::env::var("ULIDE_PERF_IME_STEPS").ok();
    for (id, f) in table {
        if only
            .as_deref()
            .is_some_and(|o| !o.split(',').any(|x| x.trim() == id))
        {
            continue;
        }
        steps.push(ed.step(id, |ed| f(ed, &mut st)));
    }
    st.guard.restore();
    ed.finish();
    Ok(steps)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expectations_are_consistent() {
        // E92：「a」と「b」の間の確定の後のカーソルのバイト位置
        assert_eq!("a日本語".len(), 10);
        assert_eq!(crate::ime::NIHONGO_KANJI.len(), 9);
        // E94：確定した「にほんご」が 1 行目の「a」の右に入る
        let doc = "a日本語\nx";
        let committed = format!("a{NIHONGO_YOMI}{}", &doc["a".len()..]);
        assert_eq!(committed, "aにほんご日本語\nx");
    }

    #[test]
    fn shift_modifier_has_only_shift() {
        let m = shift();
        assert!(m.shift && !m.ctrl && !m.alt);
    }
}
