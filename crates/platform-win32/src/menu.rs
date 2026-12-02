//! ポップアップメニューの表示（`Window::popup_menu` の後回し処理の実体）。
//!
//! `CreatePopupMenu` ＋ `MF_OWNERDRAW` ＋ `TrackPopupMenuEx(TPM_RETURNCMD)`。`WM_MEASUREITEM`／
//! `WM_DRAWITEM` は window.rs の wndproc から [`measure`]／[`draw`] へ振る（ハンドラーの借用は不要）。
//! メニューを開いている間だけ `WH_MSGFILTER` フックを掛け、←→ を検出したら `EndMenu` して
//! `MoveLeft`／`MoveRight` を返す（research R-08）。メニューが閉じていれば何も動かない。

use std::cell::{Cell, RefCell};

use ulide_platform::ui::{MenuOutcome, MenuStyle, PopupEntry, PopupMenu};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::Controls::{DRAWITEMSTRUCT, MEASUREITEMSTRUCT, ODS_GRAYED, ODS_SELECTED};
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_LEFT, VK_RIGHT};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows_core::{PCWSTR, w};

use crate::text::colorref;

// 寸法（DIP）。00_Screen_Common §3.7 に数値の定めが無いので、メニューバー（高さ 26）より
// 少し低い項目 24・区切り 9 を使う（T040 の指定）。
const ITEM_H_DIP: i32 = 24;
const SEP_H_DIP: i32 = 9;
const PAD_L_DIP: i32 = 16;
const PAD_R_DIP: i32 = 16;
const GAP_DIP: i32 = 32;
const SEP_INSET_DIP: i32 = 8;

/// 1 項目ぶんの、描画に要る値（`&` 付きの表示文字列などを開くときに 1 回だけ作る）。
struct Item {
    separator: bool,
    enabled: bool,
    /// アクセスキー（小文字化済み）
    accel: Option<char>,
    /// `&` を入れた描画用ラベル（UTF-16、終端なし）
    label_draw: Vec<u16>,
    /// `&` を除いた幅の計測用ラベル
    label_plain: Vec<u16>,
    shortcut: Vec<u16>,
}

/// `WM_MEASUREITEM`／`WM_DRAWITEM` が参照する、メニューを開いている間だけの状態。
struct MenuCtx {
    items: Vec<Item>,
    font: HFONT,
    bg: HBRUSH,
    hover: HBRUSH,
    line: HBRUSH,
    fg: u32,
    disabled: u32,
    dpi: u32,
}

thread_local! {
    static CTX: RefCell<Option<MenuCtx>> = const { RefCell::new(None) };
    /// フックが記録した ←(1)／→(2)
    static DIR: Cell<u8> = const { Cell::new(0) };
}

