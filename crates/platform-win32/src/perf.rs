//! 測定用の外部契約（T016、contracts/platform-ui.md §7。単位 #2 で入力ログ・EditorProbe を追加）。
//!
//! 測定用の機能はすべて `ULIDE_PERF_READY`（＋入力ログは `ULIDE_PERF_INPUT_LOG`）があるときだけ動く。
//! 変数が無いときは、ウィンドウ作成時の環境変数の確認だけで、メモリ・ファイルは使わない（原則 V）。
//!
//! 単位 #3：`<READY>.opened` イベント（M-021、contracts/platform-fs-dialogs.md §4、M-54）と、probe の JSON に足す
//! `doc`・`dialog`・`dialog_kind`・`notice`・`load_done_qpc`（perf-cli.md §4、M-025・IF-007 のダイアログの ID）。
//! 単位 #4：タブバーの要約 `tabs`・`active`・`tabbar`・`hover`・`tooltip`・`dialog_target`（矩形は物理ピクセル）。

use std::cell::{Cell, RefCell};
use std::ffi::OsString;
use std::os::windows::ffi::OsStrExt;

use ulide_platform::ui::{
    ConflictBarProbe, DocProbe, EditorProbe, ErrlogProbe, FindProbe, NameEditProbe, PerfMark,
    PopupProbe, QuickOpenProbe, RecoveryProbe, RectDip, SyntaxProbe, TabsProbe, TerminalProbe,
    TreeProbe, WatchProbe,
};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Gdi::GdiFlush;
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::Threading::{
    EVENT_MODIFY_STATE, GetCurrentThread, OpenEventW, SetEvent,
};
use windows::Win32::UI::WindowsAndMessaging::{
    RemovePropW, SMTO_ABORTIFHUNG, SendMessageTimeoutW, SetPropW, WM_COPYDATA,
};
use windows_core::{BOOL, PCWSTR, w};

/// 入力ログの記録の上限（組の数）。メモリは 1.6 MB 程度（測定時のみ）。
const INPUT_LOG_CAP: usize = 100_000;
/// `WM_COPYDATA` の `dwData`（"ULID"）。
pub(crate) const PROBE_COPYDATA_ID: usize = 0x554C_4944;
/// perf からの要求メッセージ（`WM_APP + 0x50`）。
pub(crate) const WM_PROBE: u32 = 0x8000 + 0x50;
/// perf からの DPI 変更の模擬（`WM_APP + 0x51`、測定時だけ：A-032）。
pub(crate) const WM_SIM_DPI: u32 = 0x8000 + 0x51;
/// perf からの IME オン／元に戻す（`WM_APP + 0x52`、測定時だけ：単位 #5 A-017）。
/// 契約の案では `WM_APP + 0x51` だったが、単位 #2 の `WM_SIM_DPI` が既に使っているため別の番号にした（A-019）。
pub(crate) const WM_IME_OPEN: u32 = 0x8000 + 0x52;
pub(crate) const WM_FORCE_WATCH_OVERFLOW: u32 = 0x8000 + 0x53;
/// perf からの故障の注入（`WM_APP + 0x54`、測定時だけ：単位 #11 A-011。wParam＝種類）。
pub(crate) const WM_PERF_FAULT: u32 = 0x8000 + 0x54;
/// perf からのターミナルの測定の入口（`WM_APP + 0x55`、測定時だけ：単位 #12。wParam 1＝次の起動を失敗させる）。
pub(crate) const WM_PERF_TERM: u32 = 0x8000 + 0x55;

/// `WM_IME_OPEN` の `wParam`：1＝オン（元の状態を保存）、0＝元に戻す。測定時でない・それ以外の値なら None。
pub(crate) fn ime_open_arg(enabled: bool, wp: usize) -> Option<bool> {
    (enabled && wp <= 1).then_some(wp == 1)
}

/// `WM_SIM_DPI` の引数：wParam＝DPI（96〜960）、lParam＝推奨矩形の left・top・right・bottom
/// （下位から 16 ビットずつ、符号付き）。測定時でない・範囲外なら None。
pub(crate) fn sim_dpi_args(
    enabled: bool,
    wp: usize,
    lp: isize,
) -> Option<(u32, windows::Win32::Foundation::RECT)> {
    if !enabled || !(96..=960).contains(&wp) {
        return None;
    }
    let v = lp as u64;
    let part = |i: u32| ((v >> (16 * i)) & 0xFFFF) as u16 as i16 as i32;
    let rc = windows::Win32::Foundation::RECT {
        left: part(0),
        top: part(1),
        right: part(2),
        bottom: part(3),
    };
    (rc.right > rc.left && rc.bottom > rc.top).then_some((wp as u32, rc))
}

/// 名前（NUL 終端の UTF-16）の既存の名前付きイベントを `SetEvent` する。開けなければ何もしない。
fn set_named_event(wide: &[u16]) {
    unsafe {
        if let Ok(h) = OpenEventW(EVENT_MODIFY_STATE, false, PCWSTR(wide.as_ptr())) {
            let _ = SetEvent(h);
            let _ = CloseHandle(h);
        }
    }
}

/// 環境変数 `ULIDE_PERF_READY` の名前付きイベントを `SetEvent` する。
/// 変数が無い、またはイベントを開けないときは何もしない。
pub(crate) fn signal_ready() {
    let Some(name) = std::env::var_os("ULIDE_PERF_READY") else {
        return;
    };
    let wide: Vec<u16> = name.encode_wide().chain(Some(0)).collect();
    set_named_event(&wide);
}

/// `ULIDE_PERF_READY` の名前に `.opened` を付けたイベントの名前（NUL 終端の UTF-16）。
fn opened_event_name(ready: &std::ffi::OsStr) -> Vec<u16> {
    ready
        .encode_wide()
        .chain(".opened".encode_utf16())
        .chain(Some(0))
        .collect()
}

/// `<ULIDE_PERF_READY>.opened` を `SetEvent` する（M-54：`Window::signal_opened` の次の描画の後）。
/// 変数が無い、またはイベントを開けないときは何もしない。
pub(crate) fn signal_opened() {
    if let Some(name) = std::env::var_os("ULIDE_PERF_READY") {
        set_named_event(&opened_event_name(&name));
    }
}

/// ウィンドウのプロパティ `ULIDE.RenderBackend` ＝ 1（dwrite_gdi：M-40）。perf が読む。
pub(crate) fn set_render_backend(hwnd: HWND) {
    unsafe {
        let _ = SetPropW(
            hwnd,
            w!("ULIDE.RenderBackend"),
            Some(HANDLE(std::ptr::dangling_mut())),
        );
    }
}

/// `set_render_backend` で付けたプロパティを外す（WM_DESTROY で呼ぶ。SetPropW と対にする規則）。
pub(crate) fn remove_render_backend(hwnd: HWND) {
    unsafe {
        let _ = RemovePropW(hwnd, w!("ULIDE.RenderBackend"));
    }
}

// ---------------------------------------------------------------------------
// EditorProbe（contracts/perf-cli.md §3、T049）

/// 測定時（`ULIDE_PERF_READY` あり）か。
pub(crate) fn perf_enabled() -> bool {
    std::env::var_os("ULIDE_PERF_READY").is_some()
}

/// ウィンドウのプロパティ `ULIDE.EditorProbe` ＝ 1。perf が「応答できる IDE」の判定に使う。
pub(crate) fn set_editor_probe(hwnd: HWND) {
    unsafe {
        let _ = SetPropW(
            hwnd,
            w!("ULIDE.EditorProbe"),
            Some(HANDLE(std::ptr::dangling_mut())),
        );
    }
}

pub(crate) fn remove_editor_probe(hwnd: HWND) {
    unsafe {
        let _ = RemovePropW(hwnd, w!("ULIDE.EditorProbe"));
    }
}

/// 応答の JSON 1 行（末尾の改行なし）。キーの順は契約どおり。内容そのものは含めない。
pub(crate) fn probe_json(p: &EditorProbe) -> String {
    format!(
        "{{\"hash\":\"{:016x}\",\"len\":{},\"lines\":{},\"line\":{},\"col\":{},\"sel\":[{},{}],\"top\":{},\"dpi\":{},\"line_len\":{},\"line_hash\":\"{:016x}\",\"text_left\":{:.2},\"text_top\":{:.2},\"line_h\":{:.2},\"ime\":{{\"composing\":{},\"comp_len\":{},\"comp_hash\":\"{:016x}\",\"cursor\":{},\"caret\":[{},{},{},{}],\"line\":[{},{},{},{}],\"enabled\":{}}}}}",
        p.hash,
        p.len,
        p.lines,
        p.line,
        p.col,
        p.sel.0,
        p.sel.1,
        p.top,
        p.dpi,
        p.line_len,
        p.line_hash,
        p.text_left,
        p.text_top,
        p.line_h,
        p.ime.composing,
        p.ime.comp_len,
        p.ime.comp_hash,
        p.ime.cursor,
        p.ime.caret[0],
        p.ime.caret[1],
        p.ime.caret[2],
        p.ime.caret[3],
        p.ime.line[0],
        p.ime.line[1],
        p.ime.line[2],
        p.ime.line[3],
        p.ime.enabled,
    )
}

/// 物理ピクセルの矩形 → `[x, y, w, h]`（`ImeProbe` の `caret`・`line`）。
pub(crate) fn rect_xywh(r: &windows::Win32::Foundation::RECT) -> [i32; 4] {
    [r.left, r.top, r.right - r.left, r.bottom - r.top]
}

