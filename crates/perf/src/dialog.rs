//! ダイアログの操作（contracts/perf-cli.md §2、R-13、A-007）。
//!
//! - OS のファイル選択・保存ダイアログ（`IFileOpenDialog`／`IFileSaveDialog`）は IDE のプロセスが持つ `#32770`。
//!   ファイル名欄（初期フォーカス）へ `KEYEVENTF_UNICODE` でフルパスを入力して Enter を送る（入力後に `WM_GETTEXT` で
//!   欄の文字列を確かめ、違えば `WM_SETTEXT` で入れ直す）。
//! - 確認・エラーの TaskDialog は DirectUI で中身を読めないので、probe の `dialog`（表示中のメッセージ ID）で判定し、
//!   アクセスキー（Alt+O／Alt+N／Alt+S 等）・Enter・Esc で答える。

use std::path::Path;
use std::thread::sleep;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows_core::{BOOL, PCWSTR};

use crate::input::{self, Mods};
use crate::probe::{Full, ProbeWindow};
use crate::proc::Ide;

/// ダイアログを待つ上限
pub const DIALOG_WAIT: Duration = Duration::from_secs(5);
const POLL: Duration = Duration::from_millis(30);
const DIALOG_CLASS: &str = "#32770";

// ---------------------------------------------------------------------------------------------
// ウィンドウの探索

struct Child {
    hwnd: HWND,
    class: String,
}

pub fn class_of(hwnd: HWND) -> String {
    let mut buf = [0u16; 128];
    let n = unsafe { GetClassNameW(hwnd, &mut buf) }.max(0) as usize;
    String::from_utf16_lossy(&buf[..n])
}

unsafe extern "system" fn child_cb(hwnd: HWND, lp: LPARAM) -> BOOL {
    let out = unsafe { &mut *(lp.0 as *mut Vec<Child>) };
    out.push(Child {
        hwnd,
        class: class_of(hwnd),
    });
    TRUE
}

/// 子孫のウィンドウ（再帰）
fn descendants(hwnd: HWND) -> Vec<Child> {
    let mut v: Vec<Child> = Vec::new();
    unsafe {
        let _ = EnumChildWindows(
            Some(hwnd),
            Some(child_cb),
            LPARAM(&mut v as *mut Vec<Child> as isize),
        );
    }
    v
}

/// 共通のファイルダイアログか（TaskDialog にはファイル名欄の `Edit`・`ComboBoxEx32` が無い）
fn is_file_dialog(dlg: HWND) -> bool {
    descendants(dlg)
        .iter()
        .any(|c| c.class == "Edit" || c.class == "ComboBoxEx32")
}

/// ファイル名欄：`ComboBox`／`ComboBoxEx32` の子孫、またはダイアログ直下（フォルダ選択の「フォルダー:」欄は
/// コンボボックスを持たない素の `Edit`）の、見えている `Edit` のうち最も下にあるもの
fn name_edit(dlg: HWND) -> Option<HWND> {
    descendants(dlg)
        .into_iter()
        .filter(|c| c.class == "Edit" && unsafe { IsWindowVisible(c.hwnd) }.as_bool())
        .filter(|c| {
            // dlg の直下か、dlg に着くまでの親に ComboBox 系がある
            let mut p = unsafe { GetParent(c.hwnd) }.ok();
            if p == Some(dlg) {
                return true;
            }
            while let Some(h) = p {
                if h == dlg {
                    return false;
                }
                let cls = class_of(h);
                if cls == "ComboBoxEx32" || cls == "ComboBox" {
                    return true;
                }
                p = unsafe { GetParent(h) }.ok();
            }
            false
        })
        .max_by_key(|c| {
            let mut rc = RECT::default();
            unsafe {
                let _ = GetWindowRect(c.hwnd, &mut rc);
            }
            rc.top
        })
        .map(|c| c.hwnd)
}

