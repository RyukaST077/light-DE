//! UI 抽象（contracts/platform-ui.md §1〜§5）。座標はすべてクライアント座標の DIP。

use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;

use crate::{ErrorKind, PlatformError};

/// 点（DIP）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PointDip {
    pub x: f32,
    pub y: f32,
}

/// 大きさ（DIP）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SizeDip {
    pub w: f32,
    pub h: f32,
}

/// 矩形（DIP）。左・上は含み、右・下は含まない。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RectDip {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl RectDip {
    pub fn right(&self) -> f32 {
        self.x + self.w
    }

    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }

    /// 点が矩形内か（右・下の辺は含まない）。
    pub fn contains(&self, p: PointDip) -> bool {
        p.x >= self.x && p.x < self.right() && p.y >= self.y && p.y < self.bottom()
    }

    /// 共有する面積があるか（辺が接するだけ・空の矩形なら false）。
    pub fn intersects(&self, o: &RectDip) -> bool {
        if self.w <= 0.0 || self.h <= 0.0 || o.w <= 0.0 || o.h <= 0.0 {
            return false;
        }
        self.x < o.right() && o.x < self.right() && self.y < o.bottom() && o.y < self.bottom()
    }
}

/// 色 0xRRGGBB（不透明のみ：ADR-019）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Color(pub u32);

/// フォントの役割。Ui＝Segoe UI 9 pt（S-01）。Editor＝Cascadia Mono 11 pt、無ければ Consolas
/// （TBL-001、A-005。単位 #2 で追加）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FontRole {
    Ui,
    Editor,
    /// 統合ターミナル（設定画面で Editor と別に選べる：feature 014）。
    Terminal,
}

/// 1 つの役割のフォント指定（ファミリー名と pt）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FontSpec {
    pub family: String,
    pub size_pt: u8,
}

/// Editor・Terminal のフォント設定。既定は両方 Cascadia Mono 11 pt。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FontConfig {
    pub editor: FontSpec,
    pub terminal: FontSpec,
}

impl Default for FontConfig {
    fn default() -> Self {
        let spec = FontSpec {
            family: "Cascadia Mono".to_owned(),
            size_pt: 11,
        };
        Self {
            editor: spec.clone(),
            terminal: spec,
        }
    }
}

/// 設定画面の一覧に出すフォントファミリー（`mono`＝等幅）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FontFamily {
    pub name: String,
    pub mono: bool,
}

/// 設定画面の入力値（文字列のまま。検証は `settings_apply` 側）。
/// `theme`＝0 System／1 Light／2 Dark、`eol`＝0 LF／1 CRLF。
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct SettingsForm {
    pub theme: u8,
    pub editor_font: String,
    pub editor_size: String,
    pub eol: u8,
    pub terminal_font: String,
    pub terminal_size: String,
    pub shell: String,
    pub exclude: String,
}

/// 設定画面のコントロールの種類（エラーの場所の指定に使う）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsControl {
    Theme,
    EditorFont,
    EditorSize,
    Eol,
    TerminalFont,
    TerminalSize,
    Shell,
    Exclude,
}

/// ［適用］［OK］［既定に戻す］への返事。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SettingsReply {
    Applied,
    Invalid {
        control: SettingsControl,
        line: Option<u32>,
        msg: TaskSpec,
    },
    SaveFailed {
        msg: TaskSpec,
    },
    Reset {
        form: SettingsForm,
        save_failed: Option<TaskSpec>,
    },
}

/// 設定画面の文言一式（platform-win32 は ui の文言に依存しない）。
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct SettingsTexts {
    pub title: String,
    pub group_view: String,
    pub group_editor: String,
    pub group_terminal: String,
    pub group_workspace: String,
    pub label_theme: String,
    pub label_editor_font: String,
    pub label_editor_size: String,
    pub label_eol: String,
    pub label_terminal_font: String,
    pub label_terminal_size: String,
    pub label_shell: String,
    pub label_exclude: String,
    pub units: String,
    pub browse: String,
    pub reset: String,
    pub ok: String,
    pub cancel: String,
    pub apply: String,
    pub browse_title: String,
    pub theme_items: [String; 3],
    pub eol_items: [String; 2],
    /// ［参照］のファイル種類（表示名, パターン）。
    pub exe_filter: (String, String),
}

/// 設定の状態の観測値（測定モードの probe 用。文字列はハッシュのみ）。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SettingsProbe {
    pub theme: u8,
    pub dark: bool,
    pub editor_font_hash: u64,
    pub editor_size: u8,
    pub terminal_font_hash: u64,
    pub terminal_size: u8,
    pub eol: u8,
    pub shell_hash: u64,
    pub exclude_len: u32,
    pub unsaved: bool,
    pub applies: u32,
    pub saves: u32,
    pub save_failures: u32,
    pub dialog_open: bool,
    pub notice: String,
    pub editor_line_h: f32,
    pub editor_digit_w: f32,
    pub terminal_cell_w: f32,
    pub terminal_cell_h: f32,
    pub font_sets: u32,
    pub full_invalidations: u32,
    pub load_us: u32,
}

/// キー入力。`composing`＝IME 変換中。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyEvent {
    pub vk: u16,
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub repeat: bool,
    pub composing: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseKind {
    Down,
    Up,
    Move,
    DoubleClick,
    /// ホイール（単位 #2、R-09）。`delta` は 1 ノッチ＝120。`horizontal`＝横ホイール、
    /// または Shift＋縦ホイール。`button` は意味を持たない（`Middle` を入れる）。
    Wheel {
        delta: i16,
        horizontal: bool,
    },
    /// マウスがウィンドウから出た（単位 #4、R-09）。`button` は意味を持たない（`Left`）、
    /// `pos` は最後の位置。`track_mouse` で要求したときだけ届く。
    Leave,
    /// マウスが止まった（`track_mouse(true)` の要求への 1 回きりの通知）。`button` は意味を持たない
    /// （`Left`）、`pos` は通知時の位置。
    Hover,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
}

/// マウス入力。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MouseEvent {
    pub kind: MouseKind,
    pub button: MouseButton,
    pub pos: PointDip,
    pub ctrl: bool,
    pub shift: bool,
    /// メッセージの時刻（ms、`GetMessageTime`）。クリック回数の判定に使う（単位 #2）。
    pub time_ms: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CursorShape {
    Arrow,
    SizeWE,
    SizeNS,
    /// エディタの本文の上（FR-008、単位 #2）。
    IBeam,
}

// ---------------------------------------------------------------------------
// 単位 #2 の追加（specs/002-text-editing-basics/contracts/platform-ui-ext.md）

/// タイマーの番号。1＝エディタの自動スクロール、3＝続きの構文解析（単位 #6。ui が割り当て）。
pub type TimerId = u32;

/// フォントの測定値（DIP）。`line_h` は現在の DPI の物理ピクセルに丸めた値（R-07）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FontMetrics {
    pub line_h: f32,
    pub ascent: f32,
    pub digit_w: f32,
    pub space_w: f32,
}

/// レイアウトのキャッシュのキー。`owner` の値は [`layout_owner`] の定数・関数だけで作る。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LayoutKey {
    pub owner: u32,
    pub line: u64,
    pub revision: u64,
}