/// JSON の文字列リテラル（引用符付き）。`"`・`\`・制御文字だけをエスケープし、非 ASCII は UTF-8 のまま。
fn json_str(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    o.push('"');
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

/// 文字列か null。
fn json_opt(s: Option<&str>) -> String {
    s.map_or_else(|| "null".to_string(), json_str)
}

/// 単位 #3 の拡張（perf-cli.md §4）：単位 #2 の JSON の末尾に `doc`・`dialog`・`dialog_kind`・`notice`・
/// `load_done_qpc` を足す（先頭側のキーを perf が先に検索できるよう、必ず末尾）。
/// `doc` が None（文書を持たないハンドラー・タブ 0 個）なら 4 つとも null。`load_done_qpc` が 0（未記録）なら
/// null。`tabs` が Some なら、さらにその後ろへタブバーの要約を足す（単位 #4：`tabs_json_fields`）。
/// パス・内容は含めない（原則 V）。
pub(crate) fn probe_json_full(
    p: &EditorProbe,
    doc: Option<&DocProbe>,
    tabs: Option<&TabsProbe>,
    find: Option<&FindProbe>,
    load_done_qpc: i64,
    unit8: &Unit8Probe<'_>,
) -> String {
    let mut j = probe_json(p);
    j.pop(); // 末尾の '}'
    match doc {
        Some(d) => j.push_str(&format!(
            ",\"doc\":{{\"name\":{},\"dirty\":{},\"ro\":{},\"enc\":{},\"eol\":{},\"loading\":{},\"saving\":{}}},\"dialog\":{},\"dialog_kind\":{},\"notice\":{}",
            json_str(&d.name),
            d.dirty,
            d.ro,
            json_str(d.enc),
            json_str(d.eol),
            d.loading,
            d.saving,
            json_opt(d.dialog),
            json_opt(d.dialog_kind),
            json_opt(d.notice),
        )),
        None => j.push_str(
            ",\"doc\":null,\"dialog\":null,\"dialog_kind\":null,\"notice\":null",
        ),
    }
    // 単位 #9：ダイアログの補足とクリップボードの長さ（contracts/perf-cli.md §5。文言・パスは含めない）
    j.push_str(&unit9_doc_fields(doc));
    if load_done_qpc > 0 {
        j.push_str(&format!(",\"load_done_qpc\":{load_done_qpc}"));
    } else {
        j.push_str(",\"load_done_qpc\":null");
    }
    if let Some(t) = tabs {
        j.push_str(&tabs_json_fields(t, p.dpi));
    }
    // 単位 #6：構文ハイライトの状態は、先頭側のキーの検索に影響しないよう必ず最後（perf-cli.md §4）
    j.push_str(&syntax_json_field(&p.syntax));
    // 単位 #7：検索・置換バーの要約も末尾（`syntax` の後：contracts/perf-cli.md §4）
    j.push_str(&find_json_field(find));
    // 単位 #8：ファイルツリー・ファイル名検索の要約と時刻の印は `find` の後（contracts/perf-cli.md §5）
    j.push_str(&tree_json_field(unit8.tree));
    j.push_str(&quick_open_json_field(unit8.quick_open));
    // 単位 #9：ポップアップメニューの要約は `quick_open` の後、時刻の印（`treeop` を追加）は最後
    j.push_str(&popup_json_field(unit8.popup));
    if let Some(watch) = unit8.watch {
        j.push_str(&format!(
            ",\"watch\":{{\"thread\":{},\"targets\":{},\"root_ok\":{},\"batches\":{},\"overflows\":{},\"stat_jobs\":{},\"reloads\":{},\"dir_reloads\":{}}}",
            watch.thread, watch.targets, watch.root_ok, watch.batches, watch.overflows,
            watch.stat_jobs, watch.reloads, watch.dir_reloads,
        ));
    }
    if let Some(bar) = unit8.conflict_bar {
        j.push_str(&format!(
            ",\"conflict_bar\":{{\"visible\":{},\"busy\":{},\"keep\":{},\"reload\":{}}}",
            bar.visible,
            bar.busy,
            rect_px(bar.keep, p.dpi),
            rect_px(bar.reload, p.dpi),
        ));
    }
    // 単位 #11：退避・エラーログの要約（`Some` のときだけ。パス・内容は含めない：FR-035）
    if let Some(r) = unit8.recovery {
        j.push_str(&recovery_json_field(r));
    }
    if let Some(e) = unit8.errlog {
        j.push_str(&errlog_json_field(e));
    }
    j.push_str(&terminal_json_field(unit8.terminal));
    if let Some(s) = unit8.settings {
        j.push_str(&settings_json_field(s));
    }
    if let Some(g) = unit8.git {
        j.push_str(&git_json_field(g));
    }
    let watch_mark = unit8
        .watch
        .map_or_else(String::new, |_| format!(",\"fsapply\":{}", unit8.marks[4]));
    j.push_str(&format!(
        ",\"marks\":{{\"tree\":{},\"index\":{},\"cands\":{},\"treeop\":{}{watch_mark}}}",
        unit8.marks[0], unit8.marks[1], unit8.marks[2], unit8.marks[3]
    ));
    j.push('}');
    j
}

/// ミリ秒などの小数（有限でなければ null）。
fn json_f32(v: f32) -> String {
    if v.is_finite() {
        v.to_string()
    } else {
        "null".to_string()
    }
}

/// `,"recovery":{…}`（単位 #11、contracts/platform-recovery.md §4）。
fn recovery_json_field(r: RecoveryProbe) -> String {
    format!(
        ",\"recovery\":{{\"enabled\":{},\"dir\":{},\"entries\":{},\"armed\":{},\"timer_fires\":{},\"writes\":{},\"removes\":{},\"failures\":{},\"pending\":{},\"in_flight\":{},\"ui_us_last\":{},\"worker_ms_last\":{},\"key_to_done_ms_last\":{},\"candidates\":{},\"scan_done\":{}}}",
        r.enabled,
        r.dir,
        r.entries,
        r.armed,
        r.timer_fires,
        r.writes,
        r.removes,
        r.failures,
        r.pending,
        r.in_flight,
        r.ui_us_last,
        json_f32(r.worker_ms_last),
        json_f32(r.key_to_done_ms_last),
        r.candidates,
        r.scan_done,
    )
}

/// `,"errlog":{…}`。
fn errlog_json_field(e: ErrlogProbe) -> String {
    format!(
        ",\"errlog\":{{\"thread\":{},\"records\":{},\"written\":{},\"dropped\":{},\"suppressed\":{},\"record_us_max\":{},\"record_us_p95\":{},\"write_ms_max\":{},\"write_ms_last\":{}}}",
        e.thread,
        e.records,
        e.written,
        e.dropped,
        e.suppressed,
        e.record_us_max,
        e.record_us_p95,
        json_f32(e.write_ms_max),
        json_f32(e.write_ms_last),
    )
}

/// `,"syntax":{"lang":"rust"|"plain","pending":bool}`（トークン・内容は含めない）。
fn syntax_json_field(s: &SyntaxProbe) -> String {
    format!(
        ",\"syntax\":{{\"lang\":\"{}\",\"pending\":{}}}",
        if s.rust { "rust" } else { "plain" },
        s.pending
    )
}

/// `,"find":{…}`（バーが無ければ `,"find":null`：単位 #7、contracts/perf-cli.md §4）。座標はクライアントの DIP
/// （`text_left` と同じ）。検索語・置換語・本文は含めない（原則 V）。
fn find_json_field(f: Option<&FindProbe>) -> String {
    let Some(f) = f else {
        return ",\"find\":null".to_string();
    };
    let r = rect_dip_json;
    let items: Vec<String> = f.items.iter().map(r).collect();
    format!(
        ",\"find\":{{\"open\":{},\"mode\":\"{}\",\"focus\":\"{}\",\"total\":{},\"current\":{},\"truncated\":{},\"pending\":{},\"no_match\":{},\"case\":{},\"replace_enabled\":{},\"query_chars\":{},\"replace_chars\":{},\"bar\":{},\"items\":[{}]}}",
        f.open,
        if f.replace_mode { "replace" } else { "find" },
        f.focus,
        f.total,
        f.current,
        f.truncated,
        f.pending,
        f.no_match,
        f.case_sensitive,
        f.replace_enabled,
        f.query_chars,
        f.replace_chars,
        r(&f.bar),
        items.join(",")
    )
}

/// 単位 #8 の追加の入力：ファイルツリー・ファイル名検索の要約と、時刻の印（`PerfMark`、QPC。0＝未記録）。
/// 単位 #9 でポップアップメニューの要約と `TreeOp` の印を足した。
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Unit8Probe<'a> {
    pub tree: Option<&'a TreeProbe>,
    pub quick_open: Option<&'a QuickOpenProbe>,
    /// 単位 #9：表示中のポップアップメニュー
    pub popup: Option<&'a PopupProbe>,
    pub watch: Option<WatchProbe>,
    pub conflict_bar: Option<ConflictBarProbe>,
    /// 単位 #11：退避・復元の要約
    pub recovery: Option<RecoveryProbe>,
    /// 単位 #11：エラーログの要約
    pub errlog: Option<ErrlogProbe>,
    /// 単位 #12：ターミナルの要約（`None` なら `"terminal":null`）
    pub terminal: Option<&'a TerminalProbe>,
    /// 単位 #14：設定の要約（`Some` のときだけ出す。文字列はハッシュのみ）
    pub settings: Option<&'a ulide_platform::ui::SettingsProbe>,
    /// 単位 #21：Git 状態表示の要約（`Some` のときだけ出す）
    pub git: Option<&'a ulide_platform::ui::GitProbe>,
    /// `[TreeListed, IndexDone, Candidates, TreeOp]` の順
    pub marks: [i64; MARK_KINDS],
}

/// 単位 #21・#22・#23・#24：Git 状態表示の要約（契約 perf-cli.md §1。パス・内容・コミット本文・Stash 本文・認証情報は含めない：原則 V）。
fn git_json_field(g: &ulide_platform::ui::GitProbe) -> String {
    format!(
        ",\"git\":{{\"enabled\":{},\"active\":{},\"branch\":{},\"detached\":{},\"initial\":{},\"operation\":{},\"dirty_count\":{},\"ahead\":{},\"behind\":{},\"status_text\":{},\"tree_marked\":{},\"hunks\":{},\"hunk_added\":{},\"hunk_modified\":{},\"hunk_deleted\":{},\"refreshes\":{},\"diff_runs\":{},\"runner_calls\":{},\"active_is_diff\":{},\"diff_hunk_count\":{},\"diff_truncated\":{},\"active_conflict_count\":{},\"discard_completed_count\":{},\"sidebar_sc\":{},\"sc_focused\":{},\"sc_input_focused\":{},\"staged_count\":{},\"unstaged_count\":{},\"conflict_count\":{},\"commit_chars\":{},\"commits_completed\":{},\"stage_ops_completed\":{},\"branch_switches_completed\":{},\"branch_picker_open\":{},\"branch_picker_count\":{},\"branch_picker_can_create\":{},\"branch_picker_invalid\":{},\"status_git_rect\":[{:.2},{:.2},{:.2},{:.2}],\"remote_ops_completed\":{},\"remote_busy\":{},\"stash_ops_completed\":{},\"stash_picker_open\":{},\"stash_picker_count\":{},\"stash_picker_can_save\":{},\"history_opens_completed\":{},\"active_git_view\":{}}}",
        g.enabled,
        g.active,
        json_str(&g.branch),
        g.detached,
        g.initial,
        json_str(g.operation),
        g.dirty_count,
        g.ahead,
        g.behind,
        json_str(&g.status_text),
        g.tree_marked,
        g.hunks,
        g.hunk_added,
        g.hunk_modified,
        g.hunk_deleted,
        g.refreshes,
        g.diff_runs,
        g.runner_calls,
        g.active_is_diff,
        g.diff_hunk_count,
        g.diff_truncated,
        g.active_conflict_count,
        g.discard_completed_count,
        g.sidebar_sc,
        g.sc_focused,
        g.sc_input_focused,
        g.staged_count,
        g.unstaged_count,
        g.conflict_count,
        g.commit_chars,
        g.commits_completed,
        g.stage_ops_completed,
        g.branch_switches_completed,
        g.branch_picker_open,
        g.branch_picker_count,
        g.branch_picker_can_create,
        g.branch_picker_invalid,
        g.status_git_rect.0,
        g.status_git_rect.1,
        g.status_git_rect.2,
        g.status_git_rect.3,
        g.remote_ops_completed,
        g.remote_busy,
        g.stash_ops_completed,
        g.stash_picker_open,
        g.stash_picker_count,
        g.stash_picker_can_save,
        g.history_opens_completed,
        json_str(if g.active_git_view.is_empty() {
            "none"
        } else {
            g.active_git_view
        }),
    )
}

/// 単位 #14：設定の要約（契約 platform-settings.md §5。値の文字列は出さずハッシュだけ）。
fn settings_json_field(s: &ulide_platform::ui::SettingsProbe) -> String {
    format!(
        ",\"settings\":{{\"theme\":{},\"dark\":{},\"editor_font_hash\":{},\"editor_size\":{},\"terminal_font_hash\":{},\"terminal_size\":{},\"eol\":{},\"shell_hash\":{},\"exclude_len\":{},\"unsaved\":{},\"applies\":{},\"saves\":{},\"save_failures\":{},\"dialog_open\":{},\"notice\":{},\"editor_line_h\":{:.3},\"editor_digit_w\":{:.3},\"terminal_cell_w\":{:.3},\"terminal_cell_h\":{:.3},\"font_sets\":{},\"full_invalidations\":{},\"load_us\":{}}}",
        s.theme,
        s.dark,
        s.editor_font_hash,
        s.editor_size,
        s.terminal_font_hash,
        s.terminal_size,
        s.eol,
        s.shell_hash,
        s.exclude_len,
        s.unsaved,
        s.applies,
        s.saves,
        s.save_failures,
        s.dialog_open,
        json_str(&s.notice),
        s.editor_line_h,
        s.editor_digit_w,
        s.terminal_cell_w,
        s.terminal_cell_h,
        s.font_sets,
        s.full_invalidations,
        s.load_us,
    )
}

/// 単位 #12：ターミナルの要約（契約 platform-pty.md §4。キーは `TerminalProbe` のフィールド名、
/// `row_hash` は数値の配列、`cursor` は `[row, col]`。内容・パスは含めない：FR-040）。無ければ `null`。
fn terminal_json_field(t: Option<&TerminalProbe>) -> String {
    let Some(t) = t else {
        return ",\"terminal\":null".to_string();
    };
    let hashes: Vec<String> = t.row_hash.iter().map(u64::to_string).collect();
    let exit = t
        .exit_code
        .map_or_else(|| "null".to_string(), |c| c.to_string());
    let tabs: Vec<String> = t
        .tabs
        .iter()
        .map(|b| {
            format!(
                "{{\"n\":{},\"state\":{},\"pid\":{},\"rect\":[{:.2},{:.2},{:.2},{:.2}]}}",
                b.number,
                json_str(b.state),
                b.shell_pid,
                b.rect.0,
                b.rect.1,
                b.rect.2,
                b.rect.3,
            )
        })
        .collect();
    format!(
        ",\"terminal\":{{\"state\":{},\"shell_pid\":{},\"cols\":{},\"rows\":{},\"cursor\":[{},{}],\"cursor_visible\":{},\"row_hash\":[{}],\"scrollback\":{},\"view_offset\":{},\"top_line_hash\":{},\"exit_code\":{},\"paints\":{},\"notifies\":{},\"frame_timer_fires\":{},\"last_output_qpc\":{},\"last_paint_qpc\":{},\"header_exited\":{},\"panel_visible\":{},\"body\":[{:.2},{:.2},{:.2},{:.2}],\"cell\":[{:.3},{:.3}],\"focused\":{},\"tabs\":[{}],\"active_number\":{},\"closing\":{},\"add_rect\":[{:.2},{:.2},{:.2},{:.2}]}}",
        json_str(t.state),
        t.shell_pid,
        t.cols,
        t.rows,
        t.cursor.0,
        t.cursor.1,
        t.cursor_visible,
        hashes.join(","),
        t.scrollback,
        t.view_offset,
        t.top_line_hash,
        exit,
        t.paints,
        t.notifies,
        t.frame_timer_fires,
        t.last_output_qpc,
        t.last_paint_qpc,
        t.header_exited,
        t.panel_visible,
        t.body.0,
        t.body.1,
        t.body.2,
        t.body.3,
        t.cell.0,
        t.cell.1,
        t.focused,
        tabs.join(","),
        t.active_number,
        t.closing,
        t.add_rect.0,
        t.add_rect.1,
        t.add_rect.2,
        t.add_rect.3,
    )
}