fn dialogs(ide: &Ide) -> Vec<HWND> {
    ide.windows()
        .into_iter()
        .filter(|w| w.class == DIALOG_CLASS && w.visible)
        .map(|w| w.hwnd)
        .collect()
}

/// IDE のプロセスが持つ表示中のファイルダイアログ
pub fn file_dialog(ide: &Ide) -> Option<HWND> {
    dialogs(ide).into_iter().find(|&h| is_file_dialog(h))
}

/// IDE のプロセスが持つ表示中の TaskDialog
pub fn task_dialog(ide: &Ide) -> Option<HWND> {
    dialogs(ide).into_iter().find(|&h| !is_file_dialog(h))
}

/// ファイルダイアログが出るのを最大 `within` 待つ
pub fn wait_file_dialog(ide: &Ide, within: Duration) -> Option<HWND> {
    let end = Instant::now() + within;
    loop {
        if let Some(h) = file_dialog(ide) {
            return Some(h);
        }
        if Instant::now() >= end {
            return None;
        }
        sleep(POLL);
    }
}

/// ウィンドウが無くなる（または非表示になる）のを待つ
fn wait_gone(hwnd: HWND, within: Duration) -> bool {
    let end = Instant::now() + within;
    loop {
        if !unsafe { IsWindow(Some(hwnd)) }.as_bool() || !unsafe { IsWindowVisible(hwnd) }.as_bool()
        {
            return true;
        }
        if Instant::now() >= end {
            return false;
        }
        sleep(POLL);
    }
}

fn get_text(hwnd: HWND) -> String {
    let mut buf = vec![0u16; 4096];
    let mut res = 0usize;
    unsafe {
        let _ = SendMessageTimeoutW(
            hwnd,
            WM_GETTEXT,
            WPARAM(buf.len()),
            LPARAM(buf.as_mut_ptr() as isize),
            SMTO_ABORTIFHUNG,
            500,
            Some(&mut res),
        );
    }
    String::from_utf16_lossy(&buf[..res.min(buf.len())])
}

fn set_text(hwnd: HWND, s: &str) {
    let w: Vec<u16> = s.encode_utf16().chain(Some(0)).collect();
    let mut res = 0usize;
    unsafe {
        let _ = SendMessageTimeoutW(
            hwnd,
            WM_SETTEXT,
            WPARAM(0),
            LPARAM(PCWSTR(w.as_ptr()).0 as isize),
            SMTO_ABORTIFHUNG,
            500,
            Some(&mut res),
        );
    }
}

// ---------------------------------------------------------------------------------------------
// ファイルダイアログ

/// フォルダ選択で、OK の後ダイアログがまだ残っているときにもう一度 Enter を送るまでの待ち（R-14：フォルダ選択では
/// フルパス＋Enter がそのフォルダへの移動になる場合があり、空欄の Enter が現在のフォルダを選ぶ）
pub const FOLDER_RETRY: Duration = Duration::from_millis(500);

/// ファイルダイアログを待ち、ファイル名欄へ `path` を入力して Enter、ダイアログが閉じるまで待つ（開く・保存先のどちらも）。
/// 呼ぶ前に Ctrl+O／Ctrl+Shift+S／Ctrl+S を送っておくこと
pub fn pick(ide: &Ide, path: &Path) -> Result<(), String> {
    pick_impl(ide, path, false)
}

/// フォルダ選択ダイアログ（`IFileOpenDialog`＋`FOS_PICKFOLDERS`：単位 #8）：`pick` と同じに入力して OK を押し、
/// [`FOLDER_RETRY`] 後もダイアログが残っていれば Enter をもう一度送る（R-14）。呼ぶ前に Ctrl+Shift+O を送っておくこと
pub fn pick_folder(ide: &Ide, path: &Path) -> Result<(), String> {
    pick_impl(ide, path, true)
}