/// `LayoutKey::owner` の割り当て表（単位 #4 で 1 か所にまとめた：specs/004-tab-management A-017）。
///
/// 下位 8 ビットが種類（タグ）、上位 24 ビットが種類ごとの番号。
///
/// | 値 | 用途 | 単位 |
/// | -- | -- | -- |
/// | `(n << 8) \| 0x01`（n＝1〜0xFF_FFFE） | エディタの本文（n はタブの番号。[`text_owner`]） | #2・#4 |
/// | `0x02` | 行番号（全タブで共有） | #2 |
/// | `0x03` | IME の未確定文字列の行 | #5 |
/// | `(n << 8) \| 0x04`（n＝セッションの番号、1 ウィンドウ 1 つなので 0） | ターミナルの行（`line` は行の通し番号。[`terminal_owner`]） | #12 |
/// | `0xFFFF_FF01` ／ `0xFFFF_FF02` | 検索バーの入力欄（検索・置換） | #7 |
/// | `0xFFFF_FF03` | ファイル名検索の入力欄（[`QUICK_OPEN_INPUT`]） | #8 |
/// | `0xFFFF_FF04` | 単位 #9：ツリーの名前入力（[`TREE_NAME_INPUT`]） | #9 |
/// | `0xFFFF_FF05` | ステータスバーのカーソル位置（[`STATUS_CURSOR`]） | 調査項目（PWS の増加） |
/// | `0xFFFF_FF06` | ソース管理パネルのコミットメッセージ入力欄（[`SC_COMMIT_INPUT`]） | #23 |
/// | `0xFFFF_FF07` | ブランチ切替・作成オーバーレイの絞り込み入力欄（[`BRANCH_PICKER_INPUT`]） | #23 |
/// | `0xFFFF_FF08` | Stash オーバーレイの入力欄（[`STASH_PICKER_INPUT`]） | #24 |
/// | `0xFFFF_FFxx`（xx＝09〜FF） | 予約（UI の入力欄など。新しい値はここに足す） | — |
///
/// タブの番号は上位 24 ビットの `1..=0xFF_FFFE` に折り返す（0xFF_FFFF は予約域なので使わない）ため、
/// 本文の値が他の用途と重ならない。折り返しで同じ値になっても、同じキーに別のテキストが来たら
/// 作り直す（`LayoutHandle` の契約）ので表示は正しい。
pub mod layout_owner {
    /// 本文のタグ（タブ番号 0 の値と同じ）。
    pub const TEXT: u32 = 0x01;
    /// 行番号。
    pub const NUMBER: u32 = 0x02;
    /// IME の未確定文字列（単位 #5）。
    pub const IME: u32 = 0x03;
    /// ターミナルの行（単位 #12）。下位 8 ビット 0x04、上位はセッションの番号（1 ウィンドウ 1 つなので 0）。
    pub const TERMINAL: u32 = 0x04;
    /// 検索バーの「検索」入力欄（単位 #7）。
    pub const FIND_INPUT: u32 = 0xFFFF_FF01;
    /// 検索バーの「置換」入力欄（単位 #7）。
    pub const REPLACE_INPUT: u32 = 0xFFFF_FF02;
    /// ファイル名検索（Ctrl+P）の入力欄（単位 #8、A-017）。
    pub const QUICK_OPEN_INPUT: u32 = 0xFFFF_FF03;
    /// ツリーの名前入力（新規作成・名前の変更：単位 #9、contracts/platform-fileops-recycle.md §3）。
    pub const TREE_NAME_INPUT: u32 = 0xFFFF_FF04;
    /// ステータスバーのカーソル位置「行 N, 列 M」。打鍵ごとに変わるので文字列のキャッシュに入れず、
    /// 1 つの枠を使い回す（文字列ごとに入れると UI のキャッシュが打鍵ごとに数 KB 増えた）。
    pub const STATUS_CURSOR: u32 = 0xFFFF_FF05;
    /// ソース管理パネルのコミットメッセージ入力欄（単位 #23）。
    pub const SC_COMMIT_INPUT: u32 = 0xFFFF_FF06;
    /// ブランチ切替・作成オーバーレイの絞り込み入力欄（単位 #23）。
    pub const BRANCH_PICKER_INPUT: u32 = 0xFFFF_FF07;
    /// Stash オーバーレイの入力欄（単位 #24）。
    pub const STASH_PICKER_INPUT: u32 = 0xFFFF_FF08;
    /// UI の入力欄などの予約域の先頭（`0xFFFF_FF00..=0xFFFF_FFFF`）。本文の値はこの域に入らない。
    pub const RESERVED_UI_BASE: u32 = 0xFFFF_FF00;

    /// タブ `tab`（`TabId` の値）の本文の値。`tab == 0` は [`TEXT`]。
    pub const fn text_owner(tab: u32) -> u32 {
        // 1..=0xFF_FFFE に折り返す（0 はそのまま 0）
        let n = if tab == 0 {
            0
        } else {
            (tab - 1) % 0x00FF_FFFE + 1
        };
        TEXT | (n << 8)
    }

    /// セッション `n` のターミナルの行の値（`n` は `1..=0xFF_FFFE` に折り返す：予約域に入らない）。
    pub const fn terminal_owner(n: u32) -> u32 {
        TERMINAL | ((n % 0x00FF_FFFE) << 8)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn text_owners_never_collide_with_other_owners() {
            for tab in [0u32, 1, 2, 3, 255, 256, 0x00FF_FFFE, 0x00FF_FFFF, u32::MAX] {
                let o = text_owner(tab);
                assert_eq!(o & 0xFF, TEXT, "tab {tab}");
                assert!(o < RESERVED_UI_BASE, "tab {tab}");
                assert!(
                    ![
                        NUMBER,
                        IME,
                        TERMINAL,
                        FIND_INPUT,
                        REPLACE_INPUT,
                        QUICK_OPEN_INPUT,
                        TREE_NAME_INPUT,
                        STATUS_CURSOR,
                        SC_COMMIT_INPUT,
                        BRANCH_PICKER_INPUT,
                        STASH_PICKER_INPUT
                    ]
                    .contains(&o)
                );
            }
            assert_eq!(text_owner(1), 0x101);
            assert_eq!(text_owner(0x00FF_FFFF), 0x101); // 折り返し
            // UI の入力欄は予約域の中で互いに重ならない
            let ui = [
                FIND_INPUT,
                REPLACE_INPUT,
                QUICK_OPEN_INPUT,
                TREE_NAME_INPUT,
                STATUS_CURSOR,
                SC_COMMIT_INPUT,
                BRANCH_PICKER_INPUT,
                STASH_PICKER_INPUT,
            ];
            for (i, a) in ui.iter().enumerate() {
                assert!(*a > RESERVED_UI_BASE);
                assert!(!ui[i + 1..].contains(a));
            }
            assert_eq!(TREE_NAME_INPUT, 0xFFFF_FF04);
            assert_eq!(SC_COMMIT_INPUT, 0xFFFF_FF06);
            assert_eq!(BRANCH_PICKER_INPUT, 0xFFFF_FF07);
            assert_eq!(STASH_PICKER_INPUT, 0xFFFF_FF08);
            // ターミナル（単位 #12）：下位 8 ビット 0x04、本文（0x01）・予約域と重ならない
            for n in [0u32, 1, 2, 0x00FF_FFFD, 0x00FF_FFFE, 0x00FF_FFFF, u32::MAX] {
                let o = terminal_owner(n);
                assert_eq!(o & 0xFF, TERMINAL, "n {n}");
                assert_ne!(o & 0xFF, TEXT);
                assert!(o < RESERVED_UI_BASE, "n {n}");
            }
            assert_eq!(terminal_owner(0), 0x04);
            assert_eq!(terminal_owner(1), 0x104);
        }
    }
}

/// 描画用のレイアウトへの参照（不透明）。キャッシュから消えていたら `draw_shaped` が
/// `text` から作り直す。同じキーで別のテキストが来たら作り直す。
#[derive(Clone, Debug, PartialEq)]
pub struct LayoutHandle {
    pub key: LayoutKey,
    pub font: FontRole,
    pub text: String,
}

/// 1 行の整形結果。
#[derive(Clone, Debug, PartialEq)]
pub struct ShapedLine {
    pub handle: LayoutHandle,
    /// 行の幅（DIP）。
    pub width: f32,
    /// (表示テキストの UTF-8 オフセット, x DIP)。0 と末尾を含み、オフセット昇順。
    /// DirectWrite のクラスタ境界（Fake では書記素境界）。
    pub stops: Vec<(u32, f32)>,
}

impl ShapedLine {
    /// 整形に失敗したときの空の行（M-030 §6）。
    pub fn empty(key: LayoutKey, font: FontRole) -> Self {
        Self {
            handle: LayoutHandle {
                key,
                font,
                text: String::new(),
            },
            width: 0.0,
            stops: vec![(0, 0.0)],
        }
    }
}

