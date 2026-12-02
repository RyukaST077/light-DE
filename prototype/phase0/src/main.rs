//! Phase 0 計測用プロトタイプ（製品コードではない）。
//!
//! Win32 のウィンドウを 1 枚作り、エディタ相当のテキストを 1 画面描画するだけのプログラム。
//! 描画方式を切り替えて、起動時間・メモリ・CPU・exe サイズを比べる（TBD-001、RSK-102）。
//!
//! 引数:
//!   --render d2d-hw | d2d-sw | gdi | dwrite-gdi
//!                                    描画方式（既定 d2d-hw）
//!   --content empty | code | mixed | jp | emoji
//!                                    描画内容（既定 mixed：日本語・絵文字を含む）
//!   --show normal | <フラグ>[+<フラグ>...]
//!                                    ウィンドウの表示方法（既定 normal）。フラグ:
//!                                      prerender    表示前に描画資源を作る（dwrite-gdi は 1 枚目をメモリ DC に描き終える）
//!                                      noactivate   SW_SHOWNA で表示する（アクティブ化の費用を切り分ける診断用）
//!                                      notransition DWMWA_TRANSITIONS_FORCEDISABLED を設定する
//!                                      lateactivate SW_SHOWNA で表示し、最初の 1 枚の後に SetForegroundWindow する
//!   --trace                          ShowWindow 中に処理したメッセージと所要時間を JSON に含める
//!   --report <path>                  最初の表示が終わった時点の計測値を JSON で書き出す
//!   --exit-after-paint               最初の表示が終わったら終了する（起動時間の測定用）
//!   --ime                            IMM32 で日本語 IME の入力を受け付ける（dwrite-gdi のみ。M-023 の試作）。
//!                                    変換中の文字列をキャレット行にインライン描画し、確定した文字列を挿入する。
//!                                    --input-log があれば、IME のイベントと描画完了の時刻も書く
//!   --open <path>                    最初の表示の後にファイルを開く（dwrite-gdi のみ。第 5 回、NFR-007）。
//!                                    ワーカーで読み込み・検証・rope 構築をして、先頭の 1 画面を描く
//!   --open-report <path>             開く操作の各段階の時刻（開始からの ms）を JSON で書き出す
//!   --exit-after-open                開いたファイルを描き終えたら終了する
//!   --term <shell>                   ConPTY でシェル（例 cmd.exe）を起動して画面に出す（dwrite-gdi のみ。第 5 回、NFR-008）
//!   --term-on-message                ターミナルを最初の表示の直後ではなく、WM_APP+4 を受けてから起動する（測定スクリプト用）
//!   --term-report <path>             ターミナルの起動の時刻と画面の内容を JSON で書き出す（出力を描くたびに更新）

#![windows_subsystem = "windows"]

mod open;
mod term;

use std::cell::{Cell, RefCell};
use std::ffi::c_void;

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dwm::{DWMWA_TRANSITIONS_FORCEDISABLED, DwmSetWindowAttribute};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::SystemInformation::GetSystemTimePreciseAsFileTime;
use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::Ime::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows_core::{BOOL, Error, IUnknown, Ref, Result, implement, w};

// ---------------------------------------------------------------------------
// 引数

#[derive(Clone, Copy, PartialEq, Eq)]
enum Render {
    D2dHw,
    D2dSw,
    Gdi,
    DwGdi,
}

impl Render {
    fn name(self) -> &'static str {
        match self {
            Render::D2dHw => "d2d-hw",
            Render::D2dSw => "d2d-sw",
            Render::Gdi => "gdi",
            Render::DwGdi => "dwrite-gdi",
        }
    }
    fn is_d2d(self) -> bool {
        matches!(self, Render::D2dHw | Render::D2dSw)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Content {
    Empty,
    Code,
    Mixed,
    Jp,
    Emoji,
}

impl Content {
    fn name(self) -> &'static str {
        match self {
            Content::Empty => "empty",
            Content::Code => "code",
            Content::Mixed => "mixed",
            Content::Jp => "jp",
            Content::Emoji => "emoji",
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Show {
    prerender: bool,
    noactivate: bool,
    notransition: bool,
    /// SW_SHOWNA で表示し、最初の 1 枚を出した後に SetForegroundWindow でアクティブにする
    lateactivate: bool,
}

impl Show {
    fn parse(s: &str) -> Option<Show> {
        let mut show = Show::default();
        if s == "normal" {
            return Some(show);
        }
        for f in s.split('+') {
            match f {
                "prerender" => show.prerender = true,
                "noactivate" => show.noactivate = true,
                "notransition" => show.notransition = true,
                "lateactivate" => show.lateactivate = true,
                _ => return None,
            }
        }
        Some(show)
    }
    fn label(self) -> String {
        let mut v = Vec::new();
        if self.prerender {
            v.push("prerender");
        }
        if self.noactivate {
            v.push("noactivate");
        }
        if self.notransition {
            v.push("notransition");
        }
        if self.lateactivate {
            v.push("lateactivate");
        }
        if v.is_empty() { "normal".to_string() } else { v.join("+") }
    }
}

struct Opts {
    render: Render,
    content: Content,
    show: Show,
    trace: bool,
    report: Option<String>,
    exit_after_paint: bool,
    /// 表示スケール（%）を擬似的に指定する。描画とウィンドウの大きさだけをこの DPI で行う（dwrite-gdi の高 DPI 確認用）
    scale: Option<u32>,
    /// dwrite-gdi のメモリ DC の大きさ（物理ピクセル）。4K で最大化したときのメモリを再現する
    surface: Option<(u32, u32)>,
    /// dwrite-gdi を帯状に描く（高さ px）。画面 1 枚分のメモリ DC を最初の表示の後に解放する
    band: Option<u32>,
    /// 現在行・選択範囲・検索の一致・キャレット・変換中の下線を描く（不透明色だけで描けるかの確認）
    decor: bool,
    /// キー入力（WM_CHAR）を受け付け、受信と描画完了の QPC 時刻をこのファイルに書く（入力遅延の分解用）
    input_log: Option<String>,
    /// IMM32 で IME の入力を受け付ける
    ime: bool,
    /// 最初の表示の後に開くファイル
    open: Option<String>,
    open_report: Option<String>,
    exit_after_open: bool,
    /// ターミナルで起動するシェル
    term: Option<String>,
    term_on_message: bool,
    term_report: Option<String>,
}

fn parse_args() -> Option<Opts> {
    let mut opts = Opts {
        render: Render::D2dHw,
        content: Content::Mixed,
        show: Show::default(),
        trace: false,
        report: None,
        exit_after_paint: false,
        scale: None,
        surface: None,
        band: None,
        decor: false,
        input_log: None,
        ime: false,
        open: None,
        open_report: None,
        exit_after_open: false,
        term: None,
        term_on_message: false,
        term_report: None,
    };
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--render" => {
                opts.render = match args.next()?.as_str() {
                    "d2d-hw" => Render::D2dHw,
                    "d2d-sw" => Render::D2dSw,
                    "gdi" => Render::Gdi,
                    "dwrite-gdi" => Render::DwGdi,
                    _ => return None,
                }
            }
            "--content" => {
                opts.content = match args.next()?.as_str() {
                    "empty" => Content::Empty,
                    "code" => Content::Code,
                    "mixed" => Content::Mixed,
                    "jp" => Content::Jp,
                    "emoji" => Content::Emoji,
                    _ => return None,
                }
            }
            "--show" => opts.show = Show::parse(&args.next()?)?,
            "--trace" => opts.trace = true,
            "--report" => opts.report = Some(args.next()?),
            "--exit-after-paint" => opts.exit_after_paint = true,
            "--scale" => opts.scale = Some(args.next()?.parse().ok().filter(|v| (100..=400).contains(v))?),
            "--surface" => {
                let v = args.next()?;
                let (w, h) = v.split_once('x')?;
                opts.surface = Some((w.parse().ok()?, h.parse().ok()?));
            }
            "--band" => opts.band = Some(args.next()?.parse().ok().filter(|v| *v >= 16)?),
            "--decor" => opts.decor = true,
            "--input-log" => opts.input_log = Some(args.next()?),
            "--ime" => opts.ime = true,
            "--open" => opts.open = Some(args.next()?),
            "--open-report" => opts.open_report = Some(args.next()?),
            "--exit-after-open" => opts.exit_after_open = true,
            "--term" => opts.term = Some(args.next()?),
            "--term-on-message" => opts.term_on_message = true,
            "--term-report" => opts.term_report = Some(args.next()?),
            _ => return None,
        }
    }
    let dw_only = opts.ime || opts.open.is_some() || opts.term.is_some();
    if dw_only && opts.render != Render::DwGdi {
        return None;
    }
    Some(opts)
}

// ---------------------------------------------------------------------------
// 時刻（すべて FILETIME の 100 ns 単位。プロセス生成時刻と同じ時計で比べる）

fn ft_to_u64(ft: FILETIME) -> u64 {
    ((ft.dwHighDateTime as u64) << 32) | ft.dwLowDateTime as u64
}

fn now_100ns() -> u64 {
    unsafe { ft_to_u64(GetSystemTimePreciseAsFileTime()) }
}

fn process_creation_100ns() -> u64 {
    let (mut c, mut e, mut k, mut u) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    unsafe {
        let _ = GetProcessTimes(GetCurrentProcess(), &mut c, &mut e, &mut k, &mut u);
    }
    ft_to_u64(c)
}