/// `PerfMark` の種類の数。
const MARK_KINDS: usize = 5;

/// 単位 #9 の文書側のフィールド `dialog_folder`・`dialog_unsaved`・`dialog_reason`・`clipboard_len`
/// （無ければ null。文言・パス・クリップボードの中身は含めない：原則 V）。
fn unit9_doc_fields(doc: Option<&DocProbe>) -> String {
    let n = |v: Option<usize>| v.map_or_else(|| "null".to_string(), |v| v.to_string());
    format!(
        ",\"dialog_folder\":{},\"dialog_unsaved\":{},\"dialog_reason\":{},\"clipboard_len\":{}",
        doc.and_then(|d| d.dialog_folder)
            .map_or_else(|| "null".to_string(), |b| b.to_string()),
        n(doc.and_then(|d| d.dialog_unsaved)),
        json_opt(doc.and_then(|d| d.dialog_reason)),
        n(doc.and_then(|d| d.clipboard_len)),
    )
}

/// `,"popup":{"owner":"tree","items":[{"id":1,"enabled":true},…]}`（無ければ `,"popup":null`）。見出しは含めない。
fn popup_json_field(p: Option<&PopupProbe>) -> String {
    let Some(p) = p else {
        return ",\"popup\":null".to_string();
    };
    let items: Vec<String> = p
        .items
        .iter()
        .map(|i| format!("{{\"id\":{},\"enabled\":{}}}", i.id, i.enabled))
        .collect();
    format!(
        ",\"popup\":{{\"owner\":{},\"items\":[{}]}}",
        json_str(p.owner),
        items.join(",")
    )
}

/// `"editing":{"kind":…,"chars":…,"sel":[a,b],"y":…}` の値（無ければ null。名前の文字列は含めない）。
fn editing_json(e: Option<&NameEditProbe>) -> String {
    e.map_or_else(
        || "null".to_string(),
        |e| {
            format!(
                "{{\"kind\":{},\"chars\":{},\"sel\":[{},{}],\"y\":{:.2}}}",
                json_str(e.kind),
                e.chars,
                e.sel.0,
                e.sel.1,
                e.y
            )
        },
    )
}

/// 時刻の印（`PerfMark`）：要求を覚えておき、次の描画（`EndPaint` の直後）の QPC を種類ごとに 1 つ上書きで持つ。
/// `ULIDE_PERF_READY` が無いときは `request` が呼ばれないので、描画のたびに `Cell` を 1 回読むだけ。
#[derive(Default)]
pub(crate) struct PerfMarks {
    pending: Cell<u8>,
    qpc: [Cell<i64>; MARK_KINDS],
}

impl PerfMarks {
    fn index(m: PerfMark) -> usize {
        match m {
            PerfMark::TreeListed => 0,
            PerfMark::IndexDone => 1,
            PerfMark::Candidates => 2,
            PerfMark::TreeOp => 3,
            PerfMark::FsApply => 4,
        }
    }

    pub(crate) fn request(&self, m: PerfMark) {
        self.pending.set(self.pending.get() | 1 << Self::index(m));
    }

    /// 描画の直後に呼ぶ。待っている印があるときだけ `now()` を 1 回呼んで全部に書く。
    pub(crate) fn on_painted(&self, now: impl FnOnce() -> i64) {
        let p = self.pending.replace(0);
        if p == 0 {
            return;
        }
        let t = now();
        for (i, c) in self.qpc.iter().enumerate() {
            if p >> i & 1 == 1 {
                c.set(t);
            }
        }
    }

    /// `[TreeListed, IndexDone, Candidates, TreeOp]`（0＝未記録）。
    pub(crate) fn values(&self) -> [i64; MARK_KINDS] {
        std::array::from_fn(|i| self.qpc[i].get())
    }
}

/// 矩形（クライアントの DIP）→ `[x,y,w,h]`（小数 2 桁）。
fn rect_dip_json(r: &RectDip) -> String {
    format!("[{:.2},{:.2},{:.2},{:.2}]", r.x, r.y, r.w, r.h)
}

/// `,"tree":{…}`（ワークスペースの機能が無ければ `,"tree":null`：単位 #8、contracts/perf-cli.md §5）。
/// パスは含めない（`root`・行の `name` は表示用の名前。原則 V）。
fn tree_json_field(t: Option<&TreeProbe>) -> String {
    let Some(t) = t else {
        return ",\"tree\":null".to_string();
    };
    let rows: Vec<String> = t
        .rows
        .iter()
        .map(|r| {
            format!(
                "{{\"name\":{},\"depth\":{},\"kind\":{},\"state\":{},\"expanded\":{},\"y\":{:.2}}}",
                json_str(&r.name),
                r.depth,
                json_str(r.kind),
                json_str(r.state),
                r.expanded,
                r.y
            )
        })
        .collect();
    format!(
        ",\"tree\":{{\"root\":{},\"focus\":{},\"selected\":{},\"scroll\":{},\"row_h\":{:.2},\"rect\":{},\"listings\":{},\"index\":{},\"index_len\":{},\"op\":{},\"editing\":{},\"rows\":[{}]}}",
        json_opt(t.root.as_deref()),
        t.focus,
        t.selected
            .map_or_else(|| "null".to_string(), |s| s.to_string()),
        t.scroll,
        t.row_h,
        rect_dip_json(&t.rect),
        t.listings,
        json_str(t.index),
        t.index_len,
        json_str(t.op),
        editing_json(t.editing.as_ref()),
        rows.join(",")
    )
}

/// `,"quick_open":{…}`（閉じていて要約が無ければ `,"quick_open":null`）。検索語は含めない（文字数だけ）。
fn quick_open_json_field(q: Option<&QuickOpenProbe>) -> String {
    let Some(q) = q else {
        return ",\"quick_open\":null".to_string();
    };
    let items: Vec<String> = q.items.iter().map(|s| json_str(s)).collect();
    let rects: Vec<String> = q.item_rects.iter().map(rect_dip_json).collect();
    format!(
        ",\"quick_open\":{{\"open\":{},\"query_chars\":{},\"items\":[{}],\"total\":{},\"selected\":{},\"status\":{},\"rect\":{},\"item_rects\":[{}]}}",
        q.open,
        q.query_chars,
        items.join(","),
        q.total,
        q.selected,
        json_str(q.status),
        rect_dip_json(&q.rect),
        rects.join(",")
    )
}

/// 測定用のテーマの上書き（A-014）：`ULIDE_PERF_READY` があるときだけ `ULIDE_PERF_THEME=light|dark` を読む。
/// `Some(true)`＝ダーク、`Some(false)`＝ライト。それ以外（未設定・別の値・測定時でない）は `None`。
/// OS の設定・レジストリは変えない。
pub fn perf_theme_override() -> Option<bool> {
    if !perf_enabled() {
        return None;
    }
    parse_perf_theme(std::env::var("ULIDE_PERF_THEME").ok().as_deref())
}

/// `ULIDE_PERF_THEME` の値 → ダークか。
fn parse_perf_theme(v: Option<&str>) -> Option<bool> {
    match v? {
        "dark" => Some(true),
        "light" => Some(false),
        _ => None,
    }
}

/// DIP → 物理ピクセル（四捨五入）。
fn px(v: f32, dpi: u32) -> i64 {
    (f64::from(v) * f64::from(dpi) / 96.0).round() as i64
}

/// `[x,y,w,h]`（物理ピクセルのクライアント座標）。
fn rect_px(r: RectDip, dpi: u32) -> String {
    format!(
        "[{},{},{},{}]",
        px(r.x, dpi),
        px(r.y, dpi),
        px(r.w, dpi),
        px(r.h, dpi)
    )
}

/// 矩形か null。
fn rect_opt(r: Option<RectDip>, dpi: u32) -> String {
    r.map_or_else(|| "null".to_string(), |r| rect_px(r, dpi))
}

/// 数か null。
fn num_opt(v: Option<u32>) -> String {
    v.map_or_else(|| "null".to_string(), |v| v.to_string())
}

/// タブバーの要約のフィールド（先頭に `,` を付けた、`}` の手前に足す断片：perf-cli.md §4）。矩形は物理
/// ピクセル、`scroll`・`max_scroll` は DIP のまま。`name` は表示名だけ（パスは含めない：原則 V）。
fn tabs_json_fields(t: &TabsProbe, dpi: u32) -> String {
    let items: Vec<String> = t
        .tabs
        .iter()
        .map(|i| {
            let hash = i.hash.map_or_else(String::new, |hash| format!(",\"hash\":\"{hash:016x}\""));
            format!(
                "{{\"id\":{},\"name\":{},\"dirty\":{},\"ro\":{},\"rect\":{},\"missing\":{},\"tooltip_dir\":{},\"conflict\":{},\"confirm_next\":{}{hash}}}",
                i.id,
                json_str(&i.name),
                i.dirty,
                i.ro,
                rect_px(i.rect, dpi),
                i.missing,
                json_str(&i.tooltip_dir),
                i.conflict,
                i.confirm_next,
            )
        })
        .collect();
    let hover = t.hover.map_or_else(
        || "null".to_string(),
        |(id, close)| format!("{{\"id\":{id},\"close\":{close}}}"),
    );
    format!(
        ",\"tabs\":[{}],\"active\":{},\"tabbar\":{{\"scroll\":{:.1},\"max_scroll\":{:.1},\"arrows\":{},\"view\":{},\"arrow_left\":{},\"arrow_right\":{}}},\"hover\":{},\"tooltip\":{},\"dialog_target\":{},\"exiting\":{}",
        items.join(","),
        num_opt(t.active),
        t.scroll,
        t.max_scroll,
        t.arrows,
        rect_px(t.view, dpi),
        rect_opt(t.arrow_left, dpi),
        rect_opt(t.arrow_right, dpi),
        hover,
        num_opt(t.tooltip),
        num_opt(t.dialog_target),
        t.exiting,
    )
}

/// `WM_COPYDATA`（`dwData = 0x554C4944`）で `requester` へ JSON を送る。送れたら true。
/// 相手が固まっていても 1 秒で諦める。
pub(crate) fn send_probe(from: HWND, requester: HWND, json: &str) -> bool {
    if requester.0.is_null() {
        return false;
    }
    let cds = COPYDATASTRUCT {
        dwData: PROBE_COPYDATA_ID,
        cbData: json.len() as u32,
        lpData: json.as_ptr() as *mut std::ffi::c_void,
    };
    let mut result = 0usize;
    let r = unsafe {
        SendMessageTimeoutW(
            requester,
            WM_COPYDATA,
            WPARAM(from.0 as usize),
            LPARAM(&cds as *const COPYDATASTRUCT as isize),
            SMTO_ABORTIFHUNG,
            1000,
            Some(&mut result),
        )
    };
    r.0 != 0
}

// ---------------------------------------------------------------------------
// 入力ログ（R-11、T028）

pub(crate) fn qpc_now() -> i64 {
    let mut v = 0i64;
    unsafe {
        let _ = QueryPerformanceCounter(&mut v);
    }
    v
}

/// キー入力の受信 → 描画の転送完了の時刻（QPC）の記録。測定時だけ作る。
pub(crate) struct InputLog {
    /// 受信したが、まだ転送完了と組にしていないキー入力の QPC
    pending: Vec<i64>,
    /// (受信, 転送完了)
    samples: Vec<(i64, i64)>,
    /// `WM_IME_COMPOSITION` を受信したが、まだ転送完了と組にしていないものの QPC（`kind = 1`）
    ime_pending: Vec<i64>,
    /// `kind = 1` の (受信, 転送完了)
    ime_samples: Vec<(i64, i64)>,
    path: OsString,
}