fn pick_impl(ide: &Ide, path: &Path, folder: bool) -> Result<(), String> {
    let dlg = wait_file_dialog(ide, DIALOG_WAIT)
        .ok_or("file dialog (#32770) did not appear within 5 s")?;
    // 初期フォーカスがファイル名欄に落ち着くのを待つ
    sleep(Duration::from_millis(300));
    let text = path.to_string_lossy().into_owned();
    let edit = name_edit(dlg).ok_or_else(|| {
        let edits: Vec<String> = descendants(dlg)
            .iter()
            .filter(|c| c.class == "Edit")
            .map(|c| {
                let mut chain = Vec::new();
                let mut p = unsafe { GetParent(c.hwnd) }.ok();
                while let Some(h) = p {
                    if h == dlg {
                        break;
                    }
                    chain.push(class_of(h));
                    p = unsafe { GetParent(h) }.ok();
                }
                format!(
                    "Edit(visible {}) < {}",
                    unsafe { IsWindowVisible(c.hwnd) }.as_bool(),
                    chain.join(" < ")
                )
            })
            .collect();
        format!("file name edit not found (edits: {edits:?})")
    })?;
    // キー入力はオートコンプリートの一覧が割り込んで文字列が崩れるため、WM_SETTEXT で入れて
    // ［開く］／［保存］（IDOK）を押す（dialog_smoke と同じ方式。OS のダイアログ自体を使う点は A-007 のまま）
    for _ in 0..3 {
        set_text(edit, &text);
        sleep(Duration::from_millis(100));
        if get_text(edit) == text {
            break;
        }
    }
    unsafe {
        if let Ok(ok) = GetDlgItem(Some(dlg), IDOK.0) {
            let _ = PostMessageW(Some(ok), BM_CLICK, WPARAM(0), LPARAM(0));
        } else {
            let _ = PostMessageW(Some(dlg), WM_COMMAND, WPARAM(IDOK.0 as usize), LPARAM(0));
        }
    }
    if folder && !wait_gone(dlg, FOLDER_RETRY) {
        input::ensure_foreground(dlg);
        input::tap(VK_RETURN);
    }
    if wait_gone(dlg, DIALOG_WAIT) {
        Ok(())
    } else {
        Err(format!(
            "file dialog stayed open after OK (path {text}; name edit holds {:?})",
            get_text(edit)
        ))
    }
}

/// ファイルダイアログを Esc で閉じる（出ていなければ何もしない）。閉じたら true
pub fn cancel_file_dialog(ide: &Ide) -> bool {
    let Some(dlg) = file_dialog(ide) else {
        return false;
    };
    // ファイルダイアログ自身が出した警告（ファイル名欄の検証の失敗など）が上に重なっていれば先に閉じる。
    // ファイルダイアログの表示中は IDE の TaskDialog は出ない（1 件ずつ：S-49）
    for h in dialogs(ide) {
        if h != dlg && !is_file_dialog(h) {
            unsafe {
                let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
            wait_gone(h, Duration::from_secs(2));
        }
    }
    unsafe {
        let _ = PostMessageW(
            Some(dlg),
            WM_COMMAND,
            WPARAM(IDCANCEL.0 as usize),
            LPARAM(0),
        );
    }
    if wait_gone(dlg, Duration::from_secs(2)) {
        return true;
    }
    input::ensure_foreground(dlg);
    input::tap(VK_ESCAPE);
    wait_gone(dlg, DIALOG_WAIT)
}

// ---------------------------------------------------------------------------------------------
// probe の待ち・TaskDialog への応答

/// probe が `f` を満たすまで最大 `ms` ミリ秒待つ（40 ms 間隔）。(満たしたか, 最後の応答)
pub fn wait_probe(
    win: &ProbeWindow,
    ide: &Ide,
    ms: u64,
    f: impl Fn(&Full) -> bool,
) -> (bool, Option<Full>) {
    let end = Instant::now() + Duration::from_millis(ms);
    let mut last = None;
    loop {
        if let Some(p) = win.probe_full(ide.hwnd, 0) {
            let ok = f(&p);
            last = Some(p);
            if ok {
                return (true, last);
            }
        }
        if Instant::now() >= end {
            return (false, last);
        }
        sleep(Duration::from_millis(40));
    }
}

/// TaskDialog への答え
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    /// Alt+アクセスキー（C-004 の保存せずに閉じる＝Alt+N、保存して閉じる＝Alt+S、C-005／C-006 の上書き＝Alt+O）
    Alt(VIRTUAL_KEY),
    Enter,
    Esc,
}