/// 起動の各区間の終了時刻（03_Architecture §6.2 の起動予算の区間に対応）
#[derive(Default)]
struct Marks {
    created: u64,
    main: u64,
    window: u64,
    gfx_init: u64,
    /// レンダーターゲット（d2d）／ビットマップターゲット（dwrite-gdi）を作り終えた時刻
    target: u64,
    /// 1 画面分をメモリ DC に描き終えた時刻（dwrite-gdi のみ）
    rendered: u64,
    shown: u64,
    first_present: u64,
    /// lateactivate のとき、最初の 1 枚の後に SetForegroundWindow から戻った時刻
    activated: u64,
}

impl Marks {
    fn ms(&self, t: u64) -> f64 {
        if t == 0 {
            -1.0
        } else {
            (t.saturating_sub(self.created)) as f64 / 10_000.0
        }
    }
}

// ---------------------------------------------------------------------------
// ShowWindow 中のメッセージ追跡（--trace）

thread_local! {
    /// [メッセージ, 入れ子の深さ, 開始, 終了]（100 ns）。None のときは追跡しない
    static TRACE: RefCell<Option<Vec<[u64; 4]>>> = const { RefCell::new(None) };
    static DEPTH: Cell<u64> = const { Cell::new(0) };
}

// ---------------------------------------------------------------------------
// 描画内容

const CODE: &[&str] = &[
    "use std::collections::HashMap;",
    "use std::io::{self, Read};",
    "",
    "/// Tokenizes a single line and returns the end state.",
    "pub fn lex_line(line: &str, state: LexState) -> (Vec<Token>, LexState) {",
    "    let mut tokens = Vec::with_capacity(16);",
    "    let mut chars = line.char_indices().peekable();",
    "    let mut state = state;",
    "    while let Some((i, c)) = chars.next() {",
    "        match (state, c) {",
    "            (LexState::Normal, '/') if line[i..].starts_with(\"//\") => {",
    "                tokens.push(Token::comment(i, line.len()));",
    "                break;",
    "            }",
    "            (LexState::Normal, '\"') => state = LexState::Str,",
    "            (LexState::Str, '\"') => state = LexState::Normal,",
    "            (_, c) if c.is_ascii_digit() => tokens.push(Token::number(i)),",
    "            _ => {}",
    "        }",
    "    }",
    "    (tokens, state)",
    "}",
    "",
    "fn main() -> io::Result<()> {",
    "    let mut input = String::new();",
    "    io::stdin().read_to_string(&mut input)?;",
    "    let mut counts: HashMap<&str, usize> = HashMap::new();",
    "    for word in input.split_whitespace() {",
    "        *counts.entry(word).or_default() += 1;",
    "    }",
    "    println!(\"{} distinct words\", counts.len());",
    "    Ok(())",
    "}",
    "",
];

/// 第 1 回の計測と同じ（比較のため変えない）
const MIXED_EXTRA: &[&str] = &[
    "    // 日本語のコメント：変換中の文字列はカーソル位置に表示する",
    "    let message = \"保存に失敗しました（ディスクの空き容量を確認してください）\";",
    "    // 絵文字と結合文字: 👍🏽 👨‍👩‍👧 é ｶﾞ 漢字かなカナ",
];

/// 日本語のみ（カラーフォントを使わない）
const JP_EXTRA: &[&str] = &[
    "    // 日本語のコメント：変換中の文字列はカーソル位置に表示する",
    "    let message = \"保存に失敗しました（ディスクの空き容量を確認してください）\";",
    "    // 半角カナと結合文字: e\u{301} ｶﾞ 漢字かなカナ",
];

/// 絵文字のみ（日本語のフォントを使わない）
const EMOJI_EXTRA: &[&str] = &[
    "    // emoji: 👍🏽 👨‍👩‍👧 🎉 ✅ 🚀",
    "    let status = \"✅ done\"; // 👀 ❤️",
    "    // flags & skin tones: 🇯🇵 👋🏻 👩🏾‍💻",
];

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

fn build_lines(content: Content) -> Vec<Vec<u16>> {
    let extras: &[&str] = match content {
        Content::Empty => return vec![wide("   1  ")],
        Content::Code => &[],
        Content::Mixed => MIXED_EXTRA,
        Content::Jp => JP_EXTRA,
        Content::Emoji => EMOJI_EXTRA,
    };
    let mut out = Vec::new();
    let mut n = 1;
    // 画面より少し多い 80 行を用意する（表示範囲外は描画しない）
    'outer: loop {
        for (i, l) in CODE.iter().enumerate() {
            let text = format!("{n:>4}  {l}");
            out.push(wide(&text));
            n += 1;
            if !extras.is_empty() && i % 11 == 10 {
                let extra = extras[(n / 11) % extras.len()];
                out.push(wide(&format!("{n:>4}  {extra}")));
                n += 1;
            }
            if out.len() >= 80 {
                break 'outer;
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------
// アプリケーション状態

const FONT_DIP: f32 = 14.0;
const LINE_DIP: f32 = 20.0;
const MARGIN_DIP: f32 = 8.0;
const BG: u32 = 0x1E1E1E;
const FG: u32 = 0xD4D4D4;
const CUR_LINE_BG: u32 = 0x2A2D2E;
const SELECTION_BG: u32 = 0x264F78;
const MATCH_BG: u32 = 0x623315;
/// キー入力を入れる行（0 始まり）。`pub fn lex_line(...)` の行
const CARET_LINE: usize = 4;
/// 行番号の部分（"   5  "）は消さない
const LINE_PREFIX: usize = 6;

struct D2d {
    factory: ID2D1Factory,
    format: IDWriteTextFormat,
    target: Option<ID2D1HwndRenderTarget>,
    brush: Option<ID2D1SolidColorBrush>,
}

struct GdiRes {
    font: HFONT,
    font_dpi: u32,
    bg: HBRUSH,
}

/// DirectWrite で整形し、GDI のメモリ DC（IDWriteBitmapRenderTarget）に描いて BitBlt する方式
struct DwGdi {
    factory: IDWriteFactory2,
    format: IDWriteTextFormat,
    bg: HBRUSH,
    /// --decor 用（すべて不透明色）
    cur_line: HBRUSH,
    selection: HBRUSH,
    find_match: HBRUSH,
    fg: HBRUSH,
    target: Option<IDWriteBitmapRenderTarget>,
    renderer: Option<IDWriteTextRenderer>,
    size: (u32, u32),
    /// メモリ DC が画面 1 枚分の内容を保持しているか（帯状の描画では最初の表示の後に false）
    full_frame: bool,
    /// メモリ DC の内容が古い（次の WM_PAINT で全体を描き直す）
    dirty: bool,
    /// 描き直す行（キー入力）
    dirty_lines: Vec<usize>,
    /// 最後に描いたときのクライアント領域の大きさ（WM_SIZE で変わったときだけ描き直す）
    client: (u32, u32),
}

struct App {
    opts: Opts,
    marks: Marks,
    lines: Vec<Vec<u16>>,
    d2d: Option<D2d>,
    gdi: Option<GdiRes>,
    dwgdi: Option<DwGdi>,
    show_trace: Vec<[u64; 4]>,
    /// キー入力の [WM_CHAR 受信, 描画完了] の QPC
    input_times: Vec<[i64; 2]>,
    pending_input: Vec<i64>,
    /// lateactivate で SetForegroundWindow が成功したか
    activated: bool,
    painted: bool,
    error: Option<String>,
    ime: Ime,
    open: OpenState,
    term: TermState,
}

/// --open（第 5 回）。時刻はすべて QPC
#[derive(Default)]
struct OpenState {
    /// 開く操作を始めた時刻
    t0: i64,
    /// UI スレッドが読み込み結果を受け取った時刻
    received: i64,
    /// 開いたファイルを描き終えた（編集可能になった）時刻
    editable: i64,
    awaiting_paint: bool,
    loaded: Option<open::Loaded>,
    error: Option<String>,
}

/// --term（第 5 回）。時刻はすべて QPC
#[derive(Default)]
struct TermState {
    t0: i64,
    spawned: i64,
    /// 最初の出力を描き終えた時刻
    first_paint: i64,
    awaiting_paint: bool,
    term: Option<term::Terminal>,
    error: Option<String>,
}

/// IME の状態（M-023 の ImeState の試作）
#[derive(Default)]
struct Ime {
    /// 変換中の文字列（UTF-16）と、文字ごとの属性（GCS_COMPATTR）、変換中のカーソル位置
    comp: Vec<u16>,
    attr: Vec<u8>,
    cursor: usize,
    /// [WM_IME_COMPOSITION 受信, 転送完了] の QPC
    times: Vec<[i64; 2]>,
    pending: Vec<i64>,
    /// 測定ツール向けのイベント（JSON の断片）
    events: Vec<String>,
}

/// IME 変換中の表示（キャレット行に足す文字列、属性、カーソル位置）
type CompView<'a> = (&'a [u16], &'a [u8], usize);

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    static IME_ON: Cell<bool> = const { Cell::new(false) };
}

/// ウィンドウプロシージャの再入（SetWindowPos → WM_SIZE 等）で二重借用しないよう try_borrow を使う
fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|a| a.try_borrow_mut().ok().and_then(|mut g| g.as_mut().map(f)))
}