/// 色の範囲（単位 #6 の構文ハイライト：specs/006-syntax-highlight/contracts/platform-render-color.md §1）。
///
/// - `from..to` は `ShapedLine.handle.text`（表示用テキスト：制御文字の記号への置き換え後・長い行の窓の
///   先頭からの相対）の UTF-8 のバイト位置。`from < to`、文字境界。
/// - 1 回の `draw_shaped` に渡す列は昇順で重ならない。範囲外は `text.len()` に切り詰める。
/// - 範囲の外は `draw_shaped` の `default` の色。空の列は色を付けない（単位 #2 と同じ）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColorRun {
    pub from: u32,
    pub to: u32,
    pub color: Color,
}

/// 測定用の状態の要約（`ULIDE_PERF_READY` があるときだけ使う：perf-cli.md §3、A-017）。
/// 内容そのものは含めない（原則 V）。行・列・先頭行は 1 始まり。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct EditorProbe {
    /// 内容全体の FNV-1a。
    pub hash: u64,
    pub len: usize,
    pub lines: usize,
    pub line: usize,
    pub col: usize,
    /// 選択（バイト位置、from ≤ to）。
    pub sel: (usize, usize),
    pub top: usize,
    pub dpi: u32,
    /// 要求された行のバイト数（改行を除く）と FNV-1a。行 0 なら 0。
    pub line_len: usize,
    pub line_hash: u64,
    /// 本文の左端・上端（クライアント座標の DIP）と行の高さ（DIP）。E2E のクリック位置・画素の判定に使う。
    pub text_left: f32,
    pub text_top: f32,
    pub line_h: f32,
    /// IME の状態（単位 #5）。
    pub ime: ImeProbe,
    /// 構文ハイライトの状態（単位 #6：contracts/perf-cli.md §4）。
    pub syntax: SyntaxProbe,
}

/// 測定用の構文ハイライトの状態（単位 #6：specs/006-syntax-highlight/contracts/perf-cli.md §4）。
/// トークン・内容は含めない（原則 V）。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SyntaxProbe {
    /// アクティブなタブの `Highlighter` が Rust か（false＝plain）。
    pub rust: bool,
    /// 続きの解析を予約中か（`EditorView` の `syntax_pending.is_some()`）。
    pub pending: bool,
}

/// 測定用の IME の状態（単位 #5：contracts/perf-cli.md §5）。内容そのものは含めない（原則 V）。
/// `caret`／`line` は `ImeControl::set_caret` に最後に渡した矩形（物理ピクセル、クライアント座標、[x,y,w,h]）。
/// `enabled` は platform が実際の値を埋める（型の既定は false）。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ImeProbe {
    pub composing: bool,
    /// 変換中の文字列のバイト数と FNV-1a。
    pub comp_len: usize,
    pub comp_hash: u64,
    /// 変換中のカーソル（バイト）。
    pub cursor: usize,
    pub caret: [i32; 4],
    pub line: [i32; 4],
    pub enabled: bool,
}

// ---------------------------------------------------------------------------
// 単位 #3 の追加（specs/003-file-open-save/contracts/platform-fs-dialogs.md §2〜§4）

/// TaskDialog のアイコン（M-020 §5）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskIcon {
    Info,
    Warning,
    Error,
}

/// TaskDialog の内容（M-020 §5、M-025 §4.1）。`buttons` は (ID, 表示名)。表示名の `&` の次の文字が
/// アクセスキー（例「上書きする(&O)」）。`on_cancel` があれば Esc・× でその ID を返す。
/// `title` はウィンドウのタイトル（製品名。M-020 §5 への追加：platform-win32 が ui の文言に依存しないため）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskSpec {
    pub icon: TaskIcon,
    pub title: String,
    pub main: String,
    pub content: String,
    pub expanded: Option<String>,
    pub buttons: Vec<(u32, String)>,
    pub default: u32,
    pub on_cancel: Option<u32>,
}

/// ファイル選択の種類（M-020 §5）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PickKind {
    OpenFile,
    OpenFolder,
    SaveFile,
}

/// ファイル選択の内容（M-020 §5、IF-007 §3）。`types` は (表示名, パターン「*.txt;*.md」)。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PickSpec {
    pub kind: PickKind,
    pub title: String,
    pub initial_folder: Option<PathBuf>,
    pub file_name: Option<String>,
    pub types: Vec<(String, String)>,
}

/// ファイル選択の結果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PickResult {
    Selected(PathBuf),
    Cancelled,
}

/// 後回しで実行するダイアログ（R-07）。`tag` は呼び出し側が結果の照合に使う。
// Settings は設定画面を開くときだけ作る（まれ）ので、大きさの差は許す。
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DialogRequest {
    Task {
        spec: TaskSpec,
        tag: u32,
    },
    Pick {
        spec: PickSpec,
        tag: u32,
    },
    Settings {
        form: SettingsForm,
        texts: SettingsTexts,
        tag: u32,
    },
}

impl DialogRequest {
    pub fn tag(&self) -> u32 {
        match self {
            DialogRequest::Task { tag, .. }
            | DialogRequest::Pick { tag, .. }
            | DialogRequest::Settings { tag, .. } => *tag,
        }
    }
}

/// ダイアログの結果。`Button` は TaskDialog の押されたボタン（Esc は `on_cancel` の ID）、
/// `Picked` はファイル選択のパス、`Cancelled` はファイル選択の取り消し、`Failed` は表示の失敗。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DialogResult {
    Button(u32),
    Picked(PathBuf),
    Cancelled,
    Failed(PlatformError),
}

/// UI スレッドを起こす（M-020 §4.1：`PostMessageW(WM_APP_NOTIFY)`）。どのスレッドからでも呼べる。
pub trait UiWaker: Send + Sync {
    fn wake(&self);
}

/// 何もしない `UiWaker`（`Window::waker` の既定）。
pub struct NoopWaker;

impl UiWaker for NoopWaker {
    fn wake(&self) {}
}

/// 測定用の文書の要約（`ULIDE_PERF_READY` があるときだけ：単位 #3 の contracts/perf-cli.md §4）。
/// パス・内容は含めない（原則 V）。`name` は表示名。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DocProbe {
    pub name: String,
    pub dirty: bool,
    pub ro: bool,
    pub enc: &'static str,
    pub eol: &'static str,
    pub loading: bool,
    pub saving: bool,
    /// 表示中（要求中）のダイアログの ID（「C-005」「E-101」など）
    pub dialog: Option<&'static str>,
    /// E- のときの `ErrorKind` の名前
    pub dialog_kind: Option<&'static str>,
    /// ステータスバーの通知の ID（「I-006」など）
    pub notice: Option<&'static str>,
    // ---- 単位 #9 の追加（contracts/perf-cli.md §5。文言・パスは含めない：原則 V） ----
    /// 削除の確認（C-007）の対象がフォルダか
    pub dialog_folder: Option<bool>,
    /// 削除の確認（C-007）の未保存のタブの数
    pub dialog_unsaved: Option<usize>,
    /// E-202 の理由（`NameReason` の名前：「InvalidChar」「Reserved」など）
    pub dialog_reason: Option<&'static str>,
    /// 直前に「パスのコピー」で書いたクリップボードの文字数（中身は道具が OS から読む）
    pub clipboard_len: Option<usize>,
}

/// 測定用のタブの 1 つ（単位 #4：contracts/perf-cli.md §4）。`name` は表示名だけ（パス・内容は含めない：原則 V）。
#[derive(Clone, Debug, PartialEq)]
pub struct TabProbeItem {
    pub id: u32,
    pub name: String,
    pub dirty: bool,
    pub ro: bool,
    /// タブの計算上の矩形（DIP。表示域の外のものも含む）
    pub rect: RectDip,
    /// ディスク上に無い（EX-019：単位 #9）
    pub missing: bool,
    pub conflict: bool,
    pub confirm_next: bool,
    pub hash: Option<u64>,
    /// ツールチップのパスの親フォルダの名前（最後の 1 要素だけ。パス全体は含めない：原則 V、単位 #9）
    pub tooltip_dir: String,
}