impl InputLog {
    /// `ULIDE_PERF_READY` と `ULIDE_PERF_INPUT_LOG` の両方があるときだけ作る。
    pub(crate) fn from_env() -> Option<Self> {
        std::env::var_os("ULIDE_PERF_READY")?;
        let path = std::env::var_os("ULIDE_PERF_INPUT_LOG")?;
        Some(Self {
            pending: Vec::with_capacity(256),
            samples: Vec::with_capacity(1024),
            ime_pending: Vec::new(),
            ime_samples: Vec::new(),
            path,
        })
    }

    /// `WM_KEYDOWN`／`WM_SYSKEYDOWN` の受信。
    pub(crate) fn on_key(&mut self) {
        self.record_key(qpc_now());
    }

    fn record_key(&mut self, qpc: i64) {
        if self.pending.len() < INPUT_LOG_CAP {
            self.pending.push(qpc);
        }
    }

    /// `WM_IME_COMPOSITION` の受信（`kind = 1`。次の描画の完了と組にする）。
    pub(crate) fn on_ime_composition(&mut self) {
        self.record_ime(qpc_now());
    }

    fn record_ime(&mut self, qpc: i64) {
        if self.ime_pending.len() < INPUT_LOG_CAP {
            self.ime_pending.push(qpc);
        }
    }

    /// `WM_PAINT` の `EndPaint` の後：待っている入力があれば `GdiFlush` して、すべて同じ転送完了の時刻と組にする。
    pub(crate) fn on_painted(&mut self) {
        if self.pending.is_empty() && self.ime_pending.is_empty() {
            return;
        }
        unsafe {
            let _ = GdiFlush();
        }
        self.pair_pending(qpc_now());
    }

    /// `on_painted` の `GdiFlush` 済み版：呼び出し側が測った転送完了時刻 `done` で組にする。
    pub(crate) fn on_painted_at(&mut self, done: i64) {
        if self.pending.is_empty() && self.ime_pending.is_empty() {
            return;
        }
        self.pair_pending(done);
    }

    fn pair_pending(&mut self, done: i64) {
        let room = INPUT_LOG_CAP.saturating_sub(self.samples.len());
        self.samples
            .extend(self.pending.drain(..).take(room).map(|r| (r, done)));
        let room = INPUT_LOG_CAP.saturating_sub(self.ime_samples.len());
        self.ime_samples
            .extend(self.ime_pending.drain(..).take(room).map(|r| (r, done)));
    }

    /// `{"qpc_freq":F,"samples":[[recv,done],...]}`（Phase 0 の `write_input_log` と同じ形式）。
    /// `kind = 1`（`WM_IME_COMPOSITION`）の組があるときだけ、`"samples"` の **前** に
    /// `"ime_samples":[[recv,done],...]` を足す（`"samples":[` から末尾まで読む単位 #2 の読み取りを壊さないため）。
    fn to_json(&self, freq: i64) -> String {
        let pairs = |v: &[(i64, i64)]| {
            v.iter()
                .map(|(a, b)| format!("[{a},{b}]"))
                .collect::<Vec<_>>()
                .join(",")
        };
        let ime = if self.ime_samples.is_empty() {
            String::new()
        } else {
            format!("\"ime_samples\":[{}],", pairs(&self.ime_samples))
        };
        format!(
            "{{\"qpc_freq\":{freq},{ime}\"samples\":[{}]}}\n",
            pairs(&self.samples)
        )
    }

    /// `WM_DESTROY`：ファイルへ書く（失敗は無視）。
    pub(crate) fn write(&self) {
        let mut freq = 0i64;
        unsafe {
            let _ = QueryPerformanceFrequency(&mut freq);
        }
        let _ = std::fs::write(&self.path, self.to_json(freq));
    }
}

// ---------------------------------------------------------------------------
// WM_PAINT の段階別プロファイラ（測定専用。環境変数が無いときは bool 1 回の読み取りだけ）

/// 描画記録の上限（超えた分は `dropped` に数える）
pub(crate) const PAINT_LOG_CAP: usize = 10_000;
/// 較正ループの反復数（4GHz 級のコアで約 20µs）
pub(crate) const CALIB_ITERS: u32 = 20_000;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn QueryThreadCycleTime(thread: HANDLE, cycles: *mut u64) -> BOOL;
}

/// 1 回の `WM_PAINT` の記録（数値のみ。ファイル内容・名前・検索語は入れない）
#[derive(Default, Clone, Debug, PartialEq)]
pub(crate) struct PaintRecord {
    pub t0: i64,
    pub t1: i64,
    pub key: i64,
    pub key_us: u32,
    pub bands: u16,
    pub shaped: u32,
    pub fill_n: u32,
    pub fill_us: u32,
    pub layout_n: u32,
    pub layout_us: u32,
    pub effects_n: u32,
    pub effects_us: u32,
    pub effects_set: u32,
    pub draw_n: u32,
    pub draw_us: u32,
    pub xlate_n: u32,
    pub xlate_us: u32,
    pub xlate_skip: u32,
    pub glyph_n: u32,
    pub glyph_us: u32,
    pub blit_n: u32,
    pub blit_us: u32,
    pub flush_us: u32,
    pub prep_us: u32,
    pub brush_new: u16,
    pub pen_new: u16,
    pub calib_us: f32,
    pub cyc: u64,
}

impl PaintRecord {
    /// 1 行の JSON（キー順は固定、値はすべて数値）
    pub(crate) fn to_json(&self) -> String {
        format!(
            "{{\"t0\":{},\"t1\":{},\"key\":{},\"key_us\":{},\"bands\":{},\"shaped\":{},\
\"fill_n\":{},\"fill_us\":{},\"layout_n\":{},\"layout_us\":{},\"effects_n\":{},\"effects_us\":{},\
\"effects_set\":{},\"draw_n\":{},\"draw_us\":{},\"xlate_n\":{},\"xlate_us\":{},\"xlate_skip\":{},\
\"glyph_n\":{},\"glyph_us\":{},\"blit_n\":{},\"blit_us\":{},\"flush_us\":{},\"prep_us\":{},\
\"brush_new\":{},\"pen_new\":{},\"calib_us\":{:.2},\"cyc\":{}}}",
            self.t0,
            self.t1,
            self.key,
            self.key_us,
            self.bands,
            self.shaped,
            self.fill_n,
            self.fill_us,
            self.layout_n,
            self.layout_us,
            self.effects_n,
            self.effects_us,
            self.effects_set,
            self.draw_n,
            self.draw_us,
            self.xlate_n,
            self.xlate_us,
            self.xlate_skip,
            self.glyph_n,
            self.glyph_us,
            self.blit_n,
            self.blit_us,
            self.flush_us,
            self.prep_us,
            self.brush_new,
            self.pen_new,
            self.calib_us,
            self.cyc,
        )
    }
}

/// 計測する段階
#[derive(Clone, Copy, Debug)]
pub(crate) enum Stage {
    Fill,
    Layout,
    Effects,
    Draw,
    Xlate,
    Glyph,
    Blit,
    /// `prepare_paint`（F1 を入れたときだけ使う）
    #[allow(dead_code)]
    Prep,
}

/// 数えるもの
#[derive(Clone, Copy, Debug)]
pub(crate) enum Count {
    Shaped,
    EffectsSet,
    /// カラーでないフォントで色の層の分解を省いた回数（F3 を入れたときだけ使う）
    #[allow(dead_code)]
    XlateSkip,
    BrushNew,
    PenNew,
    Bands,
}

/// 段階ごとの累積（QPC ティック）
#[derive(Default, Clone, Copy)]
struct StageTicks {
    fill: i64,
    layout: i64,
    effects: i64,
    draw: i64,
    xlate: i64,
    glyph: i64,
    blit: i64,
    prep: i64,
}

/// QPC ティック → µs（四捨五入、u32 に飽和）
fn ticks_us(ticks: i64, freq: i64) -> u32 {
    let us = ticks.max(0) as f64 * 1e6 / freq.max(1) as f64;
    us.round().min(u32::MAX as f64) as u32
}

/// 描画ごとの段階別記録。測定時だけ作る。
pub(crate) struct PaintProf {
    records: Vec<PaintRecord>,
    dropped: u64,
    path: OsString,
    cur: PaintRecord,
    ticks: StageTicks,
    cyc0: u64,
    pending_key: i64,
    pending_key_ticks: i64,
    freq: i64,
}

impl PaintProf {
    /// `ULIDE_PERF_READY` と `ULIDE_PERF_PAINT_LOG` の両方があるときだけ作る。
    pub(crate) fn from_values(ready: Option<OsString>, path: Option<OsString>) -> Option<Self> {
        ready?;
        let path = path?;
        let mut freq = 0i64;
        unsafe {
            let _ = QueryPerformanceFrequency(&mut freq);
        }
        Some(Self {
            records: Vec::with_capacity(1024),
            dropped: 0,
            path,
            cur: PaintRecord::default(),
            ticks: StageTicks::default(),
            cyc0: 0,
            pending_key: 0,
            pending_key_ticks: 0,
            freq,
        })
    }

    pub(crate) fn from_env() -> Option<Self> {
        Self::from_values(
            std::env::var_os("ULIDE_PERF_READY"),
            std::env::var_os("ULIDE_PERF_PAINT_LOG"),
        )
    }

    fn record(&mut self, rec: PaintRecord) {
        if self.records.len() < PAINT_LOG_CAP {
            self.records.push(rec);
        } else {
            self.dropped += 1;
        }
    }

    /// 1 回分の累積を捨てて t0・較正・サイクル起点を入れる。
    fn begin(&mut self, t0: i64, calib_us: f32, cyc0: u64) {
        self.cur = PaintRecord {
            t0,
            calib_us,
            ..PaintRecord::default()
        };
        self.ticks = StageTicks::default();
        self.cyc0 = cyc0;
    }

    /// 段階の時間（ティック）を足す。`Prep` 以外は回数も +1。
    fn add_ticks(&mut self, s: Stage, ticks: i64) {
        let (c, t) = (&mut self.cur, &mut self.ticks);
        let (n, acc) = match s {
            Stage::Fill => (Some(&mut c.fill_n), &mut t.fill),
            Stage::Layout => (Some(&mut c.layout_n), &mut t.layout),
            Stage::Effects => (Some(&mut c.effects_n), &mut t.effects),
            Stage::Draw => (Some(&mut c.draw_n), &mut t.draw),
            Stage::Xlate => (Some(&mut c.xlate_n), &mut t.xlate),
            Stage::Glyph => (Some(&mut c.glyph_n), &mut t.glyph),
            Stage::Blit => (Some(&mut c.blit_n), &mut t.blit),
            Stage::Prep => (None, &mut t.prep),
        };
        if let Some(n) = n {
            *n = n.saturating_add(1);
        }
        *acc += ticks;
    }

    fn add_count(&mut self, k: Count, n: u32) {
        let c = &mut self.cur;
        let n16 = n.min(u16::MAX as u32) as u16;
        match k {
            Count::Shaped => c.shaped = c.shaped.saturating_add(n),
            Count::EffectsSet => c.effects_set = c.effects_set.saturating_add(n),
            Count::XlateSkip => c.xlate_skip = c.xlate_skip.saturating_add(n),
            Count::BrushNew => c.brush_new = c.brush_new.saturating_add(n16),
            Count::PenNew => c.pen_new = c.pen_new.saturating_add(n16),
            Count::Bands => c.bands = c.bands.saturating_add(n16),
        }
    }

    /// 描画の終わり：累積を µs にして 1 件確定し、保留中のキー情報を使い切る。
    fn finish(&mut self, t1: i64, flush_ticks: i64, cyc_now: u64) {
        let f = self.freq;
        let t = self.ticks;
        let mut r = std::mem::take(&mut self.cur);
        r.t1 = t1;
        r.flush_us = ticks_us(flush_ticks, f);
        r.cyc = cyc_now.saturating_sub(self.cyc0);
        r.fill_us = ticks_us(t.fill, f);
        r.layout_us = ticks_us(t.layout, f);
        r.effects_us = ticks_us(t.effects, f);
        r.draw_us = ticks_us(t.draw, f);
        r.xlate_us = ticks_us(t.xlate, f);
        r.glyph_us = ticks_us(t.glyph, f);
        r.blit_us = ticks_us(t.blit, f);
        r.prep_us = ticks_us(t.prep, f);
        r.key = std::mem::take(&mut self.pending_key);
        r.key_us = ticks_us(std::mem::take(&mut self.pending_key_ticks), f);
        self.ticks = StageTicks::default();
        self.record(r);
    }