fn color(rgb: u32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: ((rgb >> 16) & 0xFF) as f32 / 255.0,
        g: ((rgb >> 8) & 0xFF) as f32 / 255.0,
        b: (rgb & 0xFF) as f32 / 255.0,
        a: 1.0,
    }
}

fn colorref(rgb: u32) -> COLORREF {
    // COLORREF は 0x00BBGGRR
    COLORREF(((rgb & 0xFF) << 16) | (rgb & 0xFF00) | ((rgb >> 16) & 0xFF))
}

fn colorref_f(c: &DWRITE_COLOR_F) -> COLORREF {
    let ch = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
    COLORREF(ch(c.r) | (ch(c.g) << 8) | (ch(c.b) << 16))
}

/// DWrite のファクトリと書式（d2d と dwrite-gdi で共通）
fn init_dwrite() -> Result<(IDWriteFactory2, IDWriteTextFormat)> {
    unsafe {
        let dwrite: IDWriteFactory2 = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
        // ADR-003: システムフォントコレクションを明示的に使う（IDWriteFactory の既定はダウンロード可能フォントを含まない）
        let mut collection: Option<IDWriteFontCollection> = None;
        dwrite.GetSystemFontCollection(&mut collection, false)?;
        let collection = collection.ok_or_else(|| Error::from(E_FAIL))?;
        let format = dwrite.CreateTextFormat(
            w!("Consolas"),
            &collection,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            FONT_DIP,
            w!("ja-JP"),
        )?;
        format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
        Ok((dwrite, format))
    }
}

fn init_d2d() -> Result<D2d> {
    unsafe {
        let factory: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
        let (_, format) = init_dwrite()?;
        Ok(D2d {
            factory,
            format,
            target: None,
            brush: None,
        })
    }
}

fn init_dwgdi() -> Result<DwGdi> {
    let (factory, format) = init_dwrite()?;
    unsafe {
        Ok(DwGdi {
            factory,
            format,
            bg: CreateSolidBrush(colorref(BG)),
            cur_line: CreateSolidBrush(colorref(CUR_LINE_BG)),
            selection: CreateSolidBrush(colorref(SELECTION_BG)),
            find_match: CreateSolidBrush(colorref(MATCH_BG)),
            fg: CreateSolidBrush(colorref(FG)),
            target: None,
            renderer: None,
            size: (0, 0),
            full_frame: false,
            dirty: true,
            dirty_lines: Vec::new(),
            client: (0, 0),
        })
    }
}

fn init_gdi(dpi: u32) -> GdiRes {
    unsafe {
        GdiRes {
            font: create_gdi_font(dpi),
            font_dpi: dpi,
            bg: CreateSolidBrush(colorref(BG)),
        }
    }
}

unsafe fn create_gdi_font(dpi: u32) -> HFONT {
    let px = -((FONT_DIP * dpi as f32 / 96.0).round() as i32);
    unsafe {
        CreateFontW(
            px,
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
            (FF_MODERN.0 | FIXED_PITCH.0) as u32,
            w!("Consolas"),
        )
    }
}

// ---------------------------------------------------------------------------
// dwrite-gdi のテキストレンダラー（IDWriteTextLayout::Draw から呼ばれる）

#[implement(IDWriteTextRenderer)]
struct GdiTextRenderer {
    factory: IDWriteFactory2,
    target: IDWriteBitmapRenderTarget,
    params: IDWriteRenderingParams,
    color: COLORREF,
}

impl IDWritePixelSnapping_Impl for GdiTextRenderer_Impl {
    fn IsPixelSnappingDisabled(&self, _ctx: *const c_void) -> Result<BOOL> {
        Ok(false.into())
    }
    fn GetCurrentTransform(&self, _ctx: *const c_void, transform: *mut DWRITE_MATRIX) -> Result<()> {
        unsafe { self.target.GetCurrentTransform(transform) }
    }
    fn GetPixelsPerDip(&self, _ctx: *const c_void) -> Result<f32> {
        Ok(unsafe { self.target.GetPixelsPerDip() })
    }
}

impl IDWriteTextRenderer_Impl for GdiTextRenderer_Impl {
    fn DrawGlyphRun(
        &self,
        _ctx: *const c_void,
        x: f32,
        y: f32,
        mode: DWRITE_MEASURING_MODE,
        run: *const DWRITE_GLYPH_RUN,
        desc: *const DWRITE_GLYPH_RUN_DESCRIPTION,
        _effect: Ref<'_, IUnknown>,
    ) -> Result<()> {
        unsafe {
            // カラーフォント（COLR）の字形は色の層に分けて、層ごとに単色で描く
            match self.factory.TranslateColorGlyphRun(x, y, run, Some(desc), mode, None, 0) {
                Ok(layers) => {
                    while layers.MoveNext()?.as_bool() {
                        let layer = &*layers.GetCurrentRun()?;
                        let c = if layer.paletteIndex == 0xFFFF {
                            self.color
                        } else {
                            colorref_f(&layer.runColor)
                        };
                        self.target.DrawGlyphRun(
                            layer.baselineOriginX,
                            layer.baselineOriginY,
                            mode,
                            &layer.glyphRun,
                            &self.params,
                            c,
                            None,
                        )?;
                    }
                    Ok(())
                }
                Err(e) if e.code() == DWRITE_E_NOCOLOR => {
                    self.target.DrawGlyphRun(x, y, mode, run, &self.params, self.color, None)
                }
                Err(e) => Err(e),
            }
        }
    }
    fn DrawUnderline(
        &self,
        _ctx: *const c_void,
        _x: f32,
        _y: f32,
        _u: *const DWRITE_UNDERLINE,
        _effect: Ref<'_, IUnknown>,
    ) -> Result<()> {
        Ok(())
    }
    fn DrawStrikethrough(
        &self,
        _ctx: *const c_void,
        _x: f32,
        _y: f32,
        _s: *const DWRITE_STRIKETHROUGH,
        _effect: Ref<'_, IUnknown>,
    ) -> Result<()> {
        Ok(())
    }
    fn DrawInlineObject(
        &self,
        _ctx: *const c_void,
        _x: f32,
        _y: f32,
        _obj: Ref<'_, IDWriteInlineObject>,
        _sideways: BOOL,
        _rtl: BOOL,
        _effect: Ref<'_, IUnknown>,
    ) -> Result<()> {
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// 描画

fn client_size(hwnd: HWND) -> (u32, u32) {
    let mut rc = RECT::default();
    unsafe {
        let _ = GetClientRect(hwnd, &mut rc);
    }
    (
        (rc.right - rc.left).max(0) as u32,
        (rc.bottom - rc.top).max(0) as u32,
    )
}

/// HWND レンダーターゲットとブラシを作る（ウィンドウが非表示でもよい）
fn ensure_d2d_target(app: &mut App, hwnd: HWND) -> Result<()> {
    let render = app.opts.render;
    let d2d = app.d2d.as_mut().ok_or_else(|| Error::from(E_UNEXPECTED))?;
    if d2d.target.is_some() {
        return Ok(());
    }
    unsafe {
        let (w, h) = client_size(hwnd);
        let dpi = GetDpiForWindow(hwnd) as f32;
        let props = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: if render == Render::D2dHw {
                D2D1_RENDER_TARGET_TYPE_HARDWARE
            } else {
                D2D1_RENDER_TARGET_TYPE_SOFTWARE
            },
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_IGNORE,
            },
            dpiX: dpi,
            dpiY: dpi,
            usage: D2D1_RENDER_TARGET_USAGE_NONE,
            minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
        };
        let hprops = D2D1_HWND_RENDER_TARGET_PROPERTIES {
            hwnd,
            pixelSize: D2D_SIZE_U {
                width: w,
                height: h,
            },
            presentOptions: D2D1_PRESENT_OPTIONS_NONE,
        };
        let target = d2d.factory.CreateHwndRenderTarget(&props, &hprops)?;
        d2d.brush = Some(target.CreateSolidColorBrush(&color(FG), None)?);
        d2d.target = Some(target);
    }
    if app.marks.target == 0 {
        app.marks.target = now_100ns();
    }
    Ok(())
}