fn px(dip: i32, dpi: u32) -> i32 {
    (dip * dpi as i32 + 48) / 96
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

/// アクセスキーの前に `&` を入れた描画用ラベルと、`&` を除いた計測用ラベル。
/// ラベルの `&` は `&&` にする。「ファイル(&F)」のように括弧内に同じ字があればそこを優先する。
fn make_labels(label: &str, access: Option<char>) -> (Vec<u16>, Vec<u16>) {
    let chars: Vec<char> = label.chars().collect();
    let eq = |a: char, b: char| a.to_lowercase().eq(b.to_lowercase());
    let pos = access.and_then(|c| {
        (1..chars.len().saturating_sub(1))
            .find(|&i| chars[i - 1] == '(' && chars[i + 1] == ')' && eq(chars[i], c))
            .or_else(|| chars.iter().position(|&x| eq(x, c)))
    });
    let mut draw = String::with_capacity(label.len() + 2);
    let mut plain = String::with_capacity(label.len());
    for (i, &ch) in chars.iter().enumerate() {
        if Some(i) == pos {
            draw.push('&');
        }
        if ch == '&' {
            draw.push_str("&&");
        } else {
            draw.push(ch);
        }
        plain.push(ch);
    }
    (wide(&draw), wide(&plain))
}

fn make_font(dpi: u32) -> HFONT {
    // Segoe UI 9 pt（高さ = -MulDiv(9, dpi, 72)）。日本語は GDI のフォントリンクで補われる
    let h = -((9 * dpi as i32 + 36) / 72);
    unsafe {
        CreateFontW(
            h,
            0,
            0,
            0,
            FW_NORMAL.0 as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            0,
            w!("Segoe UI"),
        )
    }
}

fn text_width(hdc: HDC, s: &[u16]) -> i32 {
    if s.is_empty() {
        return 0;
    }
    let mut sz = SIZE::default();
    unsafe {
        let _ = GetTextExtentPoint32W(hdc, s, &mut sz);
    }
    sz.cx
}

// ---------------------------------------------------------------------------
// WM_MEASUREITEM／WM_DRAWITEM

/// `WM_MEASUREITEM`（`ODT_MENU`）。処理したら true。
pub(crate) fn measure(hwnd: HWND, mis: &mut MEASUREITEMSTRUCT) -> bool {
    CTX.with(|c| {
        let Ok(c) = c.try_borrow() else { return false };
        let Some(ctx) = c.as_ref() else { return false };
        let Some(item) = ctx.items.get(mis.itemData) else {
            return false;
        };
        let dpi = ctx.dpi;
        if item.separator {
            mis.itemWidth = 0;
            mis.itemHeight = px(SEP_H_DIP, dpi) as u32;
            return true;
        }
        let hdc = unsafe { GetDC(Some(hwnd)) };
        let old = unsafe { SelectObject(hdc, ctx.font.into()) };
        let lw = text_width(hdc, &item.label_plain);
        let sw = text_width(hdc, &item.shortcut);
        unsafe {
            SelectObject(hdc, old);
            ReleaseDC(Some(hwnd), hdc);
        }
        let gap = if sw > 0 { px(GAP_DIP, dpi) } else { 0 };
        mis.itemWidth = (px(PAD_L_DIP, dpi) + lw + gap + sw + px(PAD_R_DIP, dpi)) as u32;
        mis.itemHeight = px(ITEM_H_DIP, dpi) as u32;
        true
    })
}

/// `WM_DRAWITEM`（`ODT_MENU`）。処理したら true。
pub(crate) fn draw(dis: &DRAWITEMSTRUCT) -> bool {
    CTX.with(|c| {
        let Ok(c) = c.try_borrow() else { return false };
        let Some(ctx) = c.as_ref() else { return false };
        let Some(item) = ctx.items.get(dis.itemData) else {
            return false;
        };
        let hdc = dis.hDC;
        let rc = dis.rcItem;
        let dpi = ctx.dpi;
        unsafe {
            if item.separator {
                FillRect(hdc, &rc, ctx.bg);
                let inset = px(SEP_INSET_DIP, dpi);
                let y = rc.top + (rc.bottom - rc.top) / 2;
                let line = RECT {
                    left: rc.left + inset,
                    top: y,
                    right: rc.right - inset,
                    bottom: y + px(1, dpi).max(1),
                };
                FillRect(hdc, &line, ctx.line);
                return true;
            }
            let hot = item.enabled && (dis.itemState.0 & ODS_SELECTED.0) != 0;
            let grayed = !item.enabled || (dis.itemState.0 & ODS_GRAYED.0) != 0;
            FillRect(hdc, &rc, if hot { ctx.hover } else { ctx.bg });
            let old = SelectObject(hdc, ctx.font.into());
            SetBkMode(hdc, TRANSPARENT);
            SetTextColor(hdc, colorref(if grayed { ctx.disabled } else { ctx.fg }));
            let mut r = RECT {
                left: rc.left + px(PAD_L_DIP, dpi),
                top: rc.top,
                right: rc.right - px(PAD_R_DIP, dpi),
                bottom: rc.bottom,
            };
            let flags = DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOCLIP;
            let mut label = item.label_draw.clone();
            DrawTextW(hdc, &mut label, &mut r, flags);
            if !item.shortcut.is_empty() {
                let mut sc = item.shortcut.clone();
                DrawTextW(
                    hdc,
                    &mut sc,
                    &mut r,
                    DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_NOCLIP | DT_NOPREFIX,
                );
            }
            SelectObject(hdc, old);
        }
        true
    })
}

/// `WM_MENUCHAR`：押された文字に対応する項目の位置（オーナードローの項目は OS がアクセスキーを
/// 解釈しないので自前で探す）。有効な項目だけが対象。
pub(crate) fn find_accel(ch: char) -> Option<usize> {
    let ch = ch.to_lowercase().next()?;
    CTX.with(|c| {
        let c = c.try_borrow().ok()?;
        let ctx = c.as_ref()?;
        ctx.items
            .iter()
            .position(|it| it.enabled && it.accel == Some(ch))
    })
}

// ---------------------------------------------------------------------------
// フック

/// `MSGF_MENU` 中の ←／→ を記録して `EndMenu`。
unsafe extern "system" fn msg_filter(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code == MSGF_MENU as i32 && lp.0 != 0 {
        let msg = unsafe { &*(lp.0 as *const MSG) };
        if msg.message == WM_KEYDOWN {
            let vk = msg.wParam.0 as u16;
            let dir = if vk == VK_LEFT.0 {
                1
            } else if vk == VK_RIGHT.0 {
                2
            } else {
                0
            };
            if dir != 0 {
                DIR.with(|d| d.set(dir));
                unsafe {
                    let _ = EndMenu();
                }
                return LRESULT(1);
            }
        }
    }
    unsafe { CallNextHookEx(None, code, wp, lp) }
}

// ---------------------------------------------------------------------------

fn make_ctx(menu: &PopupMenu, style: &MenuStyle, dpi: u32) -> MenuCtx {
    let items = menu
        .items
        .iter()
        .map(|e| match e {
            PopupEntry::Separator => Item {
                separator: true,
                enabled: false,
                accel: None,
                label_draw: Vec::new(),
                label_plain: Vec::new(),
                shortcut: Vec::new(),
            },
            PopupEntry::Item {
                label,
                access,
                shortcut,
                enabled,
                ..
            } => {
                let (label_draw, label_plain) = make_labels(label, *access);
                Item {
                    separator: false,
                    enabled: *enabled,
                    accel: access.and_then(|c| c.to_lowercase().next()),
                    label_draw,
                    label_plain,
                    shortcut: shortcut.as_deref().map(wide).unwrap_or_default(),
                }
            }
        })
        .collect();
    unsafe {
        MenuCtx {
            items,
            font: make_font(dpi),
            bg: CreateSolidBrush(colorref(style.bg.0)),
            hover: CreateSolidBrush(colorref(style.hover.0)),
            line: CreateSolidBrush(colorref(style.disabled.0)),
            fg: style.fg.0,
            disabled: style.disabled.0,
            dpi,
        }
    }
}

/// メニューを出して結果を返す（モーダル）。`dpi` は 0 なら 96。
pub(crate) fn run_popup(hwnd: HWND, menu: &PopupMenu, style: &MenuStyle, dpi: u32) -> MenuOutcome {
    if menu.items.is_empty() {
        return MenuOutcome::Cancelled;
    }
    let dpi = if dpi == 0 { 96 } else { dpi };
    let Ok(hmenu) = (unsafe { CreatePopupMenu() }) else {
        return MenuOutcome::Cancelled;
    };
    CTX.with(|c| *c.borrow_mut() = Some(make_ctx(menu, style, dpi)));
    DIR.with(|d| d.set(0));

    // コマンド ID は「位置 + 1」（0 は取り消し）。呼び出し側の id は結果で引き直す
    for (i, e) in menu.items.iter().enumerate() {
        let mut flags = MF_OWNERDRAW;
        match e {
            PopupEntry::Separator => flags |= MF_SEPARATOR,
            PopupEntry::Item { enabled: false, .. } => flags |= MF_GRAYED,
            _ => {}
        }
        unsafe {
            // MF_OWNERDRAW では lpNewItem が項目データ（＝配列の添字）になる
            let _ = AppendMenuW(hmenu, flags, i + 1, PCWSTR(i as *const u16));
        }
    }
    let bg = CTX.with(|c| c.borrow().as_ref().map(|x| x.bg));
    if let Some(bg) = bg {
        let mi = MENUINFO {
            cbSize: size_of::<MENUINFO>() as u32,
            fMask: MIM_BACKGROUND,
            hbrBack: bg,
            ..Default::default()
        };
        unsafe {
            let _ = SetMenuInfo(hmenu, &mi);
        }
    }

    let mut pt = POINT {
        x: px(menu.anchor.x.round() as i32, dpi),
        y: px(menu.anchor.y.round() as i32, dpi),
    };
    let cmd;
    unsafe {
        let _ = ClientToScreen(hwnd, &mut pt);
        let hook = SetWindowsHookExW(
            WH_MSGFILTER,
            Some(msg_filter),
            None,
            windows::Win32::System::Threading::GetCurrentThreadId(),
        )
        .ok();
        let _ = SetForegroundWindow(hwnd);
        // メニューを開いたキー（Alt+V 等）から TranslateMessage が作った WM_SYSCHAR／WM_CHAR が
        // 待ち行列に残っていると、メニューのループがアクセスキーとして読んでしまう。捨ててから開く。
        let mut m = MSG::default();
        while PeekMessageW(&mut m, Some(hwnd), WM_SYSCHAR, WM_SYSCHAR, PM_REMOVE).as_bool() {}
        while PeekMessageW(&mut m, Some(hwnd), WM_CHAR, WM_CHAR, PM_REMOVE).as_bool() {}
        cmd = TrackPopupMenuEx(
            hmenu,
            (TPM_RETURNCMD | TPM_LEFTALIGN | TPM_TOPALIGN | TPM_NOANIMATION).0,
            pt.x,
            pt.y,
            hwnd,
            None,
        )
        .0;
        if let Some(h) = hook {
            let _ = UnhookWindowsHookEx(h);
        }
        let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(hmenu);
    }
    if let Some(ctx) = CTX.with(|c| c.borrow_mut().take()) {
        unsafe {
            let _ = DeleteObject(ctx.font.into());
            let _ = DeleteObject(ctx.bg.into());
            let _ = DeleteObject(ctx.hover.into());
            let _ = DeleteObject(ctx.line.into());
        }
    }

    match DIR.with(|d| d.replace(0)) {
        1 => MenuOutcome::MoveLeft,
        2 => MenuOutcome::MoveRight,
        _ => selected(menu, cmd),
    }
}

/// コマンド ID（位置 + 1）→ 呼び出し側の id。
fn selected(menu: &PopupMenu, cmd: i32) -> MenuOutcome {
    match usize::try_from(cmd).ok().and_then(|c| c.checked_sub(1)) {
        Some(i) => match menu.items.get(i) {
            Some(PopupEntry::Item { id, .. }) => MenuOutcome::Selected(*id),
            _ => MenuOutcome::Cancelled,
        },
        None => MenuOutcome::Cancelled,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ulide_platform::ui::{Color, PointDip};

    fn s(v: &[u16]) -> String {
        String::from_utf16_lossy(v)
    }

    #[test]
    fn access_key_goes_inside_parentheses() {
        let (d, p) = make_labels("ファイルツリー(B)", Some('B'));
        assert_eq!(s(&d), "ファイルツリー(&B)");
        assert_eq!(s(&p), "ファイルツリー(B)");
    }

    #[test]
    fn access_key_falls_back_to_first_match_and_escapes_ampersand() {
        let (d, p) = make_labels("Save & Close", Some('c'));
        assert_eq!(s(&d), "Save && &Close");
        assert_eq!(s(&p), "Save & Close");
        let (d, _) = make_labels("Open", None);
        assert_eq!(s(&d), "Open");
    }

    #[test]
    fn command_id_is_position_plus_one() {
        let m = PopupMenu {
            items: vec![
                PopupEntry::Item {
                    id: 0,
                    label: "a".into(),
                    access: None,
                    shortcut: None,
                    enabled: true,
                },
                PopupEntry::Separator,
            ],
            anchor: PointDip { x: 0.0, y: 0.0 },
        };
        assert_eq!(selected(&m, 1), MenuOutcome::Selected(0));
        assert_eq!(selected(&m, 2), MenuOutcome::Cancelled);
        assert_eq!(selected(&m, 0), MenuOutcome::Cancelled);
        let _ = Color(0);
    }

    #[test]
    fn px_rounds_to_nearest() {
        assert_eq!(px(24, 96), 24);
        assert_eq!(px(24, 144), 36);
        assert_eq!(px(9, 120), 11);
    }
}
