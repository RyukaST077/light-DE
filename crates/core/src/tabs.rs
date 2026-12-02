//! M-010 tabs（単位 #3：data-model §4、単位 #4：タブ管理 data-model §1〜§3）。1 つの文書（`Tab`）、
//! 無題の番号（`UntitledCounter`）、表示用の導出値（`TabDisplay`）、複数タブの一覧（`Tabs`）を持つ。
//!
//! 「未保存」は `editor.undo.state_id() != saved_state`（A-010、research R-10）。`Buffer::revision` は
//! Undo でも増えるため使わない。

use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};

use ulide_platform::fs::{Baseline, Paths};

use crate::buffer::{Buffer, Eol};
use crate::editor::EditorState;
use crate::fileio::Loaded;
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
            editor,
            baseline: None,
            saved_state,
            highlighter: Highlighter::Plain,
            missing: false,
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
            editor,
            baseline: Some(l.baseline),
            saved_state,
            highlighter,
            missing: false,
        }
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
            self.editor.read_only = false;
        }
        self.baseline = Some(baseline);
        self.saved_state = state_id;
        self.missing = false;
        hl_changed
    }

    /// 未保存か（A-010）。
    pub fn is_dirty(&self) -> bool {
        self.editor.undo.state_id() != self.saved_state
    }

    pub fn id(&self) -> TabId {
        self.id
    }

    /// 閉じる前に確認が要るか：未保存、または「ディスク上に無し」（M-22。単位 #10 で `Conflict` を足す）。
    pub fn needs_close_confirm(&self) -> bool {
        self.is_dirty() || self.missing
    }

    /// 起動時の未編集の「無題-1」か（S-04：開く操作で置き換えてよい）。
    pub fn is_replaceable_startup(&self) -> bool {
        self.untitled_no == Some(1)
            && !self.ever_edited
            && self.path.is_none()
            && self.editor.buffer.is_empty()
    }

    /// ツールチップ：フルパス、新規は「無題-n（未保存）」（FR-020）。
    pub fn tooltip(&self) -> String {
        match (&self.path, self.untitled_no) {
            (Some(p), _) => p.to_string_lossy().into_owned(),
            (None, Some(n)) => format!("無題-{n}（未保存）"),
            (None, None) => String::from("無題（未保存）"),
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
            (None, None) => String::from("無題"),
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
            is_pristine: self.path.is_none() && !is_dirty && buf.is_empty(),
            read_only: self.editor.read_only,
            encoding_label: if buf.bom() { "UTF-8 (BOM)" } else { "UTF-8" },
            eol_label,
            name,
            is_dirty,
            title,
            missing: self.missing,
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
}
