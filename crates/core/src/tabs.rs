//! M-010 tabs（単位 #3：data-model §4、単位 #4：タブ管理 data-model §1〜§3）。1 つの文書（`Tab`）、
//! 無題の番号（`UntitledCounter`）、表示用の導出値（`TabDisplay`）、複数タブの一覧（`Tabs`）を持つ。
//!
//! 「未保存」は `editor.undo.state_id() != saved_state`（A-010、research R-10）。`Buffer::revision` は
//! Undo でも増えるため使わない。

use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};

use ulide_platform::fs::{Baseline, Paths};

use crate::buffer::{Buffer, Eol};
use crate::editor::{EditorState, Selection};
use crate::fileio::Loaded;
use crate::git::{CommitOid, DiffLineKind, DiffScope};
use crate::syntax::Highlighter;

/// ウィンドウタイトルの末尾（00_Screen_Common §3.1）。
const APP_TITLE: &str = "Ultra Lightweight IDE";

/// 「無題-n」の通し番号（M-010 §4.1）。起動時の「無題-1」で 1 を使い、`file.new` のたびに次の番号。再利用しない。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UntitledCounter {
    next: u32,
}

impl UntitledCounter {
    /// 次に払い出す番号は 1。
    pub fn new() -> Self {
        Self { next: 1 }
    }

    /// 番号を 1 つ払い出す（戻り値は今の番号、内部は +1。同じ番号は二度と返さない）。
    pub fn take(&mut self) -> u32 {
        let n = self.next;
        self.next = self.next.saturating_add(1);
        n
    }
}

impl Default for UntitledCounter {
    fn default() -> Self {
        Self::new()
    }
}

/// タブの識別子。1 から増やすだけで再利用しない（data-model §1）。
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct TabId(pub u32);

/// タブごとの表示位置（切り替え時だけ更新する作業コピーの退避先：R-06）。
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct TabView {
    pub top_line: usize,
    pub scroll_x: f32,
}

/// 再読み込み後のカーソル位置（M-010 §5）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReloadApplied {
    pub line: usize,
    pub col: usize,
}

/// 仮想差分・履歴・Blame タブの付帯データ（単位 #22・#23・#24）。通常のファイルタブでは `None`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffTabData {
    pub source_path: PathBuf,
    pub repo_rel: String,
    pub scope: DiffScope,
    pub line_kinds: Vec<DiffLineKind>,
    pub hunk_lines: Vec<usize>,
    /// History / Blame タブの各行に対応するコミット OID（通常差分タブは空 `Vec`）。
    pub line_oids: Vec<CommitOid>,
    pub truncated: bool,
}

/// 1 つの文書（M-010 §5 の部分集合、data-model §4）。
#[derive(Debug)]
pub struct Tab {
    /// 一意・不変の識別子
    pub id: TabId,
    /// 切り替え時に退避する表示位置
    pub view: TabView,
    /// 一度でも編集したか（S-04：Undo で戻しても true のまま）
    pub ever_edited: bool,
    /// ファイルのパス（`normalize` 済み）。新規は `None`
    pub path: Option<PathBuf>,
    /// `read_file` が返した最終パス（シンボリックリンク解決後）
    pub final_path: Option<PathBuf>,
    /// 「無題-n」の n。ファイルに結び付いたら `None`
    pub untitled_no: Option<u32>,
    /// 復元したタブで、同じパスのタブが開いていて `path` を持たないときの表示名（S-42：「{名前}（復元）」）。
    /// 別名保存でパスが付いたら `None` に戻す
    pub display_override: Option<String>,
    pub editor: EditorState,
    /// 外部変更の判定の基準値（保存・読み込み時の値）。新規は `None`
    pub baseline: Option<Baseline>,
    /// 保存時（または読み込み時）の `undo.state_id()`
    pub saved_state: u64,
    /// 構文ハイライトの状態（単位 #6：R-12）。新規＝`Plain`、開いた＝`for_path`、別名保存で Rust か否かが
    /// 変わったときだけ作り直す（上書き保存では変えない）。本文を丸ごと置き換えるときは新しいものにする
    pub highlighter: Highlighter,
    /// ディスク上に無い（削除した・外部で消えた：EX-019、R-08）。`on_saved` で `false`。編集はできる
    pub missing: bool,
    /// ディスクと未保存の編集が競合しているか（BRL-005 C2）。
    pub conflict: bool,
    /// 編集を保持したあと、次回上書き時に確認するか（M-010 §5）。
    pub confirm_on_next_save: bool,
    /// 編集を保持した時点で確認したディスクの値（A-013）。
    pub ack: Option<Baseline>,
    /// 仮想差分タブの付帯情報（単位 #22）。通常タブでは `None`。
    pub diff_view: Option<DiffTabData>,
}

/// 表示用の導出値（M-010 §4.6 の部分集合）。内容・パスは含めない。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TabDisplay {
    /// タブの表示名（ファイル名、または「無題-n」）
    pub name: String,
    /// 未保存か（A-010）
    pub is_dirty: bool,
    /// 未編集の無題か（S-04：新規かつ未保存でなく内容が空）
    pub is_pristine: bool,
    pub read_only: bool,
    /// ウィンドウタイトル `{name}{●} — Ultra Lightweight IDE`
    pub title: String,
    /// `UTF-8` ／ `UTF-8 (BOM)`
    pub encoding_label: &'static str,
    /// `LF` ／ `CRLF` ／ `混在 (LF)` ／ `混在 (CRLF)`（括弧内は新しい改行のコード：BRL-002）
    pub eol_label: &'static str,
    /// ディスク上に無い（`Tab.missing`：タブバーの印・probe 用）
    pub missing: bool,
    /// 外部変更との競合を表示するか（M-010 §5）。
    pub conflict: bool,
}

impl Tab {
    /// 新規の無題（FR-001、BRL-002 4：`new_eol` は設定値）。
    pub fn new_untitled(id: TabId, no: u32, new_eol: Eol) -> Tab {
        let editor = EditorState::from_buffer(Buffer::new_untitled(new_eol));
        let saved_state = editor.undo.state_id();
        Tab {
            id,
            view: TabView::default(),
            ever_edited: false,
            path: None,
            final_path: None,
            untitled_no: Some(no),
            display_override: None,
            editor,
            baseline: None,
            saved_state,
            highlighter: Highlighter::Plain,
            missing: false,
            conflict: false,
            confirm_on_next_save: false,
            ack: None,
            diff_view: None,
        }
    }

    /// 読み込んだファイルの文書（FR-002、BRL-001 C4／C5）。`path` は `normalize` 済みの開いたパス。
    pub fn from_loaded(id: TabId, path: PathBuf, l: Loaded) -> Tab {
        let editor = EditorState::from_loaded(l.buffer, l.read_only);
        let saved_state = editor.undo.state_id();
        let highlighter = Highlighter::for_path(Some(&path), editor.buffer.revision());
        Tab {
            id,
            view: TabView::default(),
            ever_edited: false,
            path: Some(path),
            final_path: Some(l.final_path),
            untitled_no: None,
            display_override: None,
            editor,
            baseline: Some(l.baseline),
            saved_state,
            highlighter,
            missing: false,
            conflict: false,
            confirm_on_next_save: false,
            ack: None,
            diff_view: None,
        }
    }

    /// 退避から復元した文書（単位 #11、R-11、A-014・A-015）。常に未保存（`saved_state` は到達しない値）で、
    /// Undo 履歴は空・`ever_edited` は true。`baseline` は退避時の値を引き継ぐ（保存前の確認に使う）。
    /// 構文ハイライトは `path` から決める。`path` が `None` なら新規または S-42 の別タブ扱いで、
    /// 表示名は `untitled_no`（無ければ `display_override`）。
    pub fn from_restored(
        id: TabId,
        path: Option<PathBuf>,
        untitled_no: Option<u32>,
        display_override: Option<String>,
        buffer: Buffer,
        read_only: bool,
        baseline: Option<Baseline>,
    ) -> Tab {
        let editor = EditorState::from_loaded(buffer, read_only);
        let highlighter = Highlighter::for_path(path.as_deref(), editor.buffer.revision());
        Tab {
            id,
            view: TabView::default(),
            ever_edited: true,
            final_path: path.clone(),
            path,
            untitled_no,
            display_override,
            editor,
            baseline,
            saved_state: u64::MAX,
            highlighter,
            missing: false,
            conflict: false,
            confirm_on_next_save: false,
            ack: None,
            diff_view: None,
        }
    }

    /// 仮想差分タブ（単位 #22・#23）。読み取り専用・未保存扱いしない・構文ハイライト無し。
    #[allow(clippy::too_many_arguments)]
    pub fn from_diff(
        id: TabId,
        source_path: PathBuf,
        repo_rel: String,
        scope: DiffScope,
        text: &str,
        line_kinds: Vec<DiffLineKind>,
        hunk_lines: Vec<usize>,
        truncated: bool,
    ) -> Tab {
        Self::from_git_view(
            id,
            source_path,
            repo_rel,
            scope,
            text,
            line_kinds,
            hunk_lines,
            Vec::new(),
            truncated,
        )
    }

    /// 仮想 Git ビュータブ（差分・履歴・Blame・コミット差分：単位 #22〜#24）。
    /// 読み取り専用・未保存扱いしない・構文ハイライト無し。
    #[allow(clippy::too_many_arguments)]
    pub fn from_git_view(
        id: TabId,
        source_path: PathBuf,
        repo_rel: String,
        scope: DiffScope,
        text: &str,
        line_kinds: Vec<DiffLineKind>,
        hunk_lines: Vec<usize>,
        line_oids: Vec<CommitOid>,
        truncated: bool,
    ) -> Tab {
        let display_override = Some(diff_display_name(&source_path, &repo_rel, scope));
        let editor = EditorState::from_loaded(Buffer::from_text(text, Eol::Lf), true);
        let saved_state = editor.undo.state_id();
        let highlighter = Highlighter::for_path(None, editor.buffer.revision());
        Tab {
            id,
            view: TabView::default(),
            ever_edited: true,
            path: None,
            final_path: None,
            untitled_no: None,
            display_override,
            editor,
            baseline: None,
            saved_state,
            highlighter,
            missing: false,
            conflict: false,
            confirm_on_next_save: false,
            ack: None,
            diff_view: Some(DiffTabData {
                source_path,
                repo_rel,
                scope,
                line_kinds,
                hunk_lines,
                line_oids,
                truncated,
            }),
        }
    }

    /// 仮想差分タブかどうか（単位 #22）。
    pub fn is_diff_view(&self) -> bool {
        self.diff_view.is_some()
    }

    /// 保存結果の反映（M-002 §4.3 の 1）。`state_id` は保存したスナップショットの値（保存中の入力は未保存のまま：FR-023）。
    /// `save_as` なら `path`・`final_path` を新しいパスにし、無題の番号を外し、読み取り専用を解除する（FR-018）。
    /// 戻り値は `highlighter` を作り直したか（別名保存で、新旧のパスの Rust か否かが変わったときだけ true：
    /// FR-002。呼び出し側は表示の `EditorView` に知らせる。上書き保存・`.rs` → 別の `.rs` では false で、
    /// 解析の結果を残す：US4-3）。
    pub fn on_saved(
        &mut self,
        path: PathBuf,
        baseline: Baseline,
        state_id: u64,
        save_as: bool,
    ) -> bool {
        let mut hl_changed = false;
        if save_as {
            let hl = Highlighter::for_path(Some(&path), self.editor.buffer.revision());
            if hl.is_rust() != self.highlighter.is_rust() {
                self.highlighter = hl;
                hl_changed = true;
            }
            self.final_path = Some(path.clone());
            self.path = Some(path);
            self.untitled_no = None;
            self.display_override = None;
            self.diff_view = None;
            self.editor.read_only = false;
        }
        self.baseline = Some(baseline);
        self.saved_state = state_id;
        self.missing = false;
        self.conflict = false;
        self.confirm_on_next_save = false;
        self.ack = None;
        hl_changed
    }

    /// 未保存か（A-010）。
    pub fn is_dirty(&self) -> bool {
        self.editor.undo.state_id() != self.saved_state
    }

