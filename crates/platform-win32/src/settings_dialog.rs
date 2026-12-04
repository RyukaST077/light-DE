//! 設定画面（SCR-004、M-025 §4.3・§5、contracts/platform-settings.md §4）。
//!
//! `DLGTEMPLATEEX` をメモリ上に組み立て、`DialogBoxIndirectParamW` でモーダルに表示する。
//! 文言は呼び出し側（ui）が作る。テーマは適用しない（ASM-102）。リソースファイルは持たない。
//! ハンドラーへは `run` に渡された `call` を通して届く（ハンドラーの借用は `window.rs` 側で行う）。

use std::cell::{Cell, RefCell};

use ulide_platform::ui::{
    DialogResult, Display, PickKind, PickResult, PickSpec, SettingsControl, SettingsForm,
    SettingsReply, SettingsTexts,
};
use ulide_platform::{ErrorKind, PlatformError};
use windows::Win32::Foundation::{GetLastError, HINSTANCE, HWND, LPARAM, RECT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::InitCommonControlsEx;
use windows::Win32::UI::Controls::{ICC_STANDARD_CLASSES, ICC_UPDOWN_CLASS, INITCOMMONCONTROLSEX};
use windows::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, IsWindowEnabled, SetFocus};
use windows::Win32::UI::WindowsAndMessaging::{
    DLGTEMPLATE, DialogBoxIndirectParamW, EndDialog, GWLP_USERDATA, GetDlgItem, GetWindowLongPtrW,
    GetWindowRect, GetWindowTextLengthW, GetWindowTextW, IDCANCEL, IDOK, SWP_NOSIZE, SWP_NOZORDER,
    SendMessageW, SetWindowLongPtrW, SetWindowPos, SetWindowTextW,
};
use windows_core::PCWSTR;

use crate::dialogs;
use crate::theme::Win32Display;

/// ダイアログからハンドラーへの呼び出し（`window.rs` が `with_handler` で実行する）。
pub(crate) enum Call {
    Apply(SettingsForm),
    Reset,
}

// コントロール ID（contracts §4）
const ID_THEME: u32 = 1001;
const ID_EFONT: u32 = 1002;
const ID_ESIZE: u32 = 1003;
const ID_ESIZE_UD: u32 = 1004;
const ID_EOL: u32 = 1005;
const ID_TFONT: u32 = 1006;
const ID_TSIZE: u32 = 1007;
const ID_TSIZE_UD: u32 = 1008;
const ID_SHELL: u32 = 1009;
const ID_BROWSE: u32 = 1010;
const ID_EXCLUDE: u32 = 1011;
const ID_RESET: u32 = 1012;
const ID_APPLY: u32 = 1013;
const ID_NONE: u32 = 0xFFFF_FFFF;

// ウィンドウ・ダイアログのスタイル
const WS_POPUP: u32 = 0x8000_0000;
const WS_CHILD: u32 = 0x4000_0000;
const WS_VISIBLE: u32 = 0x1000_0000;
const WS_CAPTION: u32 = 0x00C0_0000;
const WS_SYSMENU: u32 = 0x0008_0000;
const WS_TABSTOP: u32 = 0x0001_0000;
const WS_BORDER: u32 = 0x0080_0000;
const WS_VSCROLL: u32 = 0x0020_0000;
const DS_MODALFRAME: u32 = 0x80;
const DS_SETFONT: u32 = 0x40;
const DS_FIXEDSYS: u32 = 0x08;
const DS_SHELLFONT: u32 = DS_SETFONT | DS_FIXEDSYS;
const BS_DEFPUSHBUTTON: u32 = 1;
const BS_GROUPBOX: u32 = 7;
const CBS_DROPDOWNLIST: u32 = 3;
const ES_MULTILINE: u32 = 0x4;
const ES_AUTOVSCROLL: u32 = 0x40;
const ES_AUTOHSCROLL: u32 = 0x80;
const ES_WANTRETURN: u32 = 0x1000;
const ES_NUMBER: u32 = 0x2000;
const UDS_SETBUDDYINT: u32 = 0x2;
const UDS_ALIGNRIGHT: u32 = 0x4;
const UDS_AUTOBUDDY: u32 = 0x10;
const UDS_ARROWKEYS: u32 = 0x20;
const UDS_NOTHOUSANDS: u32 = 0x80;

