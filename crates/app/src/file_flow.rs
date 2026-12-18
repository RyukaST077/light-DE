//! ファイル操作の流れ（開く・新規作成・保存・別名保存）の状態機械（M-003 の controller 側、research R-08）。
//!
//! **副作用を持たない**：入力（`FlowIn`：コマンド・ダイアログの結果・ワーカーの結果）を受けて出力（`Effect`
//! の列）を返すだけで、`Tab`・OS・ワーカーに触れない。`Tabs` は**読むだけ**で変えない（controller が
//! `Effect` を実行して変える：単位 #4 data-model §5）。表駆動テストは contracts/core-tabs.md §4（G01〜G16）
//! と単位 #3 の F02・F03・F09・F13・F16〜F24。
//!
//! 規則（spec・clarify の決定）：
//! - 開く・新規作成は**新しいタブ**（`OpenLoadedTab`／`OpenNewTab`）。置き換えの確認（C-004）は無い
//!   （FR-025）。同じファイルのタブがあれば読み込まずにそのタブをアクティブにする（FR-003）。
//! - 読み込みは同時に複数（A-005）。新しい「開く」は前の読み込みを取り消さず、同じパスは追加しない。
//!   読み込みの完了時に同じファイルのタブができていたら、新しいタブは作らずそれをアクティブにする（G07）。
//!   I-002 の進捗は最後に依頼した読み込みのものを表示する。
//! - 保存はタブごとに同時に 1 つ（R-04）。そのタブの保存中の指示は完了後に 1 回にまとめる（A-011、G09）。
//! - 「保存して閉じる」（`AfterSave::CloseFlow`）の保存は、終わりに必ず `SaveFinished` を返す。保存の失敗・
//!   キャンセル（C-005・C-006・保存先の選択を含む）も `Failed`／`Cancelled` として知らせる（S-21）。
//! - 保存直前の外部変更は C-006、「上書きする」は `check_external=false` で保存し直す（A-004、F16・F17、P05）。
//! - 結果は `req` で照合する。そのタブがもう無ければ捨てる（M-010 §6、G10）。
//!
//! ファイルのダイアログは 1 つずつ（`dialog`）。結果は `on_dialog_done` が `DialogTag` の `u32` で照合し、
//! 現在のタグと違うものは無視する。タブを閉じる確認（C-004）は controller が自分で出す
//! （`CLOSE_CONFIRM_TAG`：この状態機械は出さず、来ても無視する）。エラー表示（`ShowError`）は `dialog` に
//! 入れない（controller の待ち行列で順に出る：S-49）。

use std::path::{Path, PathBuf};
use std::sync::Arc;

use ulide_core::CoreError;
use ulide_core::fileio::{Loaded, SaveTarget};
use ulide_core::tabs::{Tab, TabId, Tabs};
use ulide_platform::fs::{Baseline, FileStat, Paths, SaveOutcome};
use ulide_platform::ui::{DialogResult, PickKind, PickSpec, TaskSpec};
use ulide_platform::{ErrorKind, PlatformError};
use ulide_ui::Notice;
use ulide_ui::messages::{self, BTN_CANCEL, BTN_OVERWRITE, ConfirmId, FileOp};

use crate::workers::Notify;

/// SCR-015 §2：ファイルを開くダイアログのタイトル。
pub const OPEN_TITLE: &str = "ファイルを開く";
/// SCR-017 §2：名前を付けて保存ダイアログのタイトル。
pub const SAVE_TITLE: &str = "名前を付けて保存";
/// SCR-015 §2 No.3・SCR-017 §2 No.4：ファイルの種類（表示名、パターン）。拡張子では開く可否を決めない。
pub const FILE_TYPES: [(&str, &str); 3] = [
    ("すべてのファイル (*.*)", "*.*"),
    ("Rust ソース (*.rs)", "*.rs"),
    ("テキスト (*.txt;*.md;*.toml)", "*.txt;*.md;*.toml"),
];
/// controller が出すタブを閉じる確認（C-004）の `request_dialog` の `tag`。`DialogTag::to_u32` の値と重ならない。
pub const CLOSE_CONFIRM_TAG: u32 = 8;
/// I-009 を出す文書の大きさ（1 MB：保存に時間が掛かりうる）。I-002 の下限と同じ。
const SAVING_NOTICE_MIN_LEN: usize = 1_000_000;
/// `ERROR_ALREADY_EXISTS`（保存先がフォルダのときの E-104、SCR-009 §4）。
const ALREADY_EXISTS_CODE: u32 = 183;

/// 開く操作の出どころ（`Perf` は測定用の `ULIDE_PERF_OPEN`：開いた後に `SignalOpened`、M-54）。
/// `Tree`・`QuickOpen`（単位 #8、R-11、A-004）は、タブを表示したら `FocusEditor` でエディタへフォーカスを移す。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenFrom {
    User,
    Perf,
    /// ファイルツリーの Enter・ダブルクリック
    Tree,
    /// ファイル名検索（Ctrl+P）の候補
    QuickOpen,
    /// 閉じたタブを開き直す（Ctrl+Shift+T）
    Reopen,
}

impl OpenFrom {
    /// タブを表示した後にエディタへフォーカスを移すか（A-004）。
    fn focuses_editor(self) -> bool {
        matches!(
            self,
            OpenFrom::Tree | OpenFrom::QuickOpen | OpenFrom::Reopen
        )
    }
}

/// 保存の後にすること（`CloseFlow` なら「保存して閉じる」：結果を `SaveFinished` で知らせる）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AfterSave {
    Nothing,
    CloseFlow,
}

/// `then = CloseFlow` の保存の流れの結末（`Effect::SaveFinished`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveOutcomeKind {
    Saved,
    /// 書き込みなどの失敗（E-104 を出した）
    Failed,
    /// 保存先の選択・C-005・C-006 のキャンセル、選択ダイアログを出せなかった
    Cancelled,
}

/// 表示中・要求中のダイアログ（1 つ）。`to_u32` は `Window::request_dialog` の `tag`。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DialogTag {
    PickOpen,
    PickSave {
        tab: TabId,
        then: AfterSave,
    },
    /// C-005（SCR-009）
    ConfirmOverwrite {
        tab: TabId,
        path: PathBuf,
        then: AfterSave,
    },
    /// C-006（SCR-011）
    ConfirmExternal {
        tab: TabId,
    },
    /// E-101〜E-104・E-901（結果は無視する）
    Error,
}

impl DialogTag {
    /// `request_dialog` に渡す値。同じ種類は同じ値（`tab`・`path`・`then` は状態側が持つので含めない）。
    /// 4 は旧 `ConfirmReplace`（廃止）、8 は `CLOSE_CONFIRM_TAG`。
    pub fn to_u32(&self) -> u32 {
        match self {
            DialogTag::PickOpen => 1,
            DialogTag::PickSave {
                then: AfterSave::Nothing,
                ..
            } => 2,
            DialogTag::PickSave {
                then: AfterSave::CloseFlow,
                ..
            } => 3,
            DialogTag::ConfirmOverwrite { .. } => 5,
            DialogTag::ConfirmExternal { .. } => 6,
            DialogTag::Error => 7,
        }
    }

    fn is_pick(&self) -> bool {
        matches!(self, DialogTag::PickOpen | DialogTag::PickSave { .. })
    }
}

/// 状態機械が文書について知る必要のある値だけ（`Tab` に触れない）。`TabSummary::of` で作る。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TabSummary {
    pub is_dirty: bool,
    pub is_pristine: bool,
    pub path: Option<PathBuf>,
    pub final_path: Option<PathBuf>,
    pub read_only: bool,
    /// 表示名（ファイル名、または「無題-n」）
    pub name: String,
    /// 内容のバイト数（I-009 の判定）
    pub len: usize,
    /// 今の `undo.state_id()`
    pub state_id: u64,
}

impl TabSummary {
    pub fn of(tab: &Tab) -> Self {
        let d = tab.display();
        Self {
            is_dirty: d.is_dirty,
            is_pristine: d.is_pristine,
            path: tab.path.clone(),
            final_path: tab.final_path.clone(),
            read_only: d.read_only,
            name: d.name,
            len: tab.editor.buffer.len(),
            state_id: tab.editor.undo.state_id(),
        }
    }
}

/// 入力。`Loaded`・`Progress`・`Saved`・`TargetStat` は `Notify` から `From` で作れる。
#[derive(Debug)]
pub enum FlowIn {
    CmdNew,
    CmdOpen,
    CmdOpenPath(PathBuf, OpenFrom),
    /// そのタブを保存（パスが無い・読み取り専用なら保存先を選ばせる）
    CmdSave(TabId, AfterSave),
    /// そのタブを名前を付けて保存
    CmdSaveAs(TabId, AfterSave),
    /// ファイル選択の結果（`None` はキャンセル）
    Picked(Option<PathBuf>),
    /// TaskDialog のボタン
    Answer(u32),
    Loaded(u64, Result<Loaded, CoreError>),
    Progress(u64, u64, u64),
    /// `(req, 結果, 保存したスナップショットの state_id)`
    Saved(u64, Result<SaveOutcome, CoreError>, u64),
    TargetStat(u64, Result<FileStat, CoreError>),
    /// `SubmitSave` の `plan_save` が想定外に `NeedPath` を返した（`SaveJob` を作れなかった）
    SaveNeedsPath(u64),
    /// 上書きジョブを出す前に C-006 で確認する。
    SaveNeedsExternalConfirmation(u64),
}

impl From<Notify> for FlowIn {
    fn from(n: Notify) -> Self {
        match n {
            Notify::Progress { req, done, total } => FlowIn::Progress(req, done, total),
            Notify::Loaded { req, result } => FlowIn::Loaded(req, result),
            Notify::Saved {
                req,
                result,
                state_id,
            } => FlowIn::Saved(req, result, state_id),
            Notify::Stat { req, result } => FlowIn::TargetStat(req, result),
            // 検索・ワークスペース・ツリー操作の結果はファイルの流れではない。`Controller::on_notify` が先に取り出す。
            Notify::Found { .. }
            | Notify::DirListed { .. }
            | Notify::IndexChunk { .. }
            | Notify::QueryDone { .. }
            | Notify::OpDone { .. }
            | Notify::RecycleDone { .. }
            | Notify::RemovedVerified { .. }
            | Notify::TabsStat { .. }
            | Notify::Classified { .. }
            | Notify::Recovery(_)
            | Notify::FsChanged(_)
            | Notify::GitStatus { .. }
            | Notify::GitDiff { .. }
            | Notify::GitDiffUnified { .. }
            | Notify::GitDiscard { .. }
            | Notify::GitWriteDone { .. }
            | Notify::GitBranches { .. }
            | Notify::GitStashes { .. }
            | Notify::GitFileHistory { .. }
            | Notify::GitBlame { .. } => {
                unreachable!("検索・ワークスペース・ツリー・Git 操作の通知は on_notify で処理済み")
            }
        }
    }
}