    /// 1 レコード 1 行、最後に `{"dropped":n}`。
    pub(crate) fn to_jsonl(&self) -> String {
        let mut s = String::with_capacity(self.records.len() * 360 + 32);
        for r in &self.records {
            s.push_str(&r.to_json());
            s.push('\n');
        }
        s.push_str(&format!("{{\"dropped\":{}}}\n", self.dropped));
        s
    }

    /// `WM_DESTROY`：ファイルへ書く（失敗は 1 行ログに残すだけ。フォルダは作らない）。
    pub(crate) fn write(&self) {
        if let Err(e) = std::fs::write(&self.path, self.to_jsonl()) {
            crate::debug_out(&format!("paint log write failed: {e}"));
        }
    }
}

/// 依存連鎖の整数演算（メモリに触れない）。CPU の実効クロックの較正用。
pub(crate) fn calib_loop(iters: u32, seed: u64) -> u64 {
    let mut x = std::hint::black_box(seed);
    for _ in 0..iters {
        x = x
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407)
            ^ (x >> 29);
    }
    std::hint::black_box(x)
}

fn thread_cycles() -> u64 {
    let mut c = 0u64;
    unsafe {
        let _ = QueryThreadCycleTime(GetCurrentThread(), &mut c);
    }
    c
}

thread_local! {
    // UI スレッド専用
    static PROF_ON: Cell<bool> = const { Cell::new(false) };
    static PROF: RefCell<Option<PaintProf>> = const { RefCell::new(None) };
}

/// 測定が有効か（無効時のコストはこの 1 回の読み取りだけ）
#[inline]
pub(crate) fn prof_enabled() -> bool {
    PROF_ON.with(|c| c.get())
}

/// ウィンドウ作成時（UI スレッド）に 1 回。環境変数が揃っているときだけ有効にする。
pub(crate) fn prof_init() {
    if let Some(p) = PaintProf::from_env() {
        PROF.with(|c| {
            if let Ok(mut b) = c.try_borrow_mut() {
                *b = Some(p);
                PROF_ON.with(|o| o.set(true));
            }
        });
    }
}

/// `WM_DESTROY`：有効ならファイルへ書く。
pub(crate) fn prof_write() {
    if !prof_enabled() {
        return;
    }
    PROF.with(|c| {
        if let Ok(b) = c.try_borrow()
            && let Some(p) = b.as_ref()
        {
            p.write();
        }
    });
}

fn with_prof(f: impl FnOnce(&mut PaintProf)) {
    PROF.with(|c| {
        if let Ok(mut b) = c.try_borrow_mut()
            && let Some(p) = b.as_mut()
        {
            f(p);
        }
    });
}

/// 段階の時間を測って記録する（無効時は `f()` だけ）。
#[inline]
pub(crate) fn prof_time<R>(s: Stage, f: impl FnOnce() -> R) -> R {
    if !prof_enabled() {
        return f();
    }
    let t0 = qpc_now();
    let r = f();
    let dt = qpc_now() - t0;
    with_prof(|p| p.add_ticks(s, dt));
    r
}

#[inline]
pub(crate) fn prof_count(c: Count, n: u32) {
    if prof_enabled() {
        with_prof(|p| p.add_count(c, n));
    }
}

/// `WM_PAINT` の先頭（`BeginPaint` の前）。
pub(crate) fn prof_paint_begin() {
    let t0 = qpc_now();
    let c = calib_loop(CALIB_ITERS, t0 as u64);
    let t1 = qpc_now();
    std::hint::black_box(c);
    let cyc0 = thread_cycles();
    with_prof(|p| {
        let calib_us = ((t1 - t0) as f64 * 1e6 / p.freq.max(1) as f64) as f32;
        p.begin(t0, calib_us, cyc0);
    });
}

/// `WM_PAINT` の末尾（`GdiFlush` の後）。`t1` は入力ログの転送完了時刻と同じ値。
pub(crate) fn prof_paint_end(t1: i64, flush_ticks: i64) {
    let cyc = thread_cycles();
    with_prof(|p| p.finish(t1, flush_ticks, cyc));
}

/// キー入力の受信時刻（QPC）。
pub(crate) fn prof_key_recv(qpc: i64) {
    with_prof(|p| p.pending_key = qpc);
}

/// キー／文字の処理時間（ティック）を足す。
pub(crate) fn prof_key_add(ticks: i64) {
    with_prof(|p| p.pending_key_ticks += ticks);
}

#[cfg(test)]
mod tests {
    use super::*;
    use ulide_platform::ui::{ImeProbe, PopupItemProbe, TabProbeItem, TreeRowProbe};

    fn probe() -> EditorProbe {
        EditorProbe {
            hash: 0xCBF2_9CE4_8422_2325,
            len: 1234,
            lines: 56,
            line: 7,
            col: 8,
            sel: (10, 20),
            top: 3,
            dpi: 144,
            line_len: 9,
            line_hash: 0xAB,
            text_left: 48.0,
            text_top: 56.126,
            line_h: 17.0,
            ime: ImeProbe {
                composing: true,
                comp_len: 12,
                comp_hash: 0xAB,
                cursor: 6,
                caret: [10, 20, 2, 34],
                line: [48, 20, 1200, 34],
                enabled: true,
            },
            syntax: Default::default(),
        }
    }

    #[test]
    fn probe_json_has_contract_key_order() {
        assert_eq!(
            probe_json(&probe()),
            "{\"hash\":\"cbf29ce484222325\",\"len\":1234,\"lines\":56,\"line\":7,\"col\":8,\"sel\":[10,20],\"top\":3,\"dpi\":144,\"line_len\":9,\"line_hash\":\"00000000000000ab\",\"text_left\":48.00,\"text_top\":56.13,\"line_h\":17.00,\"ime\":{\"composing\":true,\"comp_len\":12,\"comp_hash\":\"00000000000000ab\",\"cursor\":6,\"caret\":[10,20,2,34],\"line\":[48,20,1200,34],\"enabled\":true}}"
        );
    }

    #[test]
    fn probe_json_default_is_zero_padded_and_has_no_newline() {
        let j = probe_json(&EditorProbe::default());
        assert!(j.starts_with("{\"hash\":\"0000000000000000\",\"len\":0,"));
        assert!(!j.ends_with('\n') && j.ends_with('}'));
        assert!(j.contains("\"sel\":[0,0]"));
        assert!(j.contains(concat!(
            "\"ime\":{\"composing\":false,\"comp_len\":0,\"comp_hash\":\"0000000000000000\",",
            "\"cursor\":0,\"caret\":[0,0,0,0],\"line\":[0,0,0,0],\"enabled\":false}"
        )));
    }

    fn doc() -> DocProbe {
        DocProbe {
            name: "a\"b\\c日本.txt".into(),
            dirty: true,
            ro: false,
            enc: "UTF-8",
            eol: "LF",
            loading: false,
            saving: true,
            dialog: Some("E-101"),
            dialog_kind: Some("InvalidEncoding"),
            notice: None,
            ..DocProbe::default()
        }
    }

    #[test]
    fn probe_json_full_appends_doc_fields_after_the_unit2_fields() {
        let base = probe_json(&probe());
        let j = probe_json_full(
            &probe(),
            Some(&doc()),
            None,
            None,
            123_456_789,
            &Unit8Probe::default(),
        );
        // 単位 #2 のフィールドはそのまま先頭（perf 側のキー検索が先に当たる）
        assert!(j.starts_with(&base[..base.len() - 1]));
        assert!(j.ends_with(concat!(
            ",\"doc\":{\"name\":\"a\\\"b\\\\c日本.txt\",\"dirty\":true,\"ro\":false,",
            "\"enc\":\"UTF-8\",\"eol\":\"LF\",\"loading\":false,\"saving\":true},",
            "\"dialog\":\"E-101\",\"dialog_kind\":\"InvalidEncoding\",\"notice\":null,",
            "\"dialog_folder\":null,\"dialog_unsaved\":null,\"dialog_reason\":null,\"clipboard_len\":null,",
            "\"load_done_qpc\":123456789,",
            "\"syntax\":{\"lang\":\"plain\",\"pending\":false},\"find\":null",
            ",\"tree\":null,\"quick_open\":null,\"popup\":null,\"terminal\":null,",
            "\"marks\":{\"tree\":0,\"index\":0,\"cands\":0,\"treeop\":0}}"
        )));
    }

    #[test]
    fn syntax_field_is_the_last_key_of_the_full_json() {
        let mut p = probe();
        let plain = probe_json_full(&p, None, None, None, 0, &Unit8Probe::default());
        assert!(plain.ends_with(concat!(
            ",\"load_done_qpc\":null,\"syntax\":{\"lang\":\"plain\",\"pending\":false},\"find\":null",
            ",\"tree\":null,\"quick_open\":null,\"popup\":null,\"terminal\":null,",
            "\"marks\":{\"tree\":0,\"index\":0,\"cands\":0,\"treeop\":0}}"
        )));
        p.syntax = SyntaxProbe {
            rust: true,
            pending: true,
        };
        let j = probe_json_full(
            &p,
            Some(&doc()),
            Some(&tabs_probe()),
            None,
            1,
            &Unit8Probe::default(),
        );
        assert!(j.ends_with(concat!(
            ",\"syntax\":{\"lang\":\"rust\",\"pending\":true},\"find\":null",
            ",\"tree\":null,\"quick_open\":null,\"popup\":null,\"terminal\":null,",
            "\"marks\":{\"tree\":0,\"index\":0,\"cands\":0,\"treeop\":0}}"
        )));
        // tabs の後ろ（最後のキー）で、1 つだけ
        assert!(j.contains("\"dialog_target\":2,\"exiting\":0,\"syntax\":"));
        assert_eq!(j.matches("\"syntax\"").count(), 1);
        // 単位 #2 の probe_json（ime で終わる）には足さない
        assert!(!probe_json(&p).contains("syntax"));
    }

    fn find_probe() -> FindProbe {
        let r = |x, y, w, h| RectDip { x, y, w, h };
        FindProbe {
            open: true,
            replace_mode: true,
            focus: "replace_all",
            total: 3,
            current: 1,
            truncated: false,
            pending: true,
            no_match: false,
            case_sensitive: true,
            replace_enabled: false,
            query_chars: 3,
            replace_chars: 0,
            bar: r(520.5, 56.0, 420.0, 60.0),
            items: [
                r(528.0, 62.0, 180.0, 22.0),
                r(712.0, 62.0, 22.0, 22.0),
                r(736.0, 62.0, 22.0, 22.0),
                r(760.0, 62.0, 22.0, 22.0),
                r(784.0, 62.0, 22.0, 22.0),
                r(528.0, 90.0, 180.0, 22.0),
                r(712.0, 90.0, 60.0, 22.0),
                r(776.0, 90.0, 80.0, 22.0),
            ],
        }
    }

    #[test]
    fn find_field_has_contract_key_order() {
        let j = probe_json_full(
            &probe(),
            None,
            None,
            Some(&find_probe()),
            0,
            &Unit8Probe::default(),
        );
        assert!(j.ends_with(concat!(
            ",\"syntax\":{\"lang\":\"plain\",\"pending\":false},",
            "\"find\":{\"open\":true,\"mode\":\"replace\",\"focus\":\"replace_all\",\"total\":3,",
            "\"current\":1,\"truncated\":false,\"pending\":true,\"no_match\":false,\"case\":true,",
            "\"replace_enabled\":false,\"query_chars\":3,\"replace_chars\":0,",
            "\"bar\":[520.50,56.00,420.00,60.00],\"items\":[",
            "[528.00,62.00,180.00,22.00],[712.00,62.00,22.00,22.00],[736.00,62.00,22.00,22.00],",
            "[760.00,62.00,22.00,22.00],[784.00,62.00,22.00,22.00],[528.00,90.00,180.00,22.00],",
            "[712.00,90.00,60.00,22.00],[776.00,90.00,80.00,22.00]]}",
            ",\"tree\":null,\"quick_open\":null,\"popup\":null,\"terminal\":null,",
            "\"marks\":{\"tree\":0,\"index\":0,\"cands\":0,\"treeop\":0}}"
        )));
        assert_eq!(j.matches("\"find\"").count(), 1);
        // 単位 #2 の probe_json には足さない
        assert!(!probe_json(&probe()).contains("find"));
    }