// メッセージ
const WM_INITDIALOG: u32 = 0x0110;
const WM_COMMAND: u32 = 0x0111;
const EM_SETSEL: u32 = 0x00B1;
const EM_LINEINDEX: u32 = 0x00BB;
const EM_LINELENGTH: u32 = 0x00C1;
const EM_LIMITTEXT: u32 = 0x00C5;
const CB_ADDSTRING: u32 = 0x0143;
const CB_GETCURSEL: u32 = 0x0147;
const CB_GETLBTEXT: u32 = 0x0148;
const CB_GETLBTEXTLEN: u32 = 0x0149;
const CB_INSERTSTRING: u32 = 0x014A;
const CB_SETCURSEL: u32 = 0x014E;
const CB_FINDSTRINGEXACT: u32 = 0x0158;
const UDM_SETRANGE32: u32 = 0x046F;
const EN_CHANGE: u32 = 0x0300;
const CBN_SELCHANGE: u32 = 1;
const BN_CLICKED: u32 = 0;

/// クラス（アトム or 名前）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Class {
    Atom(u16),
    Name(String),
}
const BUTTON: Class = Class::Atom(0x0080);
const EDIT: Class = Class::Atom(0x0081);
const STATIC: Class = Class::Atom(0x0082);
const COMBOBOX: Class = Class::Atom(0x0085);

const UPDOWN_NAME: &str = "msctls_updown32";
const FONT_FACE: &str = "Segoe UI";
const FONT_PT: u16 = 9;
const DLG_W: i16 = 360;
const DLG_H: i16 = 284;

// ---------------------------------------------------------------------------
// テンプレートの組み立て

struct Tpl {
    b: Vec<u8>,
    count: u16,
}

impl Tpl {
    fn u8(&mut self, v: u8) {
        self.b.push(v);
    }
    fn u16(&mut self, v: u16) {
        self.b.extend_from_slice(&v.to_le_bytes());
    }
    fn u32(&mut self, v: u32) {
        self.b.extend_from_slice(&v.to_le_bytes());
    }
    fn i16(&mut self, v: i16) {
        self.b.extend_from_slice(&v.to_le_bytes());
    }
    fn sz(&mut self, s: &str) {
        for u in s.encode_utf16() {
            self.u16(u);
        }
        self.u16(0);
    }
    fn align4(&mut self) {
        while !self.b.len().is_multiple_of(4) {
            self.b.push(0);
        }
    }
    /// `DLGITEMTEMPLATEEX` を 1 件足す（DWORD 境界から）。
    fn item(&mut self, class: Class, id: u32, style: u32, r: (i16, i16, i16, i16), text: &str) {
        self.align4();
        self.u32(0); // helpID
        self.u32(0); // exStyle
        self.u32(style | WS_CHILD | WS_VISIBLE);
        self.i16(r.0);
        self.i16(r.1);
        self.i16(r.2);
        self.i16(r.3);
        self.u32(id);
        match class {
            Class::Atom(a) => {
                self.u16(0xFFFF);
                self.u16(a);
            }
            Class::Name(n) => self.sz(&n),
        }
        self.sz(text);
        self.u16(0); // extraCount
        self.count += 1;
    }
}

