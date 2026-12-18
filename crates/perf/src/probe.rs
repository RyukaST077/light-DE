//! `EditorProbe`（contracts/perf-cli.md §3）の perf 側：メッセージ専用ウィンドウと、IDE への要求・`WM_COPYDATA` の受信。
//!
//! 要求：`SendMessageTimeoutW(ide, WM_APP + 0x50, wParam = このウィンドウ, lParam = 行番号, SMTO_ABORTIFHUNG, 1000 ms)`。
//! IDE はその呼び出しの間に `WM_COPYDATA`（`dwData = 0x554C4944`）で JSON 1 行を送ってくる（送信中は
//! このスレッドが `SendMessageTimeoutW` の中で待っているので、ウィンドウプロシージャが呼ばれる）。

use std::cell::RefCell;
use std::sync::Once;

use windows::Win32::Foundation::*;
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows_core::{PCWSTR, w};

/// `WM_COPYDATA` の `dwData`
pub const COPYDATA_ID: usize = 0x554C_4944;
/// 要求のメッセージ（`WM_APP + 0x50`）
pub const WM_PROBE: u32 = WM_APP + 0x50;

/// IDE の状態の要約。line・col・top は 1 始まり。text_left・text_top・line_h はクライアントの DIP
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Probe {
    pub hash: u64,
    pub len: u64,
    pub lines: u64,
    pub line: u64,
    pub col: u64,
    pub sel: (u64, u64),
    pub top: u64,
    pub dpi: u32,
    pub line_len: u64,
    pub line_hash: u64,
    pub text_left: f64,
    pub text_top: f64,
    pub line_h: f64,
}

/// FNV-1a 64（IDE 側と同じ。オフセット 0xcbf29ce484222325、素数 0x100000001b3）
pub fn fnv1a(bytes: &[u8]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

// ---------------------------------------------------------------------------------------------
// 最小限の JSON 読み取り（serde なし）。値の種類は数値・文字列・数値 2 つの配列だけ

/// `"key":` の直後（空白を飛ばした位置）の文字列
fn field<'a>(json: &'a str, key: &str) -> Option<&'a str> {
    let pat = format!("\"{key}\":");
    let at = json.find(&pat)? + pat.len();
    Some(json[at..].trim_start())
}

fn num_text<'a>(json: &'a str, key: &str) -> Option<&'a str> {
    let rest = field(json, key)?;
    let end = rest
        .find(|c: char| !(c.is_ascii_digit() || matches!(c, '-' | '+' | '.' | 'e' | 'E')))
        .unwrap_or(rest.len());
    (end > 0).then(|| &rest[..end])
}

fn json_u64(json: &str, key: &str) -> Option<u64> {
    num_text(json, key)?.parse().ok()
}

fn json_f64(json: &str, key: &str) -> Option<f64> {
    num_text(json, key)?.parse().ok()
}

/// `"key":"<16 桁の 16 進>"`
fn json_hex(json: &str, key: &str) -> Option<u64> {
    let rest = field(json, key)?.strip_prefix('"')?;
    let end = rest.find('"')?;
    u64::from_str_radix(&rest[..end], 16).ok()
}

fn json_pair(json: &str, key: &str) -> Option<(u64, u64)> {
    let rest = field(json, key)?.strip_prefix('[')?;
    let end = rest.find(']')?;
    let (a, b) = rest[..end].split_once(',')?;
    Some((a.trim().parse().ok()?, b.trim().parse().ok()?))
}

/// IDE が返す JSON 1 行を読む。必須のキーが 1 つでも欠けていれば None
pub fn parse(json: &str) -> Option<Probe> {
    Some(Probe {
        hash: json_hex(json, "hash")?,
        len: json_u64(json, "len")?,
        lines: json_u64(json, "lines")?,
        line: json_u64(json, "line")?,
        col: json_u64(json, "col")?,
        sel: json_pair(json, "sel")?,
        top: json_u64(json, "top")?,
        dpi: json_u64(json, "dpi")? as u32,
        line_len: json_u64(json, "line_len")?,
        line_hash: json_hex(json, "line_hash")?,
        text_left: json_f64(json, "text_left")?,
        text_top: json_f64(json, "text_top")?,
        line_h: json_f64(json, "line_h")?,
    })
}

// ---------------------------------------------------------------------------------------------
// 単位 #3 の追加フィールド（contracts/perf-cli.md §4）：`doc`・`dialog`・`dialog_kind`・`notice`・`load_done_qpc`

/// `doc`（表示名・未保存・読み取り専用・BOM と改行の表示・読み込み中・保存中）
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Doc {
    pub name: String,
    pub dirty: bool,
    pub ro: bool,
    pub enc: String,
    pub eol: String,
    pub loading: bool,
    pub saving: bool,
}

/// 単位 #2 の `Probe` ＋ 単位 #3 のフィールド
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Full {
    pub p: Probe,
    pub doc: Option<Doc>,
    /// 表示中の C-／E- の ID
    pub dialog: Option<String>,
    pub dialog_kind: Option<String>,
    /// ステータスバーの I- の ID
    pub notice: Option<String>,
    pub load_done_qpc: Option<i64>,
    /// 単位 #4：タブ（並び順）。古い IDE・`tabs` の無い応答では空
    pub tabs: Vec<TabInfo>,
    /// アクティブなタブの `TabId`
    pub active: Option<u64>,
    pub tabbar: TabBar,
    /// マウスが乗っているタブ
    pub hover: Option<Hover>,
    /// ツールチップを出しているタブ
    pub tooltip: Option<u64>,
    /// 表示中の C-004 などの対象のタブ
    pub dialog_target: Option<u64>,
    /// 単位 #14：終了の流れ（0＝なし、1＝未保存の確認 C-001、2＝保存中、3＝実行中の確認 C-002）。無ければ 0
    pub exiting: u8,
    /// 単位 #5：IME の状態。古い IDE・`ime` の無い応答では既定値
    pub ime: ImeProbe,
    /// 単位 #6：構文ハイライトの状態。古い IDE・`syntax` の無い応答では None
    pub syntax: Option<SyntaxProbe>,
    /// 単位 #7：検索・置換バーの状態。古い IDE・バーが無い（`"find":null`）応答では None
    pub find: Option<FindInfo>,
    /// 単位 #8：ファイルツリー。古い IDE・ワークスペースが無い（`"tree":null`）応答では None
    pub tree: Option<TreeInfo>,
    /// 単位 #8：ファイル名検索（Ctrl+P）。古い IDE・`"quick_open":null` の応答では None
    pub quick_open: Option<QuickOpenInfo>,
    /// 単位 #8：時刻の印（`"marks"`）。古い IDE では None
    pub marks: Option<Marks>,
    /// 単位 #9：C-007 の対象がフォルダか（specs/009-tree-file-ops/contracts/perf-cli.md §5）。無ければ None
    pub dialog_folder: Option<bool>,
    /// 単位 #9：C-007 の対象の配下の未保存のタブの数
    pub dialog_unsaved: Option<u64>,
    /// 単位 #9：E-202 の理由（`InvalidChar`・`Reserved`・`Trailing`・`Empty`・`Duplicate`・`TooLong`）
    pub dialog_reason: Option<String>,
    /// 単位 #9：表示中のポップアップメニュー（`"popup":null` なら None）
    pub popup: Option<PopupInfo>,
    /// 単位 #9：クリップボードの文字数（中身は道具が OS から読む）
    pub clipboard_len: Option<u64>,
    /// 単位 #9：タブの `missing`・`tooltip_dir`（`tabs` と同じ順。`TabInfo` は単位 #4 の形のまま）
    pub tab_ops: Vec<TabOps>,
    pub watch: Option<WatchInfo>,
    pub conflict_bar: Option<ConflictBarInfo>,
    /// 単位 #11：退避の状態（`recovery`）。古い IDE・`"recovery":null` の応答では None
    pub recovery: Option<RecoveryProbe>,
    /// 単位 #11：エラーログの状態（`errlog`）。古い IDE・`"errlog":null` の応答では None
    pub errlog: Option<ErrlogProbe>,
    /// 単位 #12：ターミナルの状態（`terminal`）。古い IDE・`"terminal":null` の応答では None
    pub terminal: Option<TermInfo>,
    /// 単位 #14：設定の状態（`settings`）。古い IDE・`"settings":null` の応答では None
    pub settings: Option<SettingsProbe>,
    /// 単位 #21：Git 状態表示の要約（`git`）。古い IDE・`"git":null` の応答では None
    pub git: Option<GitInfo>,
}

/// 単位 #21・#22・#23・#24：`git`（contracts/perf-cli.md §1）。パス・内容・コミット本文・Stash 本文・認証情報は持たない（原則 V）
#[derive(Debug, Clone, PartialEq, Default)]
pub struct GitInfo {
    pub enabled: bool,
    pub active: bool,
    pub branch: String,
    pub detached: bool,
    pub initial: bool,
    /// `"none"|"merge"|"rebase"|"cherry_pick"|"revert"`
    pub operation: String,
    pub dirty_count: u64,
    pub ahead: u64,
    pub behind: u64,
    pub status_text: String,
    pub tree_marked: u64,
    pub hunks: u64,
    pub hunk_added: u64,
    pub hunk_modified: u64,
    pub hunk_deleted: u64,
    pub refreshes: u64,
    pub diff_runs: u64,
    pub runner_calls: u64,
    /// 単位 #22：アクティブタブが仮想差分タブか
    pub active_is_diff: bool,
    /// 単位 #22：アクティブな仮想差分タブのハンク数
    pub diff_hunk_count: u64,
    /// 単位 #22：アクティブな仮想差分タブが 4 MiB 上限で打ち切られたか
    pub diff_truncated: bool,
    /// 単位 #22：アクティブタブのマージコンフリクト検出件数
    pub active_conflict_count: u64,
    /// 単位 #22：変更破棄が完了した累計回数
    pub discard_completed_count: u64,
    /// 単位 #23：サイドバーがソース管理パネルを表示しているか
    pub sidebar_sc: bool,
    /// 単位 #23：ソース管理パネルにフォーカスがあるか
    pub sc_focused: bool,
    /// 単位 #23：ソース管理パネルのコミットメッセージ入力欄にフォーカスがあるか
    pub sc_input_focused: bool,
    /// 単位 #23：ソース管理パネル「ステージ済みの変更」件数
    pub staged_count: usize,
    /// 単位 #23：ソース管理パネル「変更」件数
    pub unstaged_count: usize,
    /// 単位 #23：ソース管理パネル「マージの変更」件数
    pub conflict_count: usize,
    /// 単位 #23：コミットメッセージ入力欄の文字数（本文は持たない：原則 V）
    pub commit_chars: usize,
    /// 単位 #23：コミットが完了した累計回数
    pub commits_completed: u64,
    /// 単位 #23：ステージ／アンステージ操作が完了した累計回数
    pub stage_ops_completed: u64,
    /// 単位 #23：ブランチ切替／作成が完了した累計回数
    pub branch_switches_completed: u64,
    /// 単位 #23：ブランチ切替オーバーレイが開いているか
    pub branch_picker_open: bool,
    /// 単位 #23：ブランチ切替オーバーレイの候補件数
    pub branch_picker_count: usize,
    /// 単位 #23：ブランチ切替オーバーレイで新規作成が可能か
    pub branch_picker_can_create: bool,
    /// 単位 #23：ブランチ切替オーバーレイの入力が不正ブランチ名か
    pub branch_picker_invalid: bool,
    /// 単位 #23：ステータスバーの Git ブランチ表示矩形 `[x, y, w, h]`（クライアント DIP）
    pub status_git_rect: RectF,
    /// 単位 #24：Fetch / Pull / Push 完了累計回数
    pub remote_ops_completed: u64,
    /// 単位 #24：リモート同期実行中か
    pub remote_busy: bool,
    /// 単位 #24：Stash Push / Apply / Pop / Drop 完了累計回数
    pub stash_ops_completed: u64,
    /// 単位 #24：Stash オーバーレイが開いているか
    pub stash_picker_open: bool,
    /// 単位 #24：Stash オーバーレイの絞り込み後 Stash 件数
    pub stash_picker_count: usize,
    /// 単位 #24：Stash オーバーレイで保存可能か
    pub stash_picker_can_save: bool,
    /// 単位 #24：履歴／Blame／コミット差分表示の完了累計回数
    pub history_opens_completed: u64,
    /// 単位 #24：アクティブタブの仮想ビュー種別（`"none"|"diff"|"history"|"blame"|"commit_diff"`）
    pub active_git_view: String,
}

impl GitInfo {
    pub fn brief(&self) -> String {
        format!(
            "git enabled {} active {} branch {:?} detached {} initial {} op {} dirty {} ahead {} behind {} text {:?} marked {} hunks {} (+{} ~{} -{}) refreshes {} diffs {} runner_calls {} diff_tab {}({}) trunc {} conflicts {} discards {} sc {}/{}/{} s/u/c {}/{}/{} msg {} commits {} stage_ops {} switches {} picker {}({} create={} invalid={}) rect {:?} remote {} (busy={}) stash {} spicker {}({} save={}) history {} view {}",
            self.enabled,
            self.active,
            self.branch,
            self.detached,
            self.initial,
            self.operation,
            self.dirty_count,
            self.ahead,
            self.behind,
            self.status_text,
            self.tree_marked,
            self.hunks,
            self.hunk_added,
            self.hunk_modified,
            self.hunk_deleted,
            self.refreshes,
            self.diff_runs,
            self.runner_calls,
            self.active_is_diff,
            self.diff_hunk_count,
            self.diff_truncated,
            self.active_conflict_count,
            self.discard_completed_count,
            self.sidebar_sc,
            self.sc_focused,
            self.sc_input_focused,
            self.staged_count,
            self.unstaged_count,
            self.conflict_count,
            self.commit_chars,
            self.commits_completed,
            self.stage_ops_completed,
            self.branch_switches_completed,
            self.branch_picker_open,
            self.branch_picker_count,
            self.branch_picker_can_create,
            self.branch_picker_invalid,
            self.status_git_rect,
            self.remote_ops_completed,
            self.remote_busy,
            self.stash_ops_completed,
            self.stash_picker_open,
            self.stash_picker_count,
            self.stash_picker_can_save,
            self.history_opens_completed,
            self.active_git_view,
        )
    }
}