fn paint_d2d(app: &mut App, hwnd: HWND) -> Result<()> {
    ensure_d2d_target(app, hwnd)?;
    let d2d = app.d2d.as_mut().ok_or_else(|| Error::from(E_UNEXPECTED))?;
    unsafe {
        let target = d2d.target.as_ref().unwrap();
        let brush = d2d.brush.as_ref().unwrap();
        let size = target.GetSize();
        target.BeginDraw();
        target.Clear(Some(&color(BG) as *const _));
        for (i, line) in app.lines.iter().enumerate() {
            let top = MARGIN_DIP + i as f32 * LINE_DIP;
            if top > size.height {
                break; // 表示範囲外は描画しない
            }
            let rect = D2D_RECT_F {
                left: MARGIN_DIP,
                top,
                right: size.width,
                bottom: top + LINE_DIP,
            };
            target.DrawText(
                line,
                &d2d.format,
                &rect,
                brush,
                D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT | D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
        match target.EndDraw(None, None) {
            Err(e) if e.code() == D2DERR_RECREATE_TARGET => {
                // デバイス消失：次の WM_PAINT で作り直す
                d2d.target = None;
                d2d.brush = None;
                let _ = InvalidateRect(Some(hwnd), None, false);
                Ok(())
            }
            r => r,
        }
    }
}

fn qpc() -> i64 {
    let mut t = 0i64;
    unsafe {
        let _ = QueryPerformanceCounter(&mut t);
    }
    t
}

/// dwrite-gdi で使う DPI（--scale があればその値）
fn dw_dpi(app: &App, hwnd: HWND) -> u32 {
    match app.opts.scale {
        Some(pct) => 96 * pct / 100,
        None => unsafe { GetDpiForWindow(hwnd) },
    }
}

fn caret_line(app: &App) -> usize {
    CARET_LINE.min(app.lines.len().saturating_sub(1))
}

/// 行 i の縦の範囲（物理ピクセル、クライアント座標）
fn row_px(i: usize, dpi: u32) -> (i32, i32) {
    let scale = dpi as f32 / 96.0;
    let top = MARGIN_DIP + i as f32 * LINE_DIP;
    ((top * scale).floor() as i32, ((top + LINE_DIP) * scale).ceil() as i32)
}

/// メモリ DC を作る、または大きさを合わせる
fn ensure_dw_target(dw: &mut DwGdi, hwnd: HWND, size: (u32, u32), marks: &mut Marks) -> Result<()> {
    let size = (size.0.max(1), size.1.max(1));
    unsafe {
        match &dw.target {
            None => {
                let target = dw.factory.GetGdiInterop()?.CreateBitmapRenderTarget(None, size.0, size.1)?;
                let params = dw
                    .factory
                    .CreateMonitorRenderingParams(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST))?;
                dw.renderer = Some(
                    GdiTextRenderer {
                        factory: dw.factory.clone(),
                        target: target.clone(),
                        params,
                        color: colorref(FG),
                    }
                    .into(),
                );
                dw.target = Some(target);
                dw.size = size;
                if marks.target == 0 {
                    marks.target = now_100ns();
                }
            }
            Some(t) if dw.size != size => {
                t.Resize(size.0, size.1)?;
                dw.size = size;
            }
            Some(_) => {}
        }
    }
    Ok(())
}

/// レイアウト内の文字位置 pos の x（物理ピクセル）
fn text_x(layout: &IDWriteTextLayout, pos: usize, scale: f32) -> i32 {
    let (mut x, mut y) = (0f32, 0f32);
    let mut m = DWRITE_HIT_TEST_METRICS::default();
    unsafe {
        let _ = layout.HitTestTextPosition(pos as u32, false, &mut x, &mut y, &mut m);
    }
    ((MARGIN_DIP + x) * scale).round() as i32
}

/// クライアントの縦 [top, bottom) に掛かる行を、メモリ DC の y = クライアント y − offset に描く
#[allow(clippy::too_many_arguments)]
fn draw_rows(
    dw: &DwGdi,
    lines: &[Vec<u16>],
    decor: bool,
    caret: usize,
    comp: Option<CompView>,
    dpi: u32,
    width_px: u32,
    (top, bottom): (i32, i32),
    offset: i32,
) -> Result<()> {
    let target = dw.target.as_ref().ok_or_else(|| Error::from(E_UNEXPECTED))?;
    let renderer = dw.renderer.as_ref().ok_or_else(|| Error::from(E_UNEXPECTED))?;
    let scale = dpi as f32 / 96.0;
    let width_dip = width_px as f32 / scale;
    let fill = |l: i32, t: i32, r: i32, b: i32, br: HBRUSH| unsafe {
        let rc = RECT {
            left: l,
            top: t - offset,
            right: r,
            bottom: b - offset,
        };
        FillRect(target.GetMemoryDC(), &rc, br);
    };
    let needle: Vec<u16> = "state".encode_utf16().collect();
    unsafe {
        target.SetPixelsPerDip(scale)?;
        fill(0, top, width_px as i32, bottom, dw.bg);
        for (i, line) in lines.iter().enumerate() {
            let (y0, y1) = row_px(i, dpi);
            if y1 <= top {
                continue;
            }
            if y0 >= bottom {
                break; // 表示範囲外は描画しない
            }
            // IME 変換中は、キャレット行の末尾に変換中の文字列を足して描く（バッファは変えない）
            let composing = comp.filter(|c| i == caret && !c.0.is_empty());
            let shown: std::borrow::Cow<[u16]> = match composing {
                Some((text, _, _)) => [line.as_slice(), text].concat().into(),
                None => line.as_slice().into(),
            };
            let layout = dw.factory.CreateTextLayout(
                &shown,
                &dw.format,
                (width_dip - MARGIN_DIP).max(0.0),
                LINE_DIP,
            )?;
            let len = line.len();
            if decor {
                if i == caret {
                    fill(0, y0, width_px as i32, y1, dw.cur_line);
                }
                // 選択範囲（行 7〜9 にまたがる）
                if (7..=9).contains(&i) {
                    let from = if i == 7 { 10 } else { LINE_PREFIX }.min(len);
                    let to = if i == 9 { 20 } else { len }.min(len);
                    let mut right = text_x(&layout, to, scale);
                    if i != 9 {
                        right += (4.0 * scale) as i32; // 改行の分
                    }
                    fill(text_x(&layout, from, scale), y0, right, y1, dw.selection);
                }
                // 検索の一致（"state" をすべて）
                let mut p = 0;
                while p + needle.len() <= len {
                    if line[p..p + needle.len()] == needle[..] {
                        let (a, b) = (text_x(&layout, p, scale), text_x(&layout, p + needle.len(), scale));
                        fill(a, y0, b, y1, dw.find_match);
                        p += needle.len();
                    } else {
                        p += 1;
                    }
                }
            }
            let top_dip = MARGIN_DIP + i as f32 * LINE_DIP - offset as f32 / scale;
            layout.Draw(None, renderer, MARGIN_DIP, top_dip)?;
            let thick = (scale.round() as i32).max(1);
            // 変換中の文字列の下線を模したもの（行 12 の 10〜20 文字目）
            if decor && i == 12 && len > 10 {
                let (a, b) = (text_x(&layout, 10, scale), text_x(&layout, 20.min(len), scale));
                fill(a, y1 - 3 * thick, b, y1 - 2 * thick, dw.fg);
            }
            if let Some((text, attr, cursor)) = composing {
                // 変換中の下線：文節（同じ属性が続く範囲）ごとに引き、変換対象の文節は太線（00_Screen_Common §3.8）
                let mut a = 0;
                while a < text.len() {
                    let k = attr.get(a).copied().unwrap_or(0);
                    let mut b = a + 1;
                    while b < text.len() && attr.get(b).copied().unwrap_or(0) == k {
                        b += 1;
                    }
                    let target = k == ATTR_TARGET_CONVERTED as u8 || k == ATTR_TARGET_NOTCONVERTED as u8;
                    let h = if target { 2 * thick } else { thick };
                    let (xa, xb) = (text_x(&layout, len + a, scale), text_x(&layout, len + b, scale));
                    fill(xa + thick, y1 - thick - h, xb - thick, y1 - thick, dw.fg);
                    a = b;
                }
                let x = text_x(&layout, len + cursor.min(text.len()), scale);
                fill(x, y0 + thick, x + 2 * thick, y1 - thick, dw.fg);
            } else if i == caret && (decor || comp.is_some()) {
                // キャレット（行末、点滅なし）
                let x = text_x(&layout, len, scale);
                fill(x, y0 + thick, x + 2 * thick, y1 - thick, dw.fg);
            }
        }
    }
    Ok(())
}

/// 1 画面分をメモリ DC に描く（ウィンドウが非表示でもよい）
fn render_dwgdi(app: &mut App, hwnd: HWND) -> Result<()> {
    let dpi = dw_dpi(app, hwnd);
    let (w, h) = app.opts.surface.unwrap_or_else(|| client_size(hwnd));
    let caret = caret_line(app);
    let dw = app.dwgdi.as_mut().ok_or_else(|| Error::from(E_UNEXPECTED))?;
    ensure_dw_target(dw, hwnd, (w, h), &mut app.marks)?;
    draw_rows(dw, &app.lines, app.opts.decor, caret, comp_view(&app.opts, &app.ime), dpi, w.max(1), (0, h.max(1) as i32), 0)?;
    dw.dirty = false;
    dw.dirty_lines.clear();
    dw.full_frame = true;
    dw.client = client_size(hwnd);
    if app.marks.rendered == 0 {
        app.marks.rendered = now_100ns();
    }
    Ok(())
}

fn paint_dwgdi(app: &mut App, hwnd: HWND, hdc: HDC, rc: RECT) -> Result<()> {
    let dpi = dw_dpi(app, hwnd);
    let caret = caret_line(app);
    let (cw, ch) = client_size(hwnd);
    if let Some(band) = app.opts.band {
        let dw = app.dwgdi.as_mut().ok_or_else(|| Error::from(E_UNEXPECTED))?;
        if dw.full_frame && !dw.dirty && dw.dirty_lines.is_empty() {
            // 表示前に用意した 1 枚目を転送し、画面 1 枚分のメモリ DC を解放する
            let t = dw.target.as_ref().ok_or_else(|| Error::from(E_UNEXPECTED))?;
            unsafe { BitBlt(hdc, 0, 0, cw as i32, ch as i32, Some(t.GetMemoryDC()), 0, 0, SRCCOPY)? };
            dw.target = None;
            dw.renderer = None;
            dw.full_frame = false;
            return Ok(());
        }
        // 帯状に描いて、帯ごとに転送する（画面 1 枚分のバッファを持たない）
        let width = app.opts.surface.map_or(cw, |s| s.0).max(1);
        if dw.full_frame {
            dw.target = None;
            dw.renderer = None;
            dw.full_frame = false;
        }
        ensure_dw_target(dw, hwnd, (width, band), &mut app.marks)?;
        let mut y = rc.top;
        while y < rc.bottom {
            let yb = (y + band as i32).min(rc.bottom);
            draw_rows(dw, &app.lines, app.opts.decor, caret, comp_view(&app.opts, &app.ime), dpi, width, (y, yb), y)?;
            let t = dw.target.as_ref().unwrap();
            unsafe {
                BitBlt(hdc, rc.left, y, rc.right - rc.left, yb - y, Some(t.GetMemoryDC()), rc.left, 0, SRCCOPY)?;
            }
            y = yb;
        }
        dw.dirty = false;
        dw.dirty_lines.clear();
        if app.marks.rendered == 0 {
            app.marks.rendered = now_100ns();
        }
        return Ok(());
    }
    let stale = app.dwgdi.as_ref().is_none_or(|d| d.dirty || d.target.is_none());
    if stale {
        render_dwgdi(app, hwnd)?;
    } else {
        let dw = app.dwgdi.as_mut().ok_or_else(|| Error::from(E_UNEXPECTED))?;
        let rows: Vec<usize> = std::mem::take(&mut dw.dirty_lines);
        let width = dw.size.0;
        for i in rows {
            draw_rows(dw, &app.lines, app.opts.decor, caret, comp_view(&app.opts, &app.ime), dpi, width, row_px(i, dpi), 0)?;
        }
    }
    let dw = app.dwgdi.as_ref().ok_or_else(|| Error::from(E_UNEXPECTED))?;
    let target = dw.target.as_ref().ok_or_else(|| Error::from(E_UNEXPECTED))?;
    unsafe {
        BitBlt(
            hdc,
            rc.left,
            rc.top,
            rc.right - rc.left,
            rc.bottom - rc.top,
            Some(target.GetMemoryDC()),
            rc.left,
            rc.top,
            SRCCOPY,
        )
    }
}

/// キャレット行を描き直す（行だけ無効化する）
fn invalidate_caret_row(app: &mut App, hwnd: HWND) {
    let i = caret_line(app);
    if let Some(dw) = app.dwgdi.as_mut() {
        dw.dirty_lines.push(i);
    }
    let (y0, y1) = row_px(i, dw_dpi(app, hwnd));
    let (w, _) = client_size(hwnd);
    let rc = RECT {
        left: 0,
        top: y0,
        right: w as i32,
        bottom: y1,
    };
    unsafe {
        let _ = InvalidateRect(Some(hwnd), Some(&rc), false);
    }
}

/// キー入力（dwrite-gdi で --input-log か --ime のとき）：キャレット行の末尾に追加、Backspace で 1 文字削除
fn on_char(hwnd: HWND, ch: u16) {
    let t = qpc();
    with_app(|app| {
        if app.opts.render != Render::DwGdi || (app.opts.input_log.is_none() && !app.opts.ime) {
            return;
        }
        if app.opts.ime {
            // 確定文字列が WM_CHAR でも届いていないか（二重入力）を測定ツールが調べるため記録する
            app.ime.events.push(format!("{{\"t\":{t},\"k\":\"char\",\"c\":{ch}}}"));
        }
        let i = caret_line(app);
        let line = &mut app.lines[i];
        match ch {
            0x08 => {
                if line.len() > LINE_PREFIX {
                    line.pop();
                }
            }
            c if c >= 0x20 => line.push(c),
            _ => return,
        }
        app.pending_input.push(t);
        invalidate_caret_row(app, hwnd);
    });
}

// ---------------------------------------------------------------------------
// IME（IMM32。M-023 / IF-005 の試作）

fn comp_view<'a>(opts: &Opts, ime: &'a Ime) -> Option<CompView<'a>> {
    opts.ime.then_some((&ime.comp[..], &ime.attr[..], ime.cursor))
}