/// 設定画面の `DLGTEMPLATEEX` を組み立てる（純関数。表示しない）。
pub(crate) fn build_template(t: &SettingsTexts) -> Vec<u8> {
    let mut p = Tpl {
        b: Vec::with_capacity(2048),
        count: 0,
    };
    // DLGTEMPLATEEX
    p.u16(1); // dlgVer
    p.u16(0xFFFF); // signature
    p.u32(0); // helpID
    p.u32(0); // exStyle
    p.u32(DS_SHELLFONT | DS_MODALFRAME | WS_POPUP | WS_CAPTION | WS_SYSMENU);
    p.u16(0); // cDlgItems（最後に書き戻す）
    p.i16(0);
    p.i16(0);
    p.i16(DLG_W);
    p.i16(DLG_H);
    p.u16(0); // menu
    p.u16(0); // windowClass
    p.sz(&t.title);
    p.u16(FONT_PT);
    p.u16(400); // weight
    p.u8(0); // italic
    p.u8(1); // charset（DEFAULT_CHARSET）
    p.sz(FONT_FACE);

    let tab = WS_TABSTOP;
    let combo = CBS_DROPDOWNLIST | WS_VSCROLL | tab;
    let num = ES_NUMBER | WS_BORDER | tab;
    let ud = UDS_SETBUDDYINT | UDS_ALIGNRIGHT | UDS_AUTOBUDDY | UDS_ARROWKEYS | UDS_NOTHOUSANDS;
    let updown = || Class::Name(UPDOWN_NAME.to_string());
    let lbl = |p: &mut Tpl, x: i16, y: i16, w: i16, s: &str| {
        p.item(STATIC, ID_NONE, 0, (x, y, w, 8), s);
    };

    // 表示
    p.item(BUTTON, ID_NONE, BS_GROUPBOX, (7, 7, 346, 30), &t.group_view);
    lbl(&mut p, 14, 21, 62, &t.label_theme);
    p.item(COMBOBOX, ID_THEME, combo, (80, 19, 120, 60), "");
    // エディタ
    p.item(
        BUTTON,
        ID_NONE,
        BS_GROUPBOX,
        (7, 42, 346, 66),
        &t.group_editor,
    );
    lbl(&mut p, 14, 58, 62, &t.label_editor_font);
    p.item(COMBOBOX, ID_EFONT, combo, (80, 56, 200, 150), "");
    lbl(&mut p, 14, 76, 62, &t.label_editor_size);
    p.item(EDIT, ID_ESIZE, num, (80, 74, 40, 13), "");
    p.item(updown(), ID_ESIZE_UD, ud, (0, 0, 0, 0), "");
    lbl(&mut p, 126, 76, 40, &t.units);
    lbl(&mut p, 14, 94, 62, &t.label_eol);
    p.item(COMBOBOX, ID_EOL, combo, (80, 92, 120, 60), "");
    // ターミナル
    p.item(
        BUTTON,
        ID_NONE,
        BS_GROUPBOX,
        (7, 113, 346, 68),
        &t.group_terminal,
    );
    lbl(&mut p, 14, 129, 62, &t.label_terminal_font);
    p.item(COMBOBOX, ID_TFONT, combo, (80, 127, 200, 150), "");
    lbl(&mut p, 14, 147, 62, &t.label_terminal_size);
    p.item(EDIT, ID_TSIZE, num, (80, 145, 40, 13), "");
    p.item(updown(), ID_TSIZE_UD, ud, (0, 0, 0, 0), "");
    lbl(&mut p, 126, 147, 40, &t.units);
    lbl(&mut p, 14, 165, 62, &t.label_shell);
    p.item(
        EDIT,
        ID_SHELL,
        ES_AUTOHSCROLL | WS_BORDER | tab,
        (80, 163, 200, 13),
        "",
    );
    p.item(BUTTON, ID_BROWSE, tab, (286, 162, 60, 14), &t.browse);
    // ワークスペース
    p.item(
        BUTTON,
        ID_NONE,
        BS_GROUPBOX,
        (7, 186, 346, 70),
        &t.group_workspace,
    );
    lbl(&mut p, 14, 199, 332, &t.label_exclude);
    p.item(
        EDIT,
        ID_EXCLUDE,
        ES_MULTILINE | ES_WANTRETURN | ES_AUTOVSCROLL | WS_VSCROLL | WS_BORDER | tab,
        (14, 210, 332, 40),
        "",
    );
    // ボタン
    p.item(BUTTON, ID_RESET, tab, (7, 263, 80, 14), &t.reset);
    p.item(
        BUTTON,
        IDOK.0 as u32,
        BS_DEFPUSHBUTTON | tab,
        (190, 263, 50, 14),
        &t.ok,
    );
    p.item(
        BUTTON,
        IDCANCEL.0 as u32,
        tab,
        (245, 263, 50, 14),
        &t.cancel,
    );
    p.item(BUTTON, ID_APPLY, tab, (300, 263, 53, 14), &t.apply);

    let n = p.count.to_le_bytes();
    p.b[16] = n[0];
    p.b[17] = n[1];
    p.b
}