/// 測定用のタブバーの要約（`ULIDE_PERF_READY` があるときだけ：perf-cli.md §4）。矩形・`scroll` は DIP
/// （物理ピクセルへの変換は platform-win32 が行う）。
#[derive(Clone, Debug, PartialEq)]
pub struct TabsProbe {
    pub tabs: Vec<TabProbeItem>,
    pub active: Option<u32>,
    pub scroll: f32,
    pub max_scroll: f32,
    pub arrows: bool,
    /// タブの表示域
    pub view: RectDip,
    pub arrow_left: Option<RectDip>,
    pub arrow_right: Option<RectDip>,
    /// マウスが乗っているタブ（番号、閉じるボタンの上か）
    pub hover: Option<(u32, bool)>,
    pub tooltip: Option<u32>,
    /// 閉じる確認（C-004）の対象のタブ
    pub dialog_target: Option<u32>,
    /// 終了の流れ（単位 #14）：0＝なし、1＝未保存の確認（C-001）、2＝保存中、3＝実行中の確認（C-002）
    pub exiting: u8,
}

// ---------------------------------------------------------------------------
// 単位 #5 の追加（specs/005-clipboard-ime/contracts/platform-ime-clipboard.md §1）

/// 変換中の文字列の文節。`range` は `Composition::text` 内のバイト範囲、`target`＝変換対象（太線）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Clause {
    pub range: Range<usize>,
    pub target: bool,
}

/// 変換中の文字列。`cursor` は `text` 内のバイト位置（書記素境界に丸めない：IME の示すまま）。
/// `clauses` は `text` を隙間なく覆う昇順の範囲（区切りが無ければ全体で 1 つ）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Composition {
    pub text: String,
    pub clauses: Vec<Clause>,
    pub cursor: usize,
}

/// IME からの通知。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImeEvent {
    Composition(Composition),
    Commit(String),
    End,
}

/// クリップボード。UI スレッドから同期で呼ぶ。
pub trait Clipboard {
    /// `CF_UNICODETEXT` が無ければ Ok(None)。最初の NUL まで、不正なサロゲートは U+FFFD。改行は変換しない（M-44）。
    fn get_text(&self) -> Result<Option<String>, PlatformError>;
    /// LF・CRLF を CRLF にそろえて置く（単独の CR はそのまま：M-44）。開けない → `Locked`、確保失敗 → `Internal`。
    fn set_text(&self, s: &str) -> Result<(), PlatformError>;
}

/// IME への指示。
pub trait ImeControl {
    /// キャレットの矩形と、その行の本文の矩形（候補の除外範囲）。DIP、クライアント座標。変換中でなければ保持だけ。
    fn set_caret(&self, caret: RectDip, line: RectDip);
    /// 変換中なら確定させる。後回しの処理（ハンドラーから戻った後に実行。結果は `ime(Commit)` で届く）。
    fn complete(&self);
    /// 文字入力を受け付ける領域か。前回と同じ値なら何もしない。
    fn enable(&self, on: bool);
}

/// `Window::clipboard` の既定（get → Ok(None)、set → Err(Internal)）。
pub struct NoClipboard;

impl Clipboard for NoClipboard {
    fn get_text(&self) -> Result<Option<String>, PlatformError> {
        Ok(None)
    }
    fn set_text(&self, _s: &str) -> Result<(), PlatformError> {
        Err(PlatformError::new(ErrorKind::Internal, 0, None))
    }
}

/// `Window::ime` の既定（何もしない）。
pub struct NoIme;

impl ImeControl for NoIme {
    fn set_caret(&self, _caret: RectDip, _line: RectDip) {}
    fn complete(&self) {}
    fn enable(&self, _on: bool) {}
}

/// テキストの整形（描画の外でも使える：R-05）。`&self` で呼べ、UI スレッド専用。
pub trait TextShaper {
    /// 現在の DPI での値。
    fn font_metrics(&self, font: FontRole) -> FontMetrics;
    /// 1 行（改行を含まない）を整形する。折り返しなし、Editor のタブ位置は 4 × `space_w`。
    /// 同じ `key`・同じ `text` ならキャッシュを返す。失敗は `ShapedLine::empty`。
    fn shape_line(&self, key: LayoutKey, text: &str, font: FontRole) -> ShapedLine;
    /// 桁の格子に合わせた 1 行（単位 #12）。`cells[i]` は `text` の i 番目の文字のセル数（0・1・2）、
    /// `bold` は太字の範囲（UTF-8 のバイト位置）。既定の実装は `shape_line`。
    fn shape_grid_line(
        &self,
        key: LayoutKey,
        text: &str,
        font: FontRole,
        cell_w: f32,
        cells: &[u8],
        bold: &[(u32, u32)],
    ) -> ShapedLine {
        let _ = (cell_w, cells, bold);
        self.shape_line(key, text, font)
    }
    /// `Renderer::measure_text` と同じ値。
    fn measure(&self, text: &str, font: FontRole) -> SizeDip;
    /// `owner` の整形結果をキャッシュから捨てる（単位 #4：閉じたタブの行。research R-13）。既定は何もしない。
    fn forget_owner(&self, _owner: u32) {}
}

/// `Window::shaper` の既定（1 文字 8 DIP の等幅。実装が `shaper` を持たない場合だけ使う）。
pub struct MonoShaper;

impl TextShaper for MonoShaper {
    fn font_metrics(&self, _font: FontRole) -> FontMetrics {
        FontMetrics {
            line_h: 20.0,
            ascent: 15.0,
            digit_w: 8.0,
            space_w: 8.0,
        }
    }
    fn shape_line(&self, key: LayoutKey, text: &str, font: FontRole) -> ShapedLine {
        let mut stops = Vec::with_capacity(text.len() + 1);
        let mut x = 0.0;
        for (i, _) in text.char_indices() {
            stops.push((i as u32, x));
            x += 8.0;
        }
        stops.push((text.len() as u32, x));
        ShapedLine {
            handle: LayoutHandle {
                key,
                font,
                text: text.to_owned(),
            },
            width: x,
            stops,
        }
    }
    fn measure(&self, text: &str, _font: FontRole) -> SizeDip {
        SizeDip {
            w: text.chars().count() as f32 * 8.0,
            h: 20.0,
        }
    }
}

/// ポップアップメニュー。`anchor`＝見出しの左下。
#[derive(Clone, Debug, PartialEq)]
pub struct PopupMenu {
    pub items: Vec<PopupEntry>,
    pub anchor: PointDip,
}

#[derive(Clone, Debug, PartialEq)]
pub enum PopupEntry {
    Item {
        id: u32,
        label: String,
        access: Option<char>,
        shortcut: Option<String>,
        enabled: bool,
    },
    Separator,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MenuStyle {
    pub bg: Color,
    pub fg: Color,
    pub hover: Color,
    pub disabled: Color,
}

/// メニューの結果。←→ は MSGF_MENU フックから来る。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuOutcome {
    Selected(u32),
    Cancelled,
    MoveLeft,
    MoveRight,
}

/// ウィンドウ操作（ハンドラーの各呼び出しに `&dyn Window` で渡される）。
pub trait Window {
    /// Editor・Terminal のフォントを替える（無効化は呼び出し側）。
    fn set_fonts(&self, _f: &FontConfig) {}
    /// None＝全体。すぐには描かない。
    fn invalidate(&self, rect: Option<RectDip>);
    fn client_size(&self) -> SizeDip;
    /// 0 なら 96。
    fn dpi(&self) -> u32;
    fn set_title(&self, s: &str);
    fn set_cursor(&self, c: CursorShape);
    fn capture(&self, on: bool);
    /// 失敗は無視。
    fn set_dark_titlebar(&self, dark: bool);
    /// 後回しの処理：ハンドラーから戻った後に表示し、結果は `menu_result` で返る。
    fn popup_menu(&self, m: PopupMenu, style: MenuStyle);
    /// 後回しの処理：ハンドラーから戻った後にウィンドウを破棄する。
    fn close(&self);

    // ---- 単位 #2 の追加（既定の実装付き：platform-ui-ext.md §3） ----

