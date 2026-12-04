//! M-025：TaskDialog とファイル選択（IF-007、research R-07）。
//!
//! 文言は呼び出し側（ui）が作り、ここは表示と選択結果の返却だけを行う。テーマは適用しない（ASM-102）。
//! COM は最初のダイアログの直前に UI スレッドで 1 回だけ初期化する（I-04）。起動時には呼ばない。
//! 呼び出しは `window.rs` の後回しの処理（ハンドラーの借用を外した後）から 1 件ずつ行う。
//!
//! `ole32`・`shell32`・`comctl32` は `crates/app/build.rs` の `/DELAYLOAD` で、最初の呼び出しまで読み込まない（R-09）。

use std::cell::Cell;
use std::ffi::OsString;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

use ulide_platform::ui::{DialogRequest, DialogResult, PickKind, PickResult, PickSpec};
use ulide_platform::ui::{TaskIcon, TaskSpec};
use ulide_platform::{ErrorKind, PlatformError};
use windows::Win32::Foundation::{ERROR_CANCELLED, HWND};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
};
use windows::Win32::UI::Controls::{
    TASKDIALOG_BUTTON, TASKDIALOG_FLAGS, TASKDIALOGCONFIG, TASKDIALOGCONFIG_0, TD_ERROR_ICON,
    TD_INFORMATION_ICON, TD_WARNING_ICON, TDF_ALLOW_DIALOG_CANCELLATION,
    TDF_POSITION_RELATIVE_TO_WINDOW, TaskDialogIndirect,
};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    FOS_DONTADDTORECENT, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_NOCHANGEDIR, FOS_NOVALIDATE,
    FOS_OVERWRITEPROMPT, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, FileOpenDialog, FileSaveDialog,
    IFileDialog, IShellItem, SHCreateItemFromParsingName, SIGDN_FILESYSPATH,
};
use windows::Win32::UI::WindowsAndMessaging::{
    IDCANCEL, IDNO, IDOK, IDYES, MB_DEFBUTTON2, MB_ICONERROR, MB_ICONINFORMATION, MB_ICONWARNING,
    MB_OK, MB_OKCANCEL, MB_YESNO, MB_YESNOCANCEL, MESSAGEBOX_STYLE, MessageBoxW,
};
use windows_core::PCWSTR;

thread_local! {
    /// このスレッドで `CoInitializeEx` を呼んだか（最初のダイアログの直前に 1 回だけ）。
    static COM_READY: Cell<bool> = const { Cell::new(false) };
}