// ---------------------------------------------------------------------------
// ダイアログ手続き

struct State<'a> {
    texts: &'a SettingsTexts,
    /// 直近に反映した（または開いた時の）値
    last: RefCell<SettingsForm>,
    /// 値の流し込み中：`EN_CHANGE`・`CBN_SELCHANGE` を無視する
    suppress: Cell<bool>,
    call: &'a dyn Fn(Call) -> Option<SettingsReply>,
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn item(dlg: HWND, id: u32) -> HWND {
    unsafe { GetDlgItem(Some(dlg), id as i32) }.unwrap_or_default()
}

fn send(h: HWND, msg: u32, w: usize, l: isize) -> isize {
    unsafe { SendMessageW(h, msg, Some(WPARAM(w)), Some(LPARAM(l))) }.0
}

fn set_text(h: HWND, s: &str) {
    let w = wide(s);
    let _ = unsafe { SetWindowTextW(h, PCWSTR(w.as_ptr())) };
}

fn get_text(h: HWND) -> String {
    let n = unsafe { GetWindowTextLengthW(h) }.max(0) as usize;
    let mut buf = vec![0u16; n + 1];
    let got = unsafe { GetWindowTextW(h, &mut buf) }.max(0) as usize;
    String::from_utf16_lossy(&buf[..got.min(n)])
}

/// 除外対象は内部では LF、エディットでは CRLF。
fn to_edit_nl(s: &str) -> String {
    s.replace("\r\n", "\n").replace('\n', "\r\n")
}

fn from_edit_nl(s: &str) -> String {
    s.replace("\r\n", "\n")
}

fn combo_text(h: HWND) -> String {
    let i = send(h, CB_GETCURSEL, 0, 0);
    if i < 0 {
        return String::new();
    }
    let n = send(h, CB_GETLBTEXTLEN, i as usize, 0).max(0) as usize;
    let mut buf = vec![0u16; n + 1];
    let got = send(h, CB_GETLBTEXT, i as usize, buf.as_mut_ptr() as isize).max(0) as usize;
    String::from_utf16_lossy(&buf[..got.min(n)])
}

fn combo_add(h: HWND, s: &str) {
    let w = wide(s);
    send(h, CB_ADDSTRING, 0, w.as_ptr() as isize);
}

/// 一覧に無い値は先頭に足して選ぶ。
fn combo_select(h: HWND, s: &str) {
    let w = wide(s);
    let mut i = send(h, CB_FINDSTRINGEXACT, usize::MAX, w.as_ptr() as isize);
    if i < 0 {
        i = send(h, CB_INSERTSTRING, 0, w.as_ptr() as isize).max(0);
    }
    send(h, CB_SETCURSEL, i as usize, 0);
}

fn collect(dlg: HWND) -> SettingsForm {
    SettingsForm {
        theme: send(item(dlg, ID_THEME), CB_GETCURSEL, 0, 0).clamp(0, 2) as u8,
        editor_font: combo_text(item(dlg, ID_EFONT)),
        editor_size: get_text(item(dlg, ID_ESIZE)),
        eol: send(item(dlg, ID_EOL), CB_GETCURSEL, 0, 0).clamp(0, 1) as u8,
        terminal_font: combo_text(item(dlg, ID_TFONT)),
        terminal_size: get_text(item(dlg, ID_TSIZE)),
        shell: get_text(item(dlg, ID_SHELL)),
        exclude: from_edit_nl(&get_text(item(dlg, ID_EXCLUDE))),
    }
}