    /// テキストの整形（描画の外でも使える）。
    fn shaper(&self) -> &dyn TextShaper {
        &MonoShaper
    }
    /// `SetTimer`。エディタの自動スクロール中だけ使う（ASM-101）。
    fn set_timer(&self, _id: TimerId, _ms: u32) {}
    /// `KillTimer`。
    fn kill_timer(&self, _id: TimerId) {}
    /// `TrackMouseEvent`（単位 #4、R-09）。`hover=false`：`TME_LEAVE` のみ。`hover=true`：
    /// `TME_HOVER | TME_LEAVE`（`dwHoverTime = HOVER_DEFAULT`）。どちらも 1 回きりで、通知が届くと解除される。
    fn track_mouse(&self, _hover: bool) {}
    /// `GetDoubleClickTime`。
    fn double_click_ms(&self) -> u32 {
        500
    }
    /// `SM_CXDOUBLECLK`／`SM_CYDOUBLECLK`（DIP）。
    fn double_click_size(&self) -> SizeDip {
        SizeDip { w: 4.0, h: 4.0 }
    }
    /// `SPI_GETWHEELSCROLLLINES`。失敗は 3、`WHEEL_PAGESCROLL`（u32::MAX）はそのまま返す。
    fn wheel_scroll_lines(&self) -> u32 {
        3
    }

    // ---- 単位 #3 の追加（既定の実装付き：contracts/platform-fs-dialogs.md §2〜§4） ----

    /// 後回しの処理：ハンドラーから戻った後に 1 件ずつ（FIFO）ダイアログを表示し、結果は
    /// `WindowHandler::dialog_done` で返る。
    fn request_dialog(&self, _req: DialogRequest) {}
    /// ワーカーから UI スレッドを起こす（`WindowHandler::notified` が呼ばれる）。
    fn waker(&self) -> Arc<dyn UiWaker> {
        Arc::new(NoopWaker)
    }
    /// 測定用：次の描画の `EndPaint` の直後に `<ULIDE_PERF_READY>.opened` を立てる（M-54）。
    fn signal_opened(&self) {}
    /// 測定用：読み込みの結果を UI が受け取った時刻（QPC）を記録する（probe の `load_done_qpc`）。
    fn mark_load_done(&self) {}

    // ---- 単位 #5 の追加（既定の実装付き：contracts/platform-ime-clipboard.md §2） ----

    /// クリップボード（所有ウィンドウはこのウィンドウ）。
    fn clipboard(&self) -> &dyn Clipboard {
        &NoClipboard
    }
    /// IME の制御。
    fn ime(&self) -> &dyn ImeControl {
        &NoIme
    }

    // ---- 単位 #6 の追加（既定の実装付き：specs/006-syntax-highlight/contracts/platform-render-color.md §2） ----

    /// 入力メッセージ（キー・マウス）がキューに待っているか（続きの構文解析を入力の後に回す：R-11）。既定 false。
    fn input_pending(&self) -> bool {
        false
    }

    // ---- 単位 #8 の追加（既定は何もしない：specs/008-workspace-file-tree/contracts/platform-fs-listdir.md §2） ----

    /// 測定用：次の `EndPaint` の直後の QPC を種類ごとに記録する（probe の `marks`）。
    /// `ULIDE_PERF_READY` が無ければ何もしない。
    fn mark_perf(&self, _m: PerfMark) {}
}

/// 測定用の時刻の印の種類（単位 #8、R-14）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PerfMark {
    /// フォルダの列挙の塊・完了を反映した
    TreeListed,
    /// 名前一覧の作成が終わった（Complete／Truncated）
    IndexDone,
    /// ファイル名検索の候補を更新した
    Candidates,
    /// ツリーのファイル操作（作成・名前変更・削除・名前入力）の結果を反映した（単位 #9）
    TreeOp,
    /// 外部変更をタブまたはツリーに反映した（単位 #10）。
    FsApply,
}

/// 描画器（`WindowHandler::paint` の間だけ有効）。
pub trait Renderer {
    fn fill_rect(&mut self, r: RectDip, c: Color);
    /// 1 行（折り返しなし）。
    fn draw_text(&mut self, s: &str, font: FontRole, origin: PointDip, c: Color);
    fn measure_text(&mut self, s: &str, font: FontRole) -> SizeDip;
    /// 再利用しない短命なラベルを描く。
    fn draw_transient_text(&mut self, s: &str, font: FontRole, origin: PointDip, c: Color) {
        self.draw_text(s, font, origin, c);
    }
    /// 再利用しない短命なラベルの大きさを測る。
    fn measure_transient_text(&mut self, s: &str, font: FontRole) -> SizeDip {
        self.measure_text(s, font)
    }
    fn draw_line(&mut self, a: PointDip, b: PointDip, c: Color, width: f32);
    /// 矩形 `r` の内側に太さ `width` の枠を引く（外へははみ出さない）。
    fn stroke_rect(&mut self, r: RectDip, c: Color, width: f32);
    /// 整形済みの 1 行を描く（`origin`＝行の左上）。`runs` の範囲は `default` の代わりにその色
    /// （単位 #2 では空）。既定の実装はテキストを `draw_text` で描く。
    fn draw_shaped(
        &mut self,
        line: &ShapedLine,
        origin: PointDip,
        default: Color,
        runs: &[ColorRun],
    ) {
        let _ = runs;
        self.draw_text(&line.handle.text, line.handle.font, origin, default);
    }
}

/// 表示環境の問い合わせ（ウィンドウ作成前に呼べる）。
pub trait Display {
    /// アプリのライトテーマ設定。読めなければ None（→ライト）。
    fn apps_use_light_theme(&self) -> Option<bool>;
    /// 名前のフォントがあるか。確かめられないときは true。
    fn font_exists(&self, _name: &str) -> bool {
        true
    }
    /// 全ファミリー（等幅が先、名前順）。
    fn font_families(&self) -> Vec<FontFamily> {
        Vec::new()
    }
}

/// ウィンドウのイベントを受ける側（ui／app が実装）。
pub trait WindowHandler {
    /// 設定画面の［適用］［OK］。
    fn settings_apply(&mut self, _win: &dyn Window, _form: SettingsForm) -> SettingsReply {
        SettingsReply::Applied
    }
    /// 設定画面の［既定に戻す］。
    fn settings_reset(&mut self, _win: &dyn Window) -> SettingsReply {
        SettingsReply::Applied
    }
    /// 設定の観測値（測定モードのみ）。
    fn probe_settings(&self) -> Option<SettingsProbe> {
        None
    }
    fn paint(&mut self, win: &dyn Window, r: &mut dyn Renderer, dirty: RectDip);
    fn resized(&mut self, win: &dyn Window, size: SizeDip);
    /// true＝処理済み（DefWindowProc に渡さない）。
    fn key_down(&mut self, win: &dyn Window, e: KeyEvent) -> bool;
    /// Alt 単独の判定に使う。
    fn key_up(&mut self, win: &dyn Window, e: KeyEvent) -> bool;
    fn mouse(&mut self, win: &dyn Window, e: MouseEvent);
    fn cursor_at(&self, p: PointDip) -> CursorShape;
    fn menu_result(&mut self, win: &dyn Window, r: MenuOutcome);
    /// WM_CLOSE（×・Alt+F4 の既定処理）。
    fn close_requested(&mut self, win: &dyn Window);

    // ---- 単位 #2 の追加（既定は何もしない：platform-ui-ext.md §5） ----

    /// WM_CHAR（サロゲート結合済み。0x20 未満・0x7F は渡さない：R-08）。
    fn char_input(&mut self, _win: &dyn Window, _text: &str) {}
    /// WM_DPICHANGED の手順 (4)（R-07）。`win.dpi()` は既に新しい値。
    fn dpi_changed(&mut self, _win: &dyn Window, _dpi: u32) {}
    /// WM_TIMER。
    fn timer(&mut self, _win: &dyn Window, _id: TimerId) {}
    /// WM_CAPTURECHANGED（ドラッグ・自動スクロールの解除）。
    fn capture_lost(&mut self, _win: &dyn Window) {}
    /// 測定時だけ（perf-cli.md §3）。`line`＝情報を求める行（1 始まり、0＝なし）。
    /// `dpi` は呼び出し側（platform-win32）が埋める。
    fn probe(&self, _line: usize) -> Option<EditorProbe> {
        None
    }