/// 最初のダイアログの直前に COM を初期化する（STA）。失敗（既に別のモード等）は無視して続ける。
fn ensure_com() {
    if !COM_READY.with(|c| c.replace(true)) {
        let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// 1 件のダイアログを表示して結果を返す（`window.rs` の待ち行列から呼ぶ）。
pub(crate) fn run(owner: HWND, req: &DialogRequest) -> DialogResult {
    match req {
        DialogRequest::Task { spec, .. } => DialogResult::Button(task(owner, spec)),
        DialogRequest::Pick { spec, .. } => match pick(owner, spec) {
            Ok(PickResult::Selected(p)) => DialogResult::Picked(p),
            Ok(PickResult::Cancelled) => DialogResult::Cancelled,
            Err(e) => DialogResult::Failed(e),
        },
        // 設定画面はハンドラーを呼ぶので `window.rs` の `run_deferred` が `settings_dialog::run` へ振り分ける。
        DialogRequest::Settings { .. } => {
            DialogResult::Failed(PlatformError::new(ErrorKind::Internal, 0, None))
        }
    }
}

// ---------------------------------------------------------------------------
// 確認・エラー（M-025 §4.1）

/// 確認・エラーのダイアログを表示し、押されたボタンの ID を返す。Esc・× は `on_cancel` の ID。
/// `TaskDialogIndirect` が失敗したら `MessageBoxW` へ縮退する（M-025 §6）。
pub(crate) fn task(owner: HWND, spec: &TaskSpec) -> u32 {
    ensure_com();
    match task_indirect(owner, spec) {
        Some(id) => map_task_result(spec, id),
        None => {
            crate::debug_out("ULIDE: TaskDialogIndirect failed; falling back to MessageBoxW");
            task_fallback(owner, spec)
        }
    }
}

/// `TaskDialogIndirect` の戻り値（押されたボタン）を呼び出し側の ID へ。`IDCANCEL` は Esc・×
/// （`TDF_ALLOW_DIALOG_CANCELLATION`）と同じ扱いで `on_cancel`。
fn map_task_result(spec: &TaskSpec, id: i32) -> u32 {
    match spec.on_cancel {
        Some(c) if id == IDCANCEL.0 => c,
        _ => id as u32,
    }
}

fn task_indirect(owner: HWND, spec: &TaskSpec) -> Option<i32> {
    // 文字列は呼び出しが終わるまで生かしておく
    let title = wide(&spec.title);
    let main = wide(&spec.main);
    let content = wide(&spec.content);
    let expanded = spec.expanded.as_deref().map(wide);
    let labels: Vec<Vec<u16>> = spec.buttons.iter().map(|(_, s)| wide(s)).collect();
    let buttons: Vec<TASKDIALOG_BUTTON> = spec
        .buttons
        .iter()
        .zip(&labels)
        .map(|((id, _), l)| TASKDIALOG_BUTTON {
            nButtonID: *id as i32,
            pszButtonText: PCWSTR(l.as_ptr()),
        })
        .collect();

    let mut flags = TDF_POSITION_RELATIVE_TO_WINDOW;
    if spec.on_cancel.is_some() {
        flags |= TDF_ALLOW_DIALOG_CANCELLATION;
    }
    let icon = match spec.icon {
        TaskIcon::Info => TD_INFORMATION_ICON,
        TaskIcon::Warning => TD_WARNING_ICON,
        TaskIcon::Error => TD_ERROR_ICON,
    };
    let cfg = TASKDIALOGCONFIG {
        cbSize: size_of::<TASKDIALOGCONFIG>() as u32,
        hwndParent: owner,
        dwFlags: TASKDIALOG_FLAGS(flags.0),
        pszWindowTitle: PCWSTR(title.as_ptr()),
        Anonymous1: TASKDIALOGCONFIG_0 { pszMainIcon: icon },
        pszMainInstruction: PCWSTR(main.as_ptr()),
        pszContent: PCWSTR(content.as_ptr()),
        cButtons: buttons.len() as u32,
        pButtons: if buttons.is_empty() {
            std::ptr::null()
        } else {
            buttons.as_ptr()
        },
        nDefaultButton: spec.default as i32,
        pszExpandedInformation: expanded
            .as_ref()
            .map_or(PCWSTR::null(), |e| PCWSTR(e.as_ptr())),
        ..Default::default()
    };
    let mut pressed = 0i32;
    unsafe { TaskDialogIndirect(&cfg, Some(&mut pressed), None, None) }
        .ok()
        .map(|()| pressed)
}

// ---- MessageBoxW への縮退（M-025 §6、仮置き M-47） ----

/// `MessageBoxW` の種類。呼び出し側のボタンとの対応は `fallback_plan`。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FbKind {
    Ok,
    OkCancel,
    YesNo,
    YesNoCancel,
}

/// 縮退の計画：種類と、(IDOK／IDYES, IDNO, IDCANCEL) に対応する呼び出し側の ID。
/// - `on_cancel` あり：それ以外のボタンが 0 個 → `Ok`、1 個 → `OkCancel`（既定はキャンセル）、
///   2 個 → `YesNoCancel`（はい＝1 番目、いいえ＝2 番目、キャンセル＝`on_cancel`）。
/// - `on_cancel` なし：ボタンが 1 個 → `Ok`、2 個 → `YesNo`、3 個以上 → `YesNoCancel`（キャンセル＝最後）。
fn fallback_plan(spec: &TaskSpec) -> (FbKind, [u32; 3]) {
    let ids: Vec<u32> = spec.buttons.iter().map(|(i, _)| *i).collect();
    let first = ids.first().copied().unwrap_or(spec.default);
    match spec.on_cancel {
        Some(c) => {
            let others: Vec<u32> = ids.iter().copied().filter(|i| *i != c).collect();
            match others.len() {
                0 => (FbKind::Ok, [c, c, c]),
                1 => (FbKind::OkCancel, [others[0], others[0], c]),
                _ => (FbKind::YesNoCancel, [others[0], others[1], c]),
            }
        }
        None => match ids.len() {
            0 | 1 => (FbKind::Ok, [first, first, first]),
            2 => (FbKind::YesNo, [ids[0], ids[1], ids[1]]),
            n => (FbKind::YesNoCancel, [ids[0], ids[1], ids[n - 1]]),
        },
    }
}

fn fallback_style(kind: FbKind, icon: TaskIcon) -> MESSAGEBOX_STYLE {
    let k = match kind {
        FbKind::Ok => MB_OK,
        FbKind::OkCancel => MB_OKCANCEL | MB_DEFBUTTON2,
        FbKind::YesNo => MB_YESNO,
        FbKind::YesNoCancel => MB_YESNOCANCEL,
    };
    let i = match icon {
        TaskIcon::Info => MB_ICONINFORMATION,
        TaskIcon::Warning => MB_ICONWARNING,
        TaskIcon::Error => MB_ICONERROR,
    };
    k | i
}

/// `MessageBoxW` の戻り値 → 呼び出し側の ID。
fn fallback_map(plan: [u32; 3], ret: i32) -> u32 {
    match ret {
        r if r == IDOK.0 || r == IDYES.0 => plan[0],
        r if r == IDNO.0 => plan[1],
        _ => plan[2],
    }
}

/// 主文・補足・詳細を 1 つの本文にする。
fn fallback_text(spec: &TaskSpec) -> String {
    let mut t = spec.main.clone();
    for part in std::iter::once(spec.content.as_str()).chain(spec.expanded.as_deref()) {
        if !part.is_empty() {
            t.push_str("\n\n");
            t.push_str(part);
        }
    }
    t
}

fn task_fallback(owner: HWND, spec: &TaskSpec) -> u32 {
    let (kind, plan) = fallback_plan(spec);
    let text = wide(&fallback_text(spec));
    let title = wide(&spec.title);
    let ret = unsafe {
        MessageBoxW(
            Some(owner),
            PCWSTR(text.as_ptr()),
            PCWSTR(title.as_ptr()),
            fallback_style(kind, spec.icon),
        )
    };
    fallback_map(plan, ret.0)
}

// ---------------------------------------------------------------------------
// ファイル・フォルダ選択（M-025 §4.2、IF-007 §3）

/// 選択ダイアログのオプション：OS の既定（`cur`）に IF-007 §3 を加える。
/// 開く：`FOS_FILEMUSTEXIST | FOS_NOVALIDATE`（読み取り拒否・共有違反は OS のダイアログで止めず、IDE が E-103 で原因を示す：AC-026、A-023）。保存：`FOS_OVERWRITEPROMPT` を外す（上書きの確認は C-005 が行う：S-44）。
fn pick_options(cur: u32, kind: PickKind) -> u32 {
    let mut o = cur | FOS_FORCEFILESYSTEM.0 | FOS_NOCHANGEDIR.0 | FOS_DONTADDTORECENT.0;
    match kind {
        PickKind::OpenFile => o |= FOS_FILEMUSTEXIST.0 | FOS_NOVALIDATE.0,
        PickKind::OpenFolder => o |= FOS_PICKFOLDERS.0 | FOS_PATHMUSTEXIST.0,
        PickKind::SaveFile => o &= !FOS_OVERWRITEPROMPT.0,
    }
    o
}

/// `\\?\C:\x`・`\\?\UNC\s\x` の API 用プレフィックスを外す（シェルの名前解析に渡す前：R-14）。
fn strip_verbatim(p: &Path) -> PathBuf {
    let s = p.as_os_str().to_string_lossy();
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{rest}"))
    } else if let Some(rest) = s.strip_prefix(r"\\?\") {
        PathBuf::from(rest)
    } else {
        p.to_path_buf()
    }
}