/// 全コントロールへ値を入れる（通知は無視）。
fn fill(dlg: HWND, st: &State, f: &SettingsForm) {
    st.suppress.set(true);
    send(
        item(dlg, ID_THEME),
        CB_SETCURSEL,
        f.theme.min(2) as usize,
        0,
    );
    send(item(dlg, ID_EOL), CB_SETCURSEL, f.eol.min(1) as usize, 0);
    combo_select(item(dlg, ID_EFONT), &f.editor_font);
    combo_select(item(dlg, ID_TFONT), &f.terminal_font);
    set_text(item(dlg, ID_ESIZE), &f.editor_size);
    set_text(item(dlg, ID_TSIZE), &f.terminal_size);
    set_text(item(dlg, ID_SHELL), &f.shell);
    set_text(item(dlg, ID_EXCLUDE), &to_edit_nl(&f.exclude));
    st.suppress.set(false);
    *st.last.borrow_mut() = SettingsForm {
        exclude: from_edit_nl(&f.exclude),
        ..f.clone()
    };
}

fn set_apply(dlg: HWND, on: bool) {
    let _ = unsafe { EnableWindow(item(dlg, ID_APPLY), on) };
}

fn init(dlg: HWND, st: &State) {
    let t = st.texts;
    for (i, s) in t.theme_items.iter().enumerate() {
        let _ = i;
        combo_add(item(dlg, ID_THEME), s);
    }
    for s in &t.eol_items {
        combo_add(item(dlg, ID_EOL), s);
    }
    {
        // フォント一覧は 1 度だけ作り、流し込んだら捨てる
        let fams = Win32Display.font_families();
        for id in [ID_EFONT, ID_TFONT] {
            let h = item(dlg, id);
            for f in &fams {
                combo_add(h, &f.name);
            }
        }
    }
    for id in [ID_ESIZE, ID_TSIZE, ID_SHELL, ID_EXCLUDE] {
        send(item(dlg, id), EM_LIMITTEXT, 0x7FFE, 0);
    }
    for id in [ID_ESIZE_UD, ID_TSIZE_UD] {
        send(item(dlg, id), UDM_SETRANGE32, 6, 72);
    }
    let f = st.last.borrow().clone();
    fill(dlg, st, &f);
    set_apply(dlg, false);
    center(dlg);
}

/// IDE のウィンドウの中央へ。
fn center(dlg: HWND) {
    unsafe {
        let Ok(owner) = windows::Win32::UI::WindowsAndMessaging::GetParent(dlg) else {
            return;
        };
        let (mut a, mut b) = (RECT::default(), RECT::default());
        if GetWindowRect(owner, &mut a).is_err() || GetWindowRect(dlg, &mut b).is_err() {
            return;
        }
        let x = a.left + ((a.right - a.left) - (b.right - b.left)) / 2;
        let y = a.top + ((a.bottom - a.top) - (b.bottom - b.top)) / 2;
        let _ = SetWindowPos(dlg, None, x, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER);
    }
}

fn control_id(c: SettingsControl) -> u32 {
    match c {
        SettingsControl::Theme => ID_THEME,
        SettingsControl::EditorFont => ID_EFONT,
        SettingsControl::EditorSize => ID_ESIZE,
        SettingsControl::Eol => ID_EOL,
        SettingsControl::TerminalFont => ID_TFONT,
        SettingsControl::TerminalSize => ID_TSIZE,
        SettingsControl::Shell => ID_SHELL,
        SettingsControl::Exclude => ID_EXCLUDE,
    }
}

/// 誤りのコントロールへフォーカスして全選択（除外対象は `line`（1 始まり）の行だけ）。
fn focus_invalid(dlg: HWND, c: SettingsControl, line: Option<u32>) {
    let h = item(dlg, control_id(c));
    unsafe {
        let _ = SetFocus(Some(h));
    }
    if matches!(
        c,
        SettingsControl::Theme
            | SettingsControl::EditorFont
            | SettingsControl::Eol
            | SettingsControl::TerminalFont
    ) {
        return;
    }
    let (mut s, mut e) = (0usize, usize::MAX); // 全選択
    if let (SettingsControl::Exclude, Some(n)) = (c, line) {
        let idx = send(h, EM_LINEINDEX, (n.max(1) - 1) as usize, 0);
        if idx >= 0 {
            let len = send(h, EM_LINELENGTH, idx as usize, 0).max(0) as usize;
            s = idx as usize;
            e = s + len;
        }
    }
    send(h, EM_SETSEL, s, e as isize);
}