/// 出力。controller が順に実行する。
#[derive(Debug)]
pub enum Effect {
    /// ファイル選択を要求（`tag.to_u32()` を `request_dialog` に渡す）
    ShowPick {
        spec: PickSpec,
        tag: DialogTag,
    },
    /// TaskDialog（C-005・C-006）を要求
    ShowTask {
        spec: TaskSpec,
        tag: DialogTag,
    },
    SubmitLoad {
        req: u64,
        path: PathBuf,
    },
    /// `plan_save(tabs[tab], target, check_external)` → `Job::Save`。`NeedPath` なら `FlowIn::SaveNeedsPath(req)` を戻す
    SubmitSave {
        req: u64,
        tab: TabId,
        target: SaveTarget,
        check_external: bool,
    },
    /// `Job::Stat`（別名保存の保存先の存在確認）
    StatTarget {
        req: u64,
        path: PathBuf,
    },
    /// `Tabs::new_untitled`（新しい「無題-n」のタブ。確認なし：FR-004）
    OpenNewTab,
    /// `Tabs::open_loaded`（読み込んだファイルのタブ）
    OpenLoadedTab(Box<Loaded>, PathBuf),
    /// 同じファイルのタブをアクティブにする（FR-003）
    ActivateTab(TabId),
    /// `Tab::on_saved(path, baseline, state_id, save_as)`（そのタブにだけ）
    ApplySaved {
        tab: TabId,
        path: PathBuf,
        baseline: Baseline,
        state_id: u64,
        save_as: bool,
    },
    /// `then = CloseFlow` の保存の流れの結末（`ApplySaved` の後に出る）
    SaveFinished {
        tab: TabId,
        outcome: SaveOutcomeKind,
    },
    /// E-101〜E-104。`messages::error_task(op, &err, &name)` を `DialogTag::Error` で要求する
    ShowError {
        op: FileOp,
        err: CoreError,
        name: String,
    },
    SetNotice(Option<Notice>),
    /// `OpenFrom::Perf` の開いた後（最初の描画の後に `<READY>.opened`：M-54）
    SignalOpened,
    /// `OpenFrom::Tree`／`QuickOpen` のタブの表示の後：エディタへフォーカスを移す（単位 #8、R-11、A-004）。
    /// 開けなかったときは出さない。
    FocusEditor,
}

#[derive(Debug)]
struct LoadReq {
    req: u64,
    path: PathBuf,
    from: OpenFrom,
}

#[derive(Debug)]
struct SaveReq {
    req: u64,
    tab: TabId,
    target: SaveTarget,
    /// 保存先（`Overwrite` なら文書のパス）
    path: PathBuf,
    then: AfterSave,
}

#[derive(Debug)]
struct StatReq {
    req: u64,
    tab: TabId,
    path: PathBuf,
    then: AfterSave,
}

/// ファイル操作の状態（data-model §5）。
pub struct FileFlow {
    paths: Arc<dyn Paths>,
    /// 依頼順（最後が I-002 に表示する読み込み）
    loading: Vec<LoadReq>,
    /// タブごとに最大 1 つ
    saving: Vec<SaveReq>,
    /// 別名保存の保存先の存在確認の待ち（1 つ：ダイアログが 1 つのため）
    stat: Option<StatReq>,
    /// 保存中に保存を指示されたタブ（完了後に 1 回）
    save_again: Vec<TabId>,
    dialog: Option<DialogTag>,
    next_req: u64,
    /// I-002 を表示中ならその割合（変わったときだけ `SetNotice`）
    loading_percent: Option<u32>,
    /// I-009 を表示中か
    saving_notice: bool,
}

impl FileFlow {
    pub fn new(paths: Arc<dyn Paths>) -> Self {
        Self {
            paths,
            loading: Vec::new(),
            saving: Vec::new(),
            stat: None,
            save_again: Vec::new(),
            dialog: None,
            next_req: 1,
            loading_percent: None,
            saving_notice: false,
        }
    }

    /// 読み込み中か（probe の `loading`）。
    pub fn is_loading(&self) -> bool {
        !self.loading.is_empty()
    }

    /// ファイル操作より前に Io レーンに入った読み込み（単位 #9、A-020）。
    pub(crate) fn loading_paths(&self) -> impl Iterator<Item = &Path> {
        self.loading.iter().map(|load| load.path.as_path())
    }

    /// 実行前の保存依頼の続き（単位 #9 の名前変更・削除の結果待ちに移すときに使う）。
    pub(crate) fn save_continuation(&self, req: u64) -> Option<AfterSave> {
        self.saving.iter().find(|s| s.req == req).map(|s| s.then)
    }

    /// ワーカーには出さず、ツリー操作後に現在のパスから計画し直す（単位 #9、A-006）。
    pub(crate) fn defer_unsubmitted_save(&mut self, req: u64) -> Vec<Effect> {
        self.saving.retain(|s| s.req != req);
        let mut effects = Vec::new();
        self.clear_save_notice_if_idle(&mut effects);
        effects
    }

    /// どれかのタブが保存中か。
    pub fn is_saving(&self) -> bool {
        !self.saving.is_empty()
    }

    /// そのタブの保存の流れの途中か（保存中・保存先の存在確認中・そのタブの保存のダイアログ表示中）。
    /// 閉じる操作を無視する判定に使う（FR-017、SCR-008 §5）。
    pub fn is_saving_tab(&self, tab: TabId) -> bool {
        self.saving.iter().any(|s| s.tab == tab)
            || self.stat.as_ref().is_some_and(|s| s.tab == tab)
            || match &self.dialog {
                Some(
                    DialogTag::PickSave { tab: t, .. }
                    | DialogTag::ConfirmOverwrite { tab: t, .. }
                    | DialogTag::ConfirmExternal { tab: t },
                ) => *t == tab,
                _ => false,
            }
    }

    /// 表示中・要求中のダイアログ。
    pub fn dialog(&self) -> Option<&DialogTag> {
        self.dialog.as_ref()
    }

    /// ダイアログの結果（`request_dialog` の `tag` と `DialogResult`）を入力に直して `step` する。
    /// 現在のダイアログと違うタグ（`Error`・`CLOSE_CONFIRM_TAG` を含む）の結果は無視する。
    pub fn on_dialog_done(&mut self, tabs: &Tabs, tag: u32, result: DialogResult) -> Vec<Effect> {
        let Some(cur) = self.dialog.clone() else {
            return Vec::new();
        };
        if cur.to_u32() != tag {
            return Vec::new();
        }
        if cur.is_pick() {
            return match result {
                DialogResult::Picked(p) => self.step(tabs, FlowIn::Picked(Some(p))),
                DialogResult::Failed(e) => self.pick_failed(tabs, &cur, e),
                DialogResult::Cancelled | DialogResult::Button(_) => {
                    self.step(tabs, FlowIn::Picked(None))
                }
            };
        }
        let button = match result {
            DialogResult::Button(b) => b,
            // 失敗・取り消しは最も安全な「キャンセル」とみなす
            _ => BTN_CANCEL,
        };
        self.step(tabs, FlowIn::Answer(button))
    }

    /// ファイル選択を出せなかった（COM の初期化失敗など：SCR-015 §5）。エラーを出して操作を中止する。
    fn pick_failed(&mut self, tabs: &Tabs, cur: &DialogTag, e: PlatformError) -> Vec<Effect> {
        self.dialog = None;
        let mut out = Vec::new();
        let err = CoreError::Platform(e);
        match cur {
            DialogTag::PickSave { tab, then } => {
                out.push(Effect::ShowError {
                    op: FileOp::Save,
                    err,
                    name: summary(tabs, *tab).map(|s| s.name).unwrap_or_default(),
                });
                self.finish(*tab, *then, SaveOutcomeKind::Cancelled, &mut out);
            }
            _ => out.push(Effect::ShowError {
                op: FileOp::Open,
                err,
                name: tabs
                    .active()
                    .map(|t| TabSummary::of(t).name)
                    .unwrap_or_default(),
            }),
        }
        out
    }

    /// 入力を 1 つ処理して、実行すべき `Effect` の列を返す（副作用なし）。
    pub fn step(&mut self, tabs: &Tabs, input: FlowIn) -> Vec<Effect> {
        let mut out = Vec::new();
        match input {
            FlowIn::CmdNew => out.push(Effect::OpenNewTab),
            FlowIn::CmdOpen => self.cmd_open(tabs, &mut out),
            FlowIn::CmdOpenPath(p, from) => self.cmd_open_path(tabs, p, from, &mut out),
            FlowIn::CmdSave(tab, then) => self.cmd_save(tabs, tab, then, &mut out),
            FlowIn::CmdSaveAs(tab, then) => self.cmd_save_as(tabs, tab, then, &mut out),
            FlowIn::Picked(p) => self.on_picked(tabs, p, &mut out),
            FlowIn::Answer(b) => self.on_answer(tabs, b, &mut out),
            FlowIn::Loaded(req, r) => self.on_loaded(tabs, req, r, &mut out),
            FlowIn::Progress(req, done, total) => self.on_progress(req, done, total, &mut out),
            FlowIn::Saved(req, r, state_id) => self.on_saved(tabs, req, r, state_id, &mut out),
            FlowIn::TargetStat(req, r) => self.on_target_stat(tabs, req, r, &mut out),
            FlowIn::SaveNeedsPath(req) => self.on_save_needs_path(tabs, req, &mut out),
            FlowIn::SaveNeedsExternalConfirmation(req) => {
                self.confirm_external(req, &mut out);
            }
        }
        out
    }

    fn take_req(&mut self) -> u64 {
        let r = self.next_req;
        self.next_req += 1;
        r
    }

    fn is_same(&self, doc: &TabSummary, p: &Path) -> bool {
        [&doc.path, &doc.final_path]
            .into_iter()
            .flatten()
            .any(|d| self.paths.same_path(d, p))
    }

    // ---- 開く ---------------------------------------------------------------------------------

    fn cmd_open(&mut self, tabs: &Tabs, out: &mut Vec<Effect>) {
        if self.dialog.is_some() {
            return;
        }
        self.dialog = Some(DialogTag::PickOpen);
        out.push(Effect::ShowPick {
            spec: open_spec(tabs.active().and_then(|t| t.path.as_deref())),
            tag: DialogTag::PickOpen,
        });
    }