/// 単位 #14：`settings`（specs/014-settings-theme-font/contracts/platform-settings.md §5）。
/// 値の文字列（フォント名・シェル・除外対象）は含まず、ハッシュ（FNV-1a 64）と長さだけ
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SettingsProbe {
    /// 0＝OS に従う、1＝ライト、2＝ダーク
    pub theme: u64,
    pub dark: bool,
    pub editor_font_hash: u64,
    pub editor_size: u64,
    pub terminal_font_hash: u64,
    pub terminal_size: u64,
    /// 0＝LF、1＝CRLF
    pub eol: u64,
    pub shell_hash: u64,
    pub exclude_len: u64,
    pub unsaved: bool,
    pub applies: u64,
    pub saves: u64,
    pub save_failures: u64,
    pub dialog_open: bool,
    /// `W-001`・`W-002`・空
    pub notice: String,
    pub editor_line_h: f64,
    pub editor_digit_w: f64,
    pub terminal_cell_w: f64,
    pub terminal_cell_h: f64,
    pub font_sets: u64,
    pub full_invalidations: u64,
    /// 起動時の `settings::load` の時間（µs。古い IDE では 0）
    pub load_us: u64,
}

impl SettingsProbe {
    pub fn brief(&self) -> String {
        format!(
            "theme {} dark {} editor {}pt h={:016x} line_h {:.2} digit_w {:.2}, terminal {}pt h={:016x} cell {:.2}x{:.2}, eol {}, shell h={:016x}, exclude_len {}, unsaved {}, applies {} saves {} save_failures {}, dialog_open {}, notice {:?}, font_sets {} full_inval {}",
            self.theme,
            self.dark,
            self.editor_size,
            self.editor_font_hash,
            self.editor_line_h,
            self.editor_digit_w,
            self.terminal_size,
            self.terminal_font_hash,
            self.terminal_cell_w,
            self.terminal_cell_h,
            self.eol,
            self.shell_hash,
            self.exclude_len,
            self.unsaved,
            self.applies,
            self.saves,
            self.save_failures,
            self.dialog_open,
            self.notice,
            self.font_sets,
            self.full_invalidations
        )
    }
}

/// 単位 #12：`terminal`（specs/013-integrated-terminal/contracts/platform-pty.md §4）。内容・パスは含まない
/// （行は FNV-1a のハッシュだけ：FR-040）。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TermInfo {
    /// `none`・`starting`・`running`・`exited`・`closing`
    pub state: String,
    pub shell_pid: u32,
    pub cols: u64,
    pub rows: u64,
    /// （行, 桁）
    pub cursor: (u64, u64),
    pub cursor_visible: bool,
    /// 表示中の各行（行末の空白を除く）の FNV-1a
    pub row_hash: Vec<u64>,
    pub scrollback: u64,
    pub view_offset: u64,
    pub top_line_hash: u64,
    pub exit_code: Option<i64>,
    pub paints: u64,
    pub notifies: u64,
    pub frame_timer_fires: u64,
    pub last_output_qpc: u64,
    pub last_paint_qpc: u64,
    pub header_exited: bool,
    pub panel_visible: bool,
    /// 本体の矩形（DIP）
    pub body: RectF,
    /// セルの幅・高さ（DIP）
    pub cell: (f64, f64),
    /// フォーカスがターミナルにある
    pub focused: bool,
    /// 019：並びの全タブ（並びの順）。古い IDE の応答では空
    pub tabs: Vec<TermTabInfo>,
    /// 019：前面の番号。無ければ 0（古い IDE の応答も 0）
    pub active_number: u64,
    /// 019：終了待ちの数（古い IDE の応答は 0）
    pub closing: u64,
    /// 019：追加ボタンの矩形（古い IDE の応答は 0）
    pub add_rect: RectF,
}

/// 019：`terminal.tabs` の 1 件。画面の文字・フォルダ・コマンドは含まない。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TermTabInfo {
    /// 表示の番号
    pub number: u64,
    /// `none`・`starting`・`running`・`exited`・`closing`
    pub state: String,
    pub shell_pid: u32,
    /// タブの矩形（DIP）
    pub rect: RectF,
}

impl TermInfo {
    /// 表示中の行のうち空でないものの数
    pub fn filled_rows(&self) -> usize {
        let empty = fnv1a(b"");
        self.row_hash.iter().filter(|&&h| h != empty).count()
    }

    /// 要約（内容は出さない）
    pub fn brief(&self) -> String {
        format!(
            "state {} pid {} {}x{} cursor {:?} rows_filled {} scrollback {} view_offset {} exit {:?} header_exited {} panel {}",
            self.state,
            self.shell_pid,
            self.cols,
            self.rows,
            self.cursor,
            self.filled_rows(),
            self.scrollback,
            self.view_offset,
            self.exit_code,
            self.header_exited,
            self.panel_visible
        )
    }
}

/// `tabs[]` の単位 #9 の追加（`missing`・`tooltip_dir`）。`id` で `TabInfo` と対応する
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TabOps {
    pub id: u64,
    /// ディスク上に無い（`[ディスク上に無し]`：FR-018）
    pub missing: bool,
    /// タブのパスの親フォルダの名前（最後の 1 要素だけ：原則 V）。無題なら None
    pub tooltip_dir: Option<String>,
    pub conflict: bool,
    pub confirm_next: bool,
    pub hash: Option<u64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WatchInfo {
    pub thread: bool,
    pub targets: u64,
    pub root_ok: bool,
    pub batches: u64,
    pub overflows: u64,
    pub stat_jobs: u64,
    pub reloads: u64,
    pub dir_reloads: u64,
}

/// 単位 #11：`recovery`（specs/011-recovery-errlog/contracts/perf-cli.md §5、data-model §1.4）。パス・内容は含まない
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RecoveryProbe {
    /// 退避が使える（W-101 でない）
    pub enabled: bool,
    /// 自分のフォルダを作った
    pub dir: bool,
    /// 目録のエントリ数（UI 側の写し）
    pub entries: u64,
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
    /// 退避が必要なタブの数
    pub pending: u64,
    /// 書き込み中のタブの数
    pub in_flight: u64,
    /// 直前の発火の UI 側の処理時間（µs）
    pub ui_us_last: u64,
    /// 直前の `SnapshotBatch` のワーカーの時間（ms）
    pub worker_ms_last: f64,
    /// 最後の編集の受信 → 結果の受信（ms）
    pub key_to_done_ms_last: f64,
    /// 復元確認の残り
    pub candidates: u64,
    /// 起動時の確認を終えた
    pub scan_done: bool,
}

/// 単位 #11：`errlog`（同上）
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ErrlogProbe {
    /// ログのスレッドが動いている（エラーの前は false）
    pub thread: bool,
    pub records: u64,
    pub written: u64,
    pub dropped: u64,
    pub suppressed: u64,
    /// `record` の 1 回の最大（µs）
    pub record_us_max: u64,
    /// `record` の直近 64 回の p95（µs、SC-014。古い出力に無ければ 0）
    pub record_us_p95: u64,
    /// 書き込みの 1 回の最大（ms）
    pub write_ms_max: f64,
    /// 最後の書き込み（ms。古い出力に無ければ 0）
    pub write_ms_last: f64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ConflictBarInfo {
    pub visible: bool,
    pub busy: bool,
    pub keep: Rect4,
    pub reload: Rect4,
}

/// `popup`（単位 #9）：メニューの持ち主と、項目の ID・有効
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PopupInfo {
    /// `"tree"` など
    pub owner: String,
    pub items: Vec<PopupItem>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PopupItem {
    pub id: u64,
    pub enabled: bool,
}

impl PopupInfo {
    /// 項目 `id` の有効（項目が無ければ None）
    #[allow(dead_code)] // E2E（T051〜T058）が使う
    pub fn enabled(&self, id: u64) -> Option<bool> {
        self.items.iter().find(|i| i.id == id).map(|i| i.enabled)
    }
}

impl Full {
    /// `tree.op`（ツリーが無ければ `"none"`）
    pub fn tree_op(&self) -> &str {
        self.tree.as_ref().map_or("none", |t| t.op.as_str())
    }
    /// 名前入力（表示中でなければ None）
    pub fn editing(&self) -> Option<&NameEdit> {
        self.tree.as_ref().and_then(|t| t.editing.as_ref())
    }
    /// 名前のタブの単位 #9 の追加（タブが無い・古い IDE なら None）
    pub fn tab_ops(&self, name: &str) -> Option<&TabOps> {
        let id = self.tab(name)?.id;
        self.tab_ops.iter().find(|t| t.id == id)
    }
    /// 名前のタブが `missing` か（タブが無ければ None）
    pub fn tab_missing(&self, name: &str) -> Option<bool> {
        self.tab_ops(name).map(|t| t.missing)
    }
    /// `marks.treeop`（無ければ 0）
    #[allow(dead_code)] // E2E（T051〜T058）が使う
    pub fn mark_treeop(&self) -> i64 {
        self.marks.map_or(0, |m| m.treeop)
    }
    /// `marks.tree`（無ければ 0）
    pub fn mark_tree(&self) -> i64 {
        self.marks.map_or(0, |m| m.tree)
    }
    /// 要約（単位 #9 の失敗の detail 用。名前の文字列・パスは含まない）
    pub fn ops_brief(&self) -> String {
        format!(
            "op {}, editing {:?}, dialog {:?} kind {:?} reason {:?} folder {:?} unsaved {:?}, popup {:?}, clipboard_len {:?}, marks {:?}",
            self.tree_op(),
            self.editing().map(|e| (&e.kind, e.chars, e.sel, e.y)),
            self.dialog,
            self.dialog_kind,
            self.dialog_reason,
            self.dialog_folder,
            self.dialog_unsaved,
            self.popup.as_ref().map(|p| (
                &p.owner,
                p.items
                    .iter()
                    .map(|i| (i.id, i.enabled))
                    .collect::<Vec<_>>()
            )),
            self.clipboard_len,
            self.marks,
        )
    }
}

/// 矩形 `[x, y, w, h]`（クライアントの DIP。`text_left` と同じ座標）
pub type RectF = [f64; 4];

/// `find`（単位 #7、contracts/perf-cli.md §4）。検索語・置換語・本文は持たない（原則 V）
#[derive(Debug, Clone, PartialEq)]
pub struct FindInfo {
    pub open: bool,
    /// `mode == "replace"`（2 段）
    pub replace_mode: bool,
    /// `"query"|"case"|"prev"|"next"|"close"|"replace"|"replace_one"|"replace_all"|"editor"`
    pub focus: String,
    pub total: u64,
    /// 1 始まり、無ければ 0
    pub current: u64,
    pub truncated: bool,
    pub pending: bool,
    pub no_match: bool,
    pub case_sensitive: bool,
    pub replace_enabled: bool,
    pub query_chars: u64,
    pub replace_chars: u64,
    pub bar: RectF,
    /// `FindItem` の順（`find_item` の添字）
    pub items: [RectF; 8],
}

/// `FindInfo::items` の添字（`FindItem` の順）
pub mod find_item {
    pub const QUERY: usize = 0;
    pub const CASE: usize = 1;
    pub const PREV: usize = 2;
    pub const NEXT: usize = 3;
    pub const CLOSE: usize = 4;
    pub const REPLACE: usize = 5;
    pub const REPLACE_ONE: usize = 6;
    pub const REPLACE_ALL: usize = 7;
}

/// `syntax`（単位 #6、contracts/perf-cli.md §4）。内容・トークンは持たない（原則 V）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SyntaxProbe {
    /// `lang == "rust"`（アクティブなタブの `Highlighter` が Rust）
    pub rust: bool,
    /// 続きの解析を予約中か
    pub pending: bool,
}

/// `ime`（単位 #5、contracts/perf-cli.md §5）。変換中の文字列そのものは持たない（原則 V）
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ImeProbe {
    pub composing: bool,
    pub comp_len: u64,
    /// 変換中の文字列の FNV-1a
    pub comp_hash: u64,
    pub cursor: u64,
    /// `set_caret` に最後に渡した矩形 `[x, y, w, h]`（物理ピクセル、クライアント座標）
    pub caret: [i32; 4],
    pub line: [i32; 4],
    pub enabled: bool,
}

/// 矩形 `[x, y, w, h]`（物理ピクセル、クライアント座標）
pub type Rect4 = (i32, i32, i32, i32);

/// `tabs[]` の 1 つ（単位 #4）
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TabInfo {
    pub id: u64,
    pub name: String,
    pub dirty: bool,
    pub ro: bool,
    pub rect: Rect4,
}

/// `tabbar`（`scroll`・`max_scroll` は DIP、矩形は物理ピクセル）
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TabBar {
    pub scroll: f64,
    pub max_scroll: f64,
    pub arrows: bool,
    pub view: Rect4,
    pub arrow_left: Option<Rect4>,
    pub arrow_right: Option<Rect4>,
}

/// `hover`：マウスが乗っているタブと、閉じるボタンの上か
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hover {
    pub id: u64,
    pub close: bool,
}

impl Full {
    /// タブの表示名の並び
    pub fn tab_names(&self) -> Vec<&str> {
        self.tabs.iter().map(|t| t.name.as_str()).collect()
    }
    pub fn tab(&self, name: &str) -> Option<&TabInfo> {
        self.tabs.iter().find(|t| t.name == name)
    }
    pub fn tab_by_id(&self, id: u64) -> Option<&TabInfo> {
        self.tabs.iter().find(|t| t.id == id)
    }
    pub fn active_tab(&self) -> Option<&TabInfo> {
        self.active.and_then(|id| self.tab_by_id(id))
    }
    /// 名前のタブがアクティブか
    pub fn is_active(&self, name: &str) -> bool {
        self.active_tab().is_some_and(|t| t.name == name)
    }
    /// 要約（失敗の detail 用。単位 #4）
    pub fn tabs_brief(&self) -> String {
        let items: Vec<String> = self
            .tabs
            .iter()
            .map(|t| {
                format!(
                    "{}{}{}",
                    if Some(t.id) == self.active { "*" } else { "" },
                    t.name,
                    if t.dirty { "●" } else { "" }
                )
            })
            .collect();
        format!(
            "tabs [{}], dialog_target {:?}, hover {:?}, tooltip {:?}, scroll {:.1}/{:.1}",
            items.join(", "),
            self.dialog_target,
            self.hover.map(|h| (h.id, h.close)),
            self.tooltip,
            self.tabbar.scroll,
            self.tabbar.max_scroll
        )
    }
}

impl Full {
    /// アクティブなタブの `Highlighter` が Rust か（`syntax` が無ければ false）
    pub fn syntax_rust(&self) -> bool {
        self.syntax.is_some_and(|s| s.rust)
    }
    /// 続きの解析を予約中か（`syntax` が無い応答では None）
    pub fn syntax_pending(&self) -> Option<bool> {
        self.syntax.map(|s| s.pending)
    }
    /// 単位 #11：未保存の内容の退避が落ち着いた（タイマーなし・書き込み中なし）。`recovery` が無い
    /// 古い IDE では true。アイドルの測定の前に、編集の 5 秒後の 1 回限りの退避（ADR-011）を待つのに使う
    pub fn recovery_settled(&self) -> bool {
        self.recovery.is_none_or(|r| !r.armed && r.in_flight == 0)
    }
}

impl Full {
    /// 検索・置換バーが開いているか（`find` が無い応答では false）
    pub fn find_open(&self) -> bool {
        self.find.as_ref().is_some_and(|f| f.open)
    }
    /// 一致の件数（バーが無ければ None。テストの道具）
    #[cfg(test)]
    pub fn find_total(&self) -> Option<u64> {
        self.find.as_ref().map(|f| f.total)
    }
}

impl Full {
    pub fn doc_name(&self) -> &str {
        self.doc.as_ref().map_or("", |d| d.name.as_str())
    }
    pub fn dirty(&self) -> bool {
        self.doc.as_ref().is_some_and(|d| d.dirty)
    }
    pub fn ro(&self) -> bool {
        self.doc.as_ref().is_some_and(|d| d.ro)
    }
    pub fn busy(&self) -> bool {
        self.doc.as_ref().is_some_and(|d| d.loading || d.saving)
    }
    pub fn eol(&self) -> &str {
        self.doc.as_ref().map_or("", |d| d.eol.as_str())
    }
    pub fn enc(&self) -> &str {
        self.doc.as_ref().map_or("", |d| d.enc.as_str())
    }
    pub fn dialog_is(&self, id: &str) -> bool {
        self.dialog.as_deref() == Some(id)
    }
    /// 要約（失敗の detail 用）
    pub fn brief(&self) -> String {
        format!(
            "doc {:?}, dialog {:?}/{:?}, notice {:?}, len {}, hash {:016x}; {}",
            self.doc
                .as_ref()
                .map(|d| (&d.name, d.dirty, d.ro, d.loading, d.saving)),
            self.dialog,
            self.dialog_kind,
            self.notice,
            self.p.len,
            self.p.hash,
            self.tabs_brief()
        )
    }
}

/// `"key":"…"` の文字列（`\"`・`\\`・`\n`・`\r`・`\t`・`\uXXXX` を戻す）。null・無ければ None
fn json_string(json: &str, key: &str) -> Option<String> {
    let rest = field(json, key)?.strip_prefix('"')?;
    let mut out = String::new();
    let mut it = rest.chars();
    loop {
        match it.next()? {
            '"' => return Some(out),
            '\\' => match it.next()? {
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                'u' => {
                    let hex: String = it.by_ref().take(4).collect();
                    out.push(char::from_u32(u32::from_str_radix(&hex, 16).ok()?).unwrap_or('?'));
                }
                c => out.push(c),
            },
            c => out.push(c),
        }
    }
}

fn json_bool(json: &str, key: &str) -> Option<bool> {
    let rest = field(json, key)?;
    if rest.starts_with("true") {
        Some(true)
    } else if rest.starts_with("false") {
        Some(false)
    } else {
        None
    }
}

/// `"doc":{…}` の本体（`"doc":null` なら None）
fn parse_doc(json: &str) -> Option<Doc> {
    let rest = field(json, "doc")?;
    rest.strip_prefix('{')?;
    Some(Doc {
        name: json_string(rest, "name")?,
        dirty: json_bool(rest, "dirty")?,
        ro: json_bool(rest, "ro")?,
        enc: json_string(rest, "enc")?,
        eol: json_string(rest, "eol")?,
        loading: json_bool(rest, "loading")?,
        saving: json_bool(rest, "saving")?,
    })
}

/// 単位 #2 のフィールドが読めれば `Full`。単位 #3 のフィールドが無い（古い IDE）なら `doc` などは None
pub fn parse_full(json: &str) -> Option<Full> {
    let p = parse(json)?;
    Some(Full {
        p,
        doc: parse_doc(json),
        dialog: json_string(json, "dialog"),
        dialog_kind: json_string(json, "dialog_kind"),
        notice: json_string(&without_object(json, "settings"), "notice"),
        load_done_qpc: json_u64(json, "load_done_qpc").map(|v| v as i64),
        tabs: parse_tabs(json),
        active: json_u64(json, "active"),
        tabbar: parse_tabbar(json),
        hover: parse_hover(json),
        tooltip: json_u64(json, "tooltip"),
        dialog_target: json_u64(json, "dialog_target"),
        exiting: json_u64(json, "exiting").map_or(0, |v| v as u8),
        ime: parse_ime(json),
        syntax: parse_syntax(json),
        find: parse_find(json),
        tree: parse_tree(json),
        quick_open: parse_quick_open(json),
        marks: parse_marks(json),
        watch: parse_watch(json),
        conflict_bar: parse_conflict_bar(json),
        recovery: parse_recovery(json),
        errlog: parse_errlog(json),
        terminal: parse_terminal(json),
        settings: parse_settings(json),
        git: parse_git(json),
        dialog_folder: json_bool(json, "dialog_folder"),
        dialog_unsaved: json_u64(json, "dialog_unsaved"),
        dialog_reason: json_string(json, "dialog_reason"),
        popup: parse_popup(json),
        clipboard_len: json_u64(json, "clipboard_len"),
        tab_ops: parse_tab_ops(json),
    })
}

// ---------------------------------------------------------------------------------------------
// 単位 #4 の追加フィールド（contracts/perf-cli.md §4）：`tabs`・`active`・`tabbar`・`hover`・`tooltip`・`dialog_target`

/// `"key":[a,b,c,d]`（null・無ければ None）
fn json_rect4(json: &str, key: &str) -> Option<Rect4> {
    let rest = field(json, key)?.strip_prefix('[')?;
    let end = rest.find(']')?;
    let v: Vec<i32> = rest[..end]
        .split(',')
        .map(|n| n.trim().parse().ok())
        .collect::<Option<_>>()?;
    match v[..] {
        [a, b, c, d] => Some((a, b, c, d)),
        _ => None,
    }
}

/// `"tabs":[ {...}, {...} ]` の各オブジェクト（文字列の中の括弧は数えない）
fn tab_objects(json: &str) -> Vec<&str> {
    array_objects(json, "tabs")
}

/// `"<key>":[ {...}, {...} ]` の各オブジェクト（文字列の中の括弧は数えない。オブジェクトの入れ子は 1 つの値として返す）
fn array_objects<'a>(json: &'a str, key: &str) -> Vec<&'a str> {
    let Some(rest) = field(json, key).and_then(|r| r.strip_prefix('[')) else {
        return Vec::new();
    };
    let (mut out, mut depth, mut start) = (Vec::new(), 0usize, 0usize);
    let (mut in_str, mut esc) = (false, false);
    for (i, c) in rest.char_indices() {
        if in_str {
            match (esc, c) {
                (true, _) => esc = false,
                (false, '\\') => esc = true,
                (false, '"') => in_str = false,
                _ => {}
            }
            continue;
        }
        match c {
            '"' => in_str = true,
            '{' => {
                if depth == 0 {
                    start = i;
                }
                depth += 1;
            }
            '}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    out.push(&rest[start..=i]);
                }
            }
            ']' if depth == 0 => break,
            _ => {}
        }
    }
    out
}