fn end(dlg: HWND, id: i32) {
    let _ = unsafe { EndDialog(dlg, id as isize) };
}

/// ［適用］・［OK］。
fn commit(dlg: HWND, st: &State, ok: bool) {
    let form = collect(dlg);
    if ok && !unsafe { IsWindowEnabled(item(dlg, ID_APPLY)) }.as_bool() && form == *st.last.borrow()
    {
        // 変更なし：ハンドラーを呼ばずに閉じる（A-003）
        end(dlg, IDOK.0);
        return;
    }
    let Some(reply) = (st.call)(Call::Apply(form.clone())) else {
        return; // 借用できない（再入）：何もしない
    };
    let done = |dlg: HWND| {
        *st.last.borrow_mut() = form.clone();
        if ok {
            end(dlg, IDOK.0);
        } else {
            set_apply(dlg, false);
        }
    };
    match reply {
        SettingsReply::Applied => done(dlg),
        SettingsReply::Invalid { control, line, msg } => {
            dialogs::task(dlg, &msg);
            focus_invalid(dlg, control, line);
        }
        SettingsReply::SaveFailed { msg } => {
            dialogs::task(dlg, &msg);
            done(dlg);
        }
        SettingsReply::Reset { .. } => {}
    }
}

fn reset(dlg: HWND, st: &State) {
    if let Some(SettingsReply::Reset { form, save_failed }) = (st.call)(Call::Reset) {
        fill(dlg, st, &form);
        set_apply(dlg, false);
        if let Some(msg) = save_failed {
            dialogs::task(dlg, &msg);
        }
    }
}

fn browse(dlg: HWND, st: &State) {
    let spec = PickSpec {
        kind: PickKind::OpenFile,
        title: st.texts.browse_title.clone(),
        initial_folder: None,
        file_name: None,
        types: vec![st.texts.exe_filter.clone()],
    };
    if let Ok(PickResult::Selected(p)) = dialogs::pick(dlg, &spec) {
        set_text(item(dlg, ID_SHELL), &p.display().to_string());
    }
}