    /// 開く（FR-003：同じファイルのタブがあればそれをアクティブに／A-005：読み込み中でも取り消さず並行して読む）。
    fn cmd_open_path(&mut self, tabs: &Tabs, p: PathBuf, from: OpenFrom, out: &mut Vec<Effect>) {
        if self.dialog.is_some() {
            return;
        }
        if let Some(id) = tabs.find_by_path(&p, &*self.paths) {
            out.push(Effect::ActivateTab(id));
            if from == OpenFrom::Perf {
                out.push(Effect::SignalOpened);
            }
            if from.focuses_editor() {
                out.push(Effect::FocusEditor);
            }
            return;
        }
        if self
            .loading
            .iter()
            .any(|l| self.paths.same_path(&l.path, &p))
        {
            return;
        }
        let req = self.take_req();
        self.loading.push(LoadReq {
            req,
            path: p.clone(),
            from,
        });
        self.loading_percent = None; // 表示は最後に依頼した読み込みへ移る
        out.push(Effect::SubmitLoad { req, path: p });
    }

    fn clear_loading_notice(&mut self, out: &mut Vec<Effect>) {
        if self.loading_percent.take().is_some() {
            out.push(Effect::SetNotice(None));
        }
    }

    /// I-002 は最後に依頼した読み込みのものだけ表示する。
    fn on_progress(&mut self, req: u64, done: u64, total: u64, out: &mut Vec<Effect>) {
        let Some(l) = self.loading.last().filter(|l| l.req == req) else {
            return;
        };
        if total == 0 {
            return;
        }
        let pct = u32::try_from((done.saturating_mul(100) / total).min(100)).unwrap_or(100);
        if self.loading_percent == Some(pct) {
            return;
        }
        self.loading_percent = Some(pct);
        out.push(Effect::SetNotice(Some(Notice {
            warning: false,
            id: messages::NOTICE_I002,
            text: messages::i002_loading(&file_name(&l.path), pct),
        })));
    }

    fn on_loaded(
        &mut self,
        tabs: &Tabs,
        req: u64,
        result: Result<Loaded, CoreError>,
        out: &mut Vec<Effect>,
    ) {
        let Some(i) = self.loading.iter().position(|l| l.req == req) else {
            return; // 知らない結果は捨てる
        };
        let shown = i + 1 == self.loading.len();
        let l = self.loading.remove(i);
        if shown {
            self.clear_loading_notice(out);
        }
        match result {
            Err(CoreError::Cancelled) => {}
            // 失敗はタブを増やさず、確認も出さない（A-008、F09）
            Err(err) => out.push(Effect::ShowError {
                op: FileOp::Open,
                err: with_path(err, &l.path),
                name: file_name(&l.path),
            }),
            Ok(loaded) => {
                // 読み込み中に別の経路で同じファイルのタブができていたら、新しいタブは作らない（G07）
                match tabs.find_by_path(&l.path, &*self.paths) {
                    Some(id) => out.push(Effect::ActivateTab(id)),
                    None => out.push(Effect::OpenLoadedTab(Box::new(loaded), l.path)),
                }
                if l.from == OpenFrom::Perf {
                    out.push(Effect::SignalOpened);
                }
                if l.from.focuses_editor() {
                    out.push(Effect::FocusEditor);
                }
            }
        }
    }

    // ---- 保存 ---------------------------------------------------------------------------------

    /// その保存の指示を受け付けられない（別のダイアログ・存在確認の最中）。「保存して閉じる」なら
    /// 閉じる流れが止まらないよう `Cancelled` を返す。
    fn refuse(tab: TabId, then: AfterSave, out: &mut Vec<Effect>) {
        if then == AfterSave::CloseFlow {
            out.push(Effect::SaveFinished {
                tab,
                outcome: SaveOutcomeKind::Cancelled,
            });
        }
    }

    fn cmd_save(&mut self, tabs: &Tabs, tab: TabId, then: AfterSave, out: &mut Vec<Effect>) {
        if tabs.get(tab).is_some_and(Tab::is_diff_view) {
            return Self::refuse(tab, then, out);
        }
        let Some(doc) = summary(tabs, tab) else {
            return;
        };
        if self.dialog.is_some() || self.stat.is_some() {
            return Self::refuse(tab, then, out);
        }
        if self.saving.iter().any(|s| s.tab == tab) {
            if then == AfterSave::Nothing {
                // 完了後に 1 回だけ（A-011、G09）
                if !self.save_again.contains(&tab) {
                    self.save_again.push(tab);
                }
            } else {
                Self::refuse(tab, then, out);
            }
            return;
        }
        self.begin_save(&doc, tab, then, out);
    }

    fn cmd_save_as(&mut self, tabs: &Tabs, tab: TabId, then: AfterSave, out: &mut Vec<Effect>) {
        if tabs.get(tab).is_some_and(Tab::is_diff_view) {
            return Self::refuse(tab, then, out);
        }
        let Some(doc) = summary(tabs, tab) else {
            return;
        };
        if self.dialog.is_some() || self.stat.is_some() || self.saving.iter().any(|s| s.tab == tab)
        {
            return Self::refuse(tab, then, out);
        }
        self.open_save_pick(&doc, tab, then, out);
    }

    /// 上書き保存、または保存先の選択（新規・読み取り専用：M-21。`plan_save` の `NeedPath` と同じ判断）。
    fn begin_save(&mut self, doc: &TabSummary, tab: TabId, then: AfterSave, out: &mut Vec<Effect>) {
        match doc.path.as_ref().filter(|_| !doc.read_only) {
            Some(path) => {
                let path = path.clone();
                self.submit_save(doc, tab, SaveTarget::Overwrite, path, true, then, out);
            }
            None => self.open_save_pick(doc, tab, then, out),
        }
    }

    fn open_save_pick(
        &mut self,
        doc: &TabSummary,
        tab: TabId,
        then: AfterSave,
        out: &mut Vec<Effect>,
    ) {
        let tag = DialogTag::PickSave { tab, then };
        self.dialog = Some(tag.clone());
        out.push(Effect::ShowPick {
            spec: save_spec(doc, then),
            tag,
        });
    }

    #[allow(clippy::too_many_arguments)] // 保存の依頼を作る箇所が 1 つなので引数を束ねない
    fn submit_save(
        &mut self,
        doc: &TabSummary,
        tab: TabId,
        target: SaveTarget,
        path: PathBuf,
        check_external: bool,
        then: AfterSave,
        out: &mut Vec<Effect>,
    ) {
        if doc.len > SAVING_NOTICE_MIN_LEN && !self.saving_notice {
            self.saving_notice = true;
            out.push(Effect::SetNotice(Some(Notice {
                warning: false,
                id: messages::NOTICE_I009,
                text: messages::i009_saving(&file_name(&path)),
            })));
        }
        let req = self.take_req();
        self.saving.push(SaveReq {
            req,
            tab,
            target: target.clone(),
            path,
            then,
        });
        out.push(Effect::SubmitSave {
            req,
            tab,
            target,
            check_external,
        });
    }

    fn clear_save_notice(&mut self, out: &mut Vec<Effect>) {
        if std::mem::take(&mut self.saving_notice) {
            out.push(Effect::SetNotice(None));
        }
    }

    /// 保存が 1 つも残らないなら I-009 を消す。
    fn clear_save_notice_if_idle(&mut self, out: &mut Vec<Effect>) {
        if self.saving.is_empty() {
            self.clear_save_notice(out);
        }
    }

    /// そのタブの保存の流れを終える。`then = CloseFlow` なら結末を知らせる（S-21）。
    fn finish(
        &mut self,
        tab: TabId,
        then: AfterSave,
        outcome: SaveOutcomeKind,
        out: &mut Vec<Effect>,
    ) {
        self.save_again.retain(|t| *t != tab);
        if then == AfterSave::CloseFlow {
            out.push(Effect::SaveFinished { tab, outcome });
        }
    }

    /// そのタブの保存の記録を外して返す。
    fn take_saving_of(&mut self, tab: TabId) -> Option<SaveReq> {
        let i = self.saving.iter().position(|s| s.tab == tab)?;
        Some(self.saving.remove(i))
    }

    fn on_picked(&mut self, tabs: &Tabs, picked: Option<PathBuf>, out: &mut Vec<Effect>) {
        match self.dialog.clone() {
            Some(DialogTag::PickOpen) => {
                self.dialog = None;
                if let Some(p) = picked {
                    self.cmd_open_path(tabs, p, OpenFrom::User, out);
                }
            }
            Some(DialogTag::PickSave { tab, then }) => {
                self.dialog = None;
                match picked {
                    None => self.finish(tab, then, SaveOutcomeKind::Cancelled, out),
                    Some(path) => {
                        if tabs.get(tab).is_none() {
                            return;
                        }
                        let req = self.take_req();
                        self.stat = Some(StatReq {
                            req,
                            tab,
                            path: path.clone(),
                            then,
                        });
                        out.push(Effect::StatTarget { req, path });
                    }
                }
            }
            _ => {}
        }
    }

    fn on_target_stat(
        &mut self,
        tabs: &Tabs,
        req: u64,
        result: Result<FileStat, CoreError>,
        out: &mut Vec<Effect>,
    ) {
        if self.stat.as_ref().is_none_or(|s| s.req != req) {
            return;
        }
        let Some(StatReq {
            tab, path, then, ..
        }) = self.stat.take()
        else {
            return;
        };
        let Some(doc) = summary(tabs, tab) else {
            return; // 閉じた後に届いた
        };
        let name = file_name(&path);
        match result {
            Err(err) => {
                out.push(Effect::ShowError {
                    op: FileOp::Save,
                    err: with_path(err, &path),
                    name,
                });
                self.finish(tab, then, SaveOutcomeKind::Failed, out);
            }
            Ok(st) if st.is_dir => {
                let e =
                    PlatformError::new(ErrorKind::AlreadyExists, ALREADY_EXISTS_CODE, Some(path));
                out.push(Effect::ShowError {
                    op: FileOp::Save,
                    err: CoreError::Platform(e),
                    name,
                });
                self.finish(tab, then, SaveOutcomeKind::Failed, out);
            }
            // 存在し、今の文書のファイル以外 → C-005（SCR-009）。同じファイルなら確認しない（F20）。
            Ok(st) if st.exists && !self.is_same(&doc, &path) => {
                let tag = DialogTag::ConfirmOverwrite {
                    tab,
                    path: path.clone(),
                    then,
                };
                self.dialog = Some(tag.clone());
                out.push(Effect::ShowTask {
                    spec: messages::confirm_task(ConfirmId::C005, &name, Some(&path)),
                    tag,
                });
            }
            Ok(_) => {
                self.submit_save(
                    &doc,
                    tab,
                    SaveTarget::SaveAs(path.clone()),
                    path,
                    false,
                    then,
                    out,
                );
            }
        }
    }

    fn on_save_needs_path(&mut self, tabs: &Tabs, req: u64, out: &mut Vec<Effect>) {
        let Some(i) = self.saving.iter().position(|s| s.req == req) else {
            return;
        };
        let s = self.saving.remove(i);
        self.save_again.retain(|t| *t != s.tab);
        self.clear_save_notice_if_idle(out);
        if let Some(doc) = summary(tabs, s.tab) {
            self.open_save_pick(&doc, s.tab, s.then, out);
        }
    }