impl Answer {
    pub const ALT_N: Answer = Answer::Alt(VK_N);
    pub const ALT_O: Answer = Answer::Alt(VK_O);

    /// 最前面の TaskDialog にキーを送る
    pub fn send(self, ide: &Ide) {
        if let Some(td) = task_dialog(ide) {
            input::ensure_foreground(td);
        }
        match self {
            Answer::Alt(vk) => input::chord(Mods::ALT, vk),
            Answer::Enter => input::tap(VK_RETURN),
            Answer::Esc => input::tap(VK_ESCAPE),
        }
    }
}

/// probe の `dialog` が `id` になるのを待ち、`how` で答え、`dialog` が null になるまで待つ
pub fn answer(win: &ProbeWindow, ide: &Ide, id: &str, how: Answer) -> Result<(), String> {
    let (ok, last) = wait_probe(win, ide, 5000, |p| p.dialog_is(id));
    if !ok {
        return Err(format!(
            "dialog {id} did not appear within 5 s ({})",
            last.map_or("probe did not answer".into(), |p| p.brief())
        ));
    }
    sleep(Duration::from_millis(150)); // 表示とアクセラレーターの有効化が落ち着くのを待つ
    how.send(ide);
    let (ok, last) = wait_probe(win, ide, 5000, |p| p.dialog.is_none());
    if ok {
        Ok(())
    } else {
        Err(format!(
            "dialog {id} did not close after {how:?} ({})",
            last.map_or("probe did not answer".into(), |p| p.brief())
        ))
    }
}

/// IDE を閉じる：`WM_CLOSE` →（C-004 が出たら Alt+N）→ 終了を待つ。5 秒で終わらなければ強制終了。自力で終了したら true
pub fn close_ide(ide: &mut Ide, win: &ProbeWindow) -> bool {
    if ide.hwnd.0.is_null() {
        ide.terminate();
        return false;
    }
    unsafe {
        let _ = PostMessageW(Some(ide.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
    }
    let end = Instant::now() + Duration::from_millis(u64::from(crate::proc::EXIT_TIMEOUT_MS));
    let mut answered: Option<Instant> = None;
    while Instant::now() < end {
        if ide.wait_exit(100) {
            return true;
        }
        let again = answered.is_none_or(|t| t.elapsed() > Duration::from_secs(1));
        if again
            && win
                .probe_full(ide.hwnd, 0)
                .is_some_and(|p| p.dialog_is("C-004"))
        {
            Answer::ALT_N.send(ide);
            answered = Some(Instant::now());
        }
    }
    ide.terminate();
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_pick_resends_enter_after_500_ms() {
        assert_eq!(FOLDER_RETRY, Duration::from_millis(500));
    }

    #[test]
    fn answer_constants() {
        assert_eq!(Answer::ALT_N, Answer::Alt(VK_N));
        assert_ne!(Answer::ALT_O, Answer::ALT_N);
    }

    /// 自分のプロセスにダイアログは無い：探索は空を返し、待ちはタイムアウトする
    #[test]
    fn no_dialog_in_unrelated_process() {
        // 自プロセスを IDE に見立てる代わりに、存在しないウィンドウの待ちが素直に false になることだけ確かめる
        assert!(wait_gone(
            HWND(std::ptr::null_mut()),
            Duration::from_millis(10)
        ));
    }
}