    // ---- 単位 #3 の追加（既定は何もしない：contracts/platform-fs-dialogs.md §2・§3） ----

    /// `Window::request_dialog` の結果。
    fn dialog_done(&mut self, _win: &dyn Window, _tag: u32, _r: DialogResult) {}
    /// `WM_APP_NOTIFY`（ワーカーの結果がチャネルにある）。
    fn notified(&mut self, _win: &dyn Window) {}
    /// 測定時だけ：文書の要約（probe の JSON に `doc`・`dialog`・`notice` として足す）。
    fn probe_doc(&self) -> Option<DocProbe> {
        None
    }
    /// 測定時だけ：タブバーの要約（probe の JSON に `tabs`・`active`・`tabbar` 等として足す：単位 #4）。
    fn probe_tabs(&self) -> Option<TabsProbe> {
        None
    }

    // ---- 単位 #5 の追加（既定は何もしない：contracts/platform-ime-clipboard.md §3） ----

    /// IME の変換中の文字列・確定・終了。
    fn ime(&mut self, _win: &dyn Window, _ev: ImeEvent) {}
    /// IMR_QUERYCHARPOSITION：変換中の文字列のバイト位置 `byte` の文字の矩形（DIP、クライアント座標）。
    /// 無ければ None。再整形してはならない（保持した整形結果を引くだけ：FR-027）。
    fn ime_char_rect(&self, _byte: usize) -> Option<RectDip> {
        None
    }
    /// WM_SETFOCUS（true）／WM_KILLFOCUS（false）。false の前に、変換中なら platform が確定を済ませている。
    fn focus_changed(&mut self, _win: &dyn Window, _focused: bool) {}

    // ---- 単位 #7 の追加（既定は何もしない：specs/007-find-replace/data-model.md §5） ----

    /// 測定時だけ：検索・置換バーの要約（probe の JSON に `find` として足す）。
    fn probe_find(&self) -> Option<FindProbe> {
        None
    }

    // ---- 単位 #8 の追加（既定は何もしない：specs/008-workspace-file-tree/data-model.md §1.2） ----

    /// 測定時だけ：ファイルツリーの要約（probe の JSON に `tree` として足す）。
    fn probe_tree(&self) -> Option<TreeProbe> {
        None
    }
    /// 測定時だけ：ファイル名検索の要約（probe の JSON に `quick_open` として足す）。
    fn probe_quick_open(&self) -> Option<QuickOpenProbe> {
        None
    }

    // ---- 単位 #9 の追加（既定は何もしない：specs/009-tree-file-ops/contracts/perf-cli.md §5） ----

    /// 測定時だけ：表示中（要求中）のポップアップメニューの要約（probe の JSON に `popup` として足す）。
    fn probe_popup(&self) -> Option<PopupProbe> {
        None
    }

    fn probe_watch(&self) -> Option<WatchProbe> {
        None
    }
    fn probe_conflict_bar(&self) -> Option<ConflictBarProbe> {
        None
    }
    fn perf_force_overflow(&mut self) {}

    // ---- 単位 #11 の追加（既定は何もしない：specs/011-recovery-errlog/data-model.md §1.4） ----

    /// `WM_QUERYENDSESSION`（M-021）：セッションの終了の前に、未保存の退避を済ませる機会。
    fn session_ending(&mut self, win: &dyn Window) {
        let _ = win;
    }
    /// 測定時だけ（`ULIDE_PERF_READY`）：故障の注入（`WM_APP + 0x54`）。`kind` は測定用の種類。
    fn perf_fault(&mut self, win: &dyn Window, kind: u32) {
        let _ = (win, kind);
    }
    /// 測定時だけ：退避・復元の要約（probe の JSON に `recovery` として足す）。
    fn probe_recovery(&self) -> Option<RecoveryProbe> {
        None
    }
    /// 測定時だけ：エラーログの要約（probe の JSON に `errlog` として足す）。
    fn probe_errlog(&self) -> Option<ErrlogProbe> {
        None
    }

    // ---- 単位 #12 の追加（既定は何もしない：specs/013-integrated-terminal/contracts/platform-pty.md §4） ----

    /// 測定時だけ（`ULIDE_PERF_READY`）：`WM_APP + 0x55`（`WM_PERF_TERM`）。`code` 1＝次の起動を失敗させる。
    fn perf_term(&mut self, _code: u32) {}
    /// 測定時だけ：ターミナルの要約（probe の JSON に `terminal` として足す）。
    fn probe_terminal(&self) -> Option<TerminalProbe> {
        None
    }

    // ---- 単位 #21 の追加（既定は何もしない：specs/021-git-status-indicators/contracts/perf-cli.md §1） ----

    /// 測定時だけ：Git 状態表示の要約（probe の JSON に `git` として足す）。
    fn probe_git(&self) -> Option<GitProbe> {
        None
    }
}

/// 測定時だけ：Git 状態表示の要約（単位 #21・#22・#23・#24。パス・ファイル内容・コミット本文・Stash 本文・認証情報は含めない：原則 V）。
#[derive(Clone, Debug, PartialEq)]
pub struct GitProbe {
    pub enabled: bool,
    pub active: bool,
    pub branch: String,
    pub detached: bool,
    pub initial: bool,
    /// `"none"` | `"merge"` | `"rebase"` | `"cherry_pick"` | `"revert"`
    pub operation: &'static str,
    pub dirty_count: usize,
    pub ahead: u32,
    pub behind: u32,
    pub status_text: String,
    pub tree_marked: usize,
    pub hunks: usize,
    pub hunk_added: usize,
    pub hunk_modified: usize,
    pub hunk_deleted: usize,
    pub refreshes: u64,
    pub diff_runs: u64,
    pub runner_calls: u64,
    /// アクティブタブが仮想差分タブか（単位 #22）
    pub active_is_diff: bool,
    /// 仮想差分タブのハンク数（単位 #22）
    pub diff_hunk_count: usize,
    /// 仮想差分タブの出力がサイズ上限で切り詰められたか（単位 #22）
    pub diff_truncated: bool,
    /// アクティブタブ内のマージコンフリクト件数（単位 #22）
    pub active_conflict_count: usize,
    /// 変更破棄の完了累計回数（単位 #22）
    pub discard_completed_count: u64,
    /// サイドバーがソース管理パネル表示か（単位 #23）
    pub sidebar_sc: bool,
    /// ソース管理パネルにフォーカスがあるか（単位 #23）
    pub sc_focused: bool,
    /// コミットメッセージ入力欄にフォーカスがあるか（単位 #23）
    pub sc_input_focused: bool,
    /// ステージ済み変更の件数（単位 #23）
    pub staged_count: usize,
    /// 未ステージ変更の件数（単位 #23）
    pub unstaged_count: usize,
    /// マージコンフリクトの件数（単位 #23）
    pub conflict_count: usize,
    /// コミットメッセージ入力欄の文字数（本文は出さない：原則 V、単位 #23）
    pub commit_chars: usize,
    /// コミット完了累計回数（単位 #23）
    pub commits_completed: u64,
    /// ステージ／アンステージ操作完了累計回数（単位 #23）
    pub stage_ops_completed: u64,
    /// ブランチ切替／作成完了累計回数（単位 #23）
    pub branch_switches_completed: u64,
    /// ブランチ切替オーバーレイが開いているか（単位 #23）
    pub branch_picker_open: bool,
    /// ブランチ切替オーバーレイの候補数（単位 #23）
    pub branch_picker_count: usize,
    /// 新規ブランチ作成行が選択可能か（単位 #23）
    pub branch_picker_can_create: bool,
    /// ブランチ名入力が不正か（単位 #23）
    pub branch_picker_invalid: bool,
    /// ステータスバーの Git 表示の矩形（DIP。非表示なら `(0.0, 0.0, 0.0, 0.0)`：単位 #23）
    pub status_git_rect: (f32, f32, f32, f32),
    /// Fetch / Pull / Push 完了累計回数（単位 #24）
    pub remote_ops_completed: u64,
    /// リモート同期実行中か（単位 #24）
    pub remote_busy: bool,
    /// Stash Push / Apply / Pop / Drop 完了累計回数（単位 #24）
    pub stash_ops_completed: u64,
    /// Stash オーバーレイが開いているか（単位 #24）
    pub stash_picker_open: bool,
    /// Stash オーバーレイの絞り込み後 Stash 件数（単位 #24）
    pub stash_picker_count: usize,
    /// Stash オーバーレイで保存可能か（単位 #24）
    pub stash_picker_can_save: bool,
    /// 履歴／Blame／コミット差分表示の完了累計回数（単位 #24）
    pub history_opens_completed: u64,
    /// アクティブタブの仮想ビュー種別（`"none" | "diff" | "history" | "blame" | "commit_diff"`：単位 #24）
    pub active_git_view: &'static str,
}