    pub fn id(&self) -> TabId {
        self.id
    }

    /// 未保存・競合・ディスク上に無しのタブは閉じる前に確認する（M-010 §5）。
    pub fn needs_close_confirm(&self) -> bool {
        self.is_dirty() || self.conflict || self.missing
    }

    /// 起動時の未編集の「無題-1」か（S-04：開く操作で置き換えてよい）。
    pub fn is_replaceable_startup(&self) -> bool {
        self.untitled_no == Some(1)
            && !self.ever_edited
            && self.path.is_none()
            && self.editor.buffer.is_empty()
    }

    /// ツールチップ：フルパス、仮想差分・履歴・Blame タブは「{元パス}{scope.format_tab_suffix()}」、新規は「無題-n（未保存）」（FR-020）。
    pub fn tooltip(&self) -> String {
        if let Some(diff) = &self.diff_view {
            return format!(
                "{}{}",
                diff.source_path.to_string_lossy(),
                diff.scope.format_tab_suffix()
            );
        }
        match (&self.path, self.untitled_no) {
            (Some(p), _) => p.to_string_lossy().into_owned(),
            (None, Some(n)) => format!("無題-{n}（未保存）"),
            (None, None) => match &self.display_override {
                Some(name) => format!("{name}（未保存）"),
                None => String::from("無題（未保存）"),
            },
        }
    }

    /// 表示用の導出値（data-model §4）。
    pub fn display(&self) -> TabDisplay {
        let name = match (&self.path, self.untitled_no) {
            (Some(p), _) => p
                .file_name()
                .unwrap_or(p.as_os_str())
                .to_string_lossy()
                .into_owned(),
            (None, Some(n)) => format!("無題-{n}"),
            (None, None) => self
                .display_override
                .clone()
                .unwrap_or_else(|| String::from("無題")),
        };
        let is_dirty = self.is_dirty();
        let buf = &self.editor.buffer;
        let eol = buf.eol_summary();
        let eol_label = match (eol.lf > 0, eol.crlf > 0, buf.new_eol()) {
            (true, true, Eol::Lf) => "混在 (LF)",
            (true, true, Eol::CrLf) => "混在 (CRLF)",
            (true, false, _) => "LF",
            (false, true, _) => "CRLF",
            (false, false, Eol::Lf) => "LF",
            (false, false, Eol::CrLf) => "CRLF",
        };
        let title = format!("{name}{} — {APP_TITLE}", if is_dirty { "●" } else { "" });
        TabDisplay {
            is_pristine: self.path.is_none()
                && self.diff_view.is_none()
                && !is_dirty
                && buf.is_empty(),
            read_only: self.editor.read_only,
            encoding_label: if buf.bom() { "UTF-8 (BOM)" } else { "UTF-8" },
            eol_label,
            name,
            is_dirty,
            title,
            missing: self.missing,
            conflict: self.conflict,
        }
    }
}

/// タブの一覧（M-010 §4・§5、data-model §2）。並び順＝タブバーの左から。
/// 存在しない `TabId` への操作は何もしない・`None` を返す（ワーカーの結果が閉じた後に届くため：M-010 §6）。
#[derive(Debug)]
pub struct Tabs {
    tabs: Vec<Tab>,
    /// `tabs` が空なら `None`、空でなければ必ず `tabs` のどれか
    active: Option<TabId>,
    next_id: u32,
    untitled: UntitledCounter,
}

impl Tabs {
    /// タブが 0 個の並び（ターミナル専用のウィンドウ：020）。
    pub fn empty() -> Tabs {
        Tabs {
            tabs: Vec::new(),
            active: None,
            next_id: 1,
            untitled: UntitledCounter::new(),
        }
    }

    /// 起動時の「無題-1」1 つ（S-04）。
    pub fn with_startup(new_eol: Eol) -> Tabs {
        let mut untitled = UntitledCounter::new();
        let no = untitled.take();
        let id = TabId(1);
        Tabs {
            tabs: vec![Tab::new_untitled(id, no, new_eol)],
            active: Some(id),
            next_id: 2,
            untitled,
        }
    }

    fn alloc_id(&mut self) -> TabId {
        let id = TabId(self.next_id);
        self.next_id = self.next_id.saturating_add(1);
        id
    }

    fn index_of(&self, id: TabId) -> Option<usize> {
        self.tabs.iter().position(|t| t.id == id)
    }

    fn active_index(&self) -> Option<usize> {
        self.active.and_then(|id| self.index_of(id))
    }

    /// 挿入位置：アクティブの添字 + 1、空なら 0（M-23）。
    pub fn insert_pos(&self) -> usize {
        self.active_index().map_or(0, |i| i + 1)
    }

    /// 新しい「無題-n」を `insert_pos()` に挿入してアクティブ化する（番号は再利用しない）。
    pub fn new_untitled(&mut self, new_eol: Eol) -> TabId {
        let id = self.alloc_id();
        let no = self.untitled.take();
        let tab = Tab::new_untitled(id, no, new_eol);
        self.insert_and_activate(tab);
        id
    }

    /// 挿入してアクティブ化する。前のアクティブの Undo は封印する。
    fn insert_and_activate(&mut self, tab: Tab) {
        self.seal_active();
        let pos = self.insert_pos();
        self.active = Some(tab.id);
        self.tabs.insert(pos, tab);
    }

    fn seal_active(&mut self) {
        if let Some(t) = self.active_mut() {
            t.editor.undo.seal();
        }
    }

    /// 同じファイルのタブ（`path` または `final_path` が `same_path`）。
    pub fn find_by_path(&self, p: &Path, paths: &dyn Paths) -> Option<TabId> {
        self.tabs
            .iter()
            .find(|t| {
                [t.path.as_deref(), t.final_path.as_deref()]
                    .into_iter()
                    .flatten()
                    .any(|q| paths.same_path(q, p))
            })
            .map(|t| t.id)
    }

    /// 同じ `source_path` と `scope` を持つ仮想差分タブを検索する（大文字小文字非区別比較：単位 #22・#23）。
    pub fn find_diff_by_source_and_scope(&self, source: &Path, scope: DiffScope) -> Option<TabId> {
        self.tabs
            .iter()
            .find(|t| {
                t.diff_view
                    .as_ref()
                    .is_some_and(|d| d.scope == scope && same_source_path(&d.source_path, source))
            })
            .map(|t| t.id)
    }

    /// 同じ `source_path` を持つ最初の仮想差分タブを検索する（大文字小文字非区別比較：単位 #22）。
    pub fn find_diff_by_source(&self, source: &Path) -> Option<TabId> {
        self.tabs
            .iter()
            .find(|t| {
                t.diff_view
                    .as_ref()
                    .is_some_and(|d| same_source_path(&d.source_path, source))
            })
            .map(|t| t.id)
    }

    /// 仮想差分タブを開く、または同一 `(source_path, scope)` の既存差分タブを更新してアクティブ化する（単位 #22・#23）。
    /// 起動時の空「無題-1」は置き換えない。
    #[allow(clippy::too_many_arguments)]
    pub fn open_or_update_diff(
        &mut self,
        source_path: PathBuf,
        repo_rel: String,
        scope: DiffScope,
        text: &str,
        line_kinds: Vec<DiffLineKind>,
        hunk_lines: Vec<usize>,
        truncated: bool,
    ) -> TabId {
        self.open_or_update_git_view(
            source_path,
            repo_rel,
            scope,
            text,
            line_kinds,
            hunk_lines,
            Vec::new(),
            truncated,
        )
    }

    /// 仮想 Git ビュータブ（差分・履歴・Blame・コミット差分）を開く、または同一 `(source_path, scope)` の
    /// 既存タブを更新してアクティブ化する（単位 #22〜#24）。起動時の空「無題-1」は置き換えない。
    #[allow(clippy::too_many_arguments)]
    pub fn open_or_update_git_view(
        &mut self,
        source_path: PathBuf,
        repo_rel: String,
        scope: DiffScope,
        text: &str,
        line_kinds: Vec<DiffLineKind>,
        hunk_lines: Vec<usize>,
        line_oids: Vec<CommitOid>,
        truncated: bool,
    ) -> TabId {
        if let Some(id) = self.find_diff_by_source_and_scope(&source_path, scope) {
            let display_name = diff_display_name(&source_path, &repo_rel, scope);
            if let Some(tab) = self.get_mut(id) {
                let mut editor = EditorState::from_loaded(Buffer::from_text(text, Eol::Lf), true);
                editor.buffer.advance_from(tab.editor.buffer.revision());
                tab.saved_state = editor.undo.state_id();
                tab.highlighter = Highlighter::for_path(None, editor.buffer.revision());
                tab.editor = editor;
                tab.view = TabView::default();
                tab.display_override = Some(display_name);
                tab.diff_view = Some(DiffTabData {
                    source_path,
                    repo_rel,
                    scope,
                    line_kinds,
                    hunk_lines,
                    line_oids,
                    truncated,
                });
            }
            self.activate(id);
            return id;
        }
        let id = self.alloc_id();
        let tab = Tab::from_git_view(
            id,
            source_path,
            repo_rel,
            scope,
            text,
            line_kinds,
            hunk_lines,
            line_oids,
            truncated,
        );
        self.insert_and_activate(tab);
        id
    }

    /// `source` に対応するすべての仮想差分タブ（全 `DiffScope`）を閉じ、閉じた `TabId` 列を返す（単位 #22・#23）。
    pub fn close_diff_for_source(&mut self, source: &Path) -> Vec<TabId> {
        let ids: Vec<TabId> = self
            .tabs
            .iter()
            .filter(|t| {
                t.diff_view
                    .as_ref()
                    .is_some_and(|d| same_source_path(&d.source_path, source))
            })
            .map(|t| t.id)
            .collect();
        for &id in &ids {
            self.close(id);
        }
        ids
    }

    /// 開いているすべての仮想差分タブを閉じ、閉じた `TabId` 列を返す（単位 #22）。
    pub fn close_all_diffs(&mut self) -> Vec<TabId> {
        let ids: Vec<TabId> = self
            .tabs
            .iter()
            .filter(|t| t.is_diff_view())
            .map(|t| t.id)
            .collect();
        for &id in &ids {
            self.close(id);
        }
        ids
    }

    /// 読み込んだファイルのタブを作る。アクティブが `is_replaceable_startup` ならその位置で置き換え
    /// （旧タブは破棄）、そうでなければ `insert_pos()` に挿入する。アクティブ化する。
    pub fn open_loaded(&mut self, path: PathBuf, l: Loaded) -> TabId {
        let id = self.alloc_id();
        let tab = Tab::from_loaded(id, path, l);
        let replace_at = self
            .active_index()
            .filter(|&i| self.tabs[i].is_replaceable_startup());
        match replace_at {
            Some(i) => {
                self.tabs[i] = tab;
                self.active = Some(id);
            }
            None => self.insert_and_activate(tab),
        }
        id
    }

    /// 退避から復元したタブを `insert_pos()` に挿入してアクティブ化する（単位 #11、R-11）。
    /// 起動時の未編集の「無題-1」は置き換えない（後で呼び出し側が閉じる）。
    ///
    /// - `path` が `Some` で同じファイルのタブが既にある（`find_by_path`）：S-42 により `path` を持たず、
    ///   表示名は「{ファイル名}（復元）」。
    /// - `path` が `None`（新規）：新しい「無題-n」の番号を払い出す。
    /// - `missing`：元のパスがディスクに無い（呼び出し側が調べた結果。単位 #9 の `Tab.missing` に反映。
    ///   `path` が残るときだけ）。
    pub fn open_restored(
        &mut self,
        path: Option<PathBuf>,
        buffer: Buffer,
        read_only: bool,
        baseline: Option<Baseline>,
        missing: bool,
        paths: &dyn Paths,
    ) -> TabId {
        let id = self.alloc_id();
        let (path, untitled_no, display_override) = match path {
            None => (None, Some(self.untitled.take()), None),
            Some(p) if self.find_by_path(&p, paths).is_some() => {
                let name = p.file_name().unwrap_or(p.as_os_str()).to_string_lossy();
                let name = format!("{name}（復元）");
                (None, None, Some(name))
            }
            Some(p) => (Some(p), None, None),
        };
        let mut tab = Tab::from_restored(
            id,
            path,
            untitled_no,
            display_override,
            buffer,
            read_only,
            baseline,
        );
        tab.missing = missing && tab.path.is_some();
        self.insert_and_activate(tab);
        id
    }