    #[test]
    fn find_field_mode_is_find_for_the_single_row_bar() {
        let f = FindProbe {
            replace_mode: false,
            focus: "query",
            ..find_probe()
        };
        let j = probe_json_full(&probe(), None, None, Some(&f), 0, &Unit8Probe::default());
        assert!(j.contains("\"find\":{\"open\":true,\"mode\":\"find\",\"focus\":\"query\","));
    }

    #[test]
    fn find_field_is_null_without_a_bar() {
        assert_eq!(find_json_field(None), ",\"find\":null");
        let j = probe_json_full(
            &probe(),
            Some(&doc()),
            Some(&tabs_probe()),
            None,
            5,
            &Unit8Probe::default(),
        );
        assert!(j.ends_with(concat!(
            ",\"find\":null",
            ",\"tree\":null,\"quick_open\":null,\"popup\":null,\"terminal\":null,",
            "\"marks\":{\"tree\":0,\"index\":0,\"cands\":0,\"treeop\":0}}"
        )));
    }

    fn tree_probe() -> TreeProbe {
        let r = |name: &str, depth, kind, state, expanded, y| TreeRowProbe {
            name: name.into(),
            depth,
            kind,
            state,
            expanded,
            y,
        };
        TreeProbe {
            root: Some("ws_a".into()),
            rows: vec![
                r("ws_a", 0, "dir", "loaded", true, 26.0),
                r("src", 1, "dir", "notloaded", false, 48.0),
                r("読み込み中…", 2, "loading", "none", false, 70.0),
            ],
            selected: Some(0),
            scroll: 0,
            rect: RectDip {
                x: 0.0,
                y: 26.0,
                w: 240.0,
                h: 400.5,
            },
            row_h: 22.0,
            listings: 2,
            index: "none",
            index_len: 0,
            focus: true,
            op: "none",
            editing: None,
        }
    }

    fn quick_open_probe() -> QuickOpenProbe {
        let r = |x, y, w, h| RectDip { x, y, w, h };
        QuickOpenProbe {
            open: true,
            query_chars: 4,
            items: vec!["main.rs".into(), "MAIN_notes.txt".into()],
            total: 2,
            selected: 0,
            status: "count",
            rect: r(300.0, 40.0, 400.0, 80.0),
            item_rects: vec![r(300.0, 72.0, 400.0, 22.0), r(300.0, 94.0, 400.0, 22.0)],
        }
    }

    #[test]
    fn tree_field_exact_json() {
        assert_eq!(
            tree_json_field(Some(&tree_probe())),
            concat!(
                ",\"tree\":{\"root\":\"ws_a\",\"focus\":true,\"selected\":0,\"scroll\":0,",
                "\"row_h\":22.00,\"rect\":[0.00,26.00,240.00,400.50],\"listings\":2,",
                "\"index\":\"none\",\"index_len\":0,\"op\":\"none\",\"editing\":null,\"rows\":[",
                "{\"name\":\"ws_a\",\"depth\":0,\"kind\":\"dir\",\"state\":\"loaded\",\"expanded\":true,\"y\":26.00},",
                "{\"name\":\"src\",\"depth\":1,\"kind\":\"dir\",\"state\":\"notloaded\",\"expanded\":false,\"y\":48.00},",
                "{\"name\":\"読み込み中…\",\"depth\":2,\"kind\":\"loading\",\"state\":\"none\",\"expanded\":false,\"y\":70.00}]}"
            )
        );
    }

    #[test]
    fn tree_field_null_cases() {
        assert_eq!(tree_json_field(None), ",\"tree\":null");
        let t = TreeProbe {
            root: None,
            rows: Vec::new(),
            selected: None,
            focus: false,
            ..tree_probe()
        };
        let s = tree_json_field(Some(&t));
        assert!(s.starts_with(
            ",\"tree\":{\"root\":null,\"focus\":false,\"selected\":null,\"scroll\":0,"
        ));
        assert!(s.ends_with(",\"rows\":[]}"));
    }

    #[test]
    fn quick_open_field_exact_json() {
        assert_eq!(
            quick_open_json_field(Some(&quick_open_probe())),
            concat!(
                ",\"quick_open\":{\"open\":true,\"query_chars\":4,",
                "\"items\":[\"main.rs\",\"MAIN_notes.txt\"],\"total\":2,\"selected\":0,",
                "\"status\":\"count\",\"rect\":[300.00,40.00,400.00,80.00],",
                "\"item_rects\":[[300.00,72.00,400.00,22.00],[300.00,94.00,400.00,22.00]]}"
            )
        );
        assert_eq!(quick_open_json_field(None), ",\"quick_open\":null");
    }

    #[test]
    fn terminal_field_null_and_exact_json() {
        assert_eq!(terminal_json_field(None), ",\"terminal\":null");
        let t = TerminalProbe {
            state: "running",
            shell_pid: 42,
            cols: 100,
            rows: 11,
            cursor: (3, 7),
            cursor_visible: true,
            row_hash: vec![1, u64::MAX],
            scrollback: 5,
            exit_code: Some(0),
            panel_visible: true,
            ..TerminalProbe::default()
        };
        let j = terminal_json_field(Some(&t));
        assert!(j.starts_with(
            ",\"terminal\":{\"state\":\"running\",\"shell_pid\":42,\"cols\":100,\"rows\":11,\"cursor\":[3,7],\"cursor_visible\":true,\"row_hash\":[1,18446744073709551615],\"scrollback\":5,"
        ));
        assert!(j.contains("\"exit_code\":0,"));
        assert!(j.contains("\"header_exited\":false,\"panel_visible\":true,"));
        assert!(j.ends_with(
            "\"body\":[0.00,0.00,0.00,0.00],\"cell\":[0.000,0.000],\"focused\":false,\"tabs\":[],\"active_number\":0,\"closing\":0,\"add_rect\":[0.00,0.00,0.00,0.00]}"
        ));
        // 019：タブの要約は末尾に足す（画面の文字・フォルダは含めない）
        let t = TerminalProbe {
            tabs: vec![
                ulide_platform::ui::TermTabProbe {
                    number: 1,
                    state: "exited",
                    shell_pid: 7,
                    rect: (1.0, 2.0, 80.0, 22.0),
                },
                ulide_platform::ui::TermTabProbe {
                    number: 3,
                    state: "running",
                    shell_pid: 9,
                    rect: (81.0, 2.0, 80.0, 22.0),
                },
            ],
            active_number: 3,
            closing: 1,
            add_rect: (170.0, 2.0, 22.0, 22.0),
            ..TerminalProbe::default()
        };
        assert!(terminal_json_field(Some(&t)).ends_with(concat!(
            "\"focused\":false,\"tabs\":[",
            "{\"n\":1,\"state\":\"exited\",\"pid\":7,\"rect\":[1.00,2.00,80.00,22.00]},",
            "{\"n\":3,\"state\":\"running\",\"pid\":9,\"rect\":[81.00,2.00,80.00,22.00]}],",
            "\"active_number\":3,\"closing\":1,\"add_rect\":[170.00,2.00,22.00,22.00]}"
        )));
        let n = terminal_json_field(Some(&TerminalProbe::default()));
        assert!(n.contains("\"exit_code\":null") && n.contains("\"row_hash\":[]"));
    }

    #[test]
    fn unit8_fields_follow_find_and_marks_are_last() {
        let u = Unit8Probe {
            tree: Some(&tree_probe()),
            quick_open: Some(&quick_open_probe()),
            popup: None,
            marks: [123_456_789, 0, 123_456_790, 0, 0],
            ..Unit8Probe::default()
        };
        let j = probe_json_full(&probe(), None, None, Some(&find_probe()), 0, &u);
        let pos = |k: &str| j.find(k).unwrap_or_else(|| panic!("{k} missing"));
        assert!(pos("\"syntax\"") < pos("\"find\""));
        assert!(pos("\"find\"") < pos("\"tree\""));
        assert!(pos("\"tree\"") < pos("\"quick_open\""));
        assert!(pos("\"quick_open\"") < pos("\"popup\""));
        assert!(pos("\"popup\"") < pos("\"marks\""));
        assert!(j.ends_with(
            ",\"marks\":{\"tree\":123456789,\"index\":0,\"cands\":123456790,\"treeop\":0}}"
        ));
        assert_eq!(j.matches("\"marks\"").count(), 1);
        // 単位 #2 の probe_json には足さない
        let base = probe_json(&probe());
        assert!(!base.contains("tree") && !base.contains("marks"));
        // 両方 null でも marks は出る
        let n = probe_json_full(&probe(), None, None, None, 0, &Unit8Probe::default());
        assert!(n.contains(
            ",\"find\":null,\"tree\":null,\"quick_open\":null,\"popup\":null,\"terminal\":null,\"marks\":{"
        ));
    }

    /// 単位 #9（contracts/perf-cli.md §5）：`tree.op`・`editing`・行の `deleting`・`tabs[].missing`・
    /// `tooltip_dir`・`popup`・`dialog_folder`・`dialog_unsaved`・`dialog_reason`・`clipboard_len`・`marks.treeop`。
    #[test]
    fn unit9_probe_fields_exact_json() {
        let mut t = tree_probe();
        t.op = "editing";
        t.editing = Some(NameEditProbe {
            kind: "rename",
            chars: 7,
            sel: (0, 4),
            y: 92.0,
        });
        t.rows[1].state = "deleting";
        let ts = tree_json_field(Some(&t));
        assert!(
            ts.contains(concat!(
                "\"index_len\":0,\"op\":\"editing\",",
                "\"editing\":{\"kind\":\"rename\",\"chars\":7,\"sel\":[0,4],\"y\":92.00},\"rows\":["
            )),
            "{ts}"
        );
        assert!(
            ts.contains("{\"name\":\"src\",\"depth\":1,\"kind\":\"dir\",\"state\":\"deleting\",")
        );

        let popup = PopupProbe {
            owner: "tree",
            items: vec![
                PopupItemProbe {
                    id: 1,
                    enabled: true,
                },
                PopupItemProbe {
                    id: 7,
                    enabled: false,
                },
            ],
        };
        assert_eq!(
            popup_json_field(Some(&popup)),
            ",\"popup\":{\"owner\":\"tree\",\"items\":[{\"id\":1,\"enabled\":true},{\"id\":7,\"enabled\":false}]}"
        );
        assert_eq!(
            popup_json_field(Some(&PopupProbe::default())),
            ",\"popup\":{\"owner\":\"\",\"items\":[]}"
        );

        let d = DocProbe {
            dialog: Some("C-007"),
            dialog_kind: Some("Locked"),
            dialog_folder: Some(true),
            dialog_unsaved: Some(1),
            dialog_reason: Some("Reserved"),
            clipboard_len: Some(23),
            ..doc()
        };
        let mut tabs = tabs_probe();
        tabs.tabs[0].missing = true;
        tabs.tabs[0].tooltip_dir = "source".into();
        let u = Unit8Probe {
            tree: Some(&t),
            quick_open: None,
            popup: Some(&popup),
            marks: [0, 0, 0, 123_456_789, 0],
            ..Unit8Probe::default()
        };
        let j = probe_json_full(&probe(), Some(&d), Some(&tabs), None, 0, &u);
        assert!(j.contains(concat!(
            "\"dialog\":\"C-007\",\"dialog_kind\":\"Locked\",\"notice\":null,",
            "\"dialog_folder\":true,\"dialog_unsaved\":1,\"dialog_reason\":\"Reserved\",",
            "\"clipboard_len\":23,\"load_done_qpc\":null,"
        )));
        assert!(j.contains("],\"missing\":true,\"tooltip_dir\":\"source\",\"conflict\":false,\"confirm_next\":false},{\"id\":2,"));
        assert!(j.contains(
            "\"missing\":false,\"tooltip_dir\":\"\",\"conflict\":false,\"confirm_next\":false}],"
        ));
        assert!(j.contains(",\"quick_open\":null,\"popup\":{\"owner\":\"tree\","));
        assert!(
            j.ends_with(",\"marks\":{\"tree\":0,\"index\":0,\"cands\":0,\"treeop\":123456789}}")
        );
        for k in [
            "\"popup\"",
            "\"dialog_folder\"",
            "\"clipboard_len\"",
            "\"treeop\"",
        ] {
            assert_eq!(j.matches(k).count(), 1, "{k}");
        }
    }