    fn on_saved(
        &mut self,
        tabs: &Tabs,
        req: u64,
        result: Result<SaveOutcome, CoreError>,
        state_id: u64,
        out: &mut Vec<Effect>,
    ) {
        let Some(i) = self.saving.iter().position(|s| s.req == req) else {
            return;
        };
        let tab = self.saving[i].tab;
        let Some(doc) = summary(tabs, tab) else {
            // 保存中にタブが閉じられた（防御：M-010 §6、G10）。何も反映しない。
            self.saving.remove(i);
            self.save_again.retain(|t| *t != tab);
            self.clear_save_notice_if_idle(out);
            return;
        };
        match result {
            Ok(SaveOutcome::Saved(baseline)) => {
                let s = self.saving.remove(i);
                out.push(Effect::ApplySaved {
                    tab,
                    path: s.path.clone(),
                    baseline,
                    state_id,
                    save_as: matches!(s.target, SaveTarget::SaveAs(_)),
                });
                if let Some(j) = self.save_again.iter().position(|t| *t == tab) {
                    // 保存中に指示された保存を 1 回だけ（A-011）。結末はその後に知らせる。
                    self.save_again.remove(j);
                    self.submit_save(&doc, tab, SaveTarget::Overwrite, s.path, true, s.then, out);
                    return;
                }
                self.clear_save_notice_if_idle(out);
                self.finish(tab, s.then, SaveOutcomeKind::Saved, out);
            }
            Ok(SaveOutcome::ExternallyModified(_)) => {
                // 保存先が IDE の外で変更されていた（A-004）。C-006 の答えまで保存の流れは続いている。
                self.confirm_external(req, out);
            }
            Err(err) => {
                let s = self.saving.remove(i);
                self.clear_save_notice_if_idle(out);
                let outcome = if err == CoreError::Cancelled {
                    SaveOutcomeKind::Cancelled
                } else {
                    // 文書は未保存のまま（E-104）。取り消しは表示しない。
                    out.push(Effect::ShowError {
                        op: FileOp::Save,
                        err: with_path(err, &s.path),
                        name: file_name(&s.path),
                    });
                    SaveOutcomeKind::Failed
                };
                self.finish(tab, s.then, outcome, out);
            }
        }
    }

    // ---- 確認ダイアログの答え -----------------------------------------------------------------

    fn confirm_external(&mut self, req: u64, out: &mut Vec<Effect>) {
        let Some(save) = self.saving.iter().find(|save| save.req == req) else {
            return;
        };
        let tab = save.tab;
        let spec =
            messages::confirm_task(ConfirmId::C006, &file_name(&save.path), Some(&save.path));
        self.save_again.retain(|t| *t != tab);
        self.clear_save_notice(out);
        let tag = DialogTag::ConfirmExternal { tab };
        self.dialog = Some(tag.clone());
        out.push(Effect::ShowTask { spec, tag });
    }

    fn on_answer(&mut self, tabs: &Tabs, button: u32, out: &mut Vec<Effect>) {
        let Some(tag) = self.dialog.clone().filter(|t| !t.is_pick()) else {
            return;
        };
        self.dialog = None;
        match tag {
            DialogTag::ConfirmOverwrite { tab, path, then } => {
                let Some(doc) = summary(tabs, tab) else {
                    return;
                };
                if button == BTN_OVERWRITE {
                    self.submit_save(
                        &doc,
                        tab,
                        SaveTarget::SaveAs(path.clone()),
                        path,
                        false,
                        then,
                        out,
                    );
                } else {
                    self.finish(tab, then, SaveOutcomeKind::Cancelled, out);
                }
            }
            DialogTag::ConfirmExternal { tab } => {
                let Some(s) = self.take_saving_of(tab) else {
                    return;
                };
                let Some(doc) = summary(tabs, tab) else {
                    self.clear_save_notice_if_idle(out);
                    return;
                };
                if button == BTN_OVERWRITE {
                    // 基準値を確かめずに今の内容で保存し直す（A-004、P05）
                    self.submit_save(&doc, tab, s.target, s.path, false, s.then, out);
                } else {
                    self.finish(tab, s.then, SaveOutcomeKind::Cancelled, out);
                }
            }
            DialogTag::PickOpen | DialogTag::PickSave { .. } | DialogTag::Error => {}
        }
    }
}

fn summary(tabs: &Tabs, id: TabId) -> Option<TabSummary> {
    tabs.get(id).map(TabSummary::of)
}

/// エラーのパスを操作の対象（保存先・開くファイル）のパスにする（エラーログ用：エラー表示の文言には使わない）。
/// 原子的な保存の失敗では OS のエラーが一時ファイルのパス（毎回違う名前）を持つので、そのままでは
/// 重複抑止（module・event・kind・path）が効かず、ログにも利用者の知らない名前が出る（E230、LG01）。
fn with_path(err: CoreError, path: &Path) -> CoreError {
    match err {
        CoreError::Platform(mut e) => {
            e.path = Some(path.to_path_buf());
            CoreError::Platform(e)
        }
        e => e,
    }
}

/// パスの表示名（ファイル名。無ければパス全体）。
fn file_name(p: &Path) -> String {
    p.file_name()
        .unwrap_or(p.as_os_str())
        .to_string_lossy()
        .into_owned()
}

fn folder_of(path: Option<&Path>) -> Option<PathBuf> {
    path.and_then(Path::parent)
        .filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_path_buf)
}

fn types() -> Vec<(String, String)> {
    FILE_TYPES
        .iter()
        .map(|(n, p)| ((*n).to_string(), (*p).to_string()))
        .collect()
}

/// SCR-015 §2：初期フォルダはアクティブなタブのファイルのフォルダ。
fn open_spec(active_path: Option<&Path>) -> PickSpec {
    PickSpec {
        kind: PickKind::OpenFile,
        title: OPEN_TITLE.to_string(),
        initial_folder: folder_of(active_path),
        file_name: None,
        types: types(),
    }
}