    /// アクティブにする。前のアクティブの Undo を封印する。同じ id・存在しない id は false（何もしない）。
    pub fn activate(&mut self, id: TabId) -> bool {
        if self.active == Some(id) || self.index_of(id).is_none() {
            return false;
        }
        self.seal_active();
        self.active = Some(id);
        true
    }

    /// 並び順で右隣へ（端で折り返す）。タブが 2 個未満なら false。
    #[allow(clippy::should_implement_trait)] // 契約上の名前（contracts/core-tabs.md §1）
    pub fn next(&mut self) -> bool {
        self.step(1)
    }

    /// 並び順で左隣へ（端で折り返す）。タブが 2 個未満なら false。
    pub fn prev(&mut self) -> bool {
        self.step(-1)
    }

    fn step(&mut self, dir: isize) -> bool {
        let n = self.tabs.len();
        let Some(cur) = self.active_index().filter(|_| n >= 2) else {
            return false;
        };
        let to = (cur as isize + dir).rem_euclid(n as isize) as usize;
        let id = self.tabs[to].id;
        self.activate(id)
    }

    /// 閉じて取り除いたタブを返す。アクティブだったら右隣、無ければ左隣、無ければ `None`。
    /// アクティブでなければ `active` は変えない（FR-016）。
    pub fn close(&mut self, id: TabId) -> Option<Tab> {
        let i = self.index_of(id)?;
        let tab = self.tabs.remove(i);
        if self.active == Some(id) {
            self.active = self
                .tabs
                .get(i)
                .or_else(|| i.checked_sub(1).and_then(|j| self.tabs.get(j)))
                .map(|t| t.id);
        }
        Some(tab)
    }

    /// 編集があったことを記録する（`ever_edited`。未保存の判定は `state_id` の比較のまま）。
    pub fn on_edited(&mut self, id: TabId) {
        if let Some(t) = self.get_mut(id) {
            t.ever_edited = true;
        }
    }

    pub fn get(&self, id: TabId) -> Option<&Tab> {
        self.tabs.iter().find(|t| t.id == id)
    }

    pub fn get_mut(&mut self, id: TabId) -> Option<&mut Tab> {
        self.tabs.iter_mut().find(|t| t.id == id)
    }

    pub fn active(&self) -> Option<&Tab> {
        self.active.and_then(|id| self.get(id))
    }

    pub fn active_mut(&mut self) -> Option<&mut Tab> {
        let id = self.active?;
        self.get_mut(id)
    }

    pub fn active_id(&self) -> Option<TabId> {
        self.active
    }

    pub fn len(&self) -> usize {
        self.tabs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tabs.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = &Tab> {
        self.tabs.iter()
    }

    /// 閉じる前に確認が要るか。存在しないタブは false。
    pub fn needs_close_confirm(&self, id: TabId) -> bool {
        self.get(id).is_some_and(Tab::needs_close_confirm)
    }

    /// `old` と同じ、または `old` の配下（区切り文字までの前方一致・`same_path` の規則）のパスを持つタブの
    /// `path`・`final_path` を `new` ＋ 残りの部分に置き換え、変えたタブを返す（M-010 §4.9、R-08、AC-054）。
    /// 内容・`saved_state`・`baseline`・Undo・構文ハイライトは変えない。無題のタブは対象外。
    pub fn on_path_renamed(&mut self, old: &Path, new: &Path, paths: &dyn Paths) -> Vec<TabId> {
        let mut changed = Vec::new();
        for t in self.tabs.iter_mut() {
            let mut hit = false;
            for slot in [&mut t.path, &mut t.final_path] {
                if let Some(p) = slot.as_deref().and_then(|p| rebase(p, old, new, paths)) {
                    *slot = Some(p);
                    hit = true;
                }
            }
            if hit {
                changed.push(t.id);
            }
        }
        changed
    }

    /// `p` と同じ、または `p` の配下のパス（`path` か `final_path`）を持つタブ（並び順）。
    pub fn tabs_under(&self, p: &Path, paths: &dyn Paths) -> Vec<TabId> {
        self.tabs
            .iter()
            .filter(|t| {
                [t.path.as_deref(), t.final_path.as_deref()]
                    .into_iter()
                    .flatten()
                    .any(|q| is_under(q, p, paths))
            })
            .map(|t| t.id)
            .collect()
    }

    /// 「ディスク上に無し」にする（存在しない id は無視）。
    pub fn mark_missing(&mut self, ids: &[TabId]) {
        for t in self.tabs.iter_mut().filter(|t| ids.contains(&t.id)) {
            t.missing = true;
            t.conflict = false;
        }
    }

    /// ディスクの確認値だけを更新する（M-027、R-11）。
    pub fn set_baseline_only(&mut self, id: TabId, baseline: Baseline) {
        if let Some(tab) = self.get_mut(id) {
            tab.baseline = Some(baseline);
        }
    }

    /// ディスクから読み込んだ内容で置き換える。カーソルとスクロール位置を収まる範囲で保つ（R-11）。
    pub fn reload(&mut self, id: TabId, loaded: Loaded) -> Option<ReloadApplied> {
        let tab = self.get_mut(id)?;
        let (line, col) = tab.editor.cursor_line_col();
        let mut editor = EditorState::from_loaded(loaded.buffer, loaded.read_only);
        editor.buffer.advance_from(tab.editor.buffer.revision());
        editor.sel = Selection::caret(editor.buffer.line_col_to_pos(line, col));
        let (line, col) = editor.cursor_line_col();
        tab.view.top_line = tab
            .view
            .top_line
            .min(editor.buffer.line_count().saturating_sub(1));
        tab.saved_state = editor.undo.state_id();
        tab.baseline = Some(loaded.baseline);
        tab.final_path = Some(loaded.final_path);
        tab.highlighter = Highlighter::for_path(tab.path.as_deref(), editor.buffer.revision());
        tab.editor = editor;
        tab.conflict = false;
        tab.missing = false;
        tab.confirm_on_next_save = false;
        tab.ack = None;
        Some(ReloadApplied { line, col })
    }

    /// 未保存のタブにディスクとの競合を設定する（BRL-005 C2）。
    pub fn mark_conflict(&mut self, id: TabId) {
        if let Some(tab) = self.get_mut(id) {
            tab.conflict = true;
            tab.missing = false;
        }
    }

    /// 編集を保持し、次の上書きには確認を求める（BRL-005 C2）。
    pub fn keep_mine(&mut self, id: TabId, baseline: Baseline) {
        if let Some(tab) = self.get_mut(id) {
            tab.conflict = false;
            tab.confirm_on_next_save = true;
            tab.ack = Some(baseline);
        }
    }

    /// 「ディスク上に無し」を外す（再び見つかった：A-013）。
    pub fn clear_missing(&mut self, id: TabId) {
        if let Some(t) = self.get_mut(id) {
            t.missing = false;
        }
    }

    /// 全タブの表示名（並び順。S-16、data-model §3）。ファイル名が（大文字小文字を無視して）重複する
    /// タブは「{ファイル名} — {親フォルダ名}」。「無題-n」は重複判定の対象外。
    pub fn display_names(&self) -> Vec<String> {
        let mut count: HashMap<String, usize> = HashMap::new();
        for t in self.tabs.iter().filter(|t| t.path.is_some()) {
            *count.entry(t.display().name.to_lowercase()).or_insert(0) += 1;
        }
        self.tabs
            .iter()
            .map(|t| {
                let base = t.display().name;
                let dup =
                    t.path.is_some() && count.get(&base.to_lowercase()).is_some_and(|&c| c >= 2);
                match t.path.as_deref().filter(|_| dup).and_then(parent_label) {
                    Some(parent) => format!("{base} — {parent}"),
                    None => base,
                }
            })
            .collect()
    }
}

/// `p` が `root` と同じか配下か（祖先のどれかが `same_path`。`src2\x` は `src` の配下でない）。
pub(crate) fn is_under(p: &Path, root: &Path, paths: &dyn Paths) -> bool {
    p.ancestors().any(|a| paths.same_path(a, root))
}

/// `p` が `old` と同じか配下なら、`new` ＋ 残りの部分。
fn rebase(p: &Path, old: &Path, new: &Path, paths: &dyn Paths) -> Option<PathBuf> {
    let a = p.ancestors().find(|a| paths.same_path(a, old))?;
    let rest = p.strip_prefix(a).ok()?;
    Some(if rest.as_os_str().is_empty() {
        new.to_path_buf()
    } else {
        new.join(rest)
    })
}

/// 親フォルダ名。ドライブ直下ならドライブ名（`C:`）。親が無ければ `None`。
fn parent_label(p: &Path) -> Option<String> {
    let parent = p.parent()?;
    if let Some(name) = parent.file_name() {
        return Some(name.to_string_lossy().into_owned());
    }
    parent.components().find_map(|c| match c {
        Component::Prefix(pre) => Some(pre.as_os_str().to_string_lossy().into_owned()),
        _ => None,
    })
}

/// 仮想差分・履歴・Blame タブの表示名（`{ファイル名}{scope.format_tab_suffix()}`、無ければ `repo_rel`）。
fn diff_display_name(source_path: &Path, repo_rel: &str, scope: DiffScope) -> String {
    let name = source_path
        .file_name()
        .map(|n| n.to_string_lossy())
        .filter(|n| !n.is_empty())
        .unwrap_or(std::borrow::Cow::Borrowed(repo_rel));
    format!("{name}{}", scope.format_tab_suffix())
}

fn split_extended(s: &str) -> (bool, &str) {
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        (true, rest)
    } else if let Some(rest) = s.strip_prefix(r"\\?\") {
        (false, rest)
    } else if let Some(rest) = s.strip_prefix(r"\\") {
        (true, rest)
    } else {
        (false, s)
    }
}

fn norm_path_char(c: char) -> char {
    if c == '\\' {
        '/'
    } else {
        crate::search::fold(c)
    }
}