impl Default for GitProbe {
    fn default() -> Self {
        Self {
            enabled: false,
            active: false,
            branch: String::new(),
            detached: false,
            initial: false,
            operation: "none",
            dirty_count: 0,
            ahead: 0,
            behind: 0,
            status_text: String::new(),
            tree_marked: 0,
            hunks: 0,
            hunk_added: 0,
            hunk_modified: 0,
            hunk_deleted: 0,
            refreshes: 0,
            diff_runs: 0,
            runner_calls: 0,
            active_is_diff: false,
            diff_hunk_count: 0,
            diff_truncated: false,
            active_conflict_count: 0,
            discard_completed_count: 0,
            sidebar_sc: false,
            sc_focused: false,
            sc_input_focused: false,
            staged_count: 0,
            unstaged_count: 0,
            conflict_count: 0,
            commit_chars: 0,
            commits_completed: 0,
            stage_ops_completed: 0,
            branch_switches_completed: 0,
            branch_picker_open: false,
            branch_picker_count: 0,
            branch_picker_can_create: false,
            branch_picker_invalid: false,
            status_git_rect: (0.0, 0.0, 0.0, 0.0),
            remote_ops_completed: 0,
            remote_busy: false,
            stash_ops_completed: 0,
            stash_picker_open: false,
            stash_picker_count: 0,
            stash_picker_can_save: false,
            history_opens_completed: 0,
            active_git_view: "none",
        }
    }
}

/// 測定時だけ：ターミナルの要約（単位 #12。内容・パスは出さない：FR-040）。
#[derive(Clone, Debug, PartialEq)]
pub struct TerminalProbe {
    /// `"none"` | `"starting"` | `"running"` | `"exited"` | `"closing"`
    pub state: &'static str,
    pub shell_pid: u32,
    pub cols: u16,
    pub rows: u16,
    pub cursor: (u16, u16),
    pub cursor_visible: bool,
    /// 表示中の各行のテキスト（行末の空白を除く）の FNV-1a。
    pub row_hash: Vec<u64>,
    pub scrollback: usize,
    pub view_offset: usize,
    /// 表示の先頭行のハッシュ（AC-070 の判定用）。
    pub top_line_hash: u64,
    pub exit_code: Option<i64>,
    pub paints: u32,
    pub notifies: u32,
    pub frame_timer_fires: u32,
    pub last_output_qpc: u64,
    pub last_paint_qpc: u64,
    pub header_exited: bool,
    pub panel_visible: bool,
    /// 本体の矩形（DIP。スクロールバーを含む。E2E の画素の位置：E248・E251）。非表示なら 0。
    pub body: (f32, f32, f32, f32),
    /// セルの大きさ（DIP）。
    pub cell: (f32, f32),
    /// キーボードのフォーカスがターミナルにある。
    pub focused: bool,
    /// 並びの全タブ（並びの順。019：画面の文字・フォルダ・コマンドは含めない）。
    pub tabs: Vec<TermTabProbe>,
    /// 前面の番号。無ければ 0。
    pub active_number: u32,
    /// 終了待ちの数。
    pub closing: u32,
    /// 追加ボタンの矩形（DIP）。
    pub add_rect: (f32, f32, f32, f32),
}

/// `TerminalProbe::tabs` の 1 件。
#[derive(Clone, Debug, PartialEq)]
pub struct TermTabProbe {
    /// 表示の番号。
    pub number: u32,
    /// `TerminalProbe::state` と同じ種類。
    pub state: &'static str,
    pub shell_pid: u32,
    /// タブの矩形（DIP。幅を超えて表示域の外にあるものも計算上の位置）。
    pub rect: (f32, f32, f32, f32),
}

impl Default for TerminalProbe {
    fn default() -> Self {
        Self {
            state: "none",
            shell_pid: 0,
            cols: 0,
            rows: 0,
            cursor: (0, 0),
            cursor_visible: false,
            row_hash: Vec::new(),
            scrollback: 0,
            view_offset: 0,
            top_line_hash: 0,
            exit_code: None,
            paints: 0,
            notifies: 0,
            frame_timer_fires: 0,
            last_output_qpc: 0,
            last_paint_qpc: 0,
            header_exited: false,
            panel_visible: false,
            body: (0.0, 0.0, 0.0, 0.0),
            cell: (0.0, 0.0),
            focused: false,
            tabs: Vec::new(),
            active_number: 0,
            closing: 0,
            add_rect: (0.0, 0.0, 0.0, 0.0),
        }
    }
}

/// 測定時だけ：退避・復元の要約（単位 #11。パス・内容は含めない：FR-035）。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RecoveryProbe {
    /// 退避が使える（W-101 でない）
    pub enabled: bool,
    /// 自分のフォルダを作った
    pub dir: bool,
    /// 目録のエントリ数（UI 側の写し）
    pub entries: u32,
    /// `TIMER_SNAPSHOT` が動いている
    pub armed: bool,
    /// `TIMER_SNAPSHOT` の発火の累計
    pub timer_fires: u64,
    /// 退避の書き込みの成功の累計（タブ単位）
    pub writes: u64,
    /// エントリの削除の累計
    pub removes: u64,
    /// 退避の失敗の累計
    pub failures: u64,
    /// 退避が必要なタブの数（変わったか＝true）
    pub pending: u32,
    /// 書き込み中のタブの数
    pub in_flight: u32,
    /// 直前の発火の UI 側の処理時間（µs）
    pub ui_us_last: u32,
    /// 直前の `SnapshotBatch` のワーカーの時間（ms）
    pub worker_ms_last: f32,
    /// 最後の編集の受信 → 結果の受信（ms：A-017）
    pub key_to_done_ms_last: f32,
    /// 復元確認の残り
    pub candidates: u32,
    /// 起動時の確認（R-04）を終えた
    pub scan_done: bool,
}

/// 測定時だけ：エラーログの要約（単位 #11。パス・内容は含めない：FR-035）。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ErrlogProbe {
    /// ログのスレッドが動いている
    pub thread: bool,
    pub records: u64,
    pub written: u64,
    pub dropped: u64,
    pub suppressed: u64,
    /// 記録の依頼の最大時間（µs）
    pub record_us_max: u32,
    /// 記録の依頼の直近 64 回の p95（µs、SC-014）
    pub record_us_p95: u32,
    /// 書き込みの最大時間（ms）
    pub write_ms_max: f32,
    /// 最後の書き込みの時間（ms）
    pub write_ms_last: f32,
}

/// 外部変更の監視の計数（単位 #10）。パス・名前は含めない。
#[derive(Clone, Copy, Debug, Default)]
pub struct WatchProbe {
    pub thread: bool,
    pub targets: u32,
    pub root_ok: bool,
    pub batches: u64,
    pub overflows: u64,
    pub stat_jobs: u64,
    pub reloads: u64,
    pub dir_reloads: u64,
}

/// 競合バーの表示と操作矩形（単位 #10）。
#[derive(Clone, Copy, Debug, Default)]
pub struct ConflictBarProbe {
    pub visible: bool,
    pub busy: bool,
    pub keep: RectDip,
    pub reload: RectDip,
}

/// 測定時だけ：ポップアップメニューの要約（見出しの文言は含めない：単位 #9、CM06・CM07）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PopupProbe {
    /// 出した場所（`"tree"` など）
    pub owner: &'static str,
    /// 区切り線を除く項目の順
    pub items: Vec<PopupItemProbe>,
}