/// SCR-017 §2：既存ファイルは同じファイル名、新規は空。閉じる操作から呼ばれたら「「{表示名}」を保存」。
fn save_spec(doc: &TabSummary, then: AfterSave) -> PickSpec {
    PickSpec {
        kind: PickKind::SaveFile,
        title: match then {
            AfterSave::Nothing => SAVE_TITLE.to_string(),
            AfterSave::CloseFlow => format!("「{}」を保存", doc.name),
        },
        initial_folder: folder_of(doc.path.as_deref()),
        file_name: doc.path.as_deref().map(file_name),
        types: types(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ulide_core::buffer::{Buffer, Eol};
    use ulide_platform::fake::FakePaths;

    /// E230・LG01：原子的な保存の一時ファイルのパスを持つエラーでも、ログのパスは保存先になる
    /// （毎回違う一時ファイル名では重複抑止が効かない）。
    #[test]
    fn with_path_replaces_the_temp_file_path_with_the_target() {
        let target = Path::new("C:/w/a.rs");
        let err = CoreError::Platform(ulide_platform::PlatformError::new(
            ErrorKind::PermissionDenied,
            5,
            Some(PathBuf::from("C:/w/a.rs.~ulide-1234.tmp")),
        ));
        match with_path(err, target) {
            CoreError::Platform(e) => assert_eq!(e.path.as_deref(), Some(target)),
            other => panic!("unexpected {other:?}"),
        }
    }

    const C: u32 = BTN_CANCEL;

    fn pa() -> PathBuf {
        PathBuf::from("C:/t/a.txt")
    }
    fn pb() -> PathBuf {
        PathBuf::from("C:/t/b.txt")
    }
    fn pq() -> PathBuf {
        PathBuf::from("C:/t/q.txt")
    }

    fn loaded_at(final_path: PathBuf) -> Loaded {
        Loaded {
            buffer: Buffer::from_text("x", Eol::Lf),
            read_only: false,
            baseline: Baseline { mtime: 1, size: 1 },
            final_path,
        }
    }

    /// 読み込み結果（`b.txt`）。
    fn loaded() -> Loaded {
        loaded_at(pb())
    }

    fn base() -> Baseline {
        Baseline { mtime: 5, size: 3 }
    }

    /// 流れとタブの一覧を持つテストの道具。`go` は `Effect` を比べやすい文字列にして返す。
    struct T {
        flow: FileFlow,
        tabs: Tabs,
    }

    impl T {
        /// 起動直後：「無題-1」だけ（未編集）。
        fn startup() -> T {
            T {
                flow: FileFlow::new(Arc::new(FakePaths::new())),
                tabs: Tabs::with_startup(Eol::Lf),
            }
        }
        fn go(&mut self, i: FlowIn) -> Vec<String> {
            self.flow.step(&self.tabs, i).iter().map(brief).collect()
        }
        fn fx(&mut self, i: FlowIn) -> Vec<Effect> {
            self.flow.step(&self.tabs, i)
        }
        fn done(&mut self, tag: u32, r: DialogResult) -> Vec<String> {
            self.flow
                .on_dialog_done(&self.tabs, tag, r)
                .iter()
                .map(brief)
                .collect()
        }
        /// ファイルのタブを開く（アクティブになる。起動直後の「無題-1」は置き換わる）。
        fn add_file(&mut self, path: PathBuf, dirty: bool) -> TabId {
            let id = self.tabs.open_loaded(path.clone(), loaded_at(path));
            if dirty {
                self.make_dirty(id);
            }
            id
        }
        /// 未保存にする（`saved_state` をずらす：`is_dirty` は `state_id` との比較）。
        fn make_dirty(&mut self, id: TabId) {
            let t = self.tabs.get_mut(id).unwrap();
            t.saved_state = t.saved_state.wrapping_add(1);
        }
    }

    /// `[a.txt*]`（`C:/t/a.txt`）。
    fn file_t(dirty: bool) -> (T, TabId) {
        let mut t = T::startup();
        let id = t.add_file(pa(), dirty);
        (t, id)
    }

    /// `[無題-1*]`。
    fn new_t(dirty: bool) -> (T, TabId) {
        let mut t = T::startup();
        let id = t.tabs.active_id().unwrap();
        if dirty {
            t.make_dirty(id);
        }
        (t, id)
    }

    fn brief(e: &Effect) -> String {
        match e {
            Effect::ShowPick { spec, tag } => {
                assert!(tag.is_pick());
                match spec.kind {
                    PickKind::OpenFile => "Pick(open)".into(),
                    PickKind::SaveFile => "Pick(save)".into(),
                    PickKind::OpenFolder => "Pick(folder)".into(),
                }
            }
            Effect::ShowTask { spec: _, tag } => format!(
                "Task({})",
                match tag {
                    DialogTag::ConfirmOverwrite { .. } => "C-005",
                    DialogTag::ConfirmExternal { .. } => "C-006",
                    _ => "?",
                }
            ),
            Effect::SubmitLoad { req, path } => format!("Load({req},{})", file_name(path)),
            Effect::SubmitSave {
                req,
                target,
                check_external,
                ..
            } => {
                let t = match target {
                    SaveTarget::Overwrite => "over".to_string(),
                    SaveTarget::SaveAs(p) => format!("as:{}", file_name(p)),
                };
                format!(
                    "Save({req},{t},{})",
                    if *check_external { "ext" } else { "noext" }
                )
            }
            Effect::StatTarget { req, path } => format!("Stat({req},{})", file_name(path)),
            Effect::OpenNewTab => "OpenNew".into(),
            Effect::OpenLoadedTab(_, p) => format!("OpenLoaded({})", file_name(p)),
            Effect::ActivateTab(id) => format!("Activate({})", id.0),
            Effect::ApplySaved {
                path,
                state_id,
                save_as,
                ..
            } => format!("Applied({},{state_id},as={save_as})", file_name(path)),
            Effect::SaveFinished { outcome, .. } => format!("Finished({outcome:?})"),
            Effect::ShowError { op, err, .. } => {
                format!("Error({})", messages::error_id(*op, err))
            }
            Effect::SetNotice(None) => "NoNotice".into(),
            Effect::SetNotice(Some(n)) => format!("Notice({})", n.id),
            Effect::SignalOpened => "Opened".into(),
            Effect::FocusEditor => "FocusEditor".into(),
        }
    }

    fn v(s: &[&str]) -> Vec<String> {
        s.iter().map(|x| (*x).to_string()).collect()
    }

    fn saved(req: u64, state: u64) -> FlowIn {
        FlowIn::Saved(req, Ok(SaveOutcome::Saved(base())), state)
    }

    fn ext_modified() -> SaveOutcome {
        SaveOutcome::ExternallyModified(FileStat::default())
    }

    fn io_err() -> CoreError {
        CoreError::Platform(PlatformError::new(ErrorKind::PermissionDenied, 5, None))
    }

    fn stat(exists: bool, is_dir: bool) -> Result<FileStat, CoreError> {
        Ok(FileStat {
            exists,
            is_dir,
            ..Default::default()
        })
    }

    // ---- G01〜G07：開く・新規作成 ----

    #[test]
    fn g01_open_on_the_startup_untitled_opens_a_tab_without_confirm() {
        let mut t = T::startup();
        assert_eq!(t.go(FlowIn::CmdOpen), v(&["Pick(open)"]));
        assert_eq!(t.go(FlowIn::Picked(Some(pb()))), v(&["Load(1,b.txt)"]));
        assert_eq!(
            t.go(FlowIn::Loaded(1, Ok(loaded()))),
            v(&["OpenLoaded(b.txt)"])
        );
        assert!(t.flow.dialog().is_none() && !t.flow.is_loading());
    }

    #[test]
    fn g02_open_never_asks_c004_whatever_the_active_tab_is() {
        // (前提のタブ) 未保存のファイル・保存済みのファイル・未保存の無題
        for (mut t, _id) in [file_t(true), file_t(false), new_t(true)] {
            assert_eq!(
                t.go(FlowIn::CmdOpenPath(pb(), OpenFrom::User)),
                v(&["Load(1,b.txt)"])
            );
            assert_eq!(
                t.go(FlowIn::Loaded(1, Ok(loaded()))),
                v(&["OpenLoaded(b.txt)"])
            );
            assert!(t.flow.dialog().is_none());
        }
    }

    #[test]
    fn g03_already_open_file_is_activated_not_loaded() {
        let (mut t, _a) = file_t(true);
        let b = t.add_file(pb(), false);
        t.tabs.activate(_a);
        // 大文字小文字違い、最終パス（リンク解決後）違い
        t.tabs.get_mut(b).unwrap().final_path = Some(PathBuf::from("D:/real/x.txt"));
        for p in ["c:/T/B.TXT", "d:/REAL/X.txt"] {
            assert_eq!(
                t.go(FlowIn::CmdOpenPath(PathBuf::from(p), OpenFrom::User)),
                vec![format!("Activate({})", b.0)]
            );
            assert!(!t.flow.is_loading());
        }
    }

    #[test]
    fn g04_loads_run_in_parallel_and_none_is_cancelled() {
        let (mut t, _a) = file_t(false);
        assert_eq!(
            t.go(FlowIn::CmdOpenPath(pb(), OpenFrom::User)),
            v(&["Load(1,b.txt)"])
        );
        assert_eq!(
            t.go(FlowIn::CmdOpenPath(pq(), OpenFrom::User)),
            v(&["Load(2,q.txt)"]),
            "CancelLoad は出ない"
        );
        assert!(t.flow.is_loading());
        assert_eq!(
            t.go(FlowIn::Loaded(1, Ok(loaded()))),
            v(&["OpenLoaded(b.txt)"])
        );
        assert!(t.flow.is_loading(), "2 つ目はまだ読み込み中");
        assert_eq!(
            t.go(FlowIn::Loaded(2, Ok(loaded_at(pq())))),
            v(&["OpenLoaded(q.txt)"])
        );
        assert!(!t.flow.is_loading());
        // 順序が逆でも、それぞれ自分のパスのタブになる
        let (mut u, _) = file_t(false);
        u.go(FlowIn::CmdOpenPath(pb(), OpenFrom::User));
        u.go(FlowIn::CmdOpenPath(pq(), OpenFrom::User));
        assert_eq!(
            u.go(FlowIn::Loaded(2, Ok(loaded_at(pq())))),
            v(&["OpenLoaded(q.txt)"])
        );
        assert_eq!(
            u.go(FlowIn::Loaded(1, Ok(loaded()))),
            v(&["OpenLoaded(b.txt)"])
        );
    }

    #[test]
    fn g05_open_of_the_file_being_loaded_is_ignored() {
        let (mut t, _) = file_t(false);
        t.go(FlowIn::CmdOpenPath(pb(), OpenFrom::User));
        assert!(
            t.go(FlowIn::CmdOpenPath(
                PathBuf::from("C:/T/B.txt"),
                OpenFrom::User
            ))
            .is_empty()
        );
        // 読み込みは 1 つのまま
        assert_eq!(
            t.go(FlowIn::Loaded(1, Ok(loaded()))),
            v(&["OpenLoaded(b.txt)"])
        );
        assert!(!t.flow.is_loading());
    }

    #[test]
    fn g06_new_while_loading_opens_a_tab_and_keeps_loading() {
        let (mut t, _) = file_t(true);
        t.go(FlowIn::CmdOpenPath(pb(), OpenFrom::User));
        assert_eq!(t.go(FlowIn::CmdNew), v(&["OpenNew"]));
        assert!(t.flow.is_loading());
        assert_eq!(
            t.go(FlowIn::Loaded(1, Ok(loaded()))),
            v(&["OpenLoaded(b.txt)"])
        );
        // 未保存でも確認なし
        assert_eq!(t.go(FlowIn::CmdNew), v(&["OpenNew"]));
    }

    #[test]
    fn g07_loaded_file_that_became_a_tab_meanwhile_is_activated() {
        let (mut t, _a) = file_t(false);
        t.go(FlowIn::CmdOpenPath(pb(), OpenFrom::User));
        let x = t.add_file(pb(), false); // 別経路で同じファイルのタブができた
        assert_eq!(
            t.go(FlowIn::Loaded(1, Ok(loaded()))),
            vec![format!("Activate({})", x.0)]
        );
    }

    // ---- F02・F03・F09 ----

    #[test]
    fn f02_pick_cancel_leaves_state_unchanged() {
        let (mut t, _) = file_t(true);
        assert_eq!(t.go(FlowIn::CmdOpen), v(&["Pick(open)"]));
        assert_eq!(t.go(FlowIn::Picked(None)), v(&[]));
        assert!(t.flow.dialog().is_none() && !t.flow.is_loading() && !t.flow.is_saving());
        // もう一度開ける
        assert_eq!(t.go(FlowIn::CmdOpen), v(&["Pick(open)"]));
    }

    #[test]
    fn f03_same_file_does_nothing_case_insensitive() {
        let (mut t, a) = file_t(false);
        let q = PathBuf::from("c:/T/A.TXT");
        assert_eq!(
            t.go(FlowIn::CmdOpenPath(q, OpenFrom::User)),
            vec![format!("Activate({})", a.0)],
            "同じファイルは読み込まない"
        );
        assert!(!t.flow.is_loading());
    }

    #[test]
    fn f09_load_error_shows_error_only_no_confirm() {
        let (mut t, _) = file_t(true);
        t.go(FlowIn::CmdOpenPath(pb(), OpenFrom::User));
        assert_eq!(
            t.go(FlowIn::Loaded(1, Err(CoreError::InvalidEncoding))),
            v(&["Error(E-101)"])
        );
        assert!(t.flow.dialog().is_none());
    }

    #[test]
    fn open_pick_spec_follows_scr015() {
        let (mut t, _) = file_t(false);
        let fx = t.fx(FlowIn::CmdOpen);
        let Effect::ShowPick { spec, tag } = &fx[0] else {
            panic!()
        };
        assert_eq!(*tag, DialogTag::PickOpen);
        assert_eq!(spec.kind, PickKind::OpenFile);
        assert_eq!(spec.title, "ファイルを開く");
        assert_eq!(spec.initial_folder, Some(PathBuf::from("C:/t")));
        assert_eq!(spec.file_name, None);
        assert_eq!(spec.types.len(), 3);
        assert_eq!(
            spec.types[0],
            ("すべてのファイル (*.*)".to_string(), "*.*".to_string())
        );
        // 無題がアクティブなら初期フォルダなし
        let (mut n, _) = new_t(false);
        let fx = n.fx(FlowIn::CmdOpen);
        let Effect::ShowPick { spec, .. } = &fx[0] else {
            panic!()
        };
        assert_eq!(spec.initial_folder, None);
    }

    #[test]
    fn save_pick_spec_follows_scr017() {
        let (mut t, a) = file_t(true);
        let fx = t.fx(FlowIn::CmdSaveAs(a, AfterSave::Nothing));
        let Effect::ShowPick { spec, tag } = &fx[0] else {
            panic!()
        };
        assert_eq!(
            *tag,
            DialogTag::PickSave {
                tab: a,
                then: AfterSave::Nothing
            }
        );
        assert_eq!(spec.kind, PickKind::SaveFile);
        assert_eq!(spec.title, "名前を付けて保存");
        assert_eq!(spec.file_name.as_deref(), Some("a.txt"));
        assert_eq!(spec.initial_folder, Some(PathBuf::from("C:/t")));
        let (mut n, id) = new_t(true);
        let fx = n.fx(FlowIn::CmdSaveAs(id, AfterSave::Nothing));
        let Effect::ShowPick { spec, .. } = &fx[0] else {
            panic!()
        };
        assert_eq!(spec.file_name, None, "新規は空");
    }

    #[test]
    fn load_errors_never_open_a_tab_and_leave_state_unchanged() {
        let errs = [
            CoreError::InvalidEncoding,
            CoreError::TooLarge { size: 60_000_000 },
            io_err(),
            CoreError::Internal,
        ];
        for e in errs {
            for (mut t, _) in [file_t(true), file_t(false), new_t(false)] {
                t.go(FlowIn::CmdOpenPath(pb(), OpenFrom::Perf));
                let fx = t.fx(FlowIn::Loaded(1, Err(e.clone())));
                assert_eq!(fx.len(), 1);
                assert!(matches!(
                    fx[0],
                    Effect::ShowError {
                        op: FileOp::Open,
                        ..
                    }
                ));
                assert!(t.flow.dialog().is_none() && !t.flow.is_loading());
            }
        }
    }

    // ---- 単位 #8（T026、R-11、A-004）：ツリー・ファイル名検索から開いたらエディタへフォーカス ----

    #[test]
    fn open_from_tree_or_quick_open_focuses_the_editor_after_the_tab_is_shown() {
        for from in [OpenFrom::Tree, OpenFrom::QuickOpen] {
            let (mut t, _) = file_t(false);
            assert_eq!(t.go(FlowIn::CmdOpenPath(pb(), from)), v(&["Load(1,b.txt)"]));
            let fx = t.go(FlowIn::Loaded(1, Ok(loaded())));
            assert_eq!(fx.last().map(String::as_str), Some("FocusEditor"), "{fx:?}");
            assert!(fx.iter().any(|e| e.starts_with("OpenLoaded(")));
            let pos = |s: &str| fx.iter().position(|e| e.starts_with(s)).unwrap();
            assert!(pos("OpenLoaded(") < pos("FocusEditor"));
        }
    }

    #[test]
    fn open_from_tree_of_an_open_file_activates_then_focuses() {
        let (mut t, a) = file_t(false);
        assert_eq!(
            t.go(FlowIn::CmdOpenPath(pa(), OpenFrom::Tree)),
            v(&[&format!("Activate({})", a.0), "FocusEditor"])
        );
    }

    #[test]
    fn open_from_tree_that_fails_does_not_move_the_focus() {
        let (mut t, _) = file_t(false);
        t.go(FlowIn::CmdOpenPath(pb(), OpenFrom::Tree));
        let fx = t.go(FlowIn::Loaded(1, Err(io_err())));
        assert!(!fx.iter().any(|e| e == "FocusEditor"), "{fx:?}");
        let fx = {
            t.go(FlowIn::CmdOpenPath(pb(), OpenFrom::QuickOpen));
            t.go(FlowIn::Loaded(
                2,
                Err(CoreError::TooLarge { size: 60_000_000 }),
            ))
        };
        assert!(!fx.iter().any(|e| e == "FocusEditor"), "{fx:?}");
    }

    #[test]
    fn open_from_user_never_focuses_the_editor() {
        let (mut t, a) = file_t(false);
        t.go(FlowIn::CmdOpenPath(pb(), OpenFrom::User));
        let fx = t.go(FlowIn::Loaded(1, Ok(loaded())));
        assert!(!fx.iter().any(|e| e == "FocusEditor"));
        let fx = t.go(FlowIn::CmdOpenPath(pa(), OpenFrom::User));
        assert_eq!(fx, v(&[&format!("Activate({})", a.0)]));
    }

    #[test]
    fn cancelled_load_is_silent() {
        let (mut t, _) = file_t(false);
        t.go(FlowIn::CmdOpenPath(pb(), OpenFrom::User));
        assert!(
            t.go(FlowIn::Loaded(1, Err(CoreError::Cancelled)))
                .is_empty()
        );
    }

    #[test]
    fn open_error_names_the_file_being_opened() {
        let (mut t, _) = file_t(false);
        t.go(FlowIn::CmdOpenPath(pb(), OpenFrom::User));
        let fx = t.fx(FlowIn::Loaded(1, Err(io_err())));
        let Effect::ShowError { name, .. } = &fx[0] else {
            panic!()
        };
        assert_eq!(name, "b.txt");
    }

    #[test]
    fn unknown_load_results_are_dropped() {
        let (mut t, _) = file_t(false);
        assert!(t.go(FlowIn::Loaded(9, Ok(loaded()))).is_empty());
        t.go(FlowIn::CmdOpenPath(pb(), OpenFrom::User));
        assert!(t.go(FlowIn::Loaded(9, Err(io_err()))).is_empty());
        assert!(t.flow.is_loading());
    }

    // ---- G08〜G16：保存 ----

    #[test]
    fn g08_saves_are_per_tab_and_results_apply_to_their_own_tab() {
        let (mut t, a) = file_t(true);
        let b = t.add_file(pb(), true);
        assert_eq!(
            t.go(FlowIn::CmdSave(a, AfterSave::Nothing)),
            v(&["Save(1,over,ext)"])
        );
        assert_eq!(
            t.go(FlowIn::CmdSave(b, AfterSave::Nothing)),
            v(&["Save(2,over,ext)"])
        );
        assert!(t.flow.is_saving_tab(a) && t.flow.is_saving_tab(b));
        let fx = t.fx(saved(2, 7));
        assert_eq!(fx.len(), 1);
        let Effect::ApplySaved { tab, path, .. } = &fx[0] else {
            panic!()
        };
        assert_eq!((*tab, path), (b, &pb()));
        assert!(t.flow.is_saving_tab(a) && !t.flow.is_saving_tab(b));
        let fx = t.fx(saved(1, 7));
        let Effect::ApplySaved { tab, path, .. } = &fx[0] else {
            panic!()
        };
        assert_eq!((*tab, path), (a, &pa()));
        assert!(!t.flow.is_saving());
    }

    #[test]
    fn g09_saves_while_saving_collapse_into_one() {
        let (mut t, a) = file_t(true);
        assert_eq!(
            t.go(FlowIn::CmdSave(a, AfterSave::Nothing)),
            v(&["Save(1,over,ext)"])
        );
        for _ in 0..3 {
            assert!(t.go(FlowIn::CmdSave(a, AfterSave::Nothing)).is_empty());
        }
        assert_eq!(
            t.go(saved(1, 7)),
            v(&["Applied(a.txt,7,as=false)", "Save(2,over,ext)"])
        );
        assert_eq!(t.go(saved(2, 8)), v(&["Applied(a.txt,8,as=false)"]));
        assert!(!t.flow.is_saving());
    }

    #[test]
    fn save_of_another_tab_while_one_is_saving_runs_in_parallel() {
        let (mut t, a) = file_t(true);
        let b = t.add_file(pb(), true);
        t.go(FlowIn::CmdSave(a, AfterSave::Nothing));
        // b の「もう一度」は a には影響しない
        assert_eq!(
            t.go(FlowIn::CmdSave(b, AfterSave::Nothing)),
            v(&["Save(2,over,ext)"])
        );
        assert_eq!(t.go(saved(1, 7)), v(&["Applied(a.txt,7,as=false)"]));
    }

    #[test]
    fn g10_result_for_a_closed_tab_is_dropped() {
        let (mut t, a) = file_t(true);
        t.go(FlowIn::CmdSave(a, AfterSave::Nothing));
        t.go(FlowIn::CmdSave(a, AfterSave::Nothing)); // save_again
        t.tabs.close(a);
        assert!(t.go(saved(1, 7)).is_empty());
        assert!(!t.flow.is_saving());
        assert!(t.flow.save_again.is_empty());
        // 大きな文書の保存通知も消える
        let (mut b, id) = file_t(true);
        b.tabs.get_mut(id).unwrap().editor.buffer =
            Buffer::from_text(&"x".repeat(1_500_000), Eol::Lf);
        b.go(FlowIn::CmdSave(id, AfterSave::Nothing));
        b.tabs.close(id);
        assert_eq!(b.go(saved(1, 7)), v(&["NoNotice"]));
    }

    #[test]
    fn g11_close_save_pick_cancel_finishes_cancelled() {
        let (mut t, n) = new_t(true);
        assert_eq!(
            t.go(FlowIn::CmdSave(n, AfterSave::CloseFlow)),
            v(&["Pick(save)"])
        );
        assert_eq!(
            t.flow.dialog(),
            Some(&DialogTag::PickSave {
                tab: n,
                then: AfterSave::CloseFlow
            })
        );
        assert_eq!(t.go(FlowIn::Picked(None)), v(&["Finished(Cancelled)"]));
        assert!(t.flow.dialog().is_none());
        // 閉じる操作から呼ばれた保存ダイアログのタイトル（SCR-017 §2）
        let (mut m, id) = new_t(true);
        let fx = m.fx(FlowIn::CmdSave(id, AfterSave::CloseFlow));
        let Effect::ShowPick { spec, .. } = &fx[0] else {
            panic!()
        };
        assert_eq!(spec.title, "「無題-1」を保存");
    }

    #[test]
    fn g11_close_save_pick_then_saved_finishes_saved() {
        let (mut t, n) = new_t(true);
        t.go(FlowIn::CmdSave(n, AfterSave::CloseFlow));
        assert_eq!(t.go(FlowIn::Picked(Some(pa()))), v(&["Stat(1,a.txt)"]));
        assert_eq!(
            t.go(FlowIn::TargetStat(1, stat(false, false))),
            v(&["Save(2,as:a.txt,noext)"])
        );
        assert_eq!(
            t.go(saved(2, 7)),
            v(&["Applied(a.txt,7,as=true)", "Finished(Saved)"])
        );
    }

    #[test]
    fn g11_close_save_pick_failure_finishes_cancelled() {
        let (mut t, n) = new_t(true);
        t.go(FlowIn::CmdSave(n, AfterSave::CloseFlow));
        let fx = t.flow.on_dialog_done(
            &t.tabs,
            DialogTag::PickSave {
                tab: n,
                then: AfterSave::CloseFlow,
            }
            .to_u32(),
            DialogResult::Failed(PlatformError::new(ErrorKind::Internal, 0, None)),
        );
        assert_eq!(
            fx.iter().map(brief).collect::<Vec<_>>(),
            v(&["Error(E-901)", "Finished(Cancelled)"])
        );
        assert!(t.flow.dialog().is_none());
    }

    #[test]
    fn g12_close_save_error_shows_e104_then_finishes_failed() {
        let (mut t, a) = file_t(true);
        t.go(FlowIn::CmdSave(a, AfterSave::CloseFlow));
        assert_eq!(
            t.go(FlowIn::Saved(1, Err(io_err()), 7)),
            v(&["Error(E-104)", "Finished(Failed)"])
        );
        assert!(!t.flow.is_saving());
    }

    #[test]
    fn g13_close_save_ok_applies_then_finishes_saved() {
        let (mut t, a) = file_t(true);
        t.go(FlowIn::CmdSave(a, AfterSave::CloseFlow));
        let fx = t.fx(saved(1, 7));
        assert_eq!(
            fx.iter().map(brief).collect::<Vec<_>>(),
            v(&["Applied(a.txt,7,as=false)", "Finished(Saved)"])
        );
        assert!(matches!(fx[1], Effect::SaveFinished { tab, .. } if tab == a));
    }

    #[test]
    fn g14_close_save_external_change_cancel_finishes_cancelled() {
        let (mut t, a) = file_t(true);
        t.go(FlowIn::CmdSave(a, AfterSave::CloseFlow));
        assert_eq!(
            t.go(FlowIn::Saved(1, Ok(ext_modified()), 7)),
            v(&["Task(C-006)"])
        );
        assert_eq!(t.go(FlowIn::Answer(C)), v(&["Finished(Cancelled)"]));
        assert!(!t.flow.is_saving() && t.flow.dialog().is_none());
    }

    #[test]
    fn g14_close_save_overwrite_prompt_cancel_finishes_cancelled() {
        let (mut t, n) = new_t(true);
        t.go(FlowIn::CmdSave(n, AfterSave::CloseFlow));
        t.go(FlowIn::Picked(Some(pa())));
        assert_eq!(
            t.go(FlowIn::TargetStat(1, stat(true, false))),
            v(&["Task(C-005)"])
        );
        assert_eq!(t.go(FlowIn::Answer(C)), v(&["Finished(Cancelled)"]));
        // 保存先の存在確認の失敗は Failed
        let (mut u, id) = new_t(true);
        u.go(FlowIn::CmdSave(id, AfterSave::CloseFlow));
        u.go(FlowIn::Picked(Some(pa())));
        assert_eq!(
            u.go(FlowIn::TargetStat(1, Err(io_err()))),
            v(&["Error(E-104)", "Finished(Failed)"])
        );
    }

    #[test]
    fn close_save_with_save_again_finishes_after_the_second_save() {
        let (mut t, a) = file_t(true);
        t.go(FlowIn::CmdSave(a, AfterSave::CloseFlow));
        assert!(t.go(FlowIn::CmdSave(a, AfterSave::Nothing)).is_empty());
        assert_eq!(
            t.go(saved(1, 7)),
            v(&["Applied(a.txt,7,as=false)", "Save(2,over,ext)"])
        );
        assert_eq!(
            t.go(saved(2, 8)),
            v(&["Applied(a.txt,8,as=false)", "Finished(Saved)"])
        );
    }

    #[test]
    fn close_save_refused_while_another_dialog_is_up_finishes_cancelled() {
        let (mut t, a) = file_t(true);
        t.go(FlowIn::CmdOpen); // ファイル選択が表示中
        assert_eq!(
            t.go(FlowIn::CmdSave(a, AfterSave::CloseFlow)),
            v(&["Finished(Cancelled)"])
        );
        assert_eq!(
            t.go(FlowIn::CmdSaveAs(a, AfterSave::CloseFlow)),
            v(&["Finished(Cancelled)"])
        );
        // 通常の保存は黙って無視
        assert!(t.go(FlowIn::CmdSave(a, AfterSave::Nothing)).is_empty());
    }

    #[test]
    fn g15_read_only_tab_save_goes_to_save_as() {
        let (mut t, a) = file_t(true);
        t.tabs.get_mut(a).unwrap().editor.read_only = true;
        assert_eq!(
            t.go(FlowIn::CmdSave(a, AfterSave::Nothing)),
            v(&["Pick(save)"])
        );
        let (mut n, id) = new_t(true);
        assert_eq!(
            n.go(FlowIn::CmdSave(id, AfterSave::Nothing)),
            v(&["Pick(save)"])
        );
    }

    #[test]
    fn g16_no_tabs_or_unknown_tab_does_nothing() {
        let (mut t, a) = file_t(true);
        t.tabs.close(a);
        assert!(t.tabs.is_empty());
        assert!(t.go(FlowIn::CmdSave(a, AfterSave::Nothing)).is_empty());
        assert!(t.go(FlowIn::CmdSaveAs(a, AfterSave::CloseFlow)).is_empty());
        // 開くダイアログの初期フォルダは無し
        let fx = t.fx(FlowIn::CmdOpen);
        let Effect::ShowPick { spec, .. } = &fx[0] else {
            panic!()
        };
        assert_eq!(spec.initial_folder, None);
    }

    // ---- F16・F17・P05 ----

    #[test]
    fn f16_external_change_cancel_does_nothing() {
        let (mut t, a) = file_t(true);
        assert_eq!(
            t.go(FlowIn::CmdSave(a, AfterSave::Nothing)),
            v(&["Save(1,over,ext)"])
        );
        assert_eq!(
            t.go(FlowIn::Saved(1, Ok(ext_modified()), 7)),
            v(&["Task(C-006)"])
        );
        assert!(t.go(FlowIn::Answer(C)).is_empty());
        assert!(!t.flow.is_saving() && t.flow.dialog().is_none());
    }

    #[test]
    fn f17_p05_external_change_overwrite_skips_check() {
        let (mut t, a) = file_t(true);
        t.go(FlowIn::CmdSave(a, AfterSave::Nothing));
        t.go(FlowIn::Saved(1, Ok(ext_modified()), 7));
        assert_eq!(
            t.go(FlowIn::Answer(BTN_OVERWRITE)),
            v(&["Save(2,over,noext)"])
        );
        assert_eq!(t.go(saved(2, 7)), v(&["Applied(a.txt,7,as=false)"]));
    }

    // ---- F18〜F21 ----

    #[test]
    fn f18_overwrite_prompt_cancel() {
        let (mut t, a) = file_t(true);
        assert_eq!(
            t.go(FlowIn::CmdSaveAs(a, AfterSave::Nothing)),
            v(&["Pick(save)"])
        );
        assert_eq!(t.go(FlowIn::Picked(Some(pb()))), v(&["Stat(1,b.txt)"]));
        assert_eq!(
            t.go(FlowIn::TargetStat(1, stat(true, false))),
            v(&["Task(C-005)"])
        );
        assert!(t.go(FlowIn::Answer(C)).is_empty());
        assert!(t.flow.dialog().is_none() && !t.flow.is_saving());
    }

    #[test]
    fn f19_overwrite_prompt_overwrite_saves_as() {
        let (mut t, a) = file_t(true);
        t.go(FlowIn::CmdSaveAs(a, AfterSave::Nothing));
        t.go(FlowIn::Picked(Some(pb())));
        t.go(FlowIn::TargetStat(1, stat(true, false)));
        assert_eq!(
            t.go(FlowIn::Answer(BTN_OVERWRITE)),
            v(&["Save(2,as:b.txt,noext)"])
        );
        assert_eq!(t.go(saved(2, 7)), v(&["Applied(b.txt,7,as=true)"]));
    }

    #[test]
    fn f20_same_path_skips_c005() {
        let (mut t, a) = file_t(true);
        t.tabs.get_mut(a).unwrap().path = Some(PathBuf::from("C:/t/A.TXT"));
        t.go(FlowIn::CmdSaveAs(a, AfterSave::Nothing));
        t.go(FlowIn::Picked(Some(PathBuf::from("c:/t/a.txt"))));
        assert_eq!(
            t.go(FlowIn::TargetStat(1, stat(true, false))),
            v(&["Save(2,as:a.txt,noext)"])
        );
    }

    #[test]
    fn f21_folder_target_is_already_exists_error() {
        let (mut t, a) = file_t(true);
        t.go(FlowIn::CmdSaveAs(a, AfterSave::Nothing));
        t.go(FlowIn::Picked(Some(pb())));
        let fx = t.fx(FlowIn::TargetStat(1, stat(true, true)));
        assert_eq!(fx.len(), 1);
        let Effect::ShowError { op, err, .. } = &fx[0] else {
            panic!()
        };
        assert_eq!(*op, FileOp::Save);
        assert_eq!(messages::error_id(*op, err), "E-104");
        assert_eq!(err.kind(), ErrorKind::AlreadyExists);
        assert!(t.flow.dialog().is_none());
    }

    #[test]
    fn stat_error_shows_e104_and_stale_stat_is_dropped() {
        let (mut t, a) = file_t(true);
        t.go(FlowIn::CmdSaveAs(a, AfterSave::Nothing));
        t.go(FlowIn::Picked(Some(pb())));
        assert!(t.go(FlowIn::TargetStat(99, stat(false, false))).is_empty());
        assert_eq!(
            t.go(FlowIn::TargetStat(1, Err(io_err()))),
            v(&["Error(E-104)"])
        );
    }

    #[test]
    fn stat_result_for_a_closed_tab_is_dropped() {
        let (mut t, a) = file_t(true);
        t.go(FlowIn::CmdSaveAs(a, AfterSave::Nothing));
        t.go(FlowIn::Picked(Some(pb())));
        t.tabs.close(a);
        assert!(t.go(FlowIn::TargetStat(1, stat(false, false))).is_empty());
        assert!(!t.flow.is_saving_tab(a));
    }

    #[test]
    fn save_on_new_or_read_only_goes_to_save_as() {
        let (mut t, n) = new_t(true);
        assert_eq!(
            t.go(FlowIn::CmdSave(n, AfterSave::Nothing)),
            v(&["Pick(save)"])
        );
    }

    #[test]
    fn need_path_feedback_opens_save_pick() {
        let (mut t, a) = file_t(true);
        t.go(FlowIn::CmdSave(a, AfterSave::Nothing));
        assert_eq!(t.go(FlowIn::SaveNeedsPath(1)), v(&["Pick(save)"]));
        assert!(!t.flow.is_saving());
        assert!(t.flow.is_saving_tab(a), "保存先の選択中も保存の流れの途中");
    }

    // ---- F22・F23 ----

    #[test]
    fn f22_progress_notice_only_when_percent_changes() {
        let (mut t, _) = file_t(false);
        t.go(FlowIn::CmdOpenPath(pb(), OpenFrom::User));
        let fx = t.fx(FlowIn::Progress(1, 1_048_576, 1_500_000));
        let Effect::SetNotice(Some(n)) = &fx[0] else {
            panic!()
        };
        assert_eq!(n.id, "I-002");
        assert_eq!(n.text, "「b.txt」を読み込んでいます…（69%）");
        assert!(
            t.go(FlowIn::Progress(1, 1_048_577, 1_500_000)).is_empty(),
            "同じ割合は出さない"
        );
        assert!(
            t.go(FlowIn::Progress(7, 10, 100)).is_empty(),
            "知らない req は捨てる"
        );
        assert_eq!(
            t.go(FlowIn::Loaded(1, Ok(loaded()))),
            v(&["NoNotice", "OpenLoaded(b.txt)"])
        );
    }

    #[test]
    fn f22_notice_cleared_on_failure() {
        let (mut t, _) = file_t(false);
        t.go(FlowIn::CmdOpenPath(pb(), OpenFrom::User));
        t.go(FlowIn::Progress(1, 1_048_576, 1_500_000));
        assert_eq!(
            t.go(FlowIn::Loaded(1, Err(io_err()))),
            v(&["NoNotice", "Error(E-103)"])
        );
    }

    #[test]
    fn f22_notice_follows_the_latest_load() {
        let (mut t, _) = file_t(false);
        t.go(FlowIn::CmdOpenPath(pb(), OpenFrom::User));
        t.go(FlowIn::Progress(1, 10, 100));
        t.go(FlowIn::CmdOpenPath(pq(), OpenFrom::User));
        // 古い読み込みの進捗は表示しない。新しい読み込みの進捗は同じ割合でも表示する
        assert!(t.go(FlowIn::Progress(1, 20, 100)).is_empty());
        let fx = t.fx(FlowIn::Progress(2, 10, 100));
        let Effect::SetNotice(Some(n)) = &fx[0] else {
            panic!()
        };
        assert_eq!(n.text, "「q.txt」を読み込んでいます…（10%）");
        // 古い読み込みの完了では通知を消さない
        assert_eq!(
            t.go(FlowIn::Loaded(1, Ok(loaded()))),
            v(&["OpenLoaded(b.txt)"])
        );
        assert_eq!(
            t.go(FlowIn::Loaded(2, Ok(loaded_at(pq())))),
            v(&["NoNotice", "OpenLoaded(q.txt)"])
        );
    }

    #[test]
    fn f23_saving_notice_for_large_doc() {
        let big = |t: &mut T, id: TabId| {
            t.tabs.get_mut(id).unwrap().editor.buffer =
                Buffer::from_text(&"x".repeat(1_500_000), Eol::Lf);
        };
        let (mut t, a) = file_t(true);
        big(&mut t, a);
        let fx = t.fx(FlowIn::CmdSave(a, AfterSave::Nothing));
        assert_eq!(
            fx.iter().map(brief).collect::<Vec<_>>(),
            v(&["Notice(I-009)", "Save(1,over,ext)"])
        );
        let Effect::SetNotice(Some(n)) = &fx[0] else {
            panic!()
        };
        assert_eq!(n.text, "「a.txt」を保存しています…");
        assert_eq!(
            t.go(saved(1, 7)),
            v(&["Applied(a.txt,7,as=false)", "NoNotice"])
        );
        // 小さい文書では出さない
        let (mut s, id) = file_t(true);
        assert_eq!(
            s.go(FlowIn::CmdSave(id, AfterSave::Nothing)),
            v(&["Save(1,over,ext)"])
        );
        // 失敗でも消す
        let (mut e, id) = file_t(true);
        big(&mut e, id);
        e.go(FlowIn::CmdSave(id, AfterSave::Nothing));
        assert_eq!(
            e.go(FlowIn::Saved(1, Err(io_err()), 7)),
            v(&["NoNotice", "Error(E-104)"])
        );
    }

    // ---- F24 ----

    #[test]
    fn f24_perf_open_signals_opened() {
        let mut t = T::startup();
        assert_eq!(
            t.go(FlowIn::CmdOpenPath(pb(), OpenFrom::Perf)),
            v(&["Load(1,b.txt)"])
        );
        assert_eq!(
            t.go(FlowIn::Loaded(1, Ok(loaded()))),
            v(&["OpenLoaded(b.txt)", "Opened"])
        );
        // エラーでは立てない
        let mut e = T::startup();
        e.go(FlowIn::CmdOpenPath(pb(), OpenFrom::Perf));
        assert_eq!(e.go(FlowIn::Loaded(1, Err(io_err()))), v(&["Error(E-103)"]));
        // ユーザー操作では立てない
        let mut u = T::startup();
        u.go(FlowIn::CmdOpenPath(pb(), OpenFrom::User));
        assert_eq!(
            u.go(FlowIn::Loaded(1, Ok(loaded()))),
            v(&["OpenLoaded(b.txt)"])
        );
    }

    // ---- ダイアログのタグ・結果の照合 ----

    #[test]
    fn dialog_tags_map_to_distinct_u32() {
        let a = TabId(1);
        let tags = [
            DialogTag::PickOpen,
            DialogTag::PickSave {
                tab: a,
                then: AfterSave::Nothing,
            },
            DialogTag::PickSave {
                tab: a,
                then: AfterSave::CloseFlow,
            },
            DialogTag::ConfirmOverwrite {
                tab: a,
                path: pa(),
                then: AfterSave::Nothing,
            },
            DialogTag::ConfirmExternal { tab: a },
            DialogTag::Error,
        ];
        let mut ids: Vec<u32> = tags.iter().map(DialogTag::to_u32).collect();
        ids.push(CLOSE_CONFIRM_TAG);
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), tags.len() + 1);
        assert_eq!(CLOSE_CONFIRM_TAG, 8);
        // タブは `u32` に含めない（同じ種類は同じ値）
        let other = DialogTag::ConfirmExternal { tab: TabId(9) };
        assert_eq!(
            other.to_u32(),
            DialogTag::ConfirmExternal { tab: a }.to_u32()
        );
    }

    #[test]
    fn dialog_done_ignores_other_tags_and_maps_results() {
        let (mut t, _) = file_t(false);
        t.go(FlowIn::CmdOpen);
        // タグ違い（Error の結果・C-004 の結果など）は無視
        for tag in [DialogTag::Error.to_u32(), CLOSE_CONFIRM_TAG] {
            assert!(
                t.done(tag, DialogResult::Button(messages::BTN_OK))
                    .is_empty()
            );
        }
        assert_eq!(t.flow.dialog(), Some(&DialogTag::PickOpen));
        // 選択
        assert_eq!(
            t.done(DialogTag::PickOpen.to_u32(), DialogResult::Picked(pb())),
            v(&["Load(1,b.txt)"])
        );
        // ダイアログが無いときは無視
        assert!(
            t.done(DialogTag::PickOpen.to_u32(), DialogResult::Cancelled)
                .is_empty()
        );
    }

    #[test]
    fn dialog_cancel_and_failure_are_safe() {
        // 確認の取り消し・失敗はキャンセル扱い
        let (mut t, a) = file_t(true);
        t.go(FlowIn::CmdSave(a, AfterSave::CloseFlow));
        t.go(FlowIn::Saved(1, Ok(ext_modified()), 7));
        assert_eq!(
            t.done(
                DialogTag::ConfirmExternal { tab: a }.to_u32(),
                DialogResult::Failed(PlatformError::new(ErrorKind::Internal, 0, None))
            ),
            v(&["Finished(Cancelled)"])
        );
        // ファイル選択を出せない → E-103（開く）
        let (mut o, _) = file_t(false);
        o.go(FlowIn::CmdOpen);
        let fx = o.flow.on_dialog_done(
            &o.tabs,
            DialogTag::PickOpen.to_u32(),
            DialogResult::Failed(PlatformError::new(ErrorKind::Internal, 0, None)),
        );
        assert!(matches!(
            fx[0],
            Effect::ShowError {
                op: FileOp::Open,
                ..
            }
        ));
        assert!(o.flow.dialog().is_none());
    }

    #[test]
    fn open_save_commands_are_ignored_while_a_dialog_is_up() {
        let (mut t, a) = file_t(true);
        t.go(FlowIn::CmdSaveAs(a, AfterSave::Nothing)); // 保存先の選択中
        assert!(t.go(FlowIn::CmdSave(a, AfterSave::Nothing)).is_empty());
        assert!(t.go(FlowIn::CmdOpen).is_empty());
        assert!(t.go(FlowIn::CmdOpenPath(pb(), OpenFrom::User)).is_empty());
        assert!(t.go(FlowIn::CmdSaveAs(a, AfterSave::Nothing)).is_empty());
        // 新規作成は流れに依らず新しいタブ
        assert_eq!(t.go(FlowIn::CmdNew), v(&["OpenNew"]));
    }

    #[test]
    fn is_saving_tab_covers_the_whole_save_flow() {
        let (mut t, a) = file_t(true);
        let b = t.add_file(pb(), false);
        assert!(!t.flow.is_saving_tab(a));
        t.go(FlowIn::CmdSaveAs(a, AfterSave::Nothing)); // ダイアログ表示中
        assert!(t.flow.is_saving_tab(a) && !t.flow.is_saving_tab(b));
        t.go(FlowIn::Picked(Some(pq()))); // 存在確認中
        assert!(t.flow.is_saving_tab(a));
        t.go(FlowIn::TargetStat(1, stat(false, false))); // 保存中
        assert!(t.flow.is_saving_tab(a));
        t.go(saved(2, 7));
        assert!(!t.flow.is_saving_tab(a));
    }

    #[test]
    fn stale_saved_results_are_dropped() {
        let (mut t, a) = file_t(true);
        assert!(t.go(saved(5, 7)).is_empty(), "保存中でなければ捨てる");
        t.go(FlowIn::CmdSave(a, AfterSave::Nothing));
        assert!(t.go(saved(9, 7)).is_empty());
        assert!(t.flow.is_saving());
    }

    #[test]
    fn notify_converts_to_flow_input() {
        let n = Notify::Progress {
            req: 3,
            done: 1,
            total: 2,
        };
        assert!(matches!(FlowIn::from(n), FlowIn::Progress(3, 1, 2)));
        let n = Notify::Saved {
            req: 4,
            result: Err(CoreError::Internal),
            state_id: 9,
        };
        assert!(matches!(
            FlowIn::from(n),
            FlowIn::Saved(4, Err(CoreError::Internal), 9)
        ));
        let n = Notify::Stat {
            req: 5,
            result: stat(true, false),
        };
        assert!(matches!(FlowIn::from(n), FlowIn::TargetStat(5, Ok(_))));
        let n = Notify::Loaded {
            req: 6,
            result: Err(CoreError::Cancelled),
        };
        assert!(matches!(
            FlowIn::from(n),
            FlowIn::Loaded(6, Err(CoreError::Cancelled))
        ));
    }

    #[test]
    fn tab_summary_of_tab() {
        let tab = Tab::new_untitled(TabId(1), 3, Eol::Lf);
        let s = TabSummary::of(&tab);
        assert_eq!(s.name, "無題-3");
        assert!(s.path.is_none() && !s.is_dirty && s.is_pristine && s.len == 0);
        assert_eq!(s.state_id, tab.editor.undo.state_id());
    }
}