fn internal_hr(code: i32) -> PlatformError {
    PlatformError::new(ErrorKind::Internal, code as u32, None)
}

/// ファイル・フォルダ選択を表示する。取り消しは `Cancelled`、その他の失敗は `Internal`（E-901）。
pub(crate) fn pick(owner: HWND, spec: &PickSpec) -> Result<PickResult, PlatformError> {
    ensure_com();
    unsafe { pick_impl(owner, spec) }.map_err(|e| internal_hr(e.code().0))
}

unsafe fn pick_impl(owner: HWND, spec: &PickSpec) -> windows_core::Result<PickResult> {
    unsafe {
        let dlg: IFileDialog = match spec.kind {
            PickKind::SaveFile => CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER)?,
            PickKind::OpenFile | PickKind::OpenFolder => {
                CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?
            }
        };
        let cur = dlg.GetOptions()?;
        dlg.SetOptions(windows::Win32::UI::Shell::FILEOPENDIALOGOPTIONS(
            pick_options(cur.0, spec.kind),
        ))?;

        let title = wide(&spec.title);
        dlg.SetTitle(PCWSTR(title.as_ptr()))?;

        // 種類の文字列は Show が戻るまで生かしておく
        let names: Vec<(Vec<u16>, Vec<u16>)> =
            spec.types.iter().map(|(n, p)| (wide(n), wide(p))).collect();
        if spec.kind != PickKind::OpenFolder && !names.is_empty() {
            let filters: Vec<COMDLG_FILTERSPEC> = names
                .iter()
                .map(|(n, p)| COMDLG_FILTERSPEC {
                    pszName: PCWSTR(n.as_ptr()),
                    pszSpec: PCWSTR(p.as_ptr()),
                })
                .collect();
            dlg.SetFileTypes(&filters)?;
        }

        // 初期フォルダ：解決できなければ省略（OS の既定）
        if let Some(f) = &spec.initial_folder {
            let w: Vec<u16> = strip_verbatim(f)
                .as_os_str()
                .encode_wide()
                .chain(Some(0))
                .collect();
            if let Ok(item) =
                SHCreateItemFromParsingName::<_, _, IShellItem>(PCWSTR(w.as_ptr()), None)
            {
                let _ = dlg.SetFolder(&item);
            }
        }
        if let Some(n) = &spec.file_name {
            let w = wide(n);
            let _ = dlg.SetFileName(PCWSTR(w.as_ptr()));
        }

        match dlg.Show(Some(owner)) {
            Ok(()) => {}
            Err(e) if e.code() == ERROR_CANCELLED.to_hresult() => return Ok(PickResult::Cancelled),
            Err(e) => return Err(e),
        }
        let item = dlg.GetResult()?;
        let name = item.GetDisplayName(SIGDN_FILESYSPATH)?;
        let path = PathBuf::from(OsString::from_wide(name.as_wide()));
        CoTaskMemFree(Some(name.0 as *const std::ffi::c_void));
        Ok(PickResult::Selected(path))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(buttons: &[(u32, &str)], default: u32, on_cancel: Option<u32>) -> TaskSpec {
        TaskSpec {
            icon: TaskIcon::Warning,
            title: "ULIDE".into(),
            main: "主文".into(),
            content: "補足".into(),
            expanded: None,
            buttons: buttons.iter().map(|(i, s)| (*i, s.to_string())).collect(),
            default,
            on_cancel,
        }
    }

    #[test]
    fn idcancel_maps_to_on_cancel() {
        let s = spec(
            &[(101, "上書きする(&O)"), (102, "キャンセル")],
            102,
            Some(102),
        );
        assert_eq!(map_task_result(&s, IDCANCEL.0), 102);
        assert_eq!(map_task_result(&s, 101), 101);
        // on_cancel が無ければ IDCANCEL もそのまま
        let s = spec(&[(101, "OK")], 101, None);
        assert_eq!(map_task_result(&s, IDCANCEL.0), IDCANCEL.0 as u32);
    }

    #[test]
    fn fallback_overwrite_confirmation_is_ok_cancel_default_cancel() {
        // SCR-009：上書きする／キャンセル（Esc＝キャンセル）
        let s = spec(&[(11, "上書きする(&O)"), (12, "キャンセル")], 12, Some(12));
        let (k, plan) = fallback_plan(&s);
        assert_eq!(k, FbKind::OkCancel);
        let style = fallback_style(k, s.icon);
        assert_eq!(style.0 & 0xF, MB_OKCANCEL.0);
        assert_ne!(style.0 & MB_DEFBUTTON2.0, 0);
        assert_eq!(fallback_map(plan, IDOK.0), 11);
        assert_eq!(fallback_map(plan, IDCANCEL.0), 12);
    }

    #[test]
    fn fallback_three_choices_is_yes_no_cancel() {
        // SCR-008：保存して閉じる／保存せずに閉じる／キャンセル
        let s = spec(&[(1, "保存"), (2, "破棄"), (3, "キャンセル")], 1, Some(3));
        let (k, plan) = fallback_plan(&s);
        assert_eq!(k, FbKind::YesNoCancel);
        assert_eq!(fallback_map(plan, IDYES.0), 1);
        assert_eq!(fallback_map(plan, IDNO.0), 2);
        assert_eq!(fallback_map(plan, IDCANCEL.0), 3);
    }

    #[test]
    fn fallback_single_ok_and_yes_no() {
        // SCR-018：OK のみ（Esc・× も OK）
        let s = spec(&[(1, "OK")], 1, Some(1));
        let (k, plan) = fallback_plan(&s);
        assert_eq!(k, FbKind::Ok);
        assert_eq!(fallback_map(plan, IDOK.0), 1);
        assert_eq!(fallback_map(plan, IDCANCEL.0), 1);
        // SCR-007：復元する／破棄する、キャンセル指定なし
        let s = spec(&[(5, "復元する"), (6, "破棄する")], 5, None);
        let (k, plan) = fallback_plan(&s);
        assert_eq!(k, FbKind::YesNo);
        assert_eq!(fallback_map(plan, IDYES.0), 5);
        assert_eq!(fallback_map(plan, IDNO.0), 6);
    }

    #[test]
    fn fallback_text_joins_non_empty_parts() {
        let mut s = spec(&[(1, "OK")], 1, None);
        s.expanded = Some("詳細".into());
        assert_eq!(fallback_text(&s), "主文\n\n補足\n\n詳細");
        s.content.clear();
        s.expanded = None;
        assert_eq!(fallback_text(&s), "主文");
    }

    #[test]
    fn pick_options_follow_if007() {
        let base = FOS_OVERWRITEPROMPT.0 | 0x100; // OS の既定に FOS_OVERWRITEPROMPT が付いている想定
        let common = FOS_FORCEFILESYSTEM.0 | FOS_NOCHANGEDIR.0 | FOS_DONTADDTORECENT.0;
        let open = pick_options(base, PickKind::OpenFile);
        assert_eq!(open & common, common);
        assert_ne!(open & FOS_FILEMUSTEXIST.0, 0);
        assert_ne!(open & FOS_NOVALIDATE.0, 0);
        assert_eq!(open & 0x100, 0x100); // 既定のオプションは保つ
        let save = pick_options(base, PickKind::SaveFile);
        assert_eq!(save & common, common);
        assert_eq!(save & FOS_OVERWRITEPROMPT.0, 0);
        assert_eq!(save & FOS_FILEMUSTEXIST.0, 0);
        let folder = pick_options(0, PickKind::OpenFolder);
        assert_ne!(folder & FOS_PICKFOLDERS.0, 0);
        assert_eq!(folder & FOS_FILEMUSTEXIST.0, 0);
    }

    #[test]
    fn verbatim_prefix_is_stripped_for_the_shell() {
        assert_eq!(
            strip_verbatim(Path::new(r"\\?\C:\work\a")),
            PathBuf::from(r"C:\work\a")
        );
        assert_eq!(
            strip_verbatim(Path::new(r"\\?\UNC\srv\share\a")),
            PathBuf::from(r"\\srv\share\a")
        );
        assert_eq!(
            strip_verbatim(Path::new(r"C:\work")),
            PathBuf::from(r"C:\work")
        );
    }

    #[test]
    fn hresult_is_kept_as_internal_error() {
        let e = internal_hr(0x8000_4005u32 as i32);
        assert_eq!(e.kind, ErrorKind::Internal);
        assert_eq!(e.code, 0x8000_4005);
    }
}