/// `PopupProbe` の 1 項目。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PopupItemProbe {
    /// コマンドの ID（`PopupEntry::Item::id`）
    pub id: u32,
    pub enabled: bool,
}

/// 測定時だけ：ツリーの名前入力の要約（名前の文字列そのものは返さない：原則 V、単位 #9）。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct NameEditProbe {
    /// `"new_file"|"new_folder"|"rename"`
    pub kind: &'static str,
    /// 入力の文字数
    pub chars: usize,
    /// 選択範囲（文字単位の [始め, 終わり)）
    pub sel: (usize, usize),
    /// 入力の行の上端（クライアントの DIP）
    pub y: f32,
}

/// 測定時だけ：ファイルツリーの要約（パスは含めない：原則 V。`root`・行の `name` は表示用の名前）。
#[derive(Clone, Debug, PartialEq)]
pub struct TreeProbe {
    /// ルートのフォルダ名（ワークスペースが無ければ None）
    pub root: Option<String>,
    /// 表示中の行だけ
    pub rows: Vec<TreeRowProbe>,
    /// 選択中の行の、全体の表示行での位置
    pub selected: Option<usize>,
    /// 先頭の表示行
    pub scroll: usize,
    /// ツリーの描画領域（DIP）
    pub rect: RectDip,
    pub row_h: f32,
    /// このワークスペースで `list_dir` を出した回数
    pub listings: u64,
    /// `"none"|"building"|"complete"|"truncated"`
    pub index: &'static str,
    pub index_len: usize,
    /// ツリーにフォーカスがある
    pub focus: bool,
    /// ファイル操作の状態 `"none"|"editing"|"confirm"|"running"`（単位 #9）
    pub op: &'static str,
    /// 名前入力の表示中だけ（単位 #9）
    pub editing: Option<NameEditProbe>,
}

/// `TreeProbe` の 1 行。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TreeRowProbe {
    /// 表示用に置き換えた名前（S-13）。読み込み中の行は「読み込み中…」
    pub name: String,
    pub depth: u16,
    /// `"file"|"dir"|"link"|"loading"`
    pub kind: &'static str,
    /// `"none"|"notloaded"|"loading"|"loaded"|"unreadable"|"deleting"`（`deleting`＝削除中：単位 #9）
    pub state: &'static str,
    pub expanded: bool,
    /// 行の上端（クライアントの DIP）
    pub y: f32,
}

/// 測定時だけ：ファイル名検索の要約（検索語・パスは含めない：原則 V）。
#[derive(Clone, Debug, PartialEq)]
pub struct QuickOpenProbe {
    pub open: bool,
    pub query_chars: usize,
    /// 表示中の候補の名前（最大 12）
    pub items: Vec<String>,
    /// 201 で頭打ち
    pub total: usize,
    pub selected: usize,
    /// `"empty"|"count"|"over"|"building"|"no_match"`
    pub status: &'static str,
    pub rect: RectDip,
    pub item_rects: Vec<RectDip>,
}

/// 測定時だけ：検索・置換バーの要約（検索語・置換語・本文は含めない：原則 V）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FindProbe {
    pub open: bool,
    pub replace_mode: bool,
    /// `"query"|"case"|"prev"|"next"|"close"|"replace"|"replace_one"|"replace_all"|"editor"`
    pub focus: &'static str,
    pub total: usize,
    /// 1 始まり、無ければ 0。
    pub current: usize,
    pub truncated: bool,
    pub pending: bool,
    pub no_match: bool,
    pub case_sensitive: bool,
    pub replace_enabled: bool,
    pub query_chars: usize,
    pub replace_chars: usize,
    pub bar: RectDip,
    /// `FindItem` の順（Query・Case・Prev・Next・Close・Replace・ReplaceOne・ReplaceAll）。
    pub items: [RectDip; 8],
}

#[cfg(test)]
mod tests {
    use super::*;

    const R: RectDip = RectDip {
        x: 10.0,
        y: 20.0,
        w: 30.0,
        h: 40.0,
    };

    fn p(x: f32, y: f32) -> PointDip {
        PointDip { x, y }
    }

    #[test]
    fn contains_edges() {
        assert!(R.contains(p(10.0, 20.0)));
        assert!(R.contains(p(39.9, 59.9)));
        assert!(!R.contains(p(40.0, 30.0)));
        assert!(!R.contains(p(20.0, 60.0)));
        assert!(!R.contains(p(9.9, 30.0)));
        assert!(!R.contains(p(20.0, 19.9)));
        assert_eq!(R.right(), 40.0);
        assert_eq!(R.bottom(), 60.0);
    }

    #[test]
    fn intersects_edges() {
        let r = |x, y, w, h| RectDip { x, y, w, h };
        assert!(R.intersects(&r(30.0, 50.0, 30.0, 30.0)));
        assert!(R.intersects(&R));
        assert!(R.intersects(&r(0.0, 0.0, 100.0, 100.0)));
        // 辺が接するだけ
        assert!(!R.intersects(&r(40.0, 20.0, 10.0, 10.0)));
        assert!(!R.intersects(&r(10.0, 60.0, 10.0, 10.0)));
        assert!(!R.intersects(&r(0.0, 20.0, 10.0, 40.0)));
        // 空の矩形
        assert!(!R.intersects(&r(20.0, 30.0, 0.0, 0.0)));
    }

    #[test]
    fn git_probe_default_and_window_handler_default() {
        struct EmptyHandler;
        impl WindowHandler for EmptyHandler {
            fn paint(&mut self, _win: &dyn Window, _r: &mut dyn Renderer, _dirty: RectDip) {}
            fn resized(&mut self, _win: &dyn Window, _size: SizeDip) {}
            fn key_down(&mut self, _win: &dyn Window, _e: KeyEvent) -> bool {
                false
            }
            fn key_up(&mut self, _win: &dyn Window, _e: KeyEvent) -> bool {
                false
            }
            fn mouse(&mut self, _win: &dyn Window, _e: MouseEvent) {}
            fn cursor_at(&self, _p: PointDip) -> CursorShape {
                CursorShape::Arrow
            }
            fn menu_result(&mut self, _win: &dyn Window, _r: MenuOutcome) {}
            fn close_requested(&mut self, _win: &dyn Window) {}
        }

        let handler = EmptyHandler;
        assert_eq!(handler.probe_git(), None);
        let probe = GitProbe::default();
        assert!(!probe.enabled);
        assert!(!probe.active);
        assert!(probe.branch.is_empty());
        assert_eq!(probe.runner_calls, 0);
        assert!(!probe.active_is_diff);
        assert_eq!(probe.diff_hunk_count, 0);
        assert!(!probe.diff_truncated);
        assert_eq!(probe.active_conflict_count, 0);
        assert_eq!(probe.discard_completed_count, 0);
        assert!(!probe.sidebar_sc);
        assert!(!probe.sc_focused);
        assert!(!probe.sc_input_focused);
        assert_eq!(probe.staged_count, 0);
        assert_eq!(probe.unstaged_count, 0);
        assert_eq!(probe.conflict_count, 0);
        assert_eq!(probe.commit_chars, 0);
        assert_eq!(probe.commits_completed, 0);
        assert_eq!(probe.stage_ops_completed, 0);
        assert_eq!(probe.branch_switches_completed, 0);
        assert!(!probe.branch_picker_open);
        assert_eq!(probe.branch_picker_count, 0);
        assert!(!probe.branch_picker_can_create);
        assert!(!probe.branch_picker_invalid);
        assert_eq!(probe.status_git_rect, (0.0, 0.0, 0.0, 0.0));
        assert_eq!(probe.operation, "none");
        assert_eq!(probe.remote_ops_completed, 0);
        assert!(!probe.remote_busy);
        assert_eq!(probe.stash_ops_completed, 0);
        assert!(!probe.stash_picker_open);
        assert_eq!(probe.stash_picker_count, 0);
        assert!(!probe.stash_picker_can_save);
        assert_eq!(probe.history_opens_completed, 0);
        assert_eq!(probe.active_git_view, "none");
    }
}