fn parse_tabs(json: &str) -> Vec<TabInfo> {
    tab_objects(json)
        .into_iter()
        .filter_map(|o| {
            Some(TabInfo {
                id: json_u64(o, "id")?,
                name: json_string(o, "name")?,
                dirty: json_bool(o, "dirty")?,
                ro: json_bool(o, "ro")?,
                rect: json_rect4(o, "rect")?,
            })
        })
        .collect()
}

fn parse_tabbar(json: &str) -> TabBar {
    let Some(rest) = field(json, "tabbar").filter(|r| r.starts_with('{')) else {
        return TabBar::default();
    };
    TabBar {
        scroll: json_f64(rest, "scroll").unwrap_or(0.0),
        max_scroll: json_f64(rest, "max_scroll").unwrap_or(0.0),
        arrows: json_bool(rest, "arrows").unwrap_or(false),
        view: json_rect4(rest, "view").unwrap_or_default(),
        arrow_left: json_rect4(rest, "arrow_left"),
        arrow_right: json_rect4(rest, "arrow_right"),
    }
}

/// `"ime":{…}`（無い・null・欠けたキーは既定値）。`line` などトップレベルと同名のキーがあるので、
/// オブジェクトの本体だけを切り出してから読む
fn parse_ime(json: &str) -> ImeProbe {
    let Some(rest) = field(json, "ime").filter(|r| r.starts_with('{')) else {
        return ImeProbe::default();
    };
    let body = &rest[..rest.find('}').map_or(rest.len(), |i| i + 1)];
    let rect = |k: &str| json_rect4(body, k).map_or([0; 4], |(a, b, c, d)| [a, b, c, d]);
    ImeProbe {
        composing: json_bool(body, "composing").unwrap_or(false),
        comp_len: json_u64(body, "comp_len").unwrap_or(0),
        comp_hash: json_hex(body, "comp_hash").unwrap_or(0),
        cursor: json_u64(body, "cursor").unwrap_or(0),
        caret: rect("caret"),
        line: rect("line"),
        enabled: json_bool(body, "enabled").unwrap_or(false),
    }
}

/// `"syntax":{"lang":"rust","pending":false}`（無い・null・欠けたキーは None）。トップレベルと同名のキーを避けるため
/// オブジェクトの本体だけを切り出してから読む
fn parse_syntax(json: &str) -> Option<SyntaxProbe> {
    let rest = field(json, "syntax").filter(|r| r.starts_with('{'))?;
    let body = &rest[..rest.find('}').map_or(rest.len(), |i| i + 1)];
    Some(SyntaxProbe {
        rust: json_string(body, "lang")? == "rust",
        pending: json_bool(body, "pending")?,
    })
}

/// `a,b,c,d`（`[` `]` の中身）→ 矩形
fn rect_f_from(inner: &str) -> Option<RectF> {
    let v: Vec<f64> = inner
        .split(',')
        .map(|n| n.trim().parse().ok())
        .collect::<Option<_>>()?;
    v.try_into().ok()
}

/// `"key":[a,b,c,d]`（小数可。null・無ければ None）
fn json_rectf(json: &str, key: &str) -> Option<RectF> {
    let rest = field(json, key)?.strip_prefix('[')?;
    rect_f_from(&rest[..rest.find(']')?])
}

/// `"key":[[a,b,c,d],…]`：ちょうど 8 個の矩形
fn json_rect_items(json: &str, key: &str) -> Option<[RectF; 8]> {
    let mut tail = field(json, key)?.strip_prefix('[')?;
    let mut out = Vec::new();
    while let Some(open) = tail.find('[') {
        let after = &tail[open + 1..];
        let close = after.find(']')?;
        out.push(rect_f_from(&after[..close])?);
        tail = &after[close + 1..];
    }
    out.try_into().ok()
}

/// `"find":{…}`（無い・null・欠けたキーは None）。`pending` などトップレベルや他のオブジェクトと同名のキーが
/// あるので、オブジェクトの本体だけを切り出してから読む（本体には `{`・`}` の入れ子が無い）
fn parse_find(json: &str) -> Option<FindInfo> {
    let rest = field(json, "find").filter(|r| r.starts_with('{'))?;
    let body = &rest[..rest.find('}').map_or(rest.len(), |i| i + 1)];
    Some(FindInfo {
        open: json_bool(body, "open")?,
        replace_mode: json_string(body, "mode")? == "replace",
        focus: json_string(body, "focus")?,
        total: json_u64(body, "total")?,
        current: json_u64(body, "current")?,
        truncated: json_bool(body, "truncated")?,
        pending: json_bool(body, "pending")?,
        no_match: json_bool(body, "no_match")?,
        case_sensitive: json_bool(body, "case")?,
        replace_enabled: json_bool(body, "replace_enabled")?,
        query_chars: json_u64(body, "query_chars")?,
        replace_chars: json_u64(body, "replace_chars")?,
        bar: json_rectf(body, "bar")?,
        items: json_rect_items(body, "items")?,
    })
}

fn parse_hover(json: &str) -> Option<Hover> {
    let rest = field(json, "hover").filter(|r| r.starts_with('{'))?;
    Some(Hover {
        id: json_u64(rest, "id")?,
        close: json_bool(rest, "close")?,
    })
}

// ---------------------------------------------------------------------------------------------
// 単位 #8（ワークスペース・ファイルツリー・ファイル名検索：specs/008-workspace-file-tree/contracts/perf-cli.md §5）

/// `tree.rows[]` の 1 行（表示中の行だけ）。`name` は表示用に置き換えた名前（S-13）
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TreeRow {
    pub name: String,
    pub depth: u64,
    /// `"file"|"dir"|"link"|"loading"`
    pub kind: String,
    /// `"none"|"notloaded"|"loading"|"loaded"|"unreadable"`、単位 #9 で `"deleting"`（削除の実行中）
    pub state: String,
    pub expanded: bool,
    /// 行の上端（クライアントの DIP）
    pub y: f64,
}

/// `tree`（単位 #8）。パス・内容は持たない（原則 V）
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TreeInfo {
    /// ルートの名前（表示用）
    pub root: Option<String>,
    pub focus: bool,
    /// 全表示行（展開済みの項目を深さ優先で平らにしたもの）の中の選択の添字
    pub selected: Option<u64>,
    /// 表示の先頭の行の添字
    pub scroll: u64,
    pub row_h: f64,
    /// ツリー領域 `[x, y, w, h]`（クライアントの DIP）
    pub rect: RectF,
    /// 列挙（`list_dir`）の回数
    pub listings: u64,
    /// `"none"|"building"|"complete"|"truncated"`
    pub index: String,
    pub index_len: u64,
    pub rows: Vec<TreeRow>,
    /// 単位 #9：`"none"|"editing"|"confirm"|"running"`（古い IDE・キーが無ければ `"none"`）
    pub op: String,
    /// 単位 #9：名前入力（表示中だけ）
    pub editing: Option<NameEdit>,
}

/// `tree.editing`（単位 #9）。名前の文字列そのものは持たない（原則 V）
#[derive(Debug, Clone, PartialEq, Default)]
pub struct NameEdit {
    /// `"new_file"|"new_folder"|"rename"`
    pub kind: String,
    /// 入力の文字数
    pub chars: u64,
    /// 選択範囲（文字単位）
    pub sel: (u64, u64),
    /// 入力の行の上端（クライアントの DIP）
    pub y: f64,
}

impl TreeInfo {
    /// 行の全表示行の中での添字（`scroll` ＋ 先頭の行からの段数）
    pub fn visible_index(&self, row: &TreeRow) -> u64 {
        let step = if self.row_h > 0.0 { self.row_h } else { 22.0 };
        self.scroll + ((row.y - self.rect[1]) / step).round().max(0.0) as u64
    }
    /// 選択中の行（表示域の外にあれば None）
    pub fn selected_row(&self) -> Option<&TreeRow> {
        let sel = self.selected?;
        self.rows.iter().find(|r| self.visible_index(r) == sel)
    }
    pub fn selected_name(&self) -> Option<&str> {
        self.selected_row().map(|r| r.name.as_str())
    }
    /// 名前の行（表示中の行の最初のもの）
    pub fn row(&self, name: &str) -> Option<&TreeRow> {
        self.rows.iter().find(|r| r.name == name)
    }
    /// 表示中の行の名前の並び
    pub fn names(&self) -> Vec<&str> {
        self.rows.iter().map(|r| r.name.as_str()).collect()
    }
}