unsafe extern "system" fn dlg_proc(dlg: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> isize {
    if msg == WM_INITDIALOG {
        unsafe { SetWindowLongPtrW(dlg, GWLP_USERDATA, lp.0) };
        let st = unsafe { &*(lp.0 as *const State) };
        init(dlg, st);
        return 1;
    }
    let p = unsafe { GetWindowLongPtrW(dlg, GWLP_USERDATA) } as *const State;
    if p.is_null() {
        return 0;
    }
    let st = unsafe { &*p };
    if msg == WM_COMMAND {
        let id = (wp.0 & 0xFFFF) as u32;
        let code = ((wp.0 >> 16) & 0xFFFF) as u32;
        match (id, code) {
            (ID_THEME | ID_EFONT | ID_EOL | ID_TFONT, CBN_SELCHANGE)
            | (ID_ESIZE | ID_TSIZE | ID_SHELL | ID_EXCLUDE, EN_CHANGE) => {
                if !st.suppress.get() {
                    set_apply(dlg, true);
                }
            }
            (ID_BROWSE, BN_CLICKED) => browse(dlg, st),
            (ID_RESET, BN_CLICKED) => reset(dlg, st),
            (ID_APPLY, BN_CLICKED) => commit(dlg, st, false),
            (1, BN_CLICKED) => commit(dlg, st, true), // IDOK
            (2, BN_CLICKED) => end(dlg, IDCANCEL.0),
            _ => return 0,
        }
        return 1;
    }
    0
}

/// 設定画面をモーダルで表示する。`call` はハンドラーを呼ぶ（借用できなければ `None`）。
pub(crate) fn run(
    owner: HWND,
    form: &SettingsForm,
    texts: &SettingsTexts,
    call: &dyn Fn(Call) -> Option<SettingsReply>,
) -> DialogResult {
    unsafe {
        let icc = INITCOMMONCONTROLSEX {
            dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_UPDOWN_CLASS | ICC_STANDARD_CLASSES,
        };
        let _ = InitCommonControlsEx(&icc);
    }
    let bytes = build_template(texts);
    // DWORD 境界を保証するため u32 の領域へ写す
    let mut tpl = vec![0u32; bytes.len().div_ceil(4)];
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), tpl.as_mut_ptr().cast::<u8>(), bytes.len());
    }
    drop(bytes);
    let mut f = form.clone();
    f.exclude = from_edit_nl(&f.exclude);
    let st = State {
        texts,
        last: RefCell::new(f),
        suppress: Cell::new(true),
        call,
    };
    let r = unsafe {
        let hinst = GetModuleHandleW(None)
            .map(|h| HINSTANCE(h.0))
            .unwrap_or_default();
        DialogBoxIndirectParamW(
            Some(hinst),
            tpl.as_ptr().cast::<DLGTEMPLATE>(),
            Some(owner),
            Some(dlg_proc),
            LPARAM(&st as *const State as isize),
        )
    };
    if r <= 0 {
        let code = unsafe { GetLastError() }.0;
        return DialogResult::Failed(PlatformError::new(ErrorKind::Internal, code, None));
    }
    DialogResult::Button(if r == IDOK.0 as isize {
        IDOK.0 as u32
    } else {
        IDCANCEL.0 as u32
    })
}

// ---------------------------------------------------------------------------
// テスト（PW06：テンプレートを読み直して確かめる。ウィンドウは出さない）

#[cfg(test)]
mod tests {
    use super::*;

    struct Parsed {
        title: String,
        font: (u16, String),
        style: u32,
        /// (ID, クラス, 文字列, スタイル, 先頭のオフセット)
        items: Vec<(u32, Class, String, u32, usize)>,
    }