fn json_str(s: &[u16]) -> String {
    let mut o = String::from("\"");
    for c in String::from_utf16_lossy(s).chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

/// キャレット行の表示文字列（行＋変換中の文字列）の位置 pos の x と、行の縦の範囲（クライアント座標の物理ピクセル）
fn caret_line_pos(app: &App, hwnd: HWND, pos: usize) -> Option<(i32, i32, i32)> {
    let dw = app.dwgdi.as_ref()?;
    let i = caret_line(app);
    let dpi = dw_dpi(app, hwnd);
    let scale = dpi as f32 / 96.0;
    let shown = [app.lines[i].as_slice(), &app.ime.comp].concat();
    let layout = unsafe { dw.factory.CreateTextLayout(&shown, &dw.format, 100_000.0, LINE_DIP) }.ok()?;
    let (y0, y1) = row_px(i, dpi);
    Some((text_x(&layout, pos.min(shown.len()), scale), y0, y1))
}

/// IMM32 の入力コンテキスト（使い終わったら解放する）
struct ImeContext(HWND, HIMC);
impl ImeContext {
    fn get(hwnd: HWND) -> Option<ImeContext> {
        let himc = unsafe { ImmGetContext(hwnd) };
        (!himc.is_invalid()).then_some(ImeContext(hwnd, himc))
    }
    /// 負の値（IMM_ERROR_*）なら None
    fn string(&self, kind: IME_COMPOSITION_STRING) -> Option<Vec<u8>> {
        unsafe {
            let n = ImmGetCompositionStringW(self.1, kind, None, 0);
            if n < 0 {
                return None;
            }
            let mut buf = vec![0u8; n as usize];
            if n > 0 {
                let m = ImmGetCompositionStringW(self.1, kind, Some(buf.as_mut_ptr() as *mut c_void), n as u32);
                if m < 0 {
                    return None;
                }
                buf.truncate(m as usize);
            }
            Some(buf)
        }
    }
    fn wide(&self, kind: IME_COMPOSITION_STRING) -> Option<Vec<u16>> {
        let b = self.string(kind)?;
        Some(b.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect())
    }
}
impl Drop for ImeContext {
    fn drop(&mut self) {
        unsafe {
            let _ = ImmReleaseContext(self.0, self.1);
        }
    }
}

/// 候補ウィンドウ・変換位置を、キャレットの位置に合わせる（IF-005 §3）
fn ime_set_windows(hwnd: HWND) {
    let Some(Some((x, y0, y1, w))) = with_app(|app| {
        let pos = app.lines[caret_line(app)].len() + app.ime.cursor;
        caret_line_pos(app, hwnd, pos).map(|(x, y0, y1)| (x, y0, y1, client_size(hwnd).0 as i32))
    }) else {
        return;
    };
    let Some(ctx) = ImeContext::get(hwnd) else { return };
    unsafe {
        let cf = COMPOSITIONFORM {
            dwStyle: CFS_POINT,
            ptCurrentPos: POINT { x, y: y0 },
            rcArea: RECT::default(),
        };
        let _ = ImmSetCompositionWindow(ctx.1, &cf);
        let cand = CANDIDATEFORM {
            dwIndex: 0,
            dwStyle: CFS_EXCLUDE,
            ptCurrentPos: POINT { x, y: y1 },
            rcArea: RECT {
                left: 0,
                top: y0,
                right: w,
                bottom: y1,
            },
        };
        let _ = ImmSetCandidateWindow(ctx.1, &cand);
        let mut p = POINT { x, y: y0 };
        let _ = ClientToScreen(hwnd, &mut p);
        let t = qpc();
        with_app(|app| {
            app.ime
                .events
                .push(format!("{{\"t\":{t},\"k\":\"pos\",\"x\":{},\"top\":{},\"bottom\":{}}}", p.x, p.y, p.y + y1 - y0));
        });
    }
}

fn on_ime_composition(hwnd: HWND, flags: u32) {
    let t = qpc();
    let Some(ctx) = ImeContext::get(hwnd) else { return };
    let result = (flags & GCS_RESULTSTR.0 != 0).then(|| ctx.wide(GCS_RESULTSTR)).flatten();
    let comp = (flags & GCS_COMPSTR.0 != 0)
        .then(|| {
            let text = ctx.wide(GCS_COMPSTR)?;
            let attr = if flags & GCS_COMPATTR.0 != 0 { ctx.string(GCS_COMPATTR).unwrap_or_default() } else { Vec::new() };
            let cursor = if flags & GCS_CURSORPOS.0 != 0 {
                (unsafe { ImmGetCompositionStringW(ctx.1, GCS_CURSORPOS, None, 0) }).max(0) as usize
            } else {
                text.len()
            };
            Some((text, attr, cursor))
        })
        .flatten();
    drop(ctx);
    with_app(|app| {
        if let Some(r) = &result {
            // 確定文字列を挿入する（FR-039）
            let i = caret_line(app);
            app.lines[i].extend_from_slice(r);
            app.ime.events.push(format!("{{\"t\":{t},\"k\":\"commit\",\"s\":{}}}", json_str(r)));
        }
        match comp {
            Some((text, attr, cursor)) => {
                app.ime
                    .events
                    .push(format!("{{\"t\":{t},\"k\":\"comp\",\"s\":{},\"cursor\":{cursor}}}", json_str(&text)));
                app.ime.comp = text;
                app.ime.attr = attr;
                app.ime.cursor = cursor;
            }
            None if result.is_some() => {
                app.ime.comp.clear();
                app.ime.attr.clear();
                app.ime.cursor = 0;
            }
            None => {}
        }
        app.ime.pending.push(t);
        invalidate_caret_row(app, hwnd);
    });
    ime_set_windows(hwnd);
}

fn ime_clear(hwnd: HWND, kind: &str) {
    let t = qpc();
    with_app(|app| {
        app.ime.events.push(format!("{{\"t\":{t},\"k\":\"{kind}\"}}"));
        if !app.ime.comp.is_empty() {
            app.ime.comp.clear();
            app.ime.attr.clear();
            app.ime.cursor = 0;
            invalidate_caret_row(app, hwnd);
        }
    });
}

/// IMR_QUERYCHARPOSITION：変換中の文字列の dwCharPos 文字目の位置（スクリーン座標）を返す
fn ime_query_char_position(hwnd: HWND, q: &mut IMECHARPOSITION) -> bool {
    let Some(Some((x, y0, y1))) = with_app(|app| {
        let pos = app.lines[caret_line(app)].len() + q.dwCharPos as usize;
        caret_line_pos(app, hwnd, pos)
    }) else {
        return false;
    };
    let mut p = POINT { x, y: y0 };
    let mut doc = RECT::default();
    unsafe {
        let _ = ClientToScreen(hwnd, &mut p);
        let _ = GetClientRect(hwnd, &mut doc);
        let mut tl = POINT { x: doc.left, y: doc.top };
        let mut br = POINT { x: doc.right, y: doc.bottom };
        let _ = ClientToScreen(hwnd, &mut tl);
        let _ = ClientToScreen(hwnd, &mut br);
        doc = RECT {
            left: tl.x,
            top: tl.y,
            right: br.x,
            bottom: br.y,
        };
    }
    q.pt = p;
    q.cLineHeight = (y1 - y0) as u32;
    q.rcDocument = doc;
    let t = qpc();
    with_app(|app| {
        app.ime.events.push(format!("{{\"t\":{t},\"k\":\"query\",\"pos\":{}}}", q.dwCharPos));
    });
    true
}

/// 測定ツール用：IME をオンにしてひらがな入力にする（WM_APP_IME_OPEN）
fn ime_open(hwnd: HWND) -> bool {
    let Some(ctx) = ImeContext::get(hwnd) else { return false };
    unsafe {
        let open = ImmSetOpenStatus(ctx.1, true).as_bool();
        let mode = IME_CMODE_NATIVE | IME_CMODE_FULLSHAPE | IME_CMODE_ROMAN;
        let mut cur = IME_CONVERSION_MODE::default();
        let mut sentence = IME_SENTENCE_MODE::default();
        let _ = ImmGetConversionStatus(ctx.1, Some(&mut cur), Some(&mut sentence));
        let conv = ImmSetConversionStatus(ctx.1, mode, sentence).as_bool();
        open && conv
    }
}

const WM_APP_IME_OPEN: u32 = WM_APP + 1;

fn write_input_log(app: &App) {
    let Some(path) = &app.opts.input_log else { return };
    let mut freq = 0i64;
    unsafe {
        let _ = QueryPerformanceFrequency(&mut freq);
    }
    let pairs = |v: &[[i64; 2]]| v.iter().map(|[a, b]| format!("[{a},{b}]")).collect::<Vec<_>>().join(",");
    let _ = std::fs::write(
        path,
        format!(
            "{{\"qpc_freq\":{freq},\"samples\":[{}],\"ime_samples\":[{}],\"ime_events\":[{}],\"caret_line\":{}}}\n",
            pairs(&app.input_times),
            pairs(&app.ime.times),
            app.ime.events.join(","),
            json_str(&app.lines[caret_line(app)]),
        ),
    );
}

fn paint_gdi(app: &mut App, hwnd: HWND, hdc: HDC) {
    unsafe {
        let dpi = GetDpiForWindow(hwnd);
        let gdi = app.gdi.get_or_insert_with(|| init_gdi(dpi));
        if gdi.font_dpi != dpi {
            let _ = DeleteObject(gdi.font.into());
            gdi.font = create_gdi_font(dpi);
            gdi.font_dpi = dpi;
        }
        let (w, h) = client_size(hwnd);
        let rc = RECT {
            left: 0,
            top: 0,
            right: w as i32,
            bottom: h as i32,
        };
        FillRect(hdc, &rc, gdi.bg);
        let old = SelectObject(hdc, gdi.font.into());
        SetBkMode(hdc, TRANSPARENT);
        SetTextColor(hdc, colorref(FG));
        let scale = dpi as f32 / 96.0;
        for (i, line) in app.lines.iter().enumerate() {
            let y = ((MARGIN_DIP + i as f32 * LINE_DIP) * scale) as i32;
            if y > h as i32 {
                break;
            }
            let _ = TextOutW(hdc, (MARGIN_DIP * scale) as i32, y, line);
        }
        SelectObject(hdc, old);
        if app.marks.target == 0 {
            app.marks.target = now_100ns();
        }
    }
}

fn on_paint(hwnd: HWND) {
    let mut ps = PAINTSTRUCT::default();
    let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
    let first = with_app(|app| {
        let r = match app.opts.render {
            Render::Gdi => {
                paint_gdi(app, hwnd, hdc);
                Ok(())
            }
            Render::DwGdi => {
                let r = paint_dwgdi(app, hwnd, hdc, ps.rcPaint);
                if !app.pending_input.is_empty() || !app.ime.pending.is_empty() {
                    // 転送の完了（GDI のバッチを流した後）の時刻を、待っていたキー入力・IME の通知に付ける
                    unsafe {
                        let _ = GdiFlush();
                    }
                    let t = qpc();
                    let pending = std::mem::take(&mut app.pending_input);
                    app.input_times.extend(pending.into_iter().map(|p| [p, t]));
                    let pending = std::mem::take(&mut app.ime.pending);
                    app.ime.times.extend(pending.into_iter().map(|p| [p, t]));
                }
                r
            }
            Render::D2dHw | Render::D2dSw => paint_d2d(app, hwnd),
        };
        if let Err(e) = r {
            app.error.get_or_insert_with(|| format!("paint: {e}"));
        }
        if finish_open_paint(app) {
            unsafe {
                let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        }
        finish_term_paint(app);
        if !app.painted {
            app.painted = true;
            app.marks.first_present = now_100ns();
            return Some(app.opts.show.lateactivate);
        }
        None
    });
    unsafe {
        let _ = EndPaint(hwnd, &ps);
        let Some(Some(lateactivate)) = first else { return };
        // 最初の 1 枚を出した後にアクティブにする（WM_ACTIVATE の処理は with_app の外で走らせる）
        let activated = lateactivate && SetForegroundWindow(hwnd).as_bool();
        let t_activated = if lateactivate { now_100ns() } else { 0 };
        let close = with_app(|app| {
            app.marks.activated = t_activated;
            app.activated = activated;
            write_report(app, hwnd);
            let after = (app.opts.open.is_some(), app.opts.term.is_some() && !app.opts.term_on_message);
            (app.opts.exit_after_paint || app.error.is_some(), after)
        });
        let Some((close, (open, term))) = close else { return };
        if close {
            let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
            return;
        }
        // 第 5 回：S1（空の起動状態）になってから、ファイルを開く・ターミナルを起動する
        if open {
            let _ = PostMessageW(Some(hwnd), WM_APP_OPEN, WPARAM(0), LPARAM(0));
        }
        if term {
            let _ = PostMessageW(Some(hwnd), WM_APP_TERM_START, WPARAM(0), LPARAM(0));
        }
    }
}

fn write_report(app: &App, hwnd: HWND) {
    let Some(path) = &app.opts.report else { return };
    let m = &app.marks;
    let (w, h) = client_size(hwnd);
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    let error = match &app.error {
        Some(e) => format!("\"{}\"", e.replace('\\', "\\\\").replace('"', "\\\"")),
        None => "null".to_string(),
    };
    let trace = app
        .show_trace
        .iter()
        .map(|[msg, depth, t0, t1]| {
            format!(
                "[{msg},{depth},{:.3},{:.3}]",
                m.ms(*t0),
                (t1.saturating_sub(*t0)) as f64 / 10_000.0
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    let caret_row = row_px(caret_line(app), dw_dpi(app, hwnd));
    let json = format!(
        concat!(
            "{{\"render\":\"{}\",\"content\":\"{}\",\"show\":\"{}\",\"dpi\":{},\"client_px\":[{},{}],",
            "\"ms_main\":{:.3},\"ms_window\":{:.3},\"ms_gfx_init\":{:.3},\"ms_target\":{:.3},",
            "\"ms_rendered\":{:.3},\"ms_shown\":{:.3},\"ms_first_present\":{:.3},",
            "\"ms_activated\":{:.3},\"activated\":{},\"hwnd\":{},\"scale\":{},\"caret_row_px\":[{},{}],",
            "\"show_trace\":[{}],\"error\":{}}}\n"
        ),
        app.opts.render.name(),
        app.opts.content.name(),
        app.opts.show.label(),
        dpi,
        w,
        h,
        m.ms(m.main),
        m.ms(m.window),
        m.ms(m.gfx_init),
        m.ms(m.target),
        m.ms(m.rendered),
        m.ms(m.shown),
        m.ms(m.first_present),
        m.ms(m.activated),
        app.activated,
        hwnd.0 as isize,
        app.opts.scale.unwrap_or(0),
        caret_row.0,
        caret_row.1,
        trace,
        error,
    );
    // 計測スクリプトが書きかけを読まないよう、一時ファイルに書いてから置き換える
    let tmp = format!("{path}.tmp");
    if std::fs::write(&tmp, json).is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
}

// ---------------------------------------------------------------------------
// 第 5 回：大きいファイルを開く（--open、NFR-007）とターミナル（--term、NFR-008）

const WM_APP_OPEN: u32 = WM_APP + 2;
const WM_APP_LOADED: u32 = WM_APP + 3;
/// 測定スクリプトが PostMessage で送る（--term-on-message）
const WM_APP_TERM_START: u32 = WM_APP + 4;
const WM_APP_TERM: u32 = WM_APP + 5;

fn qpc_freq() -> i64 {
    let mut f = 0i64;
    unsafe {
        let _ = QueryPerformanceFrequency(&mut f);
    }
    f
}

/// QPC の区間を ms で（終わりが 0 なら -1）
fn qpc_ms(t0: i64, t1: i64, freq: i64) -> f64 {
    if t1 == 0 { -1.0 } else { (t1 - t0) as f64 * 1000.0 / freq as f64 }
}

fn write_atomic(path: &str, json: String) {
    let tmp = format!("{path}.tmp");
    if std::fs::write(&tmp, json).is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
}

fn json_opt(s: &Option<String>) -> String {
    s.as_deref().map_or("null".to_string(), |e| json_str(&wide(e)))
}

/// クライアント領域に入る行数（余裕を 1 行足す）
fn visible_rows(app: &App, hwnd: HWND) -> usize {
    let scale = dw_dpi(app, hwnd) as f32 / 96.0;
    let (_, h) = client_size(hwnd);
    ((h as f32 / scale - MARGIN_DIP) / LINE_DIP).ceil().max(1.0) as usize + 1
}

/// 全体を描き直す
fn invalidate_all(app: &mut App, hwnd: HWND) {
    if let Some(d) = app.dwgdi.as_mut() {
        d.dirty = true;
    }
    unsafe {
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
}

fn start_open(hwnd: HWND) {
    let Some(Some(path)) = with_app(|app| {
        app.open.t0 = qpc();
        app.opts.open.clone()
    }) else {
        return;
    };
    let h = hwnd.0 as isize;
    // ファイル読み込みのワーカー（M-003）。UI スレッドはメッセージ処理を続ける（NFR-009）
    let spawned = std::thread::Builder::new()
        .name("file-loader".into())
        .stack_size(256 * 1024)
        .spawn(move || {
            let r = Box::new(open::load(&path));
            unsafe {
                let hwnd = HWND(h as *mut c_void);
                let _ = PostMessageW(Some(hwnd), WM_APP_LOADED, WPARAM(0), LPARAM(Box::into_raw(r) as isize));
            }
        });
    if let Err(e) = spawned {
        on_loaded(hwnd, Err(format!("spawn: {e}")));
    }
}

fn on_loaded(hwnd: HWND, r: std::result::Result<open::Loaded, String>) {
    with_app(|app| {
        app.open.received = qpc();
        match r {
            Ok(l) => {
                // 先頭の 1 画面分だけ表示用の行を作る（rope 全体は変換しない）
                let n = visible_rows(app, hwnd).min(l.rope.len_lines());
                app.lines = (0..n)
                    .map(|i| {
                        let mut s = format!("{:>7}  ", i + 1);
                        s.extend(l.rope.line(i).chars().filter(|&c| c != '\n' && c != '\r'));
                        wide(&s)
                    })
                    .collect();
                app.open.loaded = Some(l);
            }
            Err(e) => app.open.error = Some(e),
        }
        app.open.awaiting_paint = true;
        invalidate_all(app, hwnd);
    });
}

/// 開いたファイルを描き終えたら時刻を取り、レポートを書く。終了すべきなら true
fn finish_open_paint(app: &mut App) -> bool {
    if !app.open.awaiting_paint {
        return false;
    }
    unsafe {
        let _ = GdiFlush();
    }
    app.open.editable = qpc();
    app.open.awaiting_paint = false;
    if let Some(path) = &app.opts.open_report {
        let o = &app.open;
        let f = qpc_freq();
        let ms = |t| qpc_ms(o.t0, t, f);
        let (stats, stages) = match &o.loaded {
            Some(l) => (
                format!(
                    "\"bytes\":{},\"lines\":{},\"lf\":{},\"crlf\":{},\"bom\":{},\"rope_capacity\":{},",
                    l.bytes,
                    l.rope.len_lines(),
                    l.lf,
                    l.crlf,
                    l.bom,
                    l.rope.capacity()
                ),
                format!(
                    "\"ms_thread\":{:.3},\"ms_read\":{:.3},\"ms_validate\":{:.3},\"ms_eol\":{:.3},\"ms_rope\":{:.3},",
                    ms(l.t[0]),
                    ms(l.t[1]),
                    ms(l.t[2]),
                    ms(l.t[3]),
                    ms(l.t[4])
                ),
            ),
            None => (String::new(), String::new()),
        };
        write_atomic(
            path,
            format!(
                "{{\"file\":{},{stats}{stages}\"ms_received\":{:.3},\"ms_editable\":{:.3},\"error\":{}}}\n",
                json_opt(&app.opts.open),
                ms(o.received),
                ms(o.editable),
                json_opt(&o.error)
            ),
        );
    }
    app.opts.exit_after_open
}

fn start_term(hwnd: HWND) {
    with_app(|app| {
        let Some(shell) = app.opts.term.clone() else { return };
        if app.term.term.is_some() || app.term.t0 != 0 {
            return; // 1 ウィンドウに 1 つ（ASM-110）
        }
        // 画面の桁数・行数（Consolas の文字幅を em の 0.55 とみなす）
        let scale = dw_dpi(app, hwnd) as f32 / 96.0;
        let (w, h) = client_size(hwnd);
        let cols = ((w as f32 / scale - 2.0 * MARGIN_DIP) / (FONT_DIP * 0.55)).floor() as usize;
        let rows = ((h as f32 / scale - 2.0 * MARGIN_DIP) / LINE_DIP).floor() as usize;
        app.term.t0 = qpc();
        let h = hwnd.0 as isize;
        let notify = move || unsafe {
            let _ = PostMessageW(Some(HWND(h as *mut c_void)), WM_APP_TERM, WPARAM(0), LPARAM(0));
        };
        match term::spawn(&shell, cols, rows, notify) {
            Ok(t) => {
                app.term.spawned = qpc();
                app.term.term = Some(t);
            }
            Err(e) => {
                app.term.error = Some(format!("spawn: {e}"));
                app.term.awaiting_paint = true;
                invalidate_all(app, hwnd);
            }
        }
    });
}

/// 読み取りスレッドからの通知：画面を取り込んで描き直す
fn on_term_output(hwnd: HWND) {
    with_app(|app| {
        let Some(t) = app.term.term.as_ref() else { return };
        // 先に通知済みの印を消す（取り込み中に届いた出力は、もう一度通知される）
        t.stats.pending.store(false, std::sync::atomic::Ordering::Release);
        let Ok(g) = t.grid.lock() else { return };
        let lines = (0..g.rows).map(|r| wide(&g.row_text(r))).collect();
        drop(g);
        app.lines = lines;
        app.term.awaiting_paint = true;
        invalidate_all(app, hwnd);
    });
}

fn finish_term_paint(app: &mut App) {
    if !app.term.awaiting_paint {
        return;
    }
    unsafe {
        let _ = GdiFlush();
    }
    app.term.awaiting_paint = false;
    let now = qpc();
    if app.term.first_paint == 0 {
        app.term.first_paint = now;
    }
    let Some(path) = &app.opts.term_report else { return };
    let s = &app.term;
    let f = qpc_freq();
    let ms = |t| qpc_ms(s.t0, t, f);
    let (pid, first_output, bytes, cols, rows, scrollback) = match &s.term {
        Some(t) => {
            let g = t.grid.lock().ok();
            (
                t.shell_pid,
                t.stats.first_output.load(std::sync::atomic::Ordering::Relaxed),
                t.stats.bytes.load(std::sync::atomic::Ordering::Relaxed),
                g.as_ref().map_or(0, |g| g.cols),
                g.as_ref().map_or(0, |g| g.rows),
                g.as_ref().map_or(0, |g| g.scrollback_len()),
            )
        }
        None => (0, 0, 0, 0, 0, 0),
    };
    let screen = app
        .lines
        .iter()
        .filter(|l| !l.is_empty())
        .map(|l| json_str(l))
        .collect::<Vec<_>>()
        .join(",");
    write_atomic(
        path,
        format!(
            concat!(
                "{{\"shell\":{},\"shell_pid\":{},\"cols\":{},\"rows\":{},\"ms_spawned\":{:.3},",
                "\"ms_first_output\":{:.3},\"ms_first_paint\":{:.3},\"ms_last_paint\":{:.3},",
                "\"output_bytes\":{},\"scrollback_lines\":{},\"screen\":[{}],\"error\":{}}}\n"
            ),
            json_opt(&app.opts.term),
            pid,
            cols,
            rows,
            ms(s.spawned),
            ms(first_output),
            ms(s.first_paint),
            ms(now),
            bytes,
            scrollback,
            screen,
            json_opt(&s.error)
        ),
    );
}

// ---------------------------------------------------------------------------
// ウィンドウ

extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let tracing = TRACE.with(|t| t.borrow().is_some());
    if !tracing {
        return handle_message(hwnd, msg, wp, lp);
    }
    let depth = DEPTH.with(|d| d.replace(d.get() + 1));
    let t0 = now_100ns();
    let r = handle_message(hwnd, msg, wp, lp);
    let t1 = now_100ns();
    DEPTH.with(|d| d.set(depth));
    TRACE.with(|t| {
        if let Some(v) = t.borrow_mut().as_mut() {
            v.push([msg as u64, depth, t0, t1]);
        }
    });
    r
}

fn ime_enabled() -> bool {
    // with_app の中から再入したメッセージでも判定できるよう、APP の借用とは別に持つ
    IME_ON.with(Cell::get)
}

fn handle_message(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_PAINT => {
                on_paint(hwnd);
                LRESULT(0)
            }
            WM_ERASEBKGND => LRESULT(1), // 背景は WM_PAINT で塗る（ちらつき防止）
            WM_SIZE => {
                let size = D2D_SIZE_U {
                    width: (lp.0 & 0xFFFF) as u32,
                    height: ((lp.0 >> 16) & 0xFFFF) as u32,
                };
                with_app(|app| {
                    if let Some(t) = app.d2d.as_ref().and_then(|d| d.target.as_ref()) {
                        let _ = t.Resize(&size);
                    }
                    if let Some(d) = app.dwgdi.as_mut() {
                        let now = (size.width, size.height);
                        if d.client != now {
                            d.client = now;
                            d.dirty = true;
                        }
                    }
                });
                LRESULT(0)
            }
            WM_DPICHANGED => {
                let dpi = (wp.0 & 0xFFFF) as f32;
                with_app(|app| {
                    if let Some(t) = app.d2d.as_ref().and_then(|d| d.target.as_ref()) {
                        t.SetDpi(dpi, dpi);
                    }
                    if let Some(d) = app.dwgdi.as_mut() {
                        d.dirty = true;
                    }
                });
                let rc = &*(lp.0 as *const RECT);
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    rc.left,
                    rc.top,
                    rc.right - rc.left,
                    rc.bottom - rc.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
                LRESULT(0)
            }
            WM_CHAR => {
                on_char(hwnd, wp.0 as u16);
                LRESULT(0)
            }
            // IME（--ime のときだけ。M-023 §4.1）
            WM_IME_SETCONTEXT if ime_enabled() => {
                // IME 標準の変換ウィンドウを出さない（変換中の文字列は自分で描く）
                let lp = LPARAM(lp.0 & !(ISC_SHOWUICOMPOSITIONWINDOW as isize));
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_IME_STARTCOMPOSITION if ime_enabled() => {
                ime_clear(hwnd, "start");
                ime_set_windows(hwnd);
                LRESULT(0)
            }
            WM_IME_COMPOSITION if ime_enabled() => {
                // DefWindowProcW へ渡さない（WM_IME_CHAR / WM_CHAR が重ねて届くのを防ぐ）
                on_ime_composition(hwnd, lp.0 as u32);
                LRESULT(0)
            }
            WM_IME_ENDCOMPOSITION if ime_enabled() => {
                ime_clear(hwnd, "end");
                LRESULT(0)
            }
            WM_KILLFOCUS if ime_enabled() => {
                ime_clear(hwnd, "killfocus");
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_IME_REQUEST if ime_enabled() => match wp.0 as u32 {
                IMR_QUERYCHARPOSITION => {
                    let q = &mut *(lp.0 as *mut IMECHARPOSITION);
                    LRESULT(ime_query_char_position(hwnd, q) as isize)
                }
                IMR_RECONVERTSTRING => LRESULT(0), // 再変換は対応しない（仮置き I-14）
                _ => DefWindowProcW(hwnd, msg, wp, lp),
            },
            WM_APP_IME_OPEN => LRESULT(ime_open(hwnd) as isize),
            WM_APP_OPEN => {
                start_open(hwnd);
                LRESULT(0)
            }
            WM_APP_LOADED => {
                // start_open のワーカーが Box::into_raw で渡した結果
                let r = Box::from_raw(lp.0 as *mut std::result::Result<open::Loaded, String>);
                on_loaded(hwnd, *r);
                LRESULT(0)
            }
            WM_APP_TERM_START => {
                start_term(hwnd);
                LRESULT(0)
            }
            WM_APP_TERM => {
                on_term_output(hwnd);
                LRESULT(0)
            }
            WM_DESTROY => {
                with_app(|app| write_input_log(app));
                let code = with_app(|app| app.error.is_some() as i32).unwrap_or(0);
                PostQuitMessage(code);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

fn run(opts: Opts, marks: Marks) -> Result<i32> {
    unsafe {
        // 本番はマニフェストで指定する（ADR-015）。プロトタイプでは API で同等にする
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)?;

        let hinst = GetModuleHandleW(None)?;
        let class = w!("Phase0Probe");
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wndproc),
            hInstance: hinst.into(),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            lpszClassName: class,
            ..Default::default()
        };
        if RegisterClassExW(&wc) == 0 {
            return Err(Error::from_win32());
        }

        let render = opts.render;
        let show = opts.show;
        let trace = opts.trace;
        IME_ON.with(|c| c.set(opts.ime));
        let lines = build_lines(opts.content);
        APP.with(|a| {
            *a.borrow_mut() = Some(App {
                opts,
                marks,
                lines,
                d2d: None,
                gdi: None,
                dwgdi: None,
                show_trace: Vec::new(),
                input_times: Vec::new(),
                pending_input: Vec::new(),
                activated: false,
                painted: false,
                error: None,
                ime: Ime::default(),
                open: OpenState::default(),
                term: TermState::default(),
            })
        });

        let scale_pct = APP.with(|a| a.borrow().as_ref().and_then(|a| a.opts.scale));
        let sys_dpi = scale_pct.map_or(GetDpiForSystem() as i32, |p| 96 * p as i32 / 100);
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            class,
            w!("Phase0 Probe"),
            WS_OVERLAPPEDWINDOW,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            (1200 * sys_dpi / 96).min(1880),
            (800 * sys_dpi / 96).min(1120),
            None,
            None,
            Some(hinst.into()),
            None,
        )?;
        with_app(|app| app.marks.window = now_100ns());

        // 描画基盤の初期化（D2D/DWrite のファクトリとフォント、または GDI のフォント）
        let gfx = match render {
            Render::Gdi => {
                let g = init_gdi(GetDpiForWindow(hwnd));
                with_app(|app| app.gdi = Some(g));
                Ok(())
            }
            Render::DwGdi => init_dwgdi().map(|d| {
                with_app(|app| app.dwgdi = Some(d));
            }),
            Render::D2dHw | Render::D2dSw => init_d2d().map(|d| {
                with_app(|app| app.d2d = Some(d));
            }),
        };
        with_app(|app| {
            app.marks.gfx_init = now_100ns();
            if let Err(e) = &gfx {
                app.error = Some(format!("gfx_init: {e}"));
            }
        });

        // 表示前の準備（M-38：最初の 1 枚を用意してから表示する）
        if show.prerender && gfx.is_ok() {
            with_app(|app| {
                let r = match render {
                    Render::DwGdi => render_dwgdi(app, hwnd),
                    _ if render.is_d2d() => ensure_d2d_target(app, hwnd),
                    _ => Ok(()),
                };
                if let Err(e) = r {
                    app.error.get_or_insert_with(|| format!("prerender: {e}"));
                }
            });
        }
        if show.notransition {
            let disable = BOOL::from(true);
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_TRANSITIONS_FORCEDISABLED,
                &disable as *const BOOL as *const c_void,
                size_of::<BOOL>() as u32,
            );
        }

        if trace {
            TRACE.with(|t| *t.borrow_mut() = Some(Vec::new()));
        }
        let cmd = if show.noactivate || show.lateactivate { SW_SHOWNA } else { SW_SHOW };
        let _ = ShowWindow(hwnd, cmd);
        let shown = now_100ns();
        let traced = TRACE.with(|t| t.borrow_mut().take()).unwrap_or_default();
        with_app(|app| {
            app.marks.shown = shown;
            app.show_trace = traced;
        });
        let _ = UpdateWindow(hwnd); // WM_PAINT を同期的に処理させる

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        // COM オブジェクト（D2D/DWrite）は DLL が生きているうちに解放する。
        // スレッドローカルに残すとプロセス終了時（DLL 切り離し後）に解放され、終了コードが壊れる
        drop(APP.with(|a| a.borrow_mut().take()));
        Ok(msg.wParam.0 as i32)
    }
}

fn main() {
    let t_main = now_100ns();
    let marks = Marks {
        created: process_creation_100ns(),
        main: t_main,
        ..Default::default()
    };
    let Some(opts) = parse_args() else {
        std::process::exit(2);
    };
    std::process::exit(run(opts, marks).unwrap_or(1));
}