/// `quick_open`（単位 #8）。検索語は持たない（原則 V）
#[derive(Debug, Clone, PartialEq, Default)]
pub struct QuickOpenInfo {
    pub open: bool,
    pub query_chars: u64,
    /// 候補の名前（12 行まで）
    pub items: Vec<String>,
    pub total: u64,
    pub selected: u64,
    /// `"empty"|"count"|"over"|"building"|"no_match"`
    pub status: String,
    pub rect: RectF,
    pub item_rects: Vec<RectF>,
}

/// `marks`：時刻の印（QPC。0 は無し）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Marks {
    pub tree: i64,
    pub index: i64,
    pub cands: i64,
    /// 単位 #9：操作の結果を受けた直後の描画（`PerfMark::TreeOp`）。古い IDE では 0
    pub treeop: i64,
    pub fsapply: i64,
}

fn json_i64(json: &str, key: &str) -> Option<i64> {
    num_text(json, key)?.parse().ok()
}

/// `"key":{…}` の本体（括弧は文字列の中を数えない）。null・無ければ None
fn object_body<'a>(json: &'a str, key: &str) -> Option<&'a str> {
    let rest = field(json, key).filter(|r| r.starts_with('{'))?;
    let (mut depth, mut in_str, mut esc) = (0usize, false, false);
    for (i, c) in rest.char_indices() {
        if in_str {
            match (esc, c) {
                (true, _) => esc = false,
                (false, '\\') => esc = true,
                (false, '"') => in_str = false,
                _ => {}
            }
            continue;
        }
        match c {
            '"' => in_str = true,
            '{' => depth += 1,
            '}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(&rest[..=i]);
                }
            }
            _ => {}
        }
    }
    None
}

/// 先頭が `"` の文字列リテラルを読み、（中身、残り）を返す（`\"`・`\\`・`\n`・`\r`・`\t`・`\uXXXX` を戻す）
fn read_string(s: &str) -> Option<(String, &str)> {
    let body = s.strip_prefix('"')?;
    let mut out = String::new();
    let mut it = body.char_indices();
    while let Some((i, c)) = it.next() {
        match c {
            '"' => return Some((out, &body[i + 1..])),
            '\\' => match it.next()?.1 {
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                'u' => {
                    let hex: String = it.by_ref().take(4).map(|(_, c)| c).collect();
                    out.push(char::from_u32(u32::from_str_radix(&hex, 16).ok()?).unwrap_or('?'));
                }
                c => out.push(c),
            },
            c => out.push(c),
        }
    }
    None
}

/// `"key":["a","b",…]`（null・無ければ None）
fn json_string_array(json: &str, key: &str) -> Option<Vec<String>> {
    let mut rest = field(json, key)?.strip_prefix('[')?;
    let mut out = Vec::new();
    loop {
        rest = rest.trim_start();
        if rest.starts_with(']') {
            return Some(out);
        }
        if let Some(r) = rest.strip_prefix(',') {
            rest = r;
            continue;
        }
        let (s, r) = read_string(rest)?;
        out.push(s);
        rest = r;
    }
}

/// `"key":[[a,b,c,d],…]`（個数は不定）
fn json_rect_list(json: &str, key: &str) -> Option<Vec<RectF>> {
    let mut tail = field(json, key)?.strip_prefix('[')?;
    let mut out = Vec::new();
    while let Some(open) = tail.find('[') {
        // 外側の `]` が先に来たら終わり
        if tail.find(']').is_some_and(|c| c < open) {
            break;
        }
        let after = &tail[open + 1..];
        let close = after.find(']')?;
        out.push(rect_f_from(&after[..close])?);
        tail = &after[close + 1..];
    }
    Some(out)
}

fn parse_tree_row(o: &str) -> Option<TreeRow> {
    Some(TreeRow {
        name: json_string(o, "name")?,
        depth: json_u64(o, "depth")?,
        kind: json_string(o, "kind")?,
        state: json_string(o, "state")?,
        expanded: json_bool(o, "expanded")?,
        y: json_f64(o, "y")?,
    })
}

/// `"tree":{…}`（無い・null・欠けたキーは None）。行のキー（`name`・`y` など）と混ざらないよう、`rows` より前の部分だけから
/// 木全体の値を読む
fn parse_tree(json: &str) -> Option<TreeInfo> {
    let body = object_body(json, "tree")?;
    let head = &body[..body.find("\"rows\":").unwrap_or(body.len())];
    Some(TreeInfo {
        root: json_string(head, "root"),
        focus: json_bool(head, "focus")?,
        selected: json_u64(head, "selected"),
        scroll: json_u64(head, "scroll")?,
        row_h: json_f64(head, "row_h")?,
        rect: json_rectf(head, "rect")?,
        listings: json_u64(head, "listings")?,
        index: json_string(head, "index")?,
        index_len: json_u64(head, "index_len")?,
        rows: array_objects(body, "rows")
            .into_iter()
            .filter_map(parse_tree_row)
            .collect(),
        // `op`・`editing` は行のキーと重ならない（行の名前は文字列の中なので `"op":` に当たらない）。並びに依らず本体から読む
        op: json_string(body, "op").unwrap_or_else(|| "none".to_string()),
        editing: object_body(body, "editing").and_then(parse_name_edit),
    })
}

fn parse_name_edit(o: &str) -> Option<NameEdit> {
    Some(NameEdit {
        kind: json_string(o, "kind")?,
        chars: json_u64(o, "chars")?,
        sel: json_pair(o, "sel")?,
        y: json_f64(o, "y")?,
    })
}

/// `"popup":{"owner":"tree","items":[{"id":1,"enabled":true},…]}`（無い・null・欠けたキーは None）
fn parse_popup(json: &str) -> Option<PopupInfo> {
    let body = object_body(json, "popup")?;
    Some(PopupInfo {
        owner: json_string(body, "owner")?,
        items: array_objects(body, "items")
            .into_iter()
            .filter_map(|o| {
                Some(PopupItem {
                    id: json_u64(o, "id")?,
                    enabled: json_bool(o, "enabled")?,
                })
            })
            .collect(),
    })
}

/// `tabs[]` の `missing`・`tooltip_dir`（無ければ `missing=false`・None）
fn parse_tab_ops(json: &str) -> Vec<TabOps> {
    tab_objects(json)
        .into_iter()
        .filter_map(|o| {
            Some(TabOps {
                id: json_u64(o, "id")?,
                missing: json_bool(o, "missing").unwrap_or(false),
                tooltip_dir: json_string(o, "tooltip_dir"),
                conflict: json_bool(o, "conflict").unwrap_or(false),
                confirm_next: json_bool(o, "confirm_next").unwrap_or(false),
                hash: json_hex(o, "hash"),
            })
        })
        .collect()
}

/// `"quick_open":{…}`（無い・null・欠けたキーは None）
fn parse_quick_open(json: &str) -> Option<QuickOpenInfo> {
    let body = object_body(json, "quick_open")?;
    Some(QuickOpenInfo {
        open: json_bool(body, "open")?,
        query_chars: json_u64(body, "query_chars")?,
        items: json_string_array(body, "items")?,
        total: json_u64(body, "total")?,
        selected: json_u64(body, "selected")?,
        status: json_string(body, "status")?,
        rect: json_rectf(body, "rect")?,
        item_rects: json_rect_list(body, "item_rects")?,
    })
}

fn parse_marks(json: &str) -> Option<Marks> {
    let body = object_body(json, "marks")?;
    Some(Marks {
        tree: json_i64(body, "tree")?,
        index: json_i64(body, "index")?,
        cands: json_i64(body, "cands")?,
        treeop: json_i64(body, "treeop").unwrap_or(0),
        fsapply: json_i64(body, "fsapply").unwrap_or(0),
    })
}

fn parse_watch(json: &str) -> Option<WatchInfo> {
    let body = object_body(json, "watch")?;
    Some(WatchInfo {
        thread: json_bool(body, "thread")?,
        targets: json_u64(body, "targets")?,
        root_ok: json_bool(body, "root_ok")?,
        batches: json_u64(body, "batches")?,
        overflows: json_u64(body, "overflows")?,
        stat_jobs: json_u64(body, "stat_jobs")?,
        reloads: json_u64(body, "reloads")?,
        dir_reloads: json_u64(body, "dir_reloads")?,
    })
}

/// `"recovery":{…}`（無い・null・欠けたキーは None。`dir`・`entries` などは他のオブジェクトと同名なので本体だけを読む）
fn parse_recovery(json: &str) -> Option<RecoveryProbe> {
    let b = object_body(json, "recovery")?;
    Some(RecoveryProbe {
        enabled: json_bool(b, "enabled")?,
        dir: json_bool(b, "dir")?,
        entries: json_u64(b, "entries")?,
        armed: json_bool(b, "armed")?,
        timer_fires: json_u64(b, "timer_fires")?,
        writes: json_u64(b, "writes")?,
        removes: json_u64(b, "removes")?,
        failures: json_u64(b, "failures")?,
        pending: json_u64(b, "pending")?,
        in_flight: json_u64(b, "in_flight")?,
        ui_us_last: json_u64(b, "ui_us_last")?,
        // まだ測っていない値は null でもよい
        worker_ms_last: json_f64(b, "worker_ms_last").unwrap_or(0.0),
        key_to_done_ms_last: json_f64(b, "key_to_done_ms_last").unwrap_or(0.0),
        candidates: json_u64(b, "candidates")?,
        scan_done: json_bool(b, "scan_done")?,
    })
}

/// `"errlog":{…}`（無い・null・欠けたキーは None）
fn parse_errlog(json: &str) -> Option<ErrlogProbe> {
    let b = object_body(json, "errlog")?;
    Some(ErrlogProbe {
        thread: json_bool(b, "thread")?,
        records: json_u64(b, "records")?,
        written: json_u64(b, "written")?,
        dropped: json_u64(b, "dropped")?,
        suppressed: json_u64(b, "suppressed")?,
        record_us_max: json_u64(b, "record_us_max")?,
        record_us_p95: json_u64(b, "record_us_p95").unwrap_or(0),
        write_ms_max: json_f64(b, "write_ms_max").unwrap_or(0.0),
        write_ms_last: json_f64(b, "write_ms_last").unwrap_or(0.0),
    })
}

/// `"key":{…}` のオブジェクトを取り除いた JSON（`settings` の中の `notice` が最上位の `notice` と取り違えられないように）
fn without_object(json: &str, key: &str) -> String {
    match object_body(json, key) {
        Some(body) => {
            let at = body.as_ptr() as usize - json.as_ptr() as usize;
            format!("{}null{}", &json[..at], &json[at + body.len()..])
        }
        None => json.to_string(),
    }
}

/// `"settings":{…}`（無い・null・欠けたキーは None）
fn parse_settings(json: &str) -> Option<SettingsProbe> {
    let b = object_body(json, "settings")?;
    Some(SettingsProbe {
        theme: json_u64(b, "theme")?,
        dark: json_bool(b, "dark")?,
        editor_font_hash: json_u64(b, "editor_font_hash")?,
        editor_size: json_u64(b, "editor_size")?,
        terminal_font_hash: json_u64(b, "terminal_font_hash")?,
        terminal_size: json_u64(b, "terminal_size")?,
        eol: json_u64(b, "eol")?,
        shell_hash: json_u64(b, "shell_hash")?,
        exclude_len: json_u64(b, "exclude_len")?,
        unsaved: json_bool(b, "unsaved")?,
        applies: json_u64(b, "applies")?,
        saves: json_u64(b, "saves")?,
        save_failures: json_u64(b, "save_failures")?,
        dialog_open: json_bool(b, "dialog_open")?,
        notice: json_string(b, "notice")?,
        editor_line_h: json_f64(b, "editor_line_h")?,
        editor_digit_w: json_f64(b, "editor_digit_w")?,
        terminal_cell_w: json_f64(b, "terminal_cell_w")?,
        terminal_cell_h: json_f64(b, "terminal_cell_h")?,
        font_sets: json_u64(b, "font_sets")?,
        full_invalidations: json_u64(b, "full_invalidations")?,
        load_us: json_u64(b, "load_us").unwrap_or(0),
    })
}

/// `"git":{…}`（無い・null・欠けたキーは None。単位 #22 の 5 項目・単位 #23 の 15 項目・単位 #24 の 8 項目は古い IDE 互換のため既定値）
fn parse_git(json: &str) -> Option<GitInfo> {
    let b = object_body(json, "git")?;
    Some(GitInfo {
        enabled: json_bool(b, "enabled")?,
        active: json_bool(b, "active")?,
        branch: json_string(b, "branch")?,
        detached: json_bool(b, "detached")?,
        initial: json_bool(b, "initial")?,
        operation: json_string(b, "operation")?,
        dirty_count: json_u64(b, "dirty_count")?,
        ahead: json_u64(b, "ahead")?,
        behind: json_u64(b, "behind")?,
        status_text: json_string(b, "status_text")?,
        tree_marked: json_u64(b, "tree_marked")?,
        hunks: json_u64(b, "hunks")?,
        hunk_added: json_u64(b, "hunk_added")?,
        hunk_modified: json_u64(b, "hunk_modified")?,
        hunk_deleted: json_u64(b, "hunk_deleted")?,
        refreshes: json_u64(b, "refreshes")?,
        diff_runs: json_u64(b, "diff_runs")?,
        runner_calls: json_u64(b, "runner_calls")?,
        active_is_diff: json_bool(b, "active_is_diff").unwrap_or(false),
        diff_hunk_count: json_u64(b, "diff_hunk_count").unwrap_or(0),
        diff_truncated: json_bool(b, "diff_truncated").unwrap_or(false),
        active_conflict_count: json_u64(b, "active_conflict_count").unwrap_or(0),
        discard_completed_count: json_u64(b, "discard_completed_count").unwrap_or(0),
        sidebar_sc: json_bool(b, "sidebar_sc").unwrap_or(false),
        sc_focused: json_bool(b, "sc_focused").unwrap_or(false),
        sc_input_focused: json_bool(b, "sc_input_focused").unwrap_or(false),
        staged_count: json_u64(b, "staged_count").unwrap_or(0) as usize,
        unstaged_count: json_u64(b, "unstaged_count").unwrap_or(0) as usize,
        conflict_count: json_u64(b, "conflict_count").unwrap_or(0) as usize,
        commit_chars: json_u64(b, "commit_chars").unwrap_or(0) as usize,
        commits_completed: json_u64(b, "commits_completed").unwrap_or(0),
        stage_ops_completed: json_u64(b, "stage_ops_completed").unwrap_or(0),
        branch_switches_completed: json_u64(b, "branch_switches_completed").unwrap_or(0),
        branch_picker_open: json_bool(b, "branch_picker_open").unwrap_or(false),
        branch_picker_count: json_u64(b, "branch_picker_count").unwrap_or(0) as usize,
        branch_picker_can_create: json_bool(b, "branch_picker_can_create").unwrap_or(false),
        branch_picker_invalid: json_bool(b, "branch_picker_invalid").unwrap_or(false),
        status_git_rect: json_rectf(b, "status_git_rect").unwrap_or_default(),
        remote_ops_completed: json_u64(b, "remote_ops_completed").unwrap_or(0),
        remote_busy: json_bool(b, "remote_busy").unwrap_or(false),
        stash_ops_completed: json_u64(b, "stash_ops_completed").unwrap_or(0),
        stash_picker_open: json_bool(b, "stash_picker_open").unwrap_or(false),
        stash_picker_count: json_u64(b, "stash_picker_count").unwrap_or(0) as usize,
        stash_picker_can_save: json_bool(b, "stash_picker_can_save").unwrap_or(false),
        history_opens_completed: json_u64(b, "history_opens_completed").unwrap_or(0),
        active_git_view: json_string(b, "active_git_view").unwrap_or_else(|| "none".to_string()),
    })
}