/// 仮想差分タブの `source_path` 比較（`\\?\` 接頭辞の有無・`/` と `\`・大文字小文字を区別しない）。
fn same_source_path(a: &Path, b: &Path) -> bool {
    let a = a.to_string_lossy();
    let b = b.to_string_lossy();
    let (a_unc, a_rest) = split_extended(&a);
    let (b_unc, b_rest) = split_extended(&b);
    if a_unc != b_unc {
        return false;
    }
    let mut ai = a_rest.chars().map(norm_path_char);
    let mut bi = b_rest.chars().map(norm_path_char);
    loop {
        match (ai.next(), bi.next()) {
            (Some(x), Some(y)) if x == y => {}
            (None, None) => return true,
            _ => return false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::{EditCmd, ViewMetrics};
    use std::time::Instant;

    fn edit(t: &mut Tab, cmd: EditCmd) {
        let xf = |_l: usize, _p: usize| 0.0f32;
        let pf = |_l: usize, _x: f32| 0usize;
        let v = ViewMetrics {
            page_lines: 10,
            x_of: &xf,
            pos_at_x: &pf,
        };
        t.editor.apply(cmd, &v, Instant::now()).expect("editable");
    }

    fn loaded(text: &str, bom: bool, read_only: bool) -> Loaded {
        let (lf, crlf) = crate::fileio::count_eols(text.as_bytes());
        Loaded {
            buffer: Buffer::from_loaded(text.to_owned(), bom, lf, crlf, Eol::Lf),
            read_only,
            baseline: Baseline { mtime: 5, size: 9 },
            final_path: PathBuf::from("final/x.txt"),
        }
    }

    #[test]
    fn untitled_counter_never_reuses() {
        let mut c = UntitledCounter::new();
        assert_eq!(c.take(), 1);
        assert_eq!(c.take(), 2);
        assert_eq!(c.take(), 3);
        assert_eq!(UntitledCounter::default().take(), 1);
    }

    #[test]
    fn new_untitled_display() {
        let t = Tab::new_untitled(TabId(1), 3, Eol::Lf);
        let d = t.display();
        assert_eq!(d.name, "無題-3");
        assert!(!d.is_dirty && d.is_pristine && !d.read_only);
        assert_eq!(d.title, "無題-3 — Ultra Lightweight IDE");
        assert_eq!(d.encoding_label, "UTF-8");
        assert_eq!(d.eol_label, "LF");
        assert_eq!(t.baseline, None);
        assert_eq!(t.path, None);
    }

    #[test]
    fn dirty_mark_and_pristine() {
        let mut t = Tab::new_untitled(TabId(1), 1, Eol::Lf);
        edit(&mut t, EditCmd::Insert("a".into()));
        let d = t.display();
        assert!(d.is_dirty && !d.is_pristine);
        assert_eq!(d.title, "無題-1● — Ultra Lightweight IDE");
    }

    #[test]
    fn undo_back_to_saved_state_is_clean() {
        let mut t = Tab::from_loaded(
            TabId(1),
            PathBuf::from("dir/a.txt"),
            loaded("abc", false, false),
        );
        assert!(!t.display().is_dirty);
        edit(&mut t, EditCmd::Insert("x".into()));
        assert!(t.display().is_dirty);
        edit(&mut t, EditCmd::Undo);
        assert!(!t.display().is_dirty);
        edit(&mut t, EditCmd::Redo);
        assert!(t.display().is_dirty);
    }

    #[test]
    fn eol_labels_cover_all_five_summaries() {
        // (内容, 設定の new_eol, 期待)
        let cases: [(&str, Eol, &str); 6] = [
            ("a\nb\n", Eol::CrLf, "LF"),
            ("a\r\nb\r\n", Eol::Lf, "CRLF"),
            ("a\nb\nc\r\n", Eol::CrLf, "混在 (LF)"),
            ("a\r\nb\r\nc\n", Eol::Lf, "混在 (CRLF)"),
            ("abc", Eol::Lf, "LF"),
            ("abc", Eol::CrLf, "CRLF"),
        ];
        for (text, setting, want) in cases {
            let (lf, crlf) = crate::fileio::count_eols(text.as_bytes());
            let l = Loaded {
                buffer: Buffer::from_loaded(text.to_owned(), false, lf, crlf, setting),
                read_only: false,
                baseline: Baseline::default(),
                final_path: PathBuf::from("f"),
            };
            let t = Tab::from_loaded(TabId(1), PathBuf::from("f"), l);
            assert_eq!(t.display().eol_label, want, "{text:?}/{setting:?}");
        }
        // 同数の混在は設定値が括弧に入る
        let (lf, crlf) = crate::fileio::count_eols(b"a\nb\r\n");
        let b = Buffer::from_loaded("a\nb\r\n".into(), false, lf, crlf, Eol::CrLf);
        let t = Tab::from_loaded(
            TabId(1),
            PathBuf::from("f"),
            Loaded {
                buffer: b,
                read_only: false,
                baseline: Baseline::default(),
                final_path: PathBuf::from("f"),
            },
        );
        assert_eq!(t.display().eol_label, "混在 (CRLF)");
    }

    #[test]
    fn bom_label_and_from_loaded_fields() {
        let t = Tab::from_loaded(
            TabId(1),
            PathBuf::from("dir/あ.txt"),
            loaded("x", true, true),
        );
        let d = t.display();
        assert_eq!(d.encoding_label, "UTF-8 (BOM)");
        assert_eq!(d.name, "あ.txt");
        assert!(d.read_only && !d.is_pristine);
        assert_eq!(
            t.final_path.as_deref(),
            Some(std::path::Path::new("final/x.txt"))
        );
        assert_eq!(t.baseline, Some(Baseline { mtime: 5, size: 9 }));
        assert_eq!(t.untitled_no, None);
        assert_eq!(t.saved_state, t.editor.undo.state_id());
    }

    #[test]
    fn on_saved_save_as_changes_identity() {
        let mut t = Tab::from_loaded(
            TabId(1),
            PathBuf::from("dir/a.txt"),
            loaded("x", false, true),
        );
        t.editor.read_only = true;
        let b = Baseline { mtime: 77, size: 1 };
        t.on_saved(PathBuf::from("other/b.md"), b, 4, true);
        assert_eq!(t.path.as_deref(), Some(std::path::Path::new("other/b.md")));
        assert_eq!(
            t.final_path.as_deref(),
            Some(std::path::Path::new("other/b.md"))
        );
        assert_eq!(t.display().name, "b.md");
        assert!(!t.display().read_only);
        assert_eq!(t.baseline, Some(b));
        assert_eq!(t.saved_state, 4);
        assert!(t.is_dirty()); // state_id 0 != 4

        // 無題からの別名保存で番号が外れる
        let mut u = Tab::new_untitled(TabId(1), 2, Eol::Lf);
        u.on_saved(PathBuf::from("n.txt"), b, 0, true);
        assert_eq!(u.untitled_no, None);
        assert_eq!(u.display().name, "n.txt");
    }

    #[test]
    fn on_saved_overwrite_keeps_path() {
        let mut t = Tab::from_loaded(
            TabId(1),
            PathBuf::from("dir/a.txt"),
            loaded("x", false, false),
        );
        edit(&mut t, EditCmd::Insert("y".into()));
        let sid = t.editor.undo.state_id();
        let b = Baseline { mtime: 9, size: 2 };
        t.on_saved(PathBuf::from("dir/a.txt"), b, sid, false);
        assert!(!t.is_dirty());
        assert_eq!(t.baseline, Some(b));
        assert_eq!(t.display().name, "a.txt");
    }

    // ---- Tabs（contracts/core-tabs.md §2：T01〜T26） ----

    use ulide_platform::fake::FakePaths;

    const LF: Eol = Eol::Lf;

    /// 指定のパスを開いた状態の `Loaded`（`final_path` は同じ）。
    fn ld(path: &str) -> Loaded {
        ld_final(path, path)
    }

    fn ld_final(_path: &str, final_path: &str) -> Loaded {
        let mut l = loaded("x", false, false);
        l.final_path = PathBuf::from(final_path);
        l
    }

    fn open(t: &mut Tabs, path: &str) -> TabId {
        t.open_loaded(PathBuf::from(path), ld(path))
    }

    /// `[A B* C]` 形式の表記（表示名、アクティブに `*`）。
    fn shape(t: &Tabs) -> String {
        let act = t.active_id();
        let items: Vec<String> = t
            .iter()
            .map(|x| {
                let n = x.display().name;
                if Some(x.id) == act {
                    format!("{n}*")
                } else {
                    n
                }
            })
            .collect();
        format!("[{}]", items.join(" "))
    }

    fn type_in(t: &mut Tabs, id: TabId, text: &str) {
        let tab = t.get_mut(id).expect("tab");
        edit(tab, EditCmd::Insert(text.into()));
        t.on_edited(id);
    }

    /// `[u1 A*]`（u1 は未編集のまま非アクティブ）を作る。
    fn u1_inactive_then_a() -> (Tabs, TabId) {
        let mut t = Tabs::with_startup(LF);
        let u2 = t.new_untitled(LF); // [u1 無題-2*]
        let a = open(&mut t, "A"); // [u1 無題-2 A*]
        t.close(u2);
        (t, a)
    }

    #[test]
    fn t01_with_startup() {
        let t = Tabs::with_startup(LF);
        assert_eq!(shape(&t), "[無題-1*]");
        assert_eq!(t.len(), 1);
        assert_eq!(t.active_id(), Some(TabId(1)));
        assert!(t.active().unwrap().is_replaceable_startup());
    }

    #[test]
    fn t02_open_replaces_untouched_startup() {
        let mut t = Tabs::with_startup(LF);
        let a = open(&mut t, "A");
        assert_eq!(shape(&t), "[A*]");
        assert_eq!(t.len(), 1);
        assert_eq!(t.active_id(), Some(a));
        assert_ne!(a, TabId(1)); // 旧タブの id は再利用しない
        assert!(t.get(TabId(1)).is_none());
    }

    #[test]
    fn t03_edited_startup_is_kept_even_after_undo() {
        let mut t = Tabs::with_startup(LF);
        let u1 = TabId(1);
        type_in(&mut t, u1, "a");
        edit(t.get_mut(u1).unwrap(), EditCmd::Undo);
        assert!(t.get(u1).unwrap().editor.buffer.is_empty());
        assert!(!t.get(u1).unwrap().is_replaceable_startup());
        open(&mut t, "A");
        assert_eq!(shape(&t), "[無題-1 A*]");
    }

    #[test]
    fn t04_inactive_startup_is_not_replaced() {
        let (mut t, _a) = u1_inactive_then_a();
        assert_eq!(shape(&t), "[無題-1 A*]");
        assert!(t.get(TabId(1)).unwrap().is_replaceable_startup());
        open(&mut t, "B");
        assert_eq!(shape(&t), "[無題-1 A B*]");
    }

    #[test]
    fn t05_insert_right_of_active() {
        let mut t = Tabs::with_startup(LF);
        let a = open(&mut t, "A");
        open(&mut t, "B"); // [A B*]
        t.activate(a); // [A* B]
        assert_eq!(t.insert_pos(), 1);
        open(&mut t, "C");
        assert_eq!(shape(&t), "[A C* B]");
    }

    #[test]
    fn t06_new_untitled_appends_after_active_with_next_numbers() {
        let mut t = Tabs::with_startup(LF);
        open(&mut t, "A");
        open(&mut t, "B"); // [A B*]
        let n2 = t.new_untitled(LF);
        assert_eq!(shape(&t), "[A B 無題-2*]");
        assert_eq!(t.active_id(), Some(n2));
        t.new_untitled(LF);
        assert_eq!(shape(&t), "[A B 無題-2 無題-3*]");
    }

    #[test]
    fn t07_new_untitled_into_empty() {
        let mut t = Tabs::with_startup(LF);
        t.close(TabId(1));
        assert!(t.is_empty());
        assert_eq!(t.insert_pos(), 0);
        let id = t.new_untitled(LF);
        assert_eq!(shape(&t), "[無題-2*]"); // 無題-1 は使用済み
        assert_eq!(t.active_id(), Some(id));
    }

    #[test]
    fn t08_untitled_number_is_not_reused() {
        let mut t = Tabs::with_startup(LF);
        open(&mut t, "A");
        open(&mut t, "B");
        let n2 = t.new_untitled(LF);
        assert_eq!(t.get(n2).unwrap().untitled_no, Some(2));
        t.close(n2);
        let n3 = t.new_untitled(LF);
        assert_eq!(t.get(n3).unwrap().untitled_no, Some(3));
        assert_ne!(n2, n3);
    }

    #[test]
    fn t09_find_by_path_ignores_case() {
        let paths = FakePaths::new();
        let mut t = Tabs::with_startup(LF);
        let a = open(&mut t, r"C:\w\a.txt");
        open(&mut t, r"C:\w\b.txt");
        open(&mut t, r"C:\w\c.txt");
        assert_eq!(t.find_by_path(Path::new(r"c:\W\A.TXT"), &paths), Some(a));
        assert_eq!(t.find_by_path(Path::new(r"C:\w\none.txt"), &paths), None);
    }

    #[test]
    fn t10_find_by_path_matches_final_path() {
        let paths = FakePaths::new();
        let mut t = Tabs::with_startup(LF);
        let a = t.open_loaded(
            PathBuf::from(r"C:\w\link.txt"),
            ld_final(r"C:\w\link.txt", r"C:\real\a.txt"),
        );
        open(&mut t, r"C:\w\b.txt");
        assert_eq!(t.find_by_path(Path::new(r"C:\real\a.txt"), &paths), Some(a));
        assert_eq!(t.find_by_path(Path::new(r"C:\w\link.txt"), &paths), Some(a));
    }

    /// `[A B C]` で `idx` 番目（0 始まり）をアクティブにして返す。
    fn abc(active: usize) -> (Tabs, [TabId; 3]) {
        let mut t = Tabs::with_startup(LF);
        let a = open(&mut t, "A");
        let b = open(&mut t, "B");
        let c = open(&mut t, "C");
        let ids = [a, b, c];
        t.activate(ids[active]);
        (t, ids)
    }

    #[test]
    fn t11_next_wraps() {
        let (mut t, _) = abc(2);
        assert!(t.next());
        assert_eq!(shape(&t), "[A* B C]");
        assert!(t.next());
        assert_eq!(shape(&t), "[A B* C]");
    }

    #[test]
    fn t12_prev_wraps() {
        let (mut t, _) = abc(0);
        assert!(t.prev());
        assert_eq!(shape(&t), "[A B C*]");
        assert!(t.prev());
        assert_eq!(shape(&t), "[A B* C]");
    }

    #[test]
    fn t13_single_tab_next_prev_do_nothing() {
        let mut t = Tabs::with_startup(LF);
        open(&mut t, "A");
        assert!(!t.next());
        assert!(!t.prev());
        assert_eq!(shape(&t), "[A*]");
        let mut e = Tabs::with_startup(LF);
        e.close(TabId(1));
        assert!(!e.next() && !e.prev());
    }

    #[test]
    fn t14_close_active_middle_goes_right() {
        let (mut t, [_, b, _]) = abc(1);
        let closed = t.close(b).expect("closed");
        assert_eq!(closed.id, b);
        assert_eq!(shape(&t), "[A C*]");
    }

    #[test]
    fn t15_close_active_last_goes_left() {
        let (mut t, [_, _, c]) = abc(2);
        t.close(c);
        assert_eq!(shape(&t), "[A B*]");
    }

    #[test]
    fn t16_close_inactive_keeps_active() {
        let (mut t, [_, _, c]) = abc(0);
        t.close(c);
        assert_eq!(shape(&t), "[A* B]");
    }

    #[test]
    fn t17_close_last_tab_leaves_none() {
        let mut t = Tabs::with_startup(LF);
        let a = open(&mut t, "A");
        let closed = t.close(a).expect("closed");
        assert_eq!(closed.id, a);
        assert!(t.is_empty());
        assert_eq!(t.active_id(), None);
        assert!(t.active().is_none());
        assert!(t.active_mut().is_none());
    }

    #[test]
    fn t18_close_unknown_id_is_noop() {
        let (mut t, _) = abc(0);
        assert!(t.close(TabId(99)).is_none());
        assert_eq!(shape(&t), "[A* B C]");
        // 他の操作も何もしない
        assert!(!t.activate(TabId(99)));
        t.on_edited(TabId(99));
        assert!(!t.needs_close_confirm(TabId(99)));
        assert!(t.get(TabId(99)).is_none() && t.get_mut(TabId(99)).is_none());
    }

    /// A に入力 → B に切り替え → A に戻って入力、の後の A の Undo の操作数。
    fn undo_len_after_switching(switch: bool) -> usize {
        let mut t = Tabs::with_startup(LF);
        let a = open(&mut t, "A");
        let b = open(&mut t, "B");
        t.activate(a);
        type_in(&mut t, a, "x");
        if switch {
            assert!(t.activate(b)); // A を封印
            assert!(t.activate(a)); // B を封印
        }
        type_in(&mut t, a, "y");
        t.get(a).unwrap().editor.undo.undo_len()
    }

    #[test]
    fn t19_activate_seals_previous_undo() {
        assert_eq!(
            undo_len_after_switching(false),
            1,
            "対照：続けて入力すると 1 操作にまとまる"
        );
        assert_eq!(
            undo_len_after_switching(true),
            2,
            "切り替えで封印され別の操作になる"
        );
    }

    #[test]
    fn t19b_next_prev_also_seal() {
        for forward in [true, false] {
            let mut t = Tabs::with_startup(LF);
            let a = open(&mut t, "A");
            open(&mut t, "B");
            t.activate(a);
            type_in(&mut t, a, "x");
            assert!(if forward { t.next() } else { t.prev() });
            assert!(if forward { t.prev() } else { t.next() });
            assert_eq!(t.active_id(), Some(a));
            type_in(&mut t, a, "y");
            assert_eq!(
                t.get(a).unwrap().editor.undo.undo_len(),
                2,
                "forward={forward}"
            );
        }
    }

    #[test]
    fn t20_activate_same_id_is_false_and_does_not_seal() {
        let mut t = Tabs::with_startup(LF);
        let a = open(&mut t, "A");
        open(&mut t, "B");
        t.activate(a);
        type_in(&mut t, a, "x");
        assert!(!t.activate(a));
        type_in(&mut t, a, "y");
        assert_eq!(t.get(a).unwrap().editor.undo.undo_len(), 1);
        assert_eq!(t.active_id(), Some(a));
    }

    fn names_of(paths: &[&str], untitled: bool) -> Vec<String> {
        let mut t = Tabs::with_startup(LF);
        for p in paths {
            open(&mut t, p);
        }
        if untitled {
            t.new_untitled(LF);
        }
        t.display_names()
    }

    #[test]
    fn t21_to_t23_display_names() {
        // (パス列, 無題-2 を足すか, 期待)
        let cases: [(&[&str], bool, &[&str]); 4] = [
            // T21
            (
                &[r"x\main.rs", r"y\MAIN.rs", r"z\lib.rs"],
                true,
                &["main.rs — x", "MAIN.rs — y", "lib.rs", "無題-2"],
            ),
            // T22：y\MAIN.rs を閉じた後と同じ構成
            (
                &[r"x\main.rs", r"z\lib.rs"],
                true,
                &["main.rs", "lib.rs", "無題-2"],
            ),
            // T23：ドライブ直下はドライブ名
            (
                &[r"C:\main.rs", r"D:\main.rs"],
                false,
                &["main.rs — C:", "main.rs — D:"],
            ),
            // 3 つ重複・親フォルダが同名でもそのまま
            (
                &[r"p\q\a.txt", r"p\r\a.txt", r"s\a.txt"],
                false,
                &["a.txt — q", "a.txt — r", "a.txt — s"],
            ),
        ];
        for (paths, untitled, want) in cases {
            // 先頭の無題-1 は最初の open で置き換わる
            assert_eq!(names_of(paths, untitled), want, "{paths:?}");
        }
    }

    #[test]
    fn t22_closing_a_duplicate_restores_plain_name() {
        let mut t = Tabs::with_startup(LF);
        open(&mut t, r"x\main.rs");
        let y = open(&mut t, r"y\MAIN.rs");
        open(&mut t, r"z\lib.rs");
        t.new_untitled(LF);
        assert_eq!(
            t.display_names(),
            ["main.rs — x", "MAIN.rs — y", "lib.rs", "無題-2"]
        );
        t.close(y);
        assert_eq!(t.display_names(), ["main.rs", "lib.rs", "無題-2"]);
    }

    #[test]
    fn tr01_reload_preserves_caret_and_clears_selection_and_undo() {
        let mut tabs = Tabs::with_startup(LF);
        let id = tabs.open_loaded(
            PathBuf::from("a.txt"),
            loaded(&"123456789\n".repeat(10), false, false),
        );
        type_in(&mut tabs, id, "edit");
        let tab = tabs.get_mut(id).unwrap();
        tab.editor.sel.anchor = 0;
        tab.editor.sel.head = tab.editor.buffer.line_col_to_pos(7, 3);
        let next = loaded(&"abcde\n".repeat(20), false, false);
        let baseline = next.baseline;
        assert_eq!(
            tabs.reload(id, next),
            Some(ReloadApplied { line: 7, col: 3 })
        );
        let tab = tabs.get(id).unwrap();
        assert_eq!(tab.editor.sel.anchor, tab.editor.sel.head);
        assert_eq!(tab.editor.undo_len(), 0);
        assert!(!tab.is_dirty());
        assert_eq!(tab.baseline, Some(baseline));
    }

    #[test]
    fn tr02_reload_clamps_line_and_grapheme_column() {
        let mut tabs = Tabs::with_startup(LF);
        let id = tabs.open_loaded(
            PathBuf::from("a.txt"),
            loaded(&"1234567890\n".repeat(10), false, false),
        );
        let tab = tabs.get_mut(id).unwrap();
        tab.editor.sel = Selection::caret(tab.editor.buffer.line_col_to_pos(7, 9));
        let next = loaded("歳万\nab\n🙂猫", false, false);
        assert_eq!(
            tabs.reload(id, next),
            Some(ReloadApplied { line: 2, col: 2 })
        );
    }

    #[test]
    fn tr03_reload_clamps_scroll_position() {
        let mut tabs = Tabs::with_startup(LF);
        let id = open(&mut tabs, "a.txt");
        tabs.get_mut(id).unwrap().view.top_line = 50;
        tabs.reload(id, loaded("x\nx\nx\nx\nx\nx\nx\nx\nx\nx", false, false));
        assert_eq!(tabs.get(id).unwrap().view.top_line, 9);
    }

    #[test]
    fn tr04_reload_clears_conflict_and_missing_flags() {
        let mut tabs = Tabs::with_startup(LF);
        let id = open(&mut tabs, "a.txt");
        let tab = tabs.get_mut(id).unwrap();
        tab.conflict = true;
        tab.missing = true;
        tab.confirm_on_next_save = true;
        tab.ack = Some(Baseline::default());
        tabs.reload(id, loaded("body", false, false));
        let tab = tabs.get(id).unwrap();
        assert!(!tab.conflict && !tab.missing && !tab.confirm_on_next_save);
        assert_eq!(tab.ack, None);
    }

    #[test]
    fn tr05_reload_updates_readonly() {
        let mut tabs = Tabs::with_startup(LF);
        let id = tabs.open_loaded(PathBuf::from("a.txt"), loaded("original", false, true));
        assert!(tabs.get(id).unwrap().editor.read_only);
        tabs.reload(id, loaded("modified", false, false));
        assert!(!tabs.get(id).unwrap().editor.read_only);
    }

    #[test]
    fn tr06_reload_rebuilds_rust_highlighter_with_fresh_revision() {
        let mut tabs = Tabs::with_startup(LF);
        let id = open(&mut tabs, "code.rs");
        let prior = tabs.get(id).unwrap().editor.buffer.revision();
        tabs.reload(id, loaded("// edited", false, false));
        let tab = tabs.get(id).unwrap();
        assert!(tab.highlighter.is_rust());
        assert_eq!(tab.editor.buffer.revision(), prior + 1);
    }

    #[test]
    fn tr07_mark_conflict_preserves_unsaved_content() {
        let mut tabs = Tabs::with_startup(LF);
        let id = open(&mut tabs, "a.txt");
        type_in(&mut tabs, id, "local");
        tabs.mark_conflict(id);
        let tab = tabs.get(id).unwrap();
        assert!(tab.conflict && tab.is_dirty());
        assert!(tab.display().conflict && tab.display().is_dirty);
    }

    #[test]
    fn tr08_keep_sets_confirmation_and_acknowledges_the_checked_version() {
        let mut tabs = Tabs::with_startup(LF);
        let id = open(&mut tabs, "a.txt");
        tabs.mark_conflict(id);
        let base = Baseline { mtime: 1, size: 99 };
        tabs.keep_mine(id, base);
        let tab = tabs.get(id).unwrap();
        assert!(!tab.conflict && tab.confirm_on_next_save);
        assert_eq!(tab.ack, Some(base));
    }

    #[test]
    fn tr09_disappearance_clears_conflict_and_keeps_the_edit() {
        let mut tabs = Tabs::with_startup(LF);
        let id = open(&mut tabs, "a.txt");
        type_in(&mut tabs, id, "local");
        tabs.mark_conflict(id);
        let revision = tabs.get(id).unwrap().editor.buffer.revision();
        tabs.mark_missing(&[id]);
        let tab = tabs.get(id).unwrap();
        assert!(tab.missing && tab.is_dirty());
        assert!(!tab.conflict);
        assert_eq!(tab.editor.buffer.revision(), revision);
    }

    #[test]
    fn tr10_conflict_requires_close_confirmation_after_edits_are_undone() {
        let mut tabs = Tabs::with_startup(LF);
        let id = open(&mut tabs, "a.txt");
        type_in(&mut tabs, id, "local");
        tabs.mark_conflict(id);
        let tab = tabs.get_mut(id).unwrap();
        tab.saved_state = tab.editor.undo.state_id();
        assert!(!tab.is_dirty());
        assert!(tab.conflict && tab.needs_close_confirm());
    }

    #[test]
    fn tr11_successful_save_clears_watch_flags() {
        let mut tabs = Tabs::with_startup(LF);
        let id = open(&mut tabs, "a.txt");
        let baseline = Baseline::default();
        tabs.keep_mine(id, baseline);
        tabs.mark_conflict(id);
        let tab = tabs.get_mut(id).unwrap();
        tab.missing = true;
        tab.on_saved(
            PathBuf::from("a.txt"),
            baseline,
            tab.editor.undo.state_id(),
            false,
        );
        assert!(!tab.conflict && !tab.missing && !tab.confirm_on_next_save);
        assert_eq!(tab.ack, None);
    }

    #[test]
    fn tr12_set_baseline_only_preserves_edit_and_status() {
        let mut tabs = Tabs::with_startup(LF);
        let id = open(&mut tabs, "a.txt");
        type_in(&mut tabs, id, "edit");
        let tab = tabs.get_mut(id).unwrap();
        tab.conflict = true;
        let undo = tab.editor.undo.state_id();
        let saved = tab.saved_state;
        let revision = tab.editor.buffer.revision();
        let baseline = Baseline { mtime: 2, size: 4 };

        tabs.set_baseline_only(id, baseline);

        let tab = tabs.get(id).unwrap();
        assert_eq!(tab.baseline, Some(baseline));
        assert_eq!(tab.saved_state, saved);
        assert_eq!(tab.editor.undo.state_id(), undo);
        assert_eq!(tab.editor.buffer.revision(), revision);
        assert!(tab.conflict && tab.is_dirty());
    }

    #[test]
    fn tr13_close_confirmation_handles_all_four_states() {
        let mut tabs = Tabs::with_startup(LF);
        let saved = open(&mut tabs, "saved.txt");
        let dirty = open(&mut tabs, "dirty.txt");
        let conflict = open(&mut tabs, "conflict.txt");
        let missing = open(&mut tabs, "missing.txt");
        type_in(&mut tabs, dirty, "edit");
        tabs.get_mut(conflict).unwrap().conflict = true;
        tabs.mark_missing(&[missing]);
        let actual = [saved, dirty, conflict, missing].map(|id| tabs.needs_close_confirm(id));
        assert_eq!(actual, [false, true, true, true]);
    }

    #[test]
    fn t24_needs_close_confirm() {
        let mut t = Tabs::with_startup(LF);
        let saved = open(&mut t, "S");
        let dirty = open(&mut t, "D");
        let ro = t.open_loaded(PathBuf::from("R"), loaded("x", false, true));
        type_in(&mut t, dirty, "z");
        assert!(!t.needs_close_confirm(saved));
        assert!(t.needs_close_confirm(dirty));
        assert!(!t.needs_close_confirm(ro));
        assert!(t.get(dirty).unwrap().needs_close_confirm());
        assert_eq!(t.get(dirty).unwrap().id(), dirty);
    }

    #[test]
    fn t25_undo_back_to_saved_needs_no_confirm() {
        let mut t = Tabs::with_startup(LF);
        let a = open(&mut t, "A");
        type_in(&mut t, a, "z");
        assert!(t.needs_close_confirm(a));
        edit(t.get_mut(a).unwrap(), EditCmd::Undo);
        assert!(!t.needs_close_confirm(a));
        assert!(t.get(a).unwrap().ever_edited); // 編集の履歴は残る
    }

    #[test]
    fn t26_tooltip() {
        let mut t = Tabs::with_startup(LF);
        let a = open(&mut t, r"C:\w\あ.txt");
        let n = t.new_untitled(LF);
        assert_eq!(t.get(a).unwrap().tooltip(), r"C:\w\あ.txt");
        assert_eq!(t.get(n).unwrap().tooltip(), "無題-2（未保存）");
    }

    // ---- パスの追従・ディスク上に無し（単位 #9：contracts/core-fileops.md §3、TT01〜TT12） ----

    fn p(s: &str) -> &Path {
        Path::new(s)
    }

    fn path_of(t: &Tabs, id: TabId) -> (String, String) {
        let tab = t.get(id).unwrap();
        (
            tab.path.as_deref().unwrap().to_string_lossy().into_owned(),
            tab.final_path
                .as_deref()
                .unwrap()
                .to_string_lossy()
                .into_owned(),
        )
    }

    #[test]
    fn tt01_tt04_rename_keeps_dirty_state() {
        let paths = FakePaths::new();
        let mut t = Tabs::with_startup(LF);
        let a = open(&mut t, r"C:\ws\a.rs");
        type_in(&mut t, a, "z");
        let (saved, base) = {
            let tab = t.get(a).unwrap();
            (tab.saved_state, tab.baseline)
        };
        assert_eq!(
            t.on_path_renamed(p(r"C:\ws\a.rs"), p(r"C:\ws\b.rs"), &paths),
            [a]
        );
        let tab = t.get(a).unwrap();
        assert_eq!(path_of(&t, a), (r"C:\ws\b.rs".into(), r"C:\ws\b.rs".into()));
        assert!(tab.is_dirty());
        assert_eq!((tab.saved_state, tab.baseline), (saved, base));
        // TT04：ツールチップ・タイトル
        let d = tab.display();
        assert_eq!(d.name, "b.rs");
        assert_eq!(d.title, "b.rs● — Ultra Lightweight IDE");
        assert_eq!(tab.tooltip(), r"C:\ws\b.rs");
    }

    #[test]
    fn tt02_tt03_folder_rename_moves_descendants_only() {
        let paths = FakePaths::new();
        let mut t = Tabs::with_startup(LF);
        let x = open(&mut t, r"C:\WS\SRC\x.rs");
        let y = open(&mut t, r"C:\ws\src\sub\y.rs");
        let z = open(&mut t, r"C:\ws\src2\z.rs");
        let changed = t.on_path_renamed(p(r"C:\ws\src"), p(r"C:\ws\source"), &paths);
        assert_eq!(changed, [x, y]);
        assert_eq!(path_of(&t, x).0, r"C:\ws\source\x.rs");
        assert_eq!(path_of(&t, y).0, r"C:\ws\source\sub\y.rs");
        assert_eq!(path_of(&t, y).1, r"C:\ws\source\sub\y.rs");
        assert_eq!(path_of(&t, z).0, r"C:\ws\src2\z.rs");
    }

    #[test]
    fn tt02_final_path_is_followed_separately() {
        let paths = FakePaths::new();
        let mut t = Tabs::with_startup(LF);
        let a = t.open_loaded(
            PathBuf::from(r"C:\ws\link.rs"),
            ld_final(r"C:\ws\link.rs", r"C:\real\a.rs"),
        );
        assert_eq!(
            t.on_path_renamed(p(r"C:\real"), p(r"C:\moved"), &paths),
            [a]
        );
        assert_eq!(
            path_of(&t, a),
            (r"C:\ws\link.rs".into(), r"C:\moved\a.rs".into())
        );
    }

    #[test]
    fn tt05_untitled_is_untouched() {
        let paths = FakePaths::new();
        let mut t = Tabs::with_startup(LF);
        type_in(&mut t, TabId(1), "a");
        assert!(
            t.on_path_renamed(p(r"C:\ws"), p(r"C:\w2"), &paths)
                .is_empty()
        );
        assert!(t.get(TabId(1)).unwrap().path.is_none());
    }

    #[test]
    fn tt06_to_tt09_and_tt11_missing() {
        let mut t = Tabs::with_startup(LF);
        let a = open(&mut t, r"C:\ws\a.rs");
        assert!(!t.get(a).unwrap().display().missing);
        assert!(!t.needs_close_confirm(a));
        t.mark_missing(&[a, TabId(99)]);
        assert!(t.get(a).unwrap().display().missing); // TT06
        assert!(t.needs_close_confirm(a)); // TT07：未編集でも確認
        // TT09：編集できる
        type_in(&mut t, a, "q");
        assert!(t.get(a).unwrap().is_dirty());
        assert!(!t.get(a).unwrap().editor.read_only);
        // TT08：保存で外れる
        let sid = t.get(a).unwrap().editor.undo.state_id();
        t.get_mut(a).unwrap().on_saved(
            PathBuf::from(r"C:\ws\a.rs"),
            Baseline::default(),
            sid,
            false,
        );
        assert!(!t.get(a).unwrap().missing);
        assert!(!t.needs_close_confirm(a));
        // TT11
        t.mark_missing(&[a]);
        t.clear_missing(a);
        assert!(!t.get(a).unwrap().display().missing);
        t.clear_missing(TabId(99));
    }

    #[test]
    fn tt10_tabs_under() {
        let paths = FakePaths::new();
        let mut t = Tabs::with_startup(LF);
        let x = open(&mut t, r"C:\ws\src\x.rs");
        let y = open(&mut t, r"C:\ws\src\sub\y.rs");
        open(&mut t, r"C:\ws\src2\z.rs");
        open(&mut t, r"C:\ws\d.rs");
        t.new_untitled(LF);
        assert_eq!(t.tabs_under(p(r"C:\ws\src"), &paths), [x, y]);
        assert_eq!(t.tabs_under(p(r"c:\WS\SRC"), &paths), [x, y]);
        assert_eq!(t.tabs_under(p(r"C:\ws\src\x.rs"), &paths), [x]);
        assert!(t.tabs_under(p(r"C:\ws\sr"), &paths).is_empty());
    }

    #[test]
    fn tt12_saved_tab_without_missing_needs_no_confirm() {
        let mut t = Tabs::with_startup(LF);
        let s = open(&mut t, "S");
        assert!(!t.get(s).unwrap().missing);
        assert!(!t.needs_close_confirm(s));
    }

    #[test]
    fn tab_view_and_new_fields_default() {
        let t = Tab::new_untitled(TabId(5), 1, LF);
        assert_eq!(t.view, TabView::default());
        assert_eq!((t.view.top_line, t.view.scroll_x), (0, 0.0));
        assert!(!t.ever_edited);
        assert!(t.is_replaceable_startup());
        // 無題-2 以降・パスあり・内容ありは置き換え対象ではない
        assert!(!Tab::new_untitled(TabId(5), 2, LF).is_replaceable_startup());
        let f = Tab::from_loaded(TabId(6), PathBuf::from("f"), loaded("", false, false));
        assert!(!f.is_replaceable_startup());
        assert!(TabId(1) < TabId(2));
    }

    // ---- 構文ハイライト（単位 #6：R-12、data-model §4） ----

    #[test]
    fn highlighter_is_decided_by_the_path_on_open() {
        let rs = Tab::from_loaded(
            TabId(1),
            PathBuf::from("dir/a.RS"),
            loaded("x", false, false),
        );
        assert!(rs.highlighter.is_rust());
        let txt = Tab::from_loaded(
            TabId(2),
            PathBuf::from("dir/a.txt"),
            loaded("x", false, false),
        );
        assert!(!txt.highlighter.is_rust());
        assert!(
            !Tab::new_untitled(TabId(3), 1, Eol::Lf)
                .highlighter
                .is_rust()
        );
    }

    #[test]
    fn on_saved_recreates_the_highlighter_only_when_rust_ness_changes() {
        let b = Baseline { mtime: 1, size: 1 };
        let mut t = Tab::new_untitled(TabId(1), 1, Eol::Lf);
        // 無題 → .txt：Plain のまま
        assert!(!t.on_saved(PathBuf::from("a.txt"), b, 0, true));
        assert!(!t.highlighter.is_rust());
        // .txt → .rs
        assert!(t.on_saved(PathBuf::from("x.rs"), b, 0, true));
        assert!(t.highlighter.is_rust());
        // .rs → 別の .rs：作り直さない（解析の結果を残す）
        assert!(!t.on_saved(PathBuf::from("y.RS"), b, 0, true));
        assert!(t.highlighter.is_rust());
        // 上書き保存：何もしない
        assert!(!t.on_saved(PathBuf::from("y.RS"), b, 0, false));
        assert!(t.highlighter.is_rust());
        // .rs → .txt
        assert!(t.on_saved(PathBuf::from("z.txt"), b, 0, true));
        assert!(!t.highlighter.is_rust());
        // 上書き保存ではパスが変わらないので、拡張子が .rs でも作り直さない
        assert!(!t.on_saved(PathBuf::from("w.rs"), b, 0, false));
        assert!(!t.highlighter.is_rust());
    }

    // ---- 単位 #11：復元したタブ（R-11、A-014・A-015、S-42） ----

    fn restored_buf(text: &str, bom: bool, new_eol: Eol) -> Buffer {
        Buffer::from_restored(text.to_owned(), bom, new_eol)
    }

    fn open_restored(
        t: &mut Tabs,
        path: Option<&str>,
        buf: Buffer,
        read_only: bool,
        missing: bool,
    ) -> TabId {
        let base = Some(Baseline { mtime: 7, size: 3 });
        t.open_restored(
            path.map(PathBuf::from),
            buf,
            read_only,
            base,
            missing,
            &FakePaths::new(),
        )
    }

    #[test]
    fn restored_tab_is_dirty_with_empty_undo_and_keeps_attributes() {
        let mut t = Tabs::with_startup(LF);
        let id = open_restored(
            &mut t,
            Some("dir/a.rs"),
            restored_buf("a\r\nb", true, Eol::CrLf),
            true,
            false,
        );
        let tab = t.get(id).unwrap();
        assert!(tab.is_dirty());
        assert!(tab.ever_edited);
        assert_eq!(tab.editor.undo_len(), 0);
        assert_eq!(tab.baseline, Some(Baseline { mtime: 7, size: 3 }));
        assert!(tab.editor.read_only);
        assert!(tab.editor.buffer.bom());
        assert_eq!(tab.editor.buffer.new_eol(), Eol::CrLf);
        assert_eq!(tab.path.as_deref(), Some(Path::new("dir/a.rs")));
        assert!(tab.highlighter.is_rust(), "ハイライトはパスから");
        assert!(!tab.missing && !tab.conflict);
        let d = tab.display();
        assert_eq!(d.name, "a.rs");
        assert!(d.is_dirty && !d.is_pristine);
        assert!(tab.needs_close_confirm());
        assert_eq!(t.active_id(), Some(id));
    }

    #[test]
    fn restored_tab_stays_dirty_and_undo_is_a_no_op() {
        let mut t = Tabs::with_startup(LF);
        let id = open_restored(
            &mut t,
            Some("a.txt"),
            restored_buf("abc", false, LF),
            false,
            false,
        );
        let tab = t.get_mut(id).unwrap();
        assert_eq!(tab.editor.undo_len(), 0);
        edit(tab, EditCmd::Insert("x".into()));
        assert!(tab.is_dirty());
        assert_eq!(tab.editor.undo_len(), 1);
    }

    #[test]
    fn restored_tab_with_same_path_open_has_no_path_and_restored_name() {
        let mut t = Tabs::with_startup(LF);
        let orig = open(&mut t, "dir/A.txt");
        // 大文字小文字違いも同じパス（FakePaths::same_path）
        let id = open_restored(
            &mut t,
            Some("dir/a.txt"),
            restored_buf("zz", false, LF),
            false,
            true,
        );
        let tab = t.get(id).unwrap();
        assert_eq!(tab.path, None);
        assert_eq!(tab.final_path, None);
        assert_eq!(tab.untitled_no, None);
        assert_eq!(tab.display().name, "a.txt（復元）");
        assert_eq!(tab.tooltip(), "a.txt（復元）（未保存）");
        assert!(!tab.missing, "パスを持たないので missing は付けない");
        assert!(tab.is_dirty());
        assert!(!t.get(orig).unwrap().is_dirty(), "元のタブは変わらない");
        // 別名保存でパスが付けば、表示名は新しいパスから
        let tab = t.get_mut(id).unwrap();
        let sid = tab.editor.undo.state_id();
        tab.on_saved(
            PathBuf::from("dir/b.txt"),
            Baseline { mtime: 1, size: 1 },
            sid,
            true,
        );
        assert_eq!(tab.display().name, "b.txt");
        assert_eq!(tab.display_override, None);
    }

    #[test]
    fn restored_new_file_takes_a_fresh_untitled_number() {
        let mut t = Tabs::with_startup(LF); // 無題-1
        let u2 = t.new_untitled(LF); // 無題-2
        t.close(u2);
        let id = open_restored(&mut t, None, restored_buf("n", false, LF), false, true);
        let tab = t.get(id).unwrap();
        assert_eq!(tab.untitled_no, Some(3), "番号は再利用しない");
        assert_eq!(tab.display().name, "無題-3");
        assert_eq!(tab.path, None);
        assert!(!tab.missing);
        assert!(tab.is_dirty());
        let id2 = open_restored(&mut t, None, restored_buf("m", false, LF), false, false);
        assert_eq!(t.get(id2).unwrap().untitled_no, Some(4));
    }

    #[test]
    fn restored_tab_missing_original_sets_missing_flag() {
        let mut t = Tabs::with_startup(LF);
        let gone = open_restored(
            &mut t,
            Some("dir/gone.txt"),
            restored_buf("g", false, LF),
            false,
            true,
        );
        let there = open_restored(
            &mut t,
            Some("dir/there.txt"),
            restored_buf("t", false, LF),
            false,
            false,
        );
        assert!(t.get(gone).unwrap().missing);
        assert!(t.get(gone).unwrap().display().missing);
        assert!(!t.get(there).unwrap().missing);
    }

    #[test]
    fn restored_tab_does_not_replace_the_startup_untitled() {
        let mut t = Tabs::with_startup(LF);
        let id = open_restored(
            &mut t,
            Some("a.txt"),
            restored_buf("a", false, LF),
            false,
            false,
        );
        assert_eq!(t.len(), 2);
        assert!(t.get(TabId(1)).unwrap().is_replaceable_startup());
        assert_eq!(t.active_id(), Some(id));
    }

    // ---- 仮想差分タブ（単位 #22） ----

    #[test]
    fn diff_tab_properties_non_collision_and_no_startup_replace() {
        let mut t = Tabs::with_startup(LF);
        let src = PathBuf::from(r"C:\repo\src\main.rs");
        let diff_id = t.open_or_update_diff(
            src.clone(),
            "src/main.rs".into(),
            DiffScope::Head,
            "@@ -1 +1 @@\n-old\n+new",
            vec![
                DiffLineKind::Hunk,
                DiffLineKind::Deleted,
                DiffLineKind::Added,
            ],
            vec![0],
            false,
        );

        // 起動時の空「無題-1」は置き換えない
        assert_eq!(t.len(), 2);
        assert!(t.get(TabId(1)).unwrap().is_replaceable_startup());
        assert_eq!(t.active_id(), Some(diff_id));

        let tab = t.get(diff_id).unwrap();
        assert!(tab.is_diff_view());
        assert_eq!(tab.diff_view.as_ref().unwrap().scope, DiffScope::Head);
        assert_eq!(tab.path, None);
        assert_eq!(tab.final_path, None);
        assert_eq!(tab.untitled_no, None);
        assert!(tab.editor.read_only);
        assert!(!tab.is_dirty());
        assert!(!tab.needs_close_confirm());
        assert!(!tab.is_replaceable_startup());
        assert!(!tab.highlighter.is_rust(), "差分タブは構文ハイライト無し");
        assert_eq!(tab.tooltip(), r"C:\repo\src\main.rs（差分）");

        let d = tab.display();
        assert_eq!(d.name, "main.rs（差分）");
        assert_eq!(d.title, "main.rs（差分） — Ultra Lightweight IDE");
        assert!(!d.is_dirty);
        assert!(!d.is_pristine);
        assert!(d.read_only);

        // 通常ファイルタブの find_by_path と衝突しない
        let paths = FakePaths::new();
        assert_eq!(t.find_by_path(&src, &paths), None);
        let file_id = open(&mut t, r"C:\repo\src\main.rs");
        assert_eq!(t.find_by_path(&src, &paths), Some(file_id));
        assert_eq!(t.find_diff_by_source(&src), Some(diff_id));
        assert_eq!(
            t.find_diff_by_source_and_scope(&src, DiffScope::Head),
            Some(diff_id)
        );
        assert_eq!(
            t.find_diff_by_source_and_scope(&src, DiffScope::Staged),
            None
        );
        // 大文字小文字・区切り文字・\\?\ 接頭辞を区別しない
        assert_eq!(
            t.find_diff_by_source(Path::new(r"c:\REPO\SRC\MAIN.RS")),
            Some(diff_id)
        );
        assert_eq!(
            t.find_diff_by_source(Path::new(r"\\?\c:/repo/src/main.rs")),
            Some(diff_id)
        );
        assert!(!t.get(file_id).unwrap().is_diff_view());
        assert_eq!(
            t.display_names(),
            vec!["無題-1", "main.rs（差分）", "main.rs"]
        );

        // source_path に file_name が無い場合は repo_rel を使う
        let fallback_id = t.open_or_update_diff(
            PathBuf::new(),
            "fallback.txt".into(),
            DiffScope::Head,
            "+x",
            vec![DiffLineKind::Added],
            vec![],
            false,
        );
        assert_eq!(
            t.get(fallback_id).unwrap().display().name,
            "fallback.txt（差分）"
        );
    }

    #[test]
    fn diff_tab_deduplicates_updates_and_closes() {
        let mut t = Tabs::empty();
        let f1 = open(&mut t, r"C:\repo\a.rs");
        let f2 = open(&mut t, r"C:\repo\b.rs");

        let d1 = t.open_or_update_diff(
            PathBuf::from(r"C:\repo\a.rs"),
            "a.rs".into(),
            DiffScope::Head,
            "@@ -1 +1 @@\n-a\n+b",
            vec![
                DiffLineKind::Hunk,
                DiffLineKind::Deleted,
                DiffLineKind::Added,
            ],
            vec![0],
            false,
        );
        let rev1 = t.get(d1).unwrap().editor.buffer.revision();
        t.get_mut(d1).unwrap().view = TabView {
            top_line: 2,
            scroll_x: 40.0,
        };
        t.activate(f1);
        assert_eq!(t.active_id(), Some(f1));

        // 同一ソース（大文字小文字違い）・同一スコープで再実行しても重複せず更新＋アクティブ化される
        let d1_again = t.open_or_update_diff(
            PathBuf::from(r"c:\REPO\A.RS"),
            "a.rs".into(),
            DiffScope::Head,
            "@@ -1 +1 @@\n-a\n+c\n... (打ち切り)",
            vec![
                DiffLineKind::Hunk,
                DiffLineKind::Deleted,
                DiffLineKind::Added,
                DiffLineKind::Header,
            ],
            vec![0],
            true,
        );
        assert_eq!(d1_again, d1);
        assert_eq!(t.len(), 3);
        assert_eq!(t.active_id(), Some(d1));
        let tab = t.get(d1).unwrap();
        assert_eq!(
            tab.editor.buffer.text_range(0..tab.editor.buffer.len()),
            "@@ -1 +1 @@\n-a\n+c\n... (打ち切り)"
        );
        assert!(
            tab.editor.buffer.revision() > rev1,
            "更新時に buffer.revision を進める"
        );
        assert_eq!(tab.view, TabView::default());
        assert!(tab.editor.read_only);
        assert!(!tab.is_dirty());
        assert!(!tab.needs_close_confirm());
        assert!(tab.diff_view.as_ref().unwrap().truncated);
        assert_eq!(tab.diff_view.as_ref().unwrap().line_kinds.len(), 4);

        // もう 1 ファイルの差分タブを開く
        let d2 = t.open_or_update_diff(
            PathBuf::from(r"C:\repo\b.rs"),
            "b.rs".into(),
            DiffScope::Head,
            "+line",
            vec![DiffLineKind::Added],
            vec![],
            false,
        );
        assert_ne!(d2, d1);
        assert_eq!(t.len(), 4);

        // close_diff_for_source は該当差分タブのみ閉じる（元ファイルは残る）
        assert!(
            t.close_diff_for_source(Path::new(r"C:\repo\missing.rs"))
                .is_empty()
        );
        assert_eq!(
            t.close_diff_for_source(Path::new(r"C:\repo\a.rs")),
            vec![d1]
        );
        assert!(t.get(d1).is_none());
        assert!(t.get(f1).is_some());
        assert!(t.get(d2).is_some());
        assert_eq!(t.len(), 3);

        // 再度 d1 を開いて close_all_diffs で全差分タブのみ閉じる
        let d3 = t.open_or_update_diff(
            PathBuf::from(r"C:\repo\a.rs"),
            "a.rs".into(),
            DiffScope::Head,
            "+new",
            vec![DiffLineKind::Added],
            vec![],
            false,
        );
        let closed = t.close_all_diffs();
        assert_eq!(closed.len(), 2);
        assert!(closed.contains(&d2));
        assert!(closed.contains(&d3));
        assert_eq!(t.len(), 2);
        assert!(t.get(f1).is_some());
        assert!(t.get(f2).is_some());
        assert!(t.iter().all(|tab| !tab.is_diff_view()));
        assert!(t.active_id().is_some());
        assert!(t.close_all_diffs().is_empty());
    }

    #[test]
    fn br11_br12_diff_scope_coexistence_update_and_close() {
        let mut t = Tabs::empty();
        let file_a = open(&mut t, r"C:\repo\a.rs");
        let file_b = open(&mut t, r"C:\repo\b.rs");

        // BR11: 同一ファイルで Staged と Unstaged を開くと別タブとして 2 つ併存
        let a_staged = t.open_or_update_diff(
            PathBuf::from(r"C:\repo\a.rs"),
            "a.rs".into(),
            DiffScope::Staged,
            "+staged",
            vec![DiffLineKind::Added],
            vec![],
            false,
        );
        let a_unstaged = t.open_or_update_diff(
            PathBuf::from(r"C:\repo\a.rs"),
            "a.rs".into(),
            DiffScope::Unstaged,
            "+unstaged",
            vec![DiffLineKind::Added],
            vec![],
            false,
        );
        let a_head = t.open_or_update_diff(
            PathBuf::from(r"C:\repo\a.rs"),
            "a.rs".into(),
            DiffScope::Head,
            "+head",
            vec![DiffLineKind::Added],
            vec![],
            false,
        );
        assert_ne!(a_staged, a_unstaged);
        assert_ne!(a_staged, a_head);
        assert_ne!(a_unstaged, a_head);
        assert_eq!(
            t.get(a_staged).unwrap().display().name,
            "a.rs（ステージ差分）"
        );
        assert_eq!(
            t.get(a_staged).unwrap().tooltip(),
            r"C:\repo\a.rs（ステージ差分）"
        );
        assert_eq!(
            t.get(a_unstaged).unwrap().display().name,
            "a.rs（作業差分）"
        );
        assert_eq!(
            t.get(a_unstaged).unwrap().tooltip(),
            r"C:\repo\a.rs（作業差分）"
        );
        assert_eq!(t.get(a_head).unwrap().display().name, "a.rs（差分）");

        // 同一 (source_path, scope) の再実行は既存タブを更新再利用する
        let a_staged_again = t.open_or_update_diff(
            PathBuf::from(r"c:\REPO\A.RS"),
            "a.rs".into(),
            DiffScope::Staged,
            "+staged_v2",
            vec![DiffLineKind::Added],
            vec![],
            false,
        );
        assert_eq!(a_staged_again, a_staged);
        assert_eq!(t.active_id(), Some(a_staged));
        let tab = t.get(a_staged).unwrap();
        assert_eq!(
            tab.editor.buffer.text_range(0..tab.editor.buffer.len()),
            "+staged_v2"
        );
        assert_eq!(t.len(), 5);

        // 別ファイルの差分タブ（複数スコープ）も開く
        let b_staged = t.open_or_update_diff(
            PathBuf::from(r"C:\repo\b.rs"),
            "b.rs".into(),
            DiffScope::Staged,
            "+b_s",
            vec![DiffLineKind::Added],
            vec![],
            false,
        );
        let b_unstaged = t.open_or_update_diff(
            PathBuf::from(r"C:\repo\b.rs"),
            "b.rs".into(),
            DiffScope::Unstaged,
            "+b_u",
            vec![DiffLineKind::Added],
            vec![],
            false,
        );
        assert_eq!(t.len(), 7);

        // BR12: close_diff_for_source は対象ファイルの全 DiffScope タブを閉じ、他ファイルの差分タブは残す
        let closed_a = t.close_diff_for_source(Path::new(r"c:/repo/a.rs"));
        assert_eq!(closed_a.len(), 3);
        assert!(closed_a.contains(&a_staged));
        assert!(closed_a.contains(&a_unstaged));
        assert!(closed_a.contains(&a_head));
        assert!(t.get(file_a).is_some());
        assert!(t.get(file_b).is_some());
        assert!(t.get(b_staged).is_some());
        assert!(t.get(b_unstaged).is_some());
        assert_eq!(t.len(), 4);

        // BR12: close_all_diffs は残りの全 DiffScope タブをすべて閉じる
        let closed_rest = t.close_all_diffs();
        assert_eq!(closed_rest.len(), 2);
        assert!(closed_rest.contains(&b_staged));
        assert!(closed_rest.contains(&b_unstaged));
        assert_eq!(t.len(), 2);
        assert!(t.iter().all(|tab| !tab.is_diff_view()));
    }

    #[test]
    fn tb01_to_tb06_history_blame_commit_tabs_and_line_oids() {
        let mut t = Tabs::empty();
        let file_a = open(&mut t, r"C:\repo\src\main.rs");
        let oid1 = CommitOid::parse("0123456789abcdef0123456789abcdef01234567").unwrap();
        let oid2 = CommitOid::parse("fedcba9876543210fedcba9876543210fedcba98").unwrap();

        // TB01: History タブの表示名・ツールチップ・line_oids・uses_diff_colors
        let hist_id = t.open_or_update_git_view(
            PathBuf::from(r"C:\repo\src\main.rs"),
            "src/main.rs".into(),
            DiffScope::History,
            "# header\n# info\n\n01234567  2026-12-18  Alice  init",
            vec![],
            vec![],
            vec![CommitOid::EMPTY, CommitOid::EMPTY, CommitOid::EMPTY, oid1],
            false,
        );
        let hist = t.get(hist_id).unwrap();
        assert_eq!(hist.display().name, "main.rs（履歴）");
        assert_eq!(hist.tooltip(), r"C:\repo\src\main.rs（履歴）");
        assert!(hist.display().read_only);
        assert!(!hist.is_dirty());
        let hd = hist.diff_view.as_ref().unwrap();
        assert_eq!(hd.scope, DiffScope::History);
        assert!(!hd.scope.uses_diff_colors());
        assert!(hd.scope.supports_commit_drilldown());
        assert_eq!(hd.line_oids.len(), 4);
        assert_eq!(hd.line_oids[3], oid1);

        // TB02: Blame タブは同一ファイルの History と別タブで併存する
        let blame_id = t.open_or_update_git_view(
            PathBuf::from(r"C:\repo\src\main.rs"),
            "src/main.rs".into(),
            DiffScope::Blame,
            "01234567 2026-12-18 Alice        | fn main() {}\n00000000 (未コミット)            | // wip",
            vec![],
            vec![],
            vec![oid1, CommitOid::EMPTY],
            false,
        );
        assert_ne!(blame_id, hist_id);
        let blame = t.get(blame_id).unwrap();
        assert_eq!(blame.display().name, "main.rs（Blame）");
        assert_eq!(blame.tooltip(), r"C:\repo\src\main.rs（Blame）");
        let bd = blame.diff_view.as_ref().unwrap();
        assert!(!bd.scope.uses_diff_colors());
        assert!(bd.scope.supports_commit_drilldown());
        assert_eq!(bd.line_oids, vec![oid1, CommitOid::EMPTY]);

        // TB03: Commit(oid) タブの表示名・ツールチップ・色付けフラグ・異なる OID で併存
        let c1_id = t.open_or_update_diff(
            PathBuf::from(r"C:\repo\src\main.rs"),
            "src/main.rs".into(),
            DiffScope::Commit(oid1),
            "+fn main() {}",
            vec![DiffLineKind::Added],
            vec![],
            false,
        );
        let c2_id = t.open_or_update_diff(
            PathBuf::from(r"C:\repo\src\main.rs"),
            "src/main.rs".into(),
            DiffScope::Commit(oid2),
            "-fn main() {}",
            vec![DiffLineKind::Deleted],
            vec![],
            false,
        );
        assert_ne!(c1_id, c2_id);
        assert_ne!(c1_id, hist_id);
        assert_ne!(c1_id, blame_id);
        let c1 = t.get(c1_id).unwrap();
        assert_eq!(c1.display().name, "main.rs（01234567）");
        assert_eq!(c1.tooltip(), r"C:\repo\src\main.rs（01234567）");
        assert!(c1.diff_view.as_ref().unwrap().scope.uses_diff_colors());
        assert!(c1.diff_view.as_ref().unwrap().line_oids.is_empty());
        assert_eq!(t.get(c2_id).unwrap().display().name, "main.rs（fedcba98）");

        // TB04: 同一 (source_path, History) の再実行は既存タブを更新再利用し line_oids も更新される
        let hist_again = t.open_or_update_git_view(
            PathBuf::from(r"c:/REPO/SRC/MAIN.RS"),
            "src/main.rs".into(),
            DiffScope::History,
            "# updated\n# info\n\nfedcba98  2026-12-19  Bob  fix",
            vec![],
            vec![],
            vec![CommitOid::EMPTY, CommitOid::EMPTY, CommitOid::EMPTY, oid2],
            true,
        );
        assert_eq!(hist_again, hist_id);
        assert_eq!(t.active_id(), Some(hist_id));
        let hd2 = t.get(hist_id).unwrap().diff_view.as_ref().unwrap();
        assert_eq!(hd2.line_oids[3], oid2);
        assert!(hd2.truncated);

        // TB05: close_diff_for_source は History / Blame / Commit を含め対象ファイルの仮想タブをすべて閉じる
        let other_hist = t.open_or_update_git_view(
            PathBuf::from(r"C:\repo\src\lib.rs"),
            "src/lib.rs".into(),
            DiffScope::History,
            "# other",
            vec![],
            vec![],
            vec![CommitOid::EMPTY],
            false,
        );
        let closed_main = t.close_diff_for_source(Path::new(r"C:\repo\src\main.rs"));
        assert_eq!(closed_main.len(), 4);
        assert!(closed_main.contains(&hist_id));
        assert!(closed_main.contains(&blame_id));
        assert!(closed_main.contains(&c1_id));
        assert!(closed_main.contains(&c2_id));
        assert!(t.get(file_a).is_some());
        assert!(t.get(other_hist).is_some());

        // TB06: close_all_diffs は残りの History / Blame / Commit タブもすべて閉じる
        let other_blame = t.open_or_update_git_view(
            PathBuf::from(r"C:\repo\src\lib.rs"),
            "src/lib.rs".into(),
            DiffScope::Blame,
            "00000000 (未コミット)            | pub fn f() {}",
            vec![],
            vec![],
            vec![CommitOid::EMPTY],
            false,
        );
        let other_commit = t.open_or_update_diff(
            PathBuf::from(r"C:\repo\src\lib.rs"),
            "src/lib.rs".into(),
            DiffScope::Commit(oid1),
            "+pub fn f() {}",
            vec![DiffLineKind::Added],
            vec![],
            false,
        );
        let closed_all = t.close_all_diffs();
        assert_eq!(closed_all.len(), 3);
        assert!(closed_all.contains(&other_hist));
        assert!(closed_all.contains(&other_blame));
        assert!(closed_all.contains(&other_commit));
        assert_eq!(t.len(), 1);
        assert!(t.get(file_a).is_some());
        assert!(t.iter().all(|tab| !tab.is_diff_view()));
    }
}