    struct Rd<'a>(&'a [u8], usize);
    impl Rd<'_> {
        fn u8(&mut self) -> u8 {
            self.1 += 1;
            self.0[self.1 - 1]
        }
        fn u16(&mut self) -> u16 {
            self.1 += 2;
            u16::from_le_bytes([self.0[self.1 - 2], self.0[self.1 - 1]])
        }
        fn u32(&mut self) -> u32 {
            let lo = self.u16() as u32;
            lo | (self.u16() as u32) << 16
        }
        fn sz(&mut self) -> String {
            let mut v = Vec::new();
            loop {
                let c = self.u16();
                if c == 0 {
                    break;
                }
                v.push(c);
            }
            String::from_utf16(&v).unwrap()
        }
    }

    fn parse(b: &[u8]) -> Parsed {
        let mut r = Rd(b, 0);
        assert_eq!(r.u16(), 1);
        assert_eq!(r.u16(), 0xFFFF);
        r.u32();
        r.u32();
        let style = r.u32();
        let n = r.u16();
        for _ in 0..4 {
            r.u16();
        }
        assert_eq!(r.u16(), 0);
        assert_eq!(r.u16(), 0);
        let title = r.sz();
        let pt = r.u16();
        r.u16();
        r.u8();
        r.u8();
        let face = r.sz();
        let mut items = Vec::new();
        for _ in 0..n {
            while !r.1.is_multiple_of(4) {
                r.1 += 1;
            }
            let at = r.1;
            r.u32();
            r.u32();
            let st = r.u32();
            for _ in 0..4 {
                r.u16();
            }
            let id = r.u32();
            let first = r.u16();
            let class = if first == 0xFFFF {
                Class::Atom(r.u16())
            } else {
                r.1 -= 2;
                Class::Name(r.sz())
            };
            let text = r.sz();
            assert_eq!(r.u16(), 0);
            items.push((id, class, text, st, at));
        }
        assert_eq!(r.1, b.len(), "余りなし");
        Parsed {
            title,
            font: (pt, face),
            style,
            items,
        }
    }

    fn texts() -> SettingsTexts {
        SettingsTexts {
            title: "設定".into(),
            group_view: "表示".into(),
            group_editor: "エディタ".into(),
            group_terminal: "ターミナル".into(),
            group_workspace: "ワークスペース".into(),
            label_theme: "テーマ(&T)".into(),
            label_editor_font: "フォント(&F)".into(),
            label_editor_size: "サイズ(&S)".into(),
            label_eol: "改行(&L)".into(),
            label_terminal_font: "フォント(&N)".into(),
            label_terminal_size: "サイズ(&Z)".into(),
            label_shell: "シェル(&H)".into(),
            label_exclude: "除外(&X)".into(),
            units: "pt".into(),
            browse: "参照(&B)...".into(),
            reset: "既定に戻す(&D)".into(),
            ok: "OK".into(),
            cancel: "キャンセル".into(),
            apply: "適用(&A)".into(),
            ..Default::default()
        }
    }

    #[test]
    fn pw06_template_layout_and_tab_order() {
        let b = build_template(&texts());
        let p = parse(&b);
        assert_eq!(p.title, "設定");
        assert_eq!(p.font, (9, "Segoe UI".to_string()));
        assert_eq!(p.style & DS_SHELLFONT, DS_SHELLFONT);
        assert_ne!(p.style & DS_MODALFRAME, 0);
        assert_ne!(p.style & WS_POPUP, 0);

        let ids: Vec<u32> = p
            .items
            .iter()
            .map(|i| i.0)
            .filter(|&i| i != ID_NONE)
            .collect();
        assert_eq!(
            ids,
            [
                1001, 1002, 1003, 1004, 1005, 1006, 1007, 1008, 1009, 1010, 1011, 1012, 1, 2, 1013
            ]
        );
        for (id, class, _, style, at) in &p.items {
            assert!(at.is_multiple_of(4), "DWORD 境界 id={id}");
            let want = match *id {
                1001 | 1002 | 1005 | 1006 => COMBOBOX,
                1003 | 1007 | 1009 | 1011 => EDIT,
                1004 | 1008 => Class::Name("msctls_updown32".into()),
                1010 | 1012 | 1013 | 1 | 2 => BUTTON,
                _ => {
                    assert!(*class == STATIC || *class == BUTTON, "ラベル・グループ");
                    continue;
                }
            };
            assert_eq!(*class, want, "id={id}");
            if matches!(*id, 1004 | 1008) {
                assert_ne!(style & UDS_AUTOBUDDY, 0);
            }
        }
        // UPDOWN は直前が自分の EDIT（AUTOBUDDY）
        for (ud, ed) in [(1004, 1003), (1008, 1007)] {
            let i = p.items.iter().position(|x| x.0 == ud).unwrap();
            assert_eq!(p.items[i - 1].0, ed);
        }
        // ラベルは対応するコントロールの直前（アクセスキー）
        let labels = [
            ("テーマ(&T)", 1001),
            ("フォント(&F)", 1002),
            ("サイズ(&S)", 1003),
            ("改行(&L)", 1005),
            ("フォント(&N)", 1006),
            ("サイズ(&Z)", 1007),
            ("シェル(&H)", 1009),
        ];
        for (text, id) in labels {
            let i = p.items.iter().position(|x| x.2 == text).unwrap();
            assert_eq!(p.items[i].1, STATIC);
            assert_eq!(p.items[i + 1].0, id, "{text}");
        }
        let i = p.items.iter().position(|x| x.2 == "除外(&X)").unwrap();
        assert_eq!(p.items[i + 1].0, 1011);
        // グループボックス 4 つ
        let groups = p.items.iter().filter(|x| x.3 & 0xF == BS_GROUPBOX).count();
        assert_eq!(groups, 4);
        // 既定ボタンは OK
        let ok = p.items.iter().find(|x| x.0 == 1).unwrap();
        assert_eq!(ok.3 & 0xF, BS_DEFPUSHBUTTON);
    }
}