    #[test]
    fn tree_and_quick_open_names_are_escaped_and_carry_no_paths() {
        let nasty = "a\"b\\c\u{1}\n\t\u{202E}txt";
        let mut t = tree_probe();
        t.root = Some(nasty.into());
        t.rows[0].name = nasty.into();
        let mut q = quick_open_probe();
        q.items = vec![nasty.into()];
        let esc = "\"a\\\"b\\\\c\\u0001\\n\\t\u{202E}txt\"";
        let ts = tree_json_field(Some(&t));
        assert!(ts.contains(&format!("\"root\":{esc}")), "{ts}");
        assert!(
            ts.contains(&format!("{{\"name\":{esc},\"depth\":0")),
            "{ts}"
        );
        assert!(quick_open_json_field(Some(&q)).contains(&format!("\"items\":[{esc}]")));
        // 制御文字は生のまま出ない（1 行の JSON）
        assert!(!ts.contains(['\n', '\t', '\u{1}']));
    }

    #[test]
    fn perf_marks_record_the_next_paint_per_kind() {
        let m = PerfMarks::default();
        assert_eq!(m.values(), [0, 0, 0, 0, 0]);
        // 要求が無ければ now() は呼ばれない
        m.on_painted(|| panic!("no pending mark"));
        m.request(PerfMark::TreeListed);
        m.request(PerfMark::Candidates);
        m.on_painted(|| 100);
        assert_eq!(m.values(), [100, 0, 100, 0, 0]);
        // 次の描画では（要求が無いので）変わらない
        m.on_painted(|| panic!("consumed"));
        // 上書き
        m.request(PerfMark::TreeListed);
        m.request(PerfMark::IndexDone);
        m.on_painted(|| 250);
        assert_eq!(m.values(), [250, 250, 100, 0, 0]);
        // 単位 #9：ツリーの操作の印は 4 番目（`marks.treeop`）
        m.request(PerfMark::TreeOp);
        m.on_painted(|| 300);
        assert_eq!(m.values(), [250, 250, 100, 300, 0]);
    }
    #[test]
    fn perf_theme_parses_only_light_or_dark() {
        assert_eq!(parse_perf_theme(Some("dark")), Some(true));
        assert_eq!(parse_perf_theme(Some("light")), Some(false));
        assert_eq!(parse_perf_theme(Some("Dark")), None);
        assert_eq!(parse_perf_theme(Some("")), None);
        assert_eq!(parse_perf_theme(Some("system")), None);
        assert_eq!(parse_perf_theme(None), None);
    }

    #[test]
    fn probe_json_full_without_doc_or_load_time_uses_null() {
        let j = probe_json_full(&probe(), None, None, None, 0, &Unit8Probe::default());
        assert!(j.ends_with(concat!(
            ",\"doc\":null,\"dialog\":null,\"dialog_kind\":null,\"notice\":null,",
            "\"dialog_folder\":null,\"dialog_unsaved\":null,\"dialog_reason\":null,\"clipboard_len\":null,",
            "\"load_done_qpc\":null,",
            "\"syntax\":{\"lang\":\"plain\",\"pending\":false},\"find\":null",
            ",\"tree\":null,\"quick_open\":null,\"popup\":null,\"terminal\":null,",
            "\"marks\":{\"tree\":0,\"index\":0,\"cands\":0,\"treeop\":0}}"
        )));
        assert_eq!(j.matches('{').count(), 4); // 外側と "ime"・"syntax"・"marks"（doc・tabs・find・tree・quick_open は null または無し）
    }

    fn tabs_probe() -> TabsProbe {
        let r = |x, y, w, h| RectDip { x, y, w, h };
        TabsProbe {
            tabs: vec![
                TabProbeItem {
                    conflict: false,
                    confirm_next: false,
                    hash: None,
                    id: 1,
                    name: "a\"b.txt".into(),
                    dirty: true,
                    ro: false,
                    rect: r(0.0, 24.0, 100.5, 32.0),
                    missing: false,
                    tooltip_dir: "src".into(),
                },
                TabProbeItem {
                    conflict: false,
                    confirm_next: false,
                    hash: None,
                    id: 2,
                    name: "無題-2".into(),
                    dirty: false,
                    ro: true,
                    rect: r(100.5, 24.0, 80.0, 32.0),
                    missing: false,
                    tooltip_dir: String::new(),
                },
            ],
            active: Some(2),
            scroll: 12.0,
            max_scroll: 40.5,
            arrows: true,
            view: r(0.0, 24.0, 600.0, 32.0),
            arrow_left: Some(r(600.0, 24.0, 20.0, 32.0)),
            arrow_right: Some(r(620.0, 24.0, 20.0, 32.0)),
            hover: Some((1, true)),
            tooltip: Some(1),
            dialog_target: Some(2),
            exiting: 0,
        }
    }

    #[test]
    fn tabs_fields_are_appended_in_physical_pixels_after_the_doc_fields() {
        let mut p = probe();
        p.dpi = 192; // 2 倍
        let j = probe_json_full(
            &p,
            Some(&doc()),
            Some(&tabs_probe()),
            None,
            0,
            &Unit8Probe::default(),
        );
        assert!(j.contains("\"load_done_qpc\":null,\"tabs\":[{\"id\":1,"));
        assert!(j.ends_with(concat!(
            ",\"tabs\":[",
            "{\"id\":1,\"name\":\"a\\\"b.txt\",\"dirty\":true,\"ro\":false,\"rect\":[0,48,201,64],",
            "\"missing\":false,\"tooltip_dir\":\"src\",\"conflict\":false,\"confirm_next\":false},",
            "{\"id\":2,\"name\":\"無題-2\",\"dirty\":false,\"ro\":true,\"rect\":[201,48,160,64],",
            "\"missing\":false,\"tooltip_dir\":\"\",\"conflict\":false,\"confirm_next\":false}],",
            "\"active\":2,",
            "\"tabbar\":{\"scroll\":12.0,\"max_scroll\":40.5,\"arrows\":true,\"view\":[0,48,1200,64],",
            "\"arrow_left\":[1200,48,40,64],\"arrow_right\":[1240,48,40,64]},",
            "\"hover\":{\"id\":1,\"close\":true},\"tooltip\":1,\"dialog_target\":2,\"exiting\":0,",
            "\"syntax\":{\"lang\":\"plain\",\"pending\":false},\"find\":null",
            ",\"tree\":null,\"quick_open\":null,\"popup\":null,\"terminal\":null,",
            "\"marks\":{\"tree\":0,\"index\":0,\"cands\":0,\"treeop\":0}}"
        )));
        assert_eq!(j.matches("\"tabs\"").count(), 1);
    }

    #[test]
    fn empty_tabs_have_null_doc_and_empty_array() {
        let t = TabsProbe {
            tabs: Vec::new(),
            active: None,
            scroll: 0.0,
            max_scroll: 0.0,
            arrows: false,
            view: RectDip {
                x: 0.0,
                y: 24.0,
                w: 800.0,
                h: 32.0,
            },
            arrow_left: None,
            arrow_right: None,
            hover: None,
            tooltip: None,
            dialog_target: None,
            exiting: 0,
        };
        let p = EditorProbe { dpi: 96, ..probe() };
        let j = probe_json_full(&p, None, Some(&t), None, 0, &Unit8Probe::default());
        assert!(j.contains("\"doc\":null"));
        assert!(j.ends_with(concat!(
            ",\"tabs\":[],\"active\":null,",
            "\"tabbar\":{\"scroll\":0.0,\"max_scroll\":0.0,\"arrows\":false,\"view\":[0,24,800,32],",
            "\"arrow_left\":null,\"arrow_right\":null},",
            "\"hover\":null,\"tooltip\":null,\"dialog_target\":null,\"exiting\":0,",
            "\"syntax\":{\"lang\":\"plain\",\"pending\":false},\"find\":null",
            ",\"tree\":null,\"quick_open\":null,\"popup\":null,\"terminal\":null,",
            "\"marks\":{\"tree\":0,\"index\":0,\"cands\":0,\"treeop\":0}}"
        )));
    }

    #[test]
    fn json_strings_are_escaped() {
        assert_eq!(json_str("plain"), "\"plain\"");
        assert_eq!(json_str("q\"b\\"), "\"q\\\"b\\\\\"");
        assert_eq!(json_str("a\nb\tc\r"), "\"a\\nb\\tc\\r\"");
        assert_eq!(json_str("\u{1}"), "\"\\u0001\"");
        assert_eq!(json_str("日本語😀"), "\"日本語😀\"");
        assert_eq!(json_opt(None), "null");
        assert_eq!(json_opt(Some("I-006")), "\"I-006\"");
    }

    #[test]
    fn recovery_and_errlog_fields_use_the_data_model_names_only_when_present() {
        let none = probe_json_full(&probe(), None, None, None, 0, &Unit8Probe::default());
        assert!(
            !none.contains("recovery") && !none.contains("errlog"),
            "{none}"
        );
        let u = Unit8Probe {
            recovery: Some(RecoveryProbe {
                enabled: true,
                dir: true,
                entries: 2,
                armed: true,
                timer_fires: 7,
                writes: 3,
                removes: 1,
                failures: 0,
                pending: 1,
                in_flight: 0,
                ui_us_last: 12,
                worker_ms_last: 1.5,
                key_to_done_ms_last: f32::NAN,
                candidates: 4,
                scan_done: true,
            }),
            errlog: Some(ErrlogProbe {
                thread: true,
                records: 9,
                written: 8,
                dropped: 1,
                suppressed: 2,
                record_us_max: 30,
                record_us_p95: 20,
                write_ms_max: 0.25,
                write_ms_last: 0.5,
            }),
            ..Unit8Probe::default()
        };
        let j = probe_json_full(&probe(), None, None, None, 0, &u);
        assert!(j.contains("\"recovery\":{\"enabled\":true,\"dir\":true,\"entries\":2,\"armed\":true,\"timer_fires\":7,\"writes\":3,\"removes\":1,\"failures\":0,\"pending\":1,\"in_flight\":0,\"ui_us_last\":12,\"worker_ms_last\":1.5,\"key_to_done_ms_last\":null,\"candidates\":4,\"scan_done\":true}"), "{j}");
        assert!(j.contains("\"errlog\":{\"thread\":true,\"records\":9,\"written\":8,\"dropped\":1,\"suppressed\":2,\"record_us_max\":30,\"record_us_p95\":20,\"write_ms_max\":0.25,\"write_ms_last\":0.5}"), "{j}");
    }

    #[test]
    fn git_field_is_omitted_when_none_and_emits_all_46_escaped_fields_when_some() {
        let none = probe_json_full(&probe(), None, None, None, 0, &Unit8Probe::default());
        assert!(!none.contains("\"git\""), "{none}");

        let g = ulide_platform::ui::GitProbe {
            enabled: true,
            active: true,
            branch: "feat/\"日本語\"\\ブランチ".into(),
            detached: false,
            initial: true,
            operation: "merge",
            dirty_count: 3,
            ahead: 1,
            behind: 2,
            status_text: "feat/\"日本語\" *3 ↑1 ↓2\t".into(),
            tree_marked: 4,
            hunks: 5,
            hunk_added: 2,
            hunk_modified: 2,
            hunk_deleted: 1,
            refreshes: 10,
            diff_runs: 11,
            runner_calls: 12,
            active_is_diff: true,
            diff_hunk_count: 6,
            diff_truncated: true,
            active_conflict_count: 2,
            discard_completed_count: 7,
            sidebar_sc: true,
            sc_focused: true,
            sc_input_focused: false,
            staged_count: 2,
            unstaged_count: 3,
            conflict_count: 1,
            commit_chars: 14,
            commits_completed: 4,
            stage_ops_completed: 9,
            branch_switches_completed: 2,
            branch_picker_open: true,
            branch_picker_count: 5,
            branch_picker_can_create: true,
            branch_picker_invalid: false,
            status_git_rect: (12.5, 576.0, 120.25, 24.0),
            remote_ops_completed: 3,
            remote_busy: true,
            stash_ops_completed: 4,
            stash_picker_open: true,
            stash_picker_count: 2,
            stash_picker_can_save: true,
            history_opens_completed: 6,
            active_git_view: "commit_diff",
        };
        let u = Unit8Probe {
            git: Some(&g),
            ..Unit8Probe::default()
        };
        let j = probe_json_full(&probe(), None, None, None, 0, &u);
        let expected = concat!(
            ",\"git\":{\"enabled\":true,\"active\":true,",
            "\"branch\":\"feat/\\\"日本語\\\"\\\\ブランチ\",",
            "\"detached\":false,\"initial\":true,\"operation\":\"merge\",",
            "\"dirty_count\":3,\"ahead\":1,\"behind\":2,",
            "\"status_text\":\"feat/\\\"日本語\\\" *3 ↑1 ↓2\\t\",",
            "\"tree_marked\":4,\"hunks\":5,\"hunk_added\":2,\"hunk_modified\":2,\"hunk_deleted\":1,",
            "\"refreshes\":10,\"diff_runs\":11,\"runner_calls\":12,",
            "\"active_is_diff\":true,\"diff_hunk_count\":6,\"diff_truncated\":true,",
            "\"active_conflict_count\":2,\"discard_completed_count\":7,",
            "\"sidebar_sc\":true,\"sc_focused\":true,\"sc_input_focused\":false,",
            "\"staged_count\":2,\"unstaged_count\":3,\"conflict_count\":1,",
            "\"commit_chars\":14,\"commits_completed\":4,\"stage_ops_completed\":9,",
            "\"branch_switches_completed\":2,\"branch_picker_open\":true,",
            "\"branch_picker_count\":5,\"branch_picker_can_create\":true,",
            "\"branch_picker_invalid\":false,\"status_git_rect\":[12.50,576.00,120.25,24.00],",
            "\"remote_ops_completed\":3,\"remote_busy\":true,\"stash_ops_completed\":4,",
            "\"stash_picker_open\":true,\"stash_picker_count\":2,\"stash_picker_can_save\":true,",
            "\"history_opens_completed\":6,\"active_git_view\":\"commit_diff\"}"
        );
        assert_eq!(git_json_field(&g), expected);
        assert!(j.contains(expected), "{j}");
        assert!(j.ends_with(&format!(
            "{expected},\"marks\":{{\"tree\":0,\"index\":0,\"cands\":0,\"treeop\":0}}}}"
        )));
        assert!(!j.contains(['\n', '\t']));

        // 空の active_git_view は JSON 出力時に "none" へ正規化される
        let empty_view = ulide_platform::ui::GitProbe {
            active_git_view: "",
            ..ulide_platform::ui::GitProbe::default()
        };
        assert!(git_json_field(&empty_view).ends_with("\"active_git_view\":\"none\"}"));
    }