/// `"terminal":{…}`（無い・null・欠けたキーは None）
fn parse_terminal(json: &str) -> Option<TermInfo> {
    let b = object_body(json, "terminal")?;
    Some(TermInfo {
        state: json_string(b, "state")?,
        shell_pid: json_u64(b, "shell_pid")? as u32,
        cols: json_u64(b, "cols")?,
        rows: json_u64(b, "rows")?,
        cursor: json_pair(b, "cursor")?,
        cursor_visible: json_bool(b, "cursor_visible")?,
        row_hash: json_u64_array(b, "row_hash")?,
        scrollback: json_u64(b, "scrollback")?,
        view_offset: json_u64(b, "view_offset")?,
        top_line_hash: json_u64(b, "top_line_hash")?,
        exit_code: num_text(b, "exit_code").and_then(|t| t.parse().ok()),
        paints: json_u64(b, "paints")?,
        notifies: json_u64(b, "notifies")?,
        frame_timer_fires: json_u64(b, "frame_timer_fires")?,
        last_output_qpc: json_u64(b, "last_output_qpc")?,
        last_paint_qpc: json_u64(b, "last_paint_qpc")?,
        header_exited: json_bool(b, "header_exited")?,
        panel_visible: json_bool(b, "panel_visible")?,
        body: json_rectf(b, "body")?,
        cell: {
            let rest = field(b, "cell")?.strip_prefix('[')?;
            let (w, h) = rest[..rest.find(']')?].split_once(',')?;
            (w.trim().parse().ok()?, h.trim().parse().ok()?)
        },
        focused: json_bool(b, "focused")?,
        // 019 の項目：欠けていれば既定（古い IDE の応答を読めるように。`load_us` と同じ作法）。
        // 本体の先頭部分のキーと混ざらないよう、タブの列は `"tabs":` 以降だけから読む
        tabs: array_objects(b, "tabs")
            .into_iter()
            .filter_map(parse_term_tab)
            .collect(),
        active_number: json_u64(b, "active_number").unwrap_or(0),
        closing: json_u64(b, "closing").unwrap_or(0),
        add_rect: json_rectf(b, "add_rect").unwrap_or_default(),
    })
}

fn parse_term_tab(o: &str) -> Option<TermTabInfo> {
    Some(TermTabInfo {
        number: json_u64(o, "n")?,
        state: json_string(o, "state")?,
        shell_pid: json_u64(o, "pid")? as u32,
        rect: json_rectf(o, "rect")?,
    })
}

/// `"key":[1,2,3]`（空配列は空）
fn json_u64_array(json: &str, key: &str) -> Option<Vec<u64>> {
    let rest = field(json, key)?.strip_prefix('[')?;
    let inner = &rest[..rest.find(']')?];
    if inner.trim().is_empty() {
        return Some(Vec::new());
    }
    inner.split(',').map(|n| n.trim().parse().ok()).collect()
}

fn parse_conflict_bar(json: &str) -> Option<ConflictBarInfo> {
    let body = object_body(json, "conflict_bar")?;
    Some(ConflictBarInfo {
        visible: json_bool(body, "visible")?,
        busy: json_bool(body, "busy")?,
        keep: json_rect4(body, "keep")?,
        reload: json_rect4(body, "reload")?,
    })
}

// ---------------------------------------------------------------------------------------------
// メッセージ専用ウィンドウ

thread_local! {
    /// 直近に受け取った `WM_COPYDATA` の本文（UTF-8）
    static LAST: RefCell<Option<String>> = const { RefCell::new(None) };
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_COPYDATA {
        let cds = lp.0 as *const COPYDATASTRUCT;
        if !cds.is_null() {
            let cds = unsafe { &*cds };
            if cds.dwData == COPYDATA_ID && !cds.lpData.is_null() {
                let bytes = unsafe {
                    std::slice::from_raw_parts(cds.lpData as *const u8, cds.cbData as usize)
                };
                let text = String::from_utf8_lossy(bytes).into_owned();
                LAST.with(|l| *l.borrow_mut() = Some(text));
                return LRESULT(1);
            }
        }
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

static REGISTER: Once = Once::new();

/// perf のメッセージ専用ウィンドウ。作ったスレッドから `probe` を呼ぶこと
pub struct ProbeWindow {
    hwnd: HWND,
}

impl ProbeWindow {
    pub fn new() -> Option<ProbeWindow> {
        unsafe {
            let hinst = GetModuleHandleW(PCWSTR::null()).ok()?;
            REGISTER.call_once(|| {
                let wc = WNDCLASSW {
                    lpfnWndProc: Some(wndproc),
                    hInstance: hinst.into(),
                    lpszClassName: w!("ULIDE.PerfProbe"),
                    ..Default::default()
                };
                RegisterClassW(&wc);
            });
            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("ULIDE.PerfProbe"),
                w!("ulide-perf probe"),
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                Some(hinst.into()),
                None,
            )
            .ok()?;
            Some(ProbeWindow { hwnd })
        }
    }

    /// IDE のウィンドウが `ULIDE.EditorProbe` を持っているか（`ULIDE_PERF_READY` 付きで起動したか）
    pub fn available(ide: HWND) -> bool {
        unsafe { !GetPropW(ide, w!("ULIDE.EditorProbe")).is_invalid() }
    }

    /// 状態を問い合わせる。`line` は行の情報を得たい行（1 始まり。0 なら行の情報なし）。応答が無ければ None
    pub fn probe(&self, ide: HWND, line: usize) -> Option<Probe> {
        self.raw(ide, line).and_then(|s| parse(&s))
    }

    /// `probe` に単位 #3 のフィールド（`doc`・`dialog`・`notice`…）を足したもの
    pub fn probe_full(&self, ide: HWND, line: usize) -> Option<Full> {
        self.raw(ide, line).and_then(|s| parse_full(&s))
    }

    /// `probe_full` の失敗の理由つき版：応答なし（1 秒以内に返らない・終了）と、JSON の解析の失敗（欠けたキーの名前と
    /// 長さだけ。値は書かない：原則 V）を分ける
    pub fn probe_full_diag(&self, ide: HWND, line: usize) -> Result<Full, String> {
        let s = self
            .raw(ide, line)
            .ok_or_else(|| "probe did not answer (no reply within 1000 ms)".to_string())?;
        parse_full(&s).ok_or_else(|| {
            const BASE: [&str; 13] = [
                "hash",
                "len",
                "lines",
                "line",
                "col",
                "sel",
                "top",
                "dpi",
                "line_len",
                "line_hash",
                "text_left",
                "text_top",
                "line_h",
            ];
            let missing: Vec<&str> = BASE
                .iter()
                .copied()
                .filter(|k| !s.contains(&format!("\"{k}\":")))
                .collect();
            format!(
                "probe reply could not be parsed ({} bytes; base keys absent: {missing:?})",
                s.len()
            )
        })
    }

    fn raw(&self, ide: HWND, line: usize) -> Option<String> {
        LAST.with(|l| *l.borrow_mut() = None);
        // 返信の `WM_COPYDATA` は IDE が `SMTO_ABORTIFHUNG` で送る。このスレッドが 5 秒以上メッセージを見ていないと
        // （TO9 の `sleep` など）ハングとみなされ、返信が即座に捨てられる。送る前にキューを覗いてその判定を外す。
        unsafe {
            let mut m = MSG::default();
            let _ = PeekMessageW(&mut m, None, 0, 0, PM_NOREMOVE);
        }
        let mut result = 0usize;
        let r = unsafe {
            SendMessageTimeoutW(
                ide,
                WM_PROBE,
                WPARAM(self.hwnd.0 as usize),
                LPARAM(line as isize),
                SMTO_ABORTIFHUNG,
                1000,
                Some(&mut result),
            )
        };
        if r.0 == 0 {
            return None;
        }
        LAST.with(|l| l.borrow_mut().take())
    }
}

impl ProbeWindow {
    /// エディタに入力が届く状態にして内容を空にする：'x' を打って届かなければ F6 を 1 回押して打ち直す。
    /// 成功（'x' が届き、Ctrl+A → Delete で空に戻った）なら true
    pub fn ensure_editor_focus(&self, ide: HWND) -> bool {
        use crate::input;
        use std::thread::sleep;
        use std::time::Duration;
        use windows::Win32::UI::Input::KeyboardAndMouse::{VK_A, VK_DELETE, VK_F6};
        let landed = |me: &ProbeWindow| {
            sleep(Duration::from_millis(300));
            me.probe(ide, 0).is_some_and(|p| p.len == 1)
        };
        input::type_text("x");
        let mut ok = landed(self);
        if !ok {
            input::tap(VK_F6);
            input::type_text("x");
            ok = landed(self);
        }
        if !ok {
            return false;
        }
        input::key(VK_A, true, false);
        input::key(VK_DELETE, false, false);
        sleep(Duration::from_millis(300));
        self.probe(ide, 0).is_some_and(|p| p.len == 0)
    }
}

impl Drop for ProbeWindow {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

impl ProbeWindow {
    /// 単位 #21：probe の `git` だけ（応答なし・`git` なしは None。`probe_full_diag` より軽い）
    pub fn git(&self, ide: HWND) -> Option<GitInfo> {
        parse_git(&self.raw(ide, 0)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "{\"hash\":\"cbf29ce484222325\",\"len\":1234,\"lines\":56,\"line\":7,\"col\":8,\"sel\":[10,20],\"top\":3,\"dpi\":144,\"line_len\":9,\"line_hash\":\"00000000000000ab\",\"text_left\":48.00,\"text_top\":56.13,\"line_h\":17.00}";

    #[test]
    fn parses_sample() {
        let p = parse(SAMPLE).expect("parse");
        assert_eq!(p.hash, 0xcbf2_9ce4_8422_2325);
        assert_eq!((p.len, p.lines, p.line, p.col), (1234, 56, 7, 8));
        assert_eq!(p.sel, (10, 20));
        assert_eq!((p.top, p.dpi, p.line_len), (3, 144, 9));
        assert_eq!(p.line_hash, 0xab);
        assert!((p.text_left - 48.0).abs() < 1e-9);
        assert!((p.text_top - 56.13).abs() < 1e-9);
        assert!((p.line_h - 17.0).abs() < 1e-9);
    }

    #[test]
    fn tolerates_spaces_and_order() {
        let j = "{ \"len\": 1, \"hash\": \"00000000000000ff\", \"lines\": 1, \"line\": 1, \"col\": 1, \"sel\": [ 0 , 0 ], \"top\": 1, \"dpi\": 96, \"line_len\": 0, \"line_hash\": \"cbf29ce484222325\", \"text_left\": 40, \"text_top\": 1.5, \"line_h\": 17 }";
        let p = parse(j).expect("parse");
        assert_eq!(p.hash, 0xff);
        assert_eq!(p.sel, (0, 0));
        assert_eq!(p.text_left, 40.0);
        assert_eq!(p.line_hash, fnv1a(b""));
    }

    #[test]
    fn missing_or_bad_keys_are_none() {
        assert!(parse("").is_none());
        assert!(parse("{}").is_none());
        assert!(parse(&SAMPLE.replace("\"top\":3,", "")).is_none());
        assert!(parse(&SAMPLE.replace("\"len\":1234", "\"len\":x")).is_none());
        assert!(parse(&SAMPLE.replace("cbf29ce484222325", "zz")).is_none());
    }

    const FULL: &str = concat!(
        "{\"hash\":\"cbf29ce484222325\",\"len\":0,\"lines\":1,\"line\":1,\"col\":1,\"sel\":[0,0],",
        "\"top\":1,\"dpi\":96,\"line_len\":0,\"line_hash\":\"cbf29ce484222325\",",
        "\"text_left\":48.00,\"text_top\":30.00,\"line_h\":17.00,",
        "\"doc\":{\"name\":\"a\\\"b\\\\c\\u65e5.txt\",\"dirty\":true,\"ro\":false,",
        "\"enc\":\"UTF-8 (BOM)\",\"eol\":\"混在 (LF)\",\"loading\":false,\"saving\":true},",
        "\"dialog\":\"E-101\",\"dialog_kind\":\"InvalidEncoding\",\"notice\":null,",
        "\"load_done_qpc\":123456789}"
    );

    #[test]
    fn parses_unit3_fields() {
        let f = parse_full(FULL).expect("parse");
        let d = f.doc.as_ref().expect("doc");
        assert_eq!(d.name, "a\"b\\c日.txt");
        assert!(d.dirty && !d.ro && !d.loading && d.saving);
        assert_eq!(d.enc, "UTF-8 (BOM)");
        assert_eq!(f.eol(), "混在 (LF)");
        assert_eq!(f.dialog.as_deref(), Some("E-101"));
        assert_eq!(f.dialog_kind.as_deref(), Some("InvalidEncoding"));
        assert_eq!(f.notice, None);
        assert_eq!(f.load_done_qpc, Some(123_456_789));
        assert!(f.dialog_is("E-101") && f.dirty() && f.busy());
    }

    #[test]
    fn unit3_fields_null_or_missing() {
        let j = FULL
            .replace(
                &FULL[FULL.find("\"doc\":").unwrap()..],
                "\"doc\":null,\"dialog\":null,\"dialog_kind\":null,\"notice\":null,\"load_done_qpc\":null}",
            );
        let f = parse_full(&j).expect("parse");
        assert!(f.doc.is_none() && f.dialog.is_none() && f.notice.is_none());
        assert_eq!(f.load_done_qpc, None);
        assert_eq!(f.doc_name(), "");
        // 単位 #2 だけの JSON でも読める
        assert!(parse_full(SAMPLE).is_some());
        assert!(parse_full("{}").is_none());
    }

    const TABS: &str = concat!(
        "{\"hash\":\"cbf29ce484222325\",\"len\":0,\"lines\":1,\"line\":1,\"col\":1,\"sel\":[0,0],",
        "\"top\":1,\"dpi\":96,\"line_len\":0,\"line_hash\":\"cbf29ce484222325\",",
        "\"text_left\":48.00,\"text_top\":30.00,\"line_h\":17.00,",
        "\"doc\":{\"name\":\"b.txt\",\"dirty\":false,\"ro\":false,",
        "\"enc\":\"UTF-8\",\"eol\":\"LF\",\"loading\":false,\"saving\":false},",
        "\"dialog\":\"C-004\",\"dialog_kind\":null,\"notice\":null,\"load_done_qpc\":null,",
        "\"tabs\":[{\"id\":1,\"name\":\"a}\\\"].txt\",\"dirty\":true,\"ro\":false,\"rect\":[240,26,120,30]},",
        "{\"id\":2,\"name\":\"b.txt\",\"dirty\":false,\"ro\":true,\"rect\":[360,26,100,30]}],",
        "\"active\":2,\"tabbar\":{\"scroll\":12.5,\"max_scroll\":80.0,\"arrows\":true,",
        "\"view\":[260,26,900,30],\"arrow_left\":[240,26,20,30],\"arrow_right\":null},",
        "\"hover\":{\"id\":1,\"close\":true},\"tooltip\":1,\"dialog_target\":2}"
    );

    #[test]
    fn parses_unit4_fields() {
        let f = parse_full(TABS).expect("parse");
        assert_eq!(f.tabs.len(), 2);
        assert_eq!(f.tabs[0].name, "a}\"].txt");
        assert!(f.tabs[0].dirty && !f.tabs[0].ro);
        assert_eq!(f.tabs[0].rect, (240, 26, 120, 30));
        assert!(f.tabs[1].ro && !f.tabs[1].dirty);
        assert_eq!(f.active, Some(2));
        assert!(f.is_active("b.txt") && !f.is_active("a}\"].txt"));
        assert_eq!(f.active_tab().map(|t| t.id), Some(2));
        assert_eq!(f.tab("b.txt").map(|t| t.rect.0), Some(360));
        assert_eq!(f.tab_names(), vec!["a}\"].txt", "b.txt"]);
        assert!((f.tabbar.scroll - 12.5).abs() < 1e-9 && f.tabbar.arrows);
        assert_eq!(f.tabbar.view, (260, 26, 900, 30));
        assert_eq!(f.tabbar.arrow_left, Some((240, 26, 20, 30)));
        assert_eq!(f.tabbar.arrow_right, None);
        assert_eq!(f.hover, Some(Hover { id: 1, close: true }));
        assert_eq!((f.tooltip, f.dialog_target), (Some(1), Some(2)));
        assert!(f.dialog_is("C-004"));
        assert_eq!(f.doc_name(), "b.txt");
    }

    #[test]
    fn unit4_fields_empty_or_missing() {
        let j = TABS.replace(
            &TABS[TABS.find("\"doc\":").unwrap()..],
            "\"doc\":null,\"dialog\":null,\"dialog_kind\":null,\"notice\":null,\"load_done_qpc\":null,\"tabs\":[],\"active\":null,\"tabbar\":{\"scroll\":0.0,\"max_scroll\":0.0,\"arrows\":false,\"view\":[1,2,3,4],\"arrow_left\":null,\"arrow_right\":null},\"hover\":null,\"tooltip\":null,\"dialog_target\":null}",
        );
        let f = parse_full(&j).expect("parse");
        assert!(f.tabs.is_empty() && f.active.is_none() && f.doc.is_none());
        assert!(f.hover.is_none() && f.tooltip.is_none() && f.dialog_target.is_none());
        assert_eq!(f.exiting, 0); // 無ければ 0（単位 #14）
        let with =
            parse_full(&TABS.replace("\"dialog_target\":2}", "\"dialog_target\":2,\"exiting\":3}"))
                .expect("parse");
        assert_eq!(with.exiting, 3);
        assert!(!f.tabbar.arrows);
        assert_eq!(f.tabbar.view, (1, 2, 3, 4));
        // 単位 #3 までの応答でも読める
        let old = parse_full(SAMPLE).expect("parse");
        assert!(old.tabs.is_empty() && old.active.is_none());
    }

    #[test]
    fn parses_unit5_ime() {
        let j = SAMPLE.replace(
            "\"line_h\":17.00}",
            concat!(
                "\"line_h\":17.00,\"ime\":{\"composing\":true,\"comp_len\":9,",
                "\"comp_hash\":\"00000000000000ab\",\"cursor\":3,",
                "\"caret\":[10,20,2,17],\"line\":[0,20,800,17],\"enabled\":true}}"
            ),
        );
        let f = parse_full(&j).expect("parse");
        assert_eq!(
            f.ime,
            ImeProbe {
                composing: true,
                comp_len: 9,
                comp_hash: 0xab,
                cursor: 3,
                caret: [10, 20, 2, 17],
                line: [0, 20, 800, 17],
                enabled: true,
            }
        );
        // トップレベルの `line`（7）とは別に読めている
        assert_eq!(f.p.line, 7);
    }

    #[test]
    fn unit5_ime_absent_or_null_is_default() {
        assert_eq!(parse_full(SAMPLE).expect("parse").ime, ImeProbe::default());
        let j = SAMPLE.replace("\"line_h\":17.00}", "\"line_h\":17.00,\"ime\":null}");
        assert_eq!(parse_full(&j).expect("parse").ime, ImeProbe::default());
        assert!(!ImeProbe::default().enabled);
    }

    #[test]
    fn parses_unit6_syntax() {
        let j =
            |tail: &str| SAMPLE.replace("\"line_h\":17.00}", &format!("\"line_h\":17.00,{tail}}}"));
        let f = parse_full(&j("\"syntax\":{\"lang\":\"rust\",\"pending\":true}")).expect("parse");
        assert_eq!(
            f.syntax,
            Some(SyntaxProbe {
                rust: true,
                pending: true
            })
        );
        assert!(f.syntax_rust());
        assert_eq!(f.syntax_pending(), Some(true));
        let f = parse_full(&j("\"syntax\":{\"lang\":\"plain\",\"pending\":false}")).expect("parse");
        assert!(!f.syntax_rust());
        assert_eq!(f.syntax_pending(), Some(false));
        // 他のフィールドと並んでいても（最後のキーとして）読める。トップレベルの `line` とは別
        let f = parse_full(&j(
            "\"ime\":{\"composing\":false,\"line\":[0,1,2,3]},\"syntax\":{\"lang\":\"rust\",\"pending\":false}",
        ))
        .expect("parse");
        assert_eq!(f.syntax_pending(), Some(false));
        assert_eq!(f.p.line, 7);
    }

    #[test]
    fn unit6_syntax_absent_null_or_broken_is_none() {
        let f = parse_full(SAMPLE).expect("parse");
        assert!(f.syntax.is_none() && !f.syntax_rust() && f.syntax_pending().is_none());
        let null = SAMPLE.replace("\"line_h\":17.00}", "\"line_h\":17.00,\"syntax\":null}");
        assert!(parse_full(&null).expect("parse").syntax.is_none());
        let broken = SAMPLE.replace(
            "\"line_h\":17.00}",
            "\"line_h\":17.00,\"syntax\":{\"lang\":\"rust\"}}",
        );
        assert!(parse_full(&broken).expect("parse").syntax.is_none());
    }

    const FIND_JSON: &str = concat!(
        "\"find\":{\"open\":true,\"mode\":\"replace\",\"focus\":\"replace_all\",\"total\":3,",
        "\"current\":1,\"truncated\":false,\"pending\":true,\"no_match\":false,\"case\":true,",
        "\"replace_enabled\":false,\"query_chars\":3,\"replace_chars\":0,",
        "\"bar\":[520.50,56.00,420.00,60.00],\"items\":[",
        "[528.00,62.00,180.00,22.00],[712.00,62.00,22.00,22.00],[736.00,62.00,22.00,22.00],",
        "[760.00,62.00,22.00,22.00],[784.00,62.00,22.00,22.00],[528.00,90.00,180.00,22.00],",
        "[712.00,90.00,60.00,22.00],[776.00,90.00,80.00,22.00]]}"
    );

    fn with_tail(tail: &str) -> String {
        SAMPLE.replace("\"line_h\":17.00}", &format!("\"line_h\":17.00,{tail}}}"))
    }

    #[test]
    fn parses_unit7_find() {
        // `syntax` の後ろ（最後のキー）に付く。同名の `pending` と取り違えない
        let j = with_tail(&format!(
            "\"syntax\":{{\"lang\":\"rust\",\"pending\":false}},{FIND_JSON}"
        ));
        let f = parse_full(&j).expect("parse");
        let find = f.find.as_ref().expect("find");
        assert!(find.open && find.replace_mode && find.pending && find.case_sensitive);
        assert!(!find.truncated && !find.no_match && !find.replace_enabled);
        assert_eq!(find.focus, "replace_all");
        assert_eq!((find.total, find.current), (3, 1));
        assert_eq!((find.query_chars, find.replace_chars), (3, 0));
        assert_eq!(find.bar, [520.5, 56.0, 420.0, 60.0]);
        assert_eq!(find.items[find_item::QUERY], [528.0, 62.0, 180.0, 22.0]);
        assert_eq!(find.items[find_item::CLOSE], [784.0, 62.0, 22.0, 22.0]);
        assert_eq!(
            find.items[find_item::REPLACE_ALL],
            [776.0, 90.0, 80.0, 22.0]
        );
        assert!(f.find_open() && f.find_total() == Some(3));
        // `syntax` のほうは `pending:false` のまま
        assert_eq!(f.syntax_pending(), Some(false));
        assert_eq!(f.p.line, 7);
    }

    #[test]
    fn unit7_find_single_row_mode_and_editor_focus() {
        let json = FIND_JSON
            .replace("\"mode\":\"replace\"", "\"mode\":\"find\"")
            .replace("\"focus\":\"replace_all\"", "\"focus\":\"editor\"");
        let find = parse_full(&with_tail(&json))
            .expect("parse")
            .find
            .expect("find");
        assert!(!find.replace_mode);
        assert_eq!(find.focus, "editor");
    }

    #[test]
    fn unit7_find_null_absent_or_broken_is_none() {
        let f = parse_full(SAMPLE).expect("parse");
        assert!(f.find.is_none() && !f.find_open() && f.find_total().is_none());
        let null = with_tail("\"find\":null");
        assert!(parse_full(&null).expect("parse").find.is_none());
        // キーが欠ける・矩形が 8 個でない
        let broken = with_tail(&FIND_JSON.replace("\"total\":3,", ""));
        assert!(parse_full(&broken).expect("parse").find.is_none());
        let short = with_tail(&FIND_JSON.replace(",[776.00,90.00,80.00,22.00]", ""));
        assert!(parse_full(&short).expect("parse").find.is_none());
    }

    #[test]
    fn fnv_known_values() {
        assert_eq!(fnv1a(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv1a(b"a"), 0xaf63_dc4c_8601_ec8c);
        assert_ne!(fnv1a(b"b"), fnv1a(b"a"));
    }

    /// 自分宛てに WM_COPYDATA を送って、ウィンドウプロシージャが本文を取り込むことを確かめる
    #[test]
    fn window_captures_copydata() {
        let Some(w) = ProbeWindow::new() else {
            return; // メッセージ専用ウィンドウが作れない環境
        };
        LAST.with(|l| *l.borrow_mut() = None);
        let cds = COPYDATASTRUCT {
            dwData: COPYDATA_ID,
            cbData: SAMPLE.len() as u32,
            lpData: SAMPLE.as_ptr() as *mut std::ffi::c_void,
        };
        let r = unsafe {
            SendMessageW(
                w.hwnd,
                WM_COPYDATA,
                Some(WPARAM(0)),
                Some(LPARAM(&cds as *const COPYDATASTRUCT as isize)),
            )
        };
        assert_eq!(r.0, 1);
        let got = LAST.with(|l| l.borrow_mut().take()).expect("captured");
        assert_eq!(parse(&got).map(|p| p.len), Some(1234));
        // dwData が違うものは無視する
        let other = COPYDATASTRUCT { dwData: 1, ..cds };
        let r = unsafe {
            SendMessageW(
                w.hwnd,
                WM_COPYDATA,
                Some(WPARAM(0)),
                Some(LPARAM(&other as *const COPYDATASTRUCT as isize)),
            )
        };
        assert_eq!(r.0, 0);
        assert!(LAST.with(|l| l.borrow().is_none()));
    }

    // ----- 単位 #8：tree・quick_open・marks

    const TREE_TAIL: &str = ",\"find\":null,\"tree\":{\"root\":\"ws_a\",\"focus\":true,\"selected\":1,\"scroll\":0,\"row_h\":22.00,\"rect\":[0.00,26.00,240.00,600.50],\"listings\":2,\"index\":\"building\",\"index_len\":1234,\"rows\":[{\"name\":\"ws_a\",\"depth\":0,\"kind\":\"dir\",\"state\":\"loaded\",\"expanded\":true,\"y\":26.00},{\"name\":\"bidi {\\\"x\\\"}\",\"depth\":1,\"kind\":\"dir\",\"state\":\"notloaded\",\"expanded\":false,\"y\":48.00},{\"name\":\"a\\\\u{202E}b.txt\",\"depth\":2,\"kind\":\"file\",\"state\":\"none\",\"expanded\":false,\"y\":70.00}]},\"quick_open\":{\"open\":true,\"query_chars\":4,\"items\":[\"main.rs\",\"MAIN_notes.txt\",\"a\\\"b\"],\"total\":3,\"selected\":0,\"status\":\"count\",\"rect\":[100.00,40.00,500.00,120.00],\"item_rects\":[[100.00,70.00,500.00,22.00],[100.00,92.00,500.00,22.00]]},\"marks\":{\"tree\":123456789,\"index\":0,\"cands\":123456790}}";

    fn append8(tail: &str) -> String {
        format!("{}{tail}", SAMPLE.trim_end_matches('}'))
    }

    #[test]
    fn parses_tree_quick_open_and_marks() {
        let f = parse_full(&append8(TREE_TAIL)).expect("parse");
        let t = f.tree.as_ref().expect("tree");
        assert_eq!(t.root.as_deref(), Some("ws_a"));
        assert!(t.focus);
        assert_eq!((t.selected, t.scroll, t.listings), (Some(1), 0, 2));
        assert_eq!(t.row_h, 22.0);
        assert_eq!(t.rect, [0.0, 26.0, 240.0, 600.5]);
        assert_eq!((t.index.as_str(), t.index_len), ("building", 1234));
        assert_eq!(t.rows.len(), 3);
        // 名前の中の括弧・引用符・`\u{202E}` の文字列があっても行が壊れない
        assert_eq!(t.names(), ["ws_a", "bidi {\"x\"}", "a\\u{202E}b.txt"]);
        assert_eq!(t.rows[1].kind, "dir");
        assert_eq!(t.rows[1].state, "notloaded");
        assert!(t.rows[0].expanded && !t.rows[1].expanded);
        assert_eq!(t.rows[2].depth, 2);
        assert_eq!(t.rows[2].y, 70.0);
        // 選択（添字 1）は y = 48 の行
        assert_eq!(t.selected_name(), Some("bidi {\"x\"}"));
        assert_eq!(t.visible_index(&t.rows[2]), 2);
        assert!(t.row("ws_a").is_some() && t.row("zzz").is_none());
        let q = f.quick_open.as_ref().expect("quick_open");
        assert!(q.open);
        assert_eq!((q.query_chars, q.total, q.selected), (4, 3, 0));
        assert_eq!(q.items, ["main.rs", "MAIN_notes.txt", "a\"b"]);
        assert_eq!(q.status, "count");
        assert_eq!(q.rect, [100.0, 40.0, 500.0, 120.0]);
        assert_eq!(q.item_rects.len(), 2);
        assert_eq!(q.item_rects[1], [100.0, 92.0, 500.0, 22.0]);
        assert_eq!(
            f.marks,
            Some(Marks {
                tree: 123_456_789,
                index: 0,
                cands: 123_456_790,
                treeop: 0,
                fsapply: 0,
            })
        );
        // 単位 #8 の応答：`op` は none、`editing`・単位 #9 の追加は無し
        assert_eq!(t.op, "none");
        assert!(t.editing.is_none() && f.popup.is_none() && f.dialog_reason.is_none());
        assert_eq!(f.tree_op(), "none");
        // 既存のフィールドは同じに読める（tree の中の `selected`・`scroll`・`y` などと混ざらない）
        assert_eq!((f.p.len, f.p.line, f.p.top), (1234, 7, 3));
        assert!(f.find.is_none());
    }

    #[test]
    fn tree_quick_open_and_marks_may_be_null_or_absent() {
        let j = append8(
            ",\"tree\":null,\"quick_open\":null,\"marks\":{\"tree\":0,\"index\":0,\"cands\":0}}",
        );
        let f = parse_full(&j).expect("parse");
        assert!(f.tree.is_none() && f.quick_open.is_none());
        assert_eq!(f.marks, Some(Marks::default()));
        // 古い IDE：どれも無い
        let old = parse_full(SAMPLE).expect("parse");
        assert!(old.tree.is_none() && old.quick_open.is_none() && old.marks.is_none());
        // ルートなし・選択なし・行なし
        let j = append8(
            ",\"tree\":{\"root\":null,\"focus\":false,\"selected\":null,\"scroll\":0,\"row_h\":22.00,\"rect\":[0.00,26.00,240.00,500.00],\"listings\":0,\"index\":\"none\",\"index_len\":0,\"rows\":[]},\"quick_open\":{\"open\":false,\"query_chars\":0,\"items\":[],\"total\":0,\"selected\":0,\"status\":\"empty\",\"rect\":[0.00,0.00,0.00,0.00],\"item_rects\":[]},\"marks\":{\"tree\":5,\"index\":6,\"cands\":7}}",
        );
        let f = parse_full(&j).expect("parse");
        let t = f.tree.expect("tree");
        assert_eq!((t.root.clone(), t.selected), (None, None));
        assert!(t.rows.is_empty() && !t.focus);
        assert_eq!(t.selected_name(), None);
        let q = f.quick_open.expect("quick_open");
        assert!(!q.open && q.items.is_empty() && q.item_rects.is_empty());
        assert_eq!(q.status, "empty");
        assert_eq!(f.marks.map(|m| (m.tree, m.index, m.cands)), Some((5, 6, 7)));
    }

    #[test]
    fn selected_row_follows_the_scroll_offset() {
        let t = TreeInfo {
            selected: Some(12),
            scroll: 10,
            row_h: 22.0,
            rect: [0.0, 26.0, 240.0, 500.0],
            rows: (0..3)
                .map(|i| TreeRow {
                    name: format!("r{}", 10 + i),
                    y: 26.0 + 22.0 * f64::from(i),
                    ..TreeRow::default()
                })
                .collect(),
            ..TreeInfo::default()
        };
        assert_eq!(t.selected_name(), Some("r12"));
        let off = TreeInfo {
            selected: Some(40),
            ..t.clone()
        };
        assert_eq!(off.selected_name(), None);
    }

    // ----- 単位 #9：tree.op・editing・deleting・tabs[].missing・popup・dialog_*・clipboard_len・marks.treeop

    const OPS_TAIL: &str = concat!(
        ",\"tabs\":[{\"id\":3,\"name\":\"lib.rs\",\"dirty\":true,\"ro\":false,\"rect\":[240,26,120,30],",
        "\"missing\":true,\"tooltip_dir\":\"source\"},",
        "{\"id\":4,\"name\":\"b.txt\",\"dirty\":false,\"ro\":false,\"rect\":[360,26,100,30],",
        "\"missing\":false,\"tooltip_dir\":null}],\"active\":3,",
        "\"dialog\":\"C-007\",\"dialog_kind\":\"Locked\",\"dialog_folder\":true,\"dialog_unsaved\":1,",
        "\"dialog_reason\":\"Reserved\",",
        "\"popup\":{\"owner\":\"tree\",\"items\":[{\"id\":1,\"enabled\":true},{\"id\":7,\"enabled\":false}]},",
        "\"clipboard_len\":23,\"find\":null,",
        "\"tree\":{\"root\":\"ops-12345678\",\"focus\":true,\"selected\":1,\"scroll\":0,\"row_h\":22.00,",
        "\"rect\":[0.00,26.00,240.00,600.00],\"listings\":3,\"index\":\"none\",\"index_len\":0,",
        "\"op\":\"editing\",\"editing\":{\"kind\":\"rename\",\"chars\":7,\"sel\":[0,4],\"y\":92.00},",
        "\"rows\":[{\"name\":\"ops-12345678\",\"depth\":0,\"kind\":\"dir\",\"state\":\"loaded\",\"expanded\":true,\"y\":26.00},",
        "{\"name\":\"op\\\":\\\"x\",\"depth\":1,\"kind\":\"dir\",\"state\":\"deleting\",\"expanded\":false,\"y\":48.00}]},",
        "\"quick_open\":null,\"marks\":{\"tree\":10,\"index\":0,\"cands\":0,\"treeop\":123456789}}"
    );

    #[test]
    fn parses_unit9_tree_op_editing_and_deleting() {
        let f = parse_full(&append8(OPS_TAIL)).expect("parse");
        let t = f.tree.as_ref().expect("tree");
        assert_eq!(t.op, "editing");
        assert_eq!(f.tree_op(), "editing");
        let e = f.editing().expect("editing");
        assert_eq!(e.kind, "rename");
        assert_eq!((e.chars, e.sel), (7, (0, 4)));
        assert_eq!(e.y, 92.0);
        // 行の名前に `op":"x` が入っていても op・行は壊れない
        assert_eq!(t.names(), ["ops-12345678", "op\":\"x"]);
        assert_eq!(t.rows[1].state, "deleting");
        // 木全体の値は `editing` の `sel`・`y` と混ざらない
        assert_eq!((t.selected, t.scroll, t.listings), (Some(1), 0, 3));
        // トップレベルの `sel`・`line` は単位 #2 のまま
        assert_eq!(f.p.sel, (10, 20));
        assert_eq!(f.p.line, 7);
    }

    #[test]
    fn parses_unit9_tabs_dialog_popup_clipboard_and_marks() {
        let f = parse_full(&append8(OPS_TAIL)).expect("parse");
        assert_eq!(f.tab_names(), ["lib.rs", "b.txt"]);
        assert_eq!(f.tab_missing("lib.rs"), Some(true));
        assert_eq!(f.tab_missing("b.txt"), Some(false));
        assert_eq!(f.tab_missing("zzz"), None);
        assert_eq!(
            f.tab_ops("lib.rs").and_then(|t| t.tooltip_dir.as_deref()),
            Some("source")
        );
        assert_eq!(
            f.tab_ops("b.txt").map(|t| t.tooltip_dir.clone()),
            Some(None)
        );
        assert!(f.dialog_is("C-007"));
        assert_eq!(f.dialog_kind.as_deref(), Some("Locked"));
        assert_eq!(f.dialog_folder, Some(true));
        assert_eq!(f.dialog_unsaved, Some(1));
        assert_eq!(f.dialog_reason.as_deref(), Some("Reserved"));
        let p = f.popup.as_ref().expect("popup");
        assert_eq!(p.owner, "tree");
        assert_eq!(
            p.items,
            [
                PopupItem {
                    id: 1,
                    enabled: true
                },
                PopupItem {
                    id: 7,
                    enabled: false
                }
            ]
        );
        assert_eq!(
            (p.enabled(1), p.enabled(7), p.enabled(2)),
            (Some(true), Some(false), None)
        );
        assert_eq!(f.clipboard_len, Some(23));
        assert_eq!(f.mark_treeop(), 123_456_789);
        assert_eq!(f.mark_tree(), 10);
        let s = f.ops_brief();
        assert!(s.contains("op editing") && s.contains("Reserved"), "{s}");
        // 名前の文字列は要約に入らない（原則 V）
        assert!(!s.contains("lib.rs") && !s.contains("source"), "{s}");
    }

    #[test]
    fn unit9_fields_null_or_absent() {
        // 単位 #8 までの応答：どれも無い
        let old = parse_full(&append8(TREE_TAIL)).expect("parse");
        assert!(old.popup.is_none() && old.dialog_folder.is_none() && old.dialog_unsaved.is_none());
        assert!(old.clipboard_len.is_none() && old.tab_ops.is_empty());
        assert_eq!(old.mark_treeop(), 0);
        assert!(old.editing().is_none());
        // null・名前入力なし
        let j = OPS_TAIL
            .replace(
                "\"op\":\"editing\",\"editing\":{\"kind\":\"rename\",\"chars\":7,\"sel\":[0,4],\"y\":92.00},",
                "\"op\":\"running\",\"editing\":null,",
            )
            .replace(
                "\"popup\":{\"owner\":\"tree\",\"items\":[{\"id\":1,\"enabled\":true},{\"id\":7,\"enabled\":false}]}",
                "\"popup\":null",
            )
            .replace("\"dialog_folder\":true,\"dialog_unsaved\":1,", "\"dialog_folder\":null,\"dialog_unsaved\":null,")
            .replace("\"clipboard_len\":23", "\"clipboard_len\":null");
        let f = parse_full(&append8(&j)).expect("parse");
        assert_eq!(f.tree_op(), "running");
        assert!(f.editing().is_none() && f.popup.is_none());
        assert!(
            f.dialog_folder.is_none() && f.dialog_unsaved.is_none() && f.clipboard_len.is_none()
        );
        // 空のメニュー
        let j = OPS_TAIL.replace(
            "\"items\":[{\"id\":1,\"enabled\":true},{\"id\":7,\"enabled\":false}]",
            "\"items\":[]",
        );
        let p = parse_full(&append8(&j))
            .expect("parse")
            .popup
            .expect("popup");
        assert!(p.items.is_empty());
        // 欠けた名前入力は None（木は読める）
        let j = OPS_TAIL.replace("\"chars\":7,", "");
        let f = parse_full(&append8(&j)).expect("parse");
        assert!(f.tree.is_some() && f.editing().is_none());
        assert!(Full::default().tree_op() == "none" && Full::default().mark_tree() == 0);
    }

    const RECOVERY_JSON: &str = concat!(
        "{\"hash\":\"cbf29ce484222325\",\"len\":0,\"lines\":1,\"line\":1,\"col\":1,\"sel\":[0,0],",
        "\"top\":1,\"dpi\":96,\"line_len\":0,\"line_hash\":\"cbf29ce484222325\",",
        "\"text_left\":48.00,\"text_top\":30.00,\"line_h\":17.00,\"dialog\":\"C-003\",\"notice\":\"W-103\",",
        "\"recovery\":{\"enabled\":true,\"dir\":true,\"entries\":2,\"armed\":false,\"timer_fires\":7,",
        "\"writes\":5,\"removes\":1,\"failures\":3,\"pending\":0,\"in_flight\":1,\"ui_us_last\":412,",
        "\"worker_ms_last\":12.5,\"key_to_done_ms_last\":null,\"candidates\":4,\"scan_done\":true},",
        "\"errlog\":{\"thread\":true,\"records\":9,\"written\":8,\"dropped\":1,\"suppressed\":2,",
        "\"record_us_max\":33,\"write_ms_max\":1.25}}"
    );

    #[test]
    fn parses_recovery_and_errlog() {
        let f = parse_full(RECOVERY_JSON).expect("parse");
        assert!(f.dialog_is("C-003"));
        assert_eq!(f.notice.as_deref(), Some("W-103"));
        let r = f.recovery.expect("recovery");
        assert!(r.enabled && r.dir && !r.armed && r.scan_done);
        assert_eq!(
            (r.entries, r.timer_fires, r.writes, r.removes),
            (2, 7, 5, 1)
        );
        assert_eq!(
            (r.failures, r.pending, r.in_flight, r.ui_us_last),
            (3, 0, 1, 412)
        );
        assert_eq!(
            (r.worker_ms_last, r.key_to_done_ms_last, r.candidates),
            (12.5, 0.0, 4)
        );
        let e = f.errlog.expect("errlog");
        assert!(e.thread);
        assert_eq!(
            (e.records, e.written, e.dropped, e.suppressed),
            (9, 8, 1, 2)
        );
        assert_eq!((e.record_us_max, e.write_ms_max), (33, 1.25));
    }

    #[test]
    fn recovery_and_errlog_absent_or_null_are_none() {
        let cut = RECOVERY_JSON.find(",\"recovery\"").unwrap();
        let old = format!("{}}}", &RECOVERY_JSON[..cut]);
        let f = parse_full(&old).expect("parse");
        assert!(f.recovery.is_none() && f.errlog.is_none());
        let nulls = format!(
            "{},\"recovery\":null,\"errlog\":null}}",
            &RECOVERY_JSON[..cut]
        );
        let f = parse_full(&nulls).expect("parse");
        assert!(f.recovery.is_none() && f.errlog.is_none());
        // 欠けたキーは None（契約とずれたら気づける）
        let broken = RECOVERY_JSON.replace("\"scan_done\":true", "\"scan\":true");
        let f = parse_full(&broken).expect("parse");
        assert!(f.recovery.is_none() && f.errlog.is_some());
    }
    const TERM_JSON: &str = concat!(
        "{\"hash\":\"cbf29ce484222325\",\"len\":0,\"lines\":1,\"line\":1,\"col\":1,\"sel\":[0,0],",
        "\"top\":1,\"dpi\":96,\"line_len\":0,\"line_hash\":\"cbf29ce484222325\",",
        "\"text_left\":48.00,\"text_top\":30.00,\"line_h\":17.00,\"dialog\":null,",
        "\"terminal\":{\"state\":\"exited\",\"shell_pid\":4242,\"cols\":100,\"rows\":3,\"cursor\":[2,5],",
        "\"cursor_visible\":false,\"row_hash\":[12638153115695167455,1,12638153115695167455],",
        "\"scrollback\":9,\"view_offset\":0,\"top_line_hash\":77,\"exit_code\":-1,\"paints\":5,\"notifies\":6,",
        "\"frame_timer_fires\":7,\"last_output_qpc\":8,\"last_paint_qpc\":9,\"header_exited\":true,",
        "\"panel_visible\":true,\"body\":[10.00,500.00,956.00,203.00],\"cell\":[8.000,17.000],\"focused\":true,",
        "\"tabs\":[{\"n\":1,\"state\":\"exited\",\"pid\":4242,\"rect\":[1.00,2.00,80.00,22.00]},",
        "{\"n\":3,\"state\":\"running\",\"pid\":77,\"rect\":[81.00,2.00,80.00,22.00]}],",
        "\"active_number\":3,\"closing\":1,\"add_rect\":[170.00,2.00,22.00,22.00]},\"marks\":{\"tree\":0}}"
    );

    #[test]
    fn parses_terminal() {
        let f = parse_full(TERM_JSON).expect("parse");
        let t = f.terminal.expect("terminal");
        assert_eq!(
            (t.state.as_str(), t.shell_pid, t.cols, t.rows),
            ("exited", 4242, 100, 3)
        );
        assert_eq!(t.cursor, (2, 5));
        assert!(!t.cursor_visible && t.header_exited && t.panel_visible);
        assert_eq!(t.row_hash.len(), 3);
        assert_eq!((t.scrollback, t.view_offset, t.top_line_hash), (9, 0, 77));
        assert_eq!(t.exit_code, Some(-1));
        assert_eq!((t.paints, t.notifies, t.frame_timer_fires), (5, 6, 7));
        assert_eq!((t.last_output_qpc, t.last_paint_qpc), (8, 9));
        assert_eq!(t.body, [10.0, 500.0, 956.0, 203.0]);
        assert_eq!(t.cell, (8.0, 17.0));
        assert!(t.focused);
        // 019：タブの要約
        assert_eq!(t.tabs.len(), 2);
        assert_eq!(
            t.tabs[1],
            TermTabInfo {
                number: 3,
                state: "running".into(),
                shell_pid: 77,
                rect: [81.0, 2.0, 80.0, 22.0],
            }
        );
        assert_eq!((t.active_number, t.closing), (3, 1));
        assert_eq!(t.add_rect, [170.0, 2.0, 22.0, 22.0]);
    }

    /// 019 の項目が無い古い応答でも `terminal` は読め、新しい項目は既定になる。
    #[test]
    fn old_terminal_without_the_tab_fields_still_parses() {
        let from = TERM_JSON.find(",\"tabs\"").unwrap();
        let to = TERM_JSON.find("},\"marks\"").unwrap();
        let old = format!("{}{}", &TERM_JSON[..from], &TERM_JSON[to..]);
        let t = parse_full(&old).expect("parse").terminal.expect("terminal");
        assert_eq!((t.state.as_str(), t.shell_pid), ("exited", 4242));
        assert!(t.tabs.is_empty());
        assert_eq!((t.active_number, t.closing, t.add_rect), (0, 0, [0.0; 4]));
        // 並びが空の応答（state none）
        let none = TERM_JSON
            .replace(
                "\"state\":\"exited\",\"shell_pid\":4242",
                "\"state\":\"none\",\"shell_pid\":0",
            )
            .replace("\"tabs\":[{", "\"tabs\":[],\"x\":[{");
        let t = parse_full(&none).unwrap().terminal.unwrap();
        assert_eq!(t.state, "none");
        assert!(t.tabs.is_empty());
    }

    #[test]
    fn terminal_absent_null_or_broken_is_none() {
        let cut = TERM_JSON.find(",\"terminal\"").unwrap();
        let old = format!("{}}}", &TERM_JSON[..cut]);
        assert!(parse_full(&old).expect("parse").terminal.is_none());
        let nulls = format!("{},\"terminal\":null}}", &TERM_JSON[..cut]);
        assert!(parse_full(&nulls).expect("parse").terminal.is_none());
        let broken = TERM_JSON.replace("\"panel_visible\":true", "\"panel\":true");
        assert!(parse_full(&broken).expect("parse").terminal.is_none());
        let exit_null = TERM_JSON.replace("\"exit_code\":-1", "\"exit_code\":null");
        let t = parse_full(&exit_null).unwrap().terminal.unwrap();
        assert_eq!(t.exit_code, None);
        let empty = TERM_JSON.replace("[12638153115695167455,1,12638153115695167455]", "[]");
        assert!(
            parse_full(&empty)
                .unwrap()
                .terminal
                .unwrap()
                .row_hash
                .is_empty()
        );
    }

    #[test]
    fn term_rows_helpers() {
        let t = TermInfo {
            row_hash: vec![
                fnv1a(b"C:\\> echo hi"),
                fnv1a(b"hi"),
                fnv1a(b""),
                fnv1a(b""),
            ],
            ..TermInfo::default()
        };
        assert_eq!(t.filled_rows(), 2);
        assert!(t.brief().contains("rows_filled 2"));
    }

    #[test]
    fn parses_settings_and_absent_is_none() {
        let body = concat!(
            "{\"theme\":2,\"dark\":true,\"editor_font_hash\":18446744073709551615,\"editor_size\":11,",
            "\"terminal_font_hash\":5,\"terminal_size\":16,\"eol\":1,\"shell_hash\":7,\"exclude_len\":9,",
            "\"unsaved\":false,\"applies\":2,\"saves\":3,\"save_failures\":1,\"dialog_open\":true,",
            "\"notice\":\"W-002\",\"editor_line_h\":17.5,\"editor_digit_w\":8.25,\"terminal_cell_w\":9.5,",
            "\"terminal_cell_h\":19.0,\"font_sets\":4,\"full_invalidations\":6}"
        );
        let base = &RECOVERY_JSON[..RECOVERY_JSON.find(",\"recovery\"").unwrap()];
        let f = parse_full(&format!("{base},\"settings\":{body}}}")).expect("parse");
        let s = f.settings.expect("settings");
        assert_eq!((s.theme, s.dark, s.editor_font_hash), (2, true, u64::MAX));
        assert_eq!((s.terminal_size, s.eol, s.exclude_len), (16, 1, 9));
        assert!(s.dialog_open && !s.unsaved);
        assert_eq!(s.notice, "W-002");
        assert_eq!((s.editor_line_h, s.terminal_cell_w), (17.5, 9.5));
        assert_eq!((s.font_sets, s.full_invalidations), (4, 6));
        let old = parse_full(&format!("{base}}}")).expect("parse");
        assert!(old.settings.is_none());
        let nul = parse_full(&format!("{base},\"settings\":null}}")).expect("parse");
        assert!(nul.settings.is_none());
    }

    #[test]
    fn parses_git_and_absent_is_none() {
        let body = concat!(
            "{\"enabled\":true,\"active\":true,\"branch\":\"ma\\\"in\",\"detached\":false,\"initial\":false,",
            "\"operation\":\"merge\",\"dirty_count\":3,\"ahead\":1,\"behind\":2,\"status_text\":\"main *3 ↑1\",",
            "\"tree_marked\":3,\"hunks\":2,\"hunk_added\":1,\"hunk_modified\":1,\"hunk_deleted\":0,",
            "\"refreshes\":4,\"diff_runs\":5,\"runner_calls\":6}"
        );
        let base = &RECOVERY_JSON[..RECOVERY_JSON.find(",\"recovery\"").unwrap()];
        let f = parse_full(&format!("{base},\"git\":{body}}}")).expect("parse");
        let g = f.git.expect("git");
        assert!(g.enabled && g.active && !g.detached && !g.initial);
        assert_eq!(
            (g.branch.as_str(), g.operation.as_str()),
            ("ma\"in", "merge")
        );
        assert_eq!(
            (g.dirty_count, g.ahead, g.behind, g.tree_marked),
            (3, 1, 2, 3)
        );
        assert_eq!(g.status_text, "main *3 ↑1");
        assert_eq!(
            (g.hunks, g.hunk_added, g.hunk_modified, g.hunk_deleted),
            (2, 1, 1, 0)
        );
        assert_eq!((g.refreshes, g.diff_runs, g.runner_calls), (4, 5, 6));
        assert!(!g.active_is_diff && !g.diff_truncated);
        assert_eq!(
            (
                g.diff_hunk_count,
                g.active_conflict_count,
                g.discard_completed_count
            ),
            (0, 0, 0)
        );
        // 単位 #22 の 5 フィールド付き（23 フィールド）。単位 #23 の 15 フィールドは既定値
        let body22 = body.replace(
            "\"runner_calls\":6}",
            "\"runner_calls\":6,\"active_is_diff\":true,\"diff_hunk_count\":3,\"diff_truncated\":true,\"active_conflict_count\":2,\"discard_completed_count\":4}",
        );
        let g22 = parse_full(&format!("{base},\"git\":{body22}}}"))
            .expect("parse")
            .git
            .expect("git");
        assert!(g22.active_is_diff && g22.diff_truncated);
        assert_eq!(
            (
                g22.diff_hunk_count,
                g22.active_conflict_count,
                g22.discard_completed_count
            ),
            (3, 2, 4)
        );
        assert!(
            !g22.sidebar_sc
                && !g22.sc_focused
                && !g22.sc_input_focused
                && !g22.branch_picker_open
                && !g22.branch_picker_can_create
                && !g22.branch_picker_invalid
        );
        assert_eq!(
            (
                g22.staged_count,
                g22.unstaged_count,
                g22.conflict_count,
                g22.commit_chars,
                g22.branch_picker_count,
            ),
            (0, 0, 0, 0, 0)
        );
        assert_eq!(
            (
                g22.commits_completed,
                g22.stage_ops_completed,
                g22.branch_switches_completed,
            ),
            (0, 0, 0)
        );
        assert_eq!(g22.status_git_rect, [0.0; 4]);
        // 単位 #23 の 15 フィールド付き（全 38 フィールド）
        let body23 = body22.replace(
            "\"discard_completed_count\":4}",
            concat!(
                "\"discard_completed_count\":4,",
                "\"sidebar_sc\":true,\"sc_focused\":true,\"sc_input_focused\":true,",
                "\"staged_count\":2,\"unstaged_count\":3,\"conflict_count\":1,\"commit_chars\":14,",
                "\"commits_completed\":7,\"stage_ops_completed\":9,\"branch_switches_completed\":2,",
                "\"branch_picker_open\":true,\"branch_picker_count\":5,",
                "\"branch_picker_can_create\":true,\"branch_picker_invalid\":true,",
                "\"status_git_rect\":[12.50,698.00,118.25,22.00]}"
            ),
        );
        let g23 = parse_full(&format!("{base},\"git\":{body23}}}"))
            .expect("parse")
            .git
            .expect("git");
        assert_eq!(
            g23,
            GitInfo {
                enabled: true,
                active: true,
                branch: "ma\"in".into(),
                detached: false,
                initial: false,
                operation: "merge".into(),
                dirty_count: 3,
                ahead: 1,
                behind: 2,
                status_text: "main *3 ↑1".into(),
                tree_marked: 3,
                hunks: 2,
                hunk_added: 1,
                hunk_modified: 1,
                hunk_deleted: 0,
                refreshes: 4,
                diff_runs: 5,
                runner_calls: 6,
                active_is_diff: true,
                diff_hunk_count: 3,
                diff_truncated: true,
                active_conflict_count: 2,
                discard_completed_count: 4,
                sidebar_sc: true,
                sc_focused: true,
                sc_input_focused: true,
                staged_count: 2,
                unstaged_count: 3,
                conflict_count: 1,
                commit_chars: 14,
                commits_completed: 7,
                stage_ops_completed: 9,
                branch_switches_completed: 2,
                branch_picker_open: true,
                branch_picker_count: 5,
                branch_picker_can_create: true,
                branch_picker_invalid: true,
                status_git_rect: [12.5, 698.0, 118.25, 22.0],
                remote_ops_completed: 0,
                remote_busy: false,
                stash_ops_completed: 0,
                stash_picker_open: false,
                stash_picker_count: 0,
                stash_picker_can_save: false,
                history_opens_completed: 0,
                active_git_view: "none".into(),
            }
        );
        // 単位 #24 の 8 フィールド付き（全 46 フィールド）
        let body24 = body23.replace(
            "\"status_git_rect\":[12.50,698.00,118.25,22.00]}",
            concat!(
                "\"status_git_rect\":[12.50,698.00,118.25,22.00],",
                "\"remote_ops_completed\":3,\"remote_busy\":true,\"stash_ops_completed\":5,",
                "\"stash_picker_open\":true,\"stash_picker_count\":2,\"stash_picker_can_save\":true,",
                "\"history_opens_completed\":8,\"active_git_view\":\"history\"}"
            ),
        );
        let g24 = parse_full(&format!("{base},\"git\":{body24}}}"))
            .expect("parse")
            .git
            .expect("git");
        assert_eq!(
            (
                g24.remote_ops_completed,
                g24.remote_busy,
                g24.stash_ops_completed,
                g24.stash_picker_open,
                g24.stash_picker_count,
                g24.stash_picker_can_save,
                g24.history_opens_completed,
                g24.active_git_view.as_str(),
            ),
            (3, true, 5, true, 2, true, 8, "history")
        );
        let brief = g24.brief();
        assert!(
            brief.contains("sc true/true/true")
                && brief.contains("s/u/c 2/3/1")
                && brief.contains("remote 3 (busy=true)")
                && brief.contains("stash 5 spicker true(2 save=true)")
                && brief.contains("history 8 view history"),
            "{brief}"
        );
        let old = parse_full(&format!("{base}}}")).expect("parse");
        assert!(old.git.is_none());
        let nul = parse_full(&format!("{base},\"git\":null}}")).expect("parse");
        assert!(nul.git.is_none());
    }
}