    #[test]
    fn opened_event_name_appends_suffix_with_nul() {
        let w = opened_event_name(std::ffi::OsStr::new("X1"));
        assert_eq!(String::from_utf16(&w[..w.len() - 1]).unwrap(), "X1.opened");
        assert_eq!(*w.last().unwrap(), 0);
    }

    #[test]
    fn probe_message_number_is_app_plus_0x50() {
        assert_eq!(WM_PROBE, 0x8050);
        assert_eq!(WM_SIM_DPI, 0x8051);
        assert_eq!(WM_IME_OPEN, 0x8052);
        assert_eq!(WM_FORCE_WATCH_OVERFLOW, 0x8053);
        assert_eq!(WM_PERF_FAULT, 0x8054);
        assert_eq!(WM_PERF_TERM, 0x8055);
        let pack = |l: i16, t: i16, r: i16, b: i16| {
            (l as u16 as u64
                | (t as u16 as u64) << 16
                | (r as u16 as u64) << 32
                | (b as u16 as u64) << 48) as isize
        };
        let (d, rc) = sim_dpi_args(true, 144, pack(-100, 20, 1200, 900)).unwrap();
        assert_eq!(
            (d, rc.left, rc.top, rc.right, rc.bottom),
            (144, -100, 20, 1200, 900)
        );
        assert!(sim_dpi_args(false, 144, pack(0, 0, 10, 10)).is_none());
        assert!(sim_dpi_args(true, 50, pack(0, 0, 10, 10)).is_none());
        assert!(sim_dpi_args(true, 144, pack(10, 0, 10, 10)).is_none());
    }

    fn log() -> InputLog {
        InputLog {
            pending: Vec::new(),
            samples: Vec::new(),
            ime_pending: Vec::new(),
            ime_samples: Vec::new(),
            path: OsString::new(),
        }
    }

    #[test]
    fn pending_inputs_share_one_done_time() {
        let mut l = log();
        l.record_key(10);
        l.record_key(20);
        l.pair_pending(35);
        l.record_key(40);
        l.pair_pending(50);
        assert_eq!(l.samples, vec![(10, 35), (20, 35), (40, 50)]);
        assert!(l.pending.is_empty());
    }

    #[test]
    fn input_log_is_capped() {
        let mut l = log();
        for i in 0..(INPUT_LOG_CAP as i64 + 10) {
            l.record_key(i);
        }
        assert_eq!(l.pending.len(), INPUT_LOG_CAP);
        l.pair_pending(1);
        assert_eq!(l.samples.len(), INPUT_LOG_CAP);
        l.record_key(5);
        l.pair_pending(6);
        assert_eq!(l.samples.len(), INPUT_LOG_CAP); // 上限を超えない
        assert!(l.pending.is_empty());
    }

    #[test]
    fn input_log_json_format() {
        let mut l = log();
        assert_eq!(
            l.to_json(10_000_000),
            "{\"qpc_freq\":10000000,\"samples\":[]}\n"
        );
        l.record_key(100);
        l.pair_pending(250);
        assert_eq!(
            l.to_json(10_000_000),
            "{\"qpc_freq\":10000000,\"samples\":[[100,250]]}\n"
        );
    }

    #[test]
    fn ime_composition_pairs_with_the_next_paint_as_kind_1() {
        let mut l = log();
        l.record_key(10);
        l.record_ime(20);
        l.record_ime(30);
        l.pair_pending(50);
        assert_eq!(l.samples, vec![(10, 50)]);
        assert_eq!(l.ime_samples, vec![(20, 50), (30, 50)]);
        assert!(l.ime_pending.is_empty());
        // kind = 1 は "samples" の前。単位 #2 の読み取り（"samples":[ から末尾）は kind = 1 を含まない
        assert_eq!(
            l.to_json(10_000_000),
            "{\"qpc_freq\":10000000,\"ime_samples\":[[20,50],[30,50]],\"samples\":[[10,50]]}
"
        );
    }

    #[test]
    fn ime_log_is_capped() {
        let mut l = log();
        for i in 0..(INPUT_LOG_CAP as i64 + 5) {
            l.record_ime(i);
        }
        assert_eq!(l.ime_pending.len(), INPUT_LOG_CAP);
        l.pair_pending(1);
        assert_eq!(l.ime_samples.len(), INPUT_LOG_CAP);
    }

    #[test]
    fn ime_open_message_has_its_own_number() {
        assert_eq!(WM_IME_OPEN, 0x8052);
        assert_ne!(WM_IME_OPEN, WM_SIM_DPI);
        assert_ne!(WM_IME_OPEN, WM_PROBE);
        assert_eq!(ime_open_arg(true, 1), Some(true));
        assert_eq!(ime_open_arg(true, 0), Some(false));
        assert_eq!(ime_open_arg(true, 2), None);
        assert_eq!(ime_open_arg(false, 1), None); // 測定時でない
    }

    fn prof(path: &str) -> PaintProf {
        PaintProf::from_values(Some("r".into()), Some(path.into())).unwrap()
    }

    // DP01：両方の環境変数があるときだけ作る
    #[test]
    fn dp01_from_values() {
        let some = || Some(OsString::from("x"));
        let cases = [
            (None, None, false),
            (some(), None, false),
            (None, some(), false),
            (some(), some(), true),
        ];
        for (ready, path, want) in cases {
            assert_eq!(PaintProf::from_values(ready, path).is_some(), want);
        }
    }

    // DP02：上限を超えた分は dropped に数える
    #[test]
    fn dp02_cap_and_dropped() {
        let mut p = prof("x");
        for _ in 0..(PAINT_LOG_CAP + 7) {
            p.record(PaintRecord::default());
        }
        assert_eq!(p.records.len(), PAINT_LOG_CAP);
        assert_eq!(p.dropped, 7);
        let s = p.to_jsonl();
        assert!(s.ends_with("{\"dropped\":7}\n"));
        assert_eq!(s.lines().count(), PAINT_LOG_CAP + 1);
        assert!(prof("x").to_jsonl() == "{\"dropped\":0}\n");
    }

    // DP03：JSON のキー順・数値のみ
    #[test]
    fn dp03_record_json() {
        let d = PaintRecord::default().to_json();
        assert_eq!(
            d,
            "{\"t0\":0,\"t1\":0,\"key\":0,\"key_us\":0,\"bands\":0,\"shaped\":0,\"fill_n\":0,\
\"fill_us\":0,\"layout_n\":0,\"layout_us\":0,\"effects_n\":0,\"effects_us\":0,\"effects_set\":0,\
\"draw_n\":0,\"draw_us\":0,\"xlate_n\":0,\"xlate_us\":0,\"xlate_skip\":0,\"glyph_n\":0,\
\"glyph_us\":0,\"blit_n\":0,\"blit_us\":0,\"flush_us\":0,\"prep_us\":0,\"brush_new\":0,\
\"pen_new\":0,\"calib_us\":0.00,\"cyc\":0}"
        );
        let r = PaintRecord {
            t0: 1,
            t1: 2,
            key: 3,
            key_us: 4,
            bands: 5,
            shaped: 6,
            fill_n: 7,
            fill_us: 8,
            layout_n: 9,
            layout_us: 10,
            effects_n: 11,
            effects_us: 12,
            effects_set: 13,
            draw_n: 14,
            draw_us: 15,
            xlate_n: 16,
            xlate_us: 17,
            xlate_skip: 18,
            glyph_n: 19,
            glyph_us: 20,
            blit_n: 21,
            blit_us: 22,
            flush_us: 23,
            prep_us: 24,
            brush_new: 25,
            pen_new: 26,
            calib_us: 21.4,
            cyc: 27,
        };
        let j = r.to_json();
        assert_eq!(
            j,
            "{\"t0\":1,\"t1\":2,\"key\":3,\"key_us\":4,\"bands\":5,\"shaped\":6,\"fill_n\":7,\
\"fill_us\":8,\"layout_n\":9,\"layout_us\":10,\"effects_n\":11,\"effects_us\":12,\"effects_set\":13,\
\"draw_n\":14,\"draw_us\":15,\"xlate_n\":16,\"xlate_us\":17,\"xlate_skip\":18,\"glyph_n\":19,\
\"glyph_us\":20,\"blit_n\":21,\"blit_us\":22,\"flush_us\":23,\"prep_us\":24,\"brush_new\":25,\
\"pen_new\":26,\"calib_us\":21.40,\"cyc\":27}"
        );
        for s in [&d, &j] {
            assert!(!s.contains('\n'));
            // 値に文字列が無い：引用符はキーの前後だけ（28 キー × 2）
            assert_eq!(s.matches('"').count(), 56);
        }
    }

    // DP04：存在しないフォルダへは書かず、作りもしない
    #[test]
    fn dp04_write_never_creates_dirs() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let dir = std::env::temp_dir().join(format!("ulide_dp04_{}_{nanos}", std::process::id()));
        let file = dir.join("x.jsonl");
        prof(file.to_str().unwrap()).write();
        assert!(!dir.exists());
        assert!(!file.exists());
    }

    // DP05：同じ段階を複数回足すと回数と合計が出る
    #[test]
    fn dp05_stage_accumulates() {
        let mut p = prof("x");
        p.freq = 1_000_000; // 1 ティック = 1µs
        p.begin(100, 1.5, 10);
        for t in [5, 7, 11] {
            p.add_ticks(Stage::Fill, t);
        }
        p.add_ticks(Stage::Prep, 9);
        p.add_count(Count::Shaped, 2);
        p.add_count(Count::Bands, 3);
        p.pending_key = 55;
        p.pending_key_ticks = 40;
        p.finish(200, 6, 110);
        let r = &p.records[0];
        assert_eq!((r.fill_n, r.fill_us), (3, 23));
        assert_eq!(r.prep_us, 9);
        assert_eq!((r.shaped, r.bands), (2, 3));
        assert_eq!((r.t0, r.t1, r.flush_us, r.cyc), (100, 200, 6, 100));
        assert_eq!((r.key, r.key_us), (55, 40));
        assert_eq!((p.pending_key, p.pending_key_ticks), (0, 0));
        // 次の描画には持ち越さない
        p.begin(300, 0.0, 0);
        p.finish(310, 0, 0);
        assert_eq!(p.records[1].fill_us, 0);
        assert_eq!(p.records[1].key, 0);
    }

    // DP06：較正ループは決定的
    #[test]
    fn dp06_calib_loop_deterministic() {
        assert_eq!(calib_loop(1000, 7), calib_loop(1000, 7));
        assert_ne!(calib_loop(1000, 7), calib_loop(1000, 8));
    }
}
