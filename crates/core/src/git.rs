//! Git 状態表示・差分ビュー・コンフリクト補助（単位 #21・#22、GT-01）の純ロジック層。
//!
//! OS・GUI に依存せず、`git rev-parse` / `git status --porcelain=v2 -z` /
//! `git diff --unified=0` / `git diff --unified=3` の出力解析、ファイル・フォルダへの状態集約、
//! ガター差分のハンク移動・編集追従、マージコンフリクト検出・移動・簡易解決、
//! `.git` 監視パス判定、ステータスバー整形を行う。

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::path::{Component, Path, PathBuf};

use crate::buffer::Buffer;
use crate::search::fold;
use crate::workspace::escape_display;

/// リポジトリで進行中の操作状態（`git_dir` 内の状態ファイルから判定）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RepoOperation {
    #[default]
    None,
    Merge,
    Rebase,
    CherryPick,
    Revert,
}

impl RepoOperation {
    /// ステータスバーに表示する日本語ラベル。
    pub fn label(self) -> &'static str {
        match self {
            RepoOperation::None => "",
            RepoOperation::Merge => "マージ中",
            RepoOperation::Rebase => "リベース中",
            RepoOperation::CherryPick => "チェリーピック中",
            RepoOperation::Revert => "リバート中",
        }
    }

    /// テスト用プローブ（`GitProbe`）へ出力する識別名。
    pub fn probe_name(self) -> &'static str {
        match self {
            RepoOperation::None => "none",
            RepoOperation::Merge => "merge",
            RepoOperation::Rebase => "rebase",
            RepoOperation::CherryPick => "cherry_pick",
            RepoOperation::Revert => "revert",
        }
    }
}

/// ブランチ・上流・進行中操作の要約。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BranchInfo {
    pub name: String,
    pub detached: bool,
    pub initial: bool,
    pub ahead: u32,
    pub behind: u32,
    pub operation: RepoOperation,
}

/// ファイル単位の代表状態（値が高いほど優先度が高い：`C > M > A > R > U > Ignored`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum FileStatus {
    Ignored,
    Untracked,
    Renamed,
    Added,
    Modified,
    Conflict,
}

impl FileStatus {
    /// ファイルツリー右端に表示する 1 文字バッジ（無視は非表示）。
    pub fn badge(self) -> Option<&'static str> {
        match self {
            FileStatus::Conflict => Some("C"),
            FileStatus::Modified => Some("M"),
            FileStatus::Added => Some("A"),
            FileStatus::Renamed => Some("R"),
            FileStatus::Untracked => Some("U"),
            FileStatus::Ignored => None,
        }
    }
}

/// フォルダ単位の集約・伝播状態（値が高いほど優先度が高い：`Conflict > Changed > Untracked > Ignored`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum DirStatus {
    Ignored,
    Untracked,
    Changed,
    Conflict,
}

impl DirStatus {
    /// ファイルツリーのフォルダ行右端に表示するバッジ（無視は非表示）。
    pub fn badge(self) -> Option<&'static str> {
        match self {
            DirStatus::Conflict => Some("C"),
            DirStatus::Changed => Some("●"),
            DirStatus::Untracked => Some("U"),
            DirStatus::Ignored => None,
        }
    }
}

/// 検証済みコミット ID（41 バイト・`Copy`・ヒープ確保 0：単位 #24）。
///
/// `len == 0` は空／未コミット（[`CommitOid::EMPTY`]）、`7..=40` は有効な ASCII 16 進文字列。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CommitOid {
    bytes: [u8; 40],
    len: u8,
}

impl Default for CommitOid {
    fn default() -> Self {
        Self::EMPTY
    }
}

impl CommitOid {
    /// 空／未コミットを表す定数（`len == 0`）。
    pub const EMPTY: Self = Self {
        bytes: [0; 40],
        len: 0,
    };

    /// `7..=40` バイトの ASCII 16 進文字列（全 `'0'` は不可）を検証して [`CommitOid`] を生成する。
    pub fn parse(s: &str) -> Option<Self> {
        let raw = s.as_bytes();
        if !(7..=40).contains(&raw.len()) {
            return None;
        }
        if !raw.iter().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        if raw.iter().all(|&b| b == b'0') {
            return None;
        }
        let mut bytes = [0u8; 40];
        bytes[..raw.len()].copy_from_slice(raw);
        Some(Self {
            bytes,
            len: raw.len() as u8,
        })
    }

    /// 空／未コミットか。
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// 完全な OID 文字列（空の場合は `""`）。
    pub fn as_str(&self) -> &str {
        let n = (self.len as usize).min(40);
        std::str::from_utf8(&self.bytes[..n]).unwrap_or("")
    }

    /// 表示用の短縮 OID（先頭最大 8 バイト）。
    pub fn short(&self) -> &str {
        let s = self.as_str();
        &s[..s.len().min(8)]
    }
}

/// 仮想差分・履歴・Blame タブの種別（単位 #23・#24）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum DiffScope {
    #[default]
    Head,
    Staged,
    Unstaged,
    History,
    Blame,
    Commit(CommitOid),
}

impl DiffScope {
    /// 仮想タブの表示名・ツールチップ末尾に付ける固定接尾辞。
    ///
    /// `Commit(oid)` の短縮 OID を含む動的接尾辞が必要な場合は [`Self::format_tab_suffix`] を使う。
    pub fn tab_suffix(self) -> &'static str {
        match self {
            DiffScope::Head => "（差分）",
            DiffScope::Staged => "（ステージ差分）",
            DiffScope::Unstaged => "（作業差分）",
            DiffScope::History => "（履歴）",
            DiffScope::Blame => "（Blame）",
            DiffScope::Commit(_) => "（差分）",
        }
    }

    /// 仮想タブの表示名・ツールチップ末尾に付ける接尾辞（`Commit(oid)` は `（{oid.short()}）`）。
    pub fn format_tab_suffix(self) -> Cow<'static, str> {
        match self {
            DiffScope::Commit(oid) if !oid.is_empty() => Cow::Owned(format!("（{}）", oid.short())),
            _ => Cow::Borrowed(self.tab_suffix()),
        }
    }

    /// ユニファイド差分の行色付け（追加・削除・ハンク・ヘッダ）を適用するか。
    pub const fn uses_diff_colors(self) -> bool {
        matches!(
            self,
            DiffScope::Head | DiffScope::Staged | DiffScope::Unstaged | DiffScope::Commit(_)
        )
    }

    /// Enter / ダブルクリックによるコミット差分ドリルダウンに対応するか。
    pub const fn supports_commit_drilldown(self) -> bool {
        matches!(self, DiffScope::History | DiffScope::Blame)
    }

    /// テスト用プローブ（`GitProbe::active_git_view`）へ出力する識別名。
    pub const fn probe_view_name(self) -> &'static str {
        match self {
            DiffScope::Head | DiffScope::Staged | DiffScope::Unstaged => "diff",
            DiffScope::History => "history",
            DiffScope::Blame => "blame",
            DiffScope::Commit(_) => "commit_diff",
        }
    }
}

/// ソース管理パネルの変更一覧セクション（単位 #23）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ChangeSection {
    Conflict,
    Staged,
    Unstaged,
}

/// ソース管理パネルの各変更項目の種別（単位 #23）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChangeKind {
    Modified,
    Added,
    Deleted,
    Renamed,
    Untracked,
    Conflict,
}

impl ChangeKind {
    /// ソース管理パネル行の 1 文字バッジ。
    pub fn badge(self) -> &'static str {
        match self {
            ChangeKind::Modified => "M",
            ChangeKind::Added => "A",
            ChangeKind::Deleted => "D",
            ChangeKind::Renamed => "R",
            ChangeKind::Untracked => "U",
            ChangeKind::Conflict => "C",
        }
    }
}

/// ソース管理パネルに表示する 1 件の変更項目（単位 #23）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangeEntry {
    pub section: ChangeSection,
    pub kind: ChangeKind,
    /// リポジトリルートからの相対パス（`/` 区切り、元の大文字小文字を保持、`GitOp` へ渡す値）。
    pub repo_rel: String,
    /// ワークスペースルートからの相対パス（`/` 区切り、元の大小文字を保持、表示用）。
    pub ws_rel: String,
    /// 未追跡ディレクトリ（`? dir/`）の場合 `true`。
    pub is_dir: bool,
    /// HEAD に存在する追跡済みファイルで変更破棄（`checkout HEAD --`）可能か。
    pub tracked_in_head: bool,
}

/// ワークスペース基準に正規化されたリポジトリ状態のスナップショット。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RepoStatus {
    pub repo_root: PathBuf,
    pub git_dir: PathBuf,
    /// `/` 区切り、`""` または末尾 `/`（大文字小文字は元のまま保持）。
    pub ws_prefix: String,
    pub branch: BranchInfo,
    pub dirty_count: usize,
    /// 正規化済み（`/` 区切り・`search::fold` 済み）ワークスペース相対パス → ファイル状態。
    pub files: HashMap<String, FileStatus>,
    /// 正規化済みフォルダ相対パス（`""` はワークスペースルート）→ フォルダ状態。
    pub dirs: HashMap<String, DirStatus>,
    /// 正規化済み未追跡ディレクトリ接頭辞（ルート全体なら `""`、それ以外は末尾 `/`）。
    pub untracked_dirs: Vec<String>,
    /// 正規化済み無視ディレクトリ接頭辞（ルート全体なら `""`、それ以外は末尾 `/`）。
    pub ignored_dirs: Vec<String>,
    /// ソース管理パネル用のワークスペース範囲内変更一覧（`section` 昇順 → `ws_rel` 畳み込み昇順）。
    pub changes: Vec<ChangeEntry>,
    pub truncated: bool,
}

impl RepoStatus {
    /// 比較用キーへ正規化する（`\` → `/`、先頭・末尾の `/` 除去、`search::fold` で畳み込み）。
    pub fn normalize_rel(rel: &str) -> String {
        let trimmed = rel.trim_matches(['/', '\\']);
        let mut out = String::with_capacity(trimmed.len());
        for c in trimmed.chars() {
            out.push(if c == '\\' { '/' } else { fold(c) });
        }
        out
    }

    /// ワークスペース相対パスのファイル状態を返す（`files` → `untracked_dirs` → `ignored_dirs`）。
    pub fn file_status(&self, ws_rel: &str) -> Option<FileStatus> {
        let norm = Self::normalize_rel(ws_rel);
        if norm.is_empty() {
            return None;
        }
        if let Some(&st) = self.files.get(&norm) {
            return Some(st);
        }
        if self.untracked_dirs.iter().any(|p| norm.starts_with(p)) {
            return Some(FileStatus::Untracked);
        }
        if self.ignored_dirs.iter().any(|p| norm.starts_with(p)) {
            return Some(FileStatus::Ignored);
        }
        None
    }

    /// ワークスペース相対パスのフォルダ状態を返す（`dirs` → `untracked_dirs` → `ignored_dirs`）。
    pub fn dir_status(&self, ws_rel: &str) -> Option<DirStatus> {
        let norm = Self::normalize_rel(ws_rel);
        if let Some(&st) = self.dirs.get(&norm) {
            return Some(st);
        }
        if self
            .untracked_dirs
            .iter()
            .any(|p| dir_matches_prefix(&norm, p))
        {
            return Some(DirStatus::Untracked);
        }
        if self
            .ignored_dirs
            .iter()
            .any(|p| dir_matches_prefix(&norm, p))
        {
            return Some(DirStatus::Ignored);
        }
        None
    }

    /// ガター差分取得（`git diff HEAD`）が必要かどうか。
    pub fn needs_diff(&self, ws_rel: &str) -> bool {
        !self.branch.initial
            && matches!(
                self.file_status(ws_rel),
                Some(
                    FileStatus::Modified
                        | FileStatus::Added
                        | FileStatus::Renamed
                        | FileStatus::Conflict
                )
            )
    }

    /// 競合または進行中操作があるかどうか（ステータスバー強調表示用）。
    pub fn has_conflict(&self) -> bool {
        self.branch.operation != RepoOperation::None
            || self.dirs.get("").copied() == Some(DirStatus::Conflict)
            || self.files.values().any(|&s| s == FileStatus::Conflict)
    }

    /// ツリー上で装飾される項目数（無視を除くファイル数 + 未追跡ディレクトリ数、プローブ用）。
    pub fn tree_marked_count(&self) -> usize {
        self.files
            .values()
            .filter(|&&s| s != FileStatus::Ignored)
            .count()
            + self.untracked_dirs.len()
    }

    /// ワークスペース相対パスへ `ws_prefix` を前置し、元の大小文字を保ったリポジトリ相対パスを返す。
    pub fn repo_rel_for_ws_rel(&self, ws_rel: &str) -> String {
        let rel = ws_rel.trim_start_matches(['/', '\\']);
        let mut out = String::with_capacity(self.ws_prefix.len() + rel.len() + 1);
        if !self.ws_prefix.is_empty() {
            out.extend(
                self.ws_prefix
                    .trim_start_matches(['/', '\\'])
                    .chars()
                    .map(slashed),
            );
            if !out.is_empty() && !out.ends_with('/') {
                out.push('/');
            }
        }
        out.extend(rel.chars().map(slashed));
        out
    }

    /// ステージ済み変更エントリ数。
    pub fn staged_count(&self) -> usize {
        self.changes
            .iter()
            .filter(|c| c.section == ChangeSection::Staged)
            .count()
    }

    /// 未ステージ変更エントリ数。
    pub fn unstaged_count(&self) -> usize {
        self.changes
            .iter()
            .filter(|c| c.section == ChangeSection::Unstaged)
            .count()
    }

    /// 競合エントリ数。
    pub fn conflict_count(&self) -> usize {
        self.changes
            .iter()
            .filter(|c| c.section == ChangeSection::Conflict)
            .count()
    }

    /// ステージ済み変更が 1 件以上あるか。
    pub fn has_staged(&self) -> bool {
        self.changes
            .iter()
            .any(|c| c.section == ChangeSection::Staged)
    }

    /// 競合エントリが 1 件以上あるか。
    pub fn has_conflicts_entries(&self) -> bool {
        self.changes
            .iter()
            .any(|c| c.section == ChangeSection::Conflict)
    }

    /// 指定のワークスペース相対パスにステージ済み変更があるか。
    pub fn is_staged_ws_rel(&self, ws_rel: &str) -> bool {
        let norm = Self::normalize_rel(ws_rel);
        !norm.is_empty()
            && self.changes.iter().any(|c| {
                c.section == ChangeSection::Staged && Self::normalize_rel(&c.ws_rel) == norm
            })
    }

    /// 指定のワークスペース相対パスに未ステージ変更があるか。
    pub fn is_unstaged_ws_rel(&self, ws_rel: &str) -> bool {
        let norm = Self::normalize_rel(ws_rel);
        !norm.is_empty()
            && self.changes.iter().any(|c| {
                c.section == ChangeSection::Unstaged && Self::normalize_rel(&c.ws_rel) == norm
            })
    }

    /// 指定のワークスペース相対パスが `checkout HEAD --` で変更破棄可能か（競合なし・HEAD 追跡済み）。
    pub fn can_discard_ws_rel(&self, ws_rel: &str) -> bool {
        let norm = Self::normalize_rel(ws_rel);
        if norm.is_empty() {
            return false;
        }
        let mut tracked = false;
        for c in &self.changes {
            if Self::normalize_rel(&c.ws_rel) == norm {
                if c.section == ChangeSection::Conflict {
                    return false;
                }
                if c.tracked_in_head {
                    tracked = true;
                }
            }
        }
        tracked
    }

    /// 指定のワークスペース相対パスが `checkout --` で作業ツリー変更のみ破棄可能か
    /// （競合なし・未ステージ変更あり・未追跡でない）。
    ///
    /// VS Code のソース管理パネル「変更」セクションの破棄と同じく、インデックス（ステージ済み）
    /// を基準に作業ツリーだけ戻すため、`MM` や `AM`（初期コミット前を含む）でも破棄可能となる。
    pub fn can_discard_worktree_ws_rel(&self, ws_rel: &str) -> bool {
        let norm = Self::normalize_rel(ws_rel);
        if norm.is_empty() {
            return false;
        }
        let mut unstaged_tracked = false;
        for c in &self.changes {
            if Self::normalize_rel(&c.ws_rel) == norm {
                if c.section == ChangeSection::Conflict {
                    return false;
                }
                if c.section == ChangeSection::Unstaged && c.kind != ChangeKind::Untracked {
                    unstaged_tracked = true;
                }
            }
        }
        unstaged_tracked
    }
}

fn slashed(c: char) -> char {
    if c == '\\' { '/' } else { c }
}

/// ガター行差分の種別。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HunkKind {
    Added,
    Modified,
    Deleted,
}

/// ガター行差分の 1 ハンク（0 始まり行番号）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DiffHunk {
    pub kind: HunkKind,
    /// 0 始まり開始行。`Deleted` は削除境界（0＝先頭行の上端、`k > 0`＝`(k - 1)` 行目の下端）。
    pub start: usize,
    /// 行数（`Added` / `Modified` は ≥ 1、`Deleted` は 0）。
    pub count: usize,
}

impl DiffHunk {
    /// このハンクへ移動する際の 0 始まりカーソル行。
    pub fn jump_line(&self) -> usize {
        match self.kind {
            HunkKind::Deleted => self.start.saturating_sub(1),
            HunkKind::Added | HunkKind::Modified => self.start,
        }
    }
}

/// `git rev-parse --show-toplevel --git-dir --show-prefix` の標準出力を解析する。
///
/// 戻り値は `(repo_root, git_dir, ws_prefix)`。`git_dir` が相対パスなら `cwd` 基準で解決し、
/// `ws_prefix` は `/` 区切りで空または末尾 `/` に正規化する（元の大小文字は保持）。
pub fn parse_rev_parse(bytes: &[u8], cwd: &Path) -> Option<(PathBuf, PathBuf, String)> {
    let text = String::from_utf8_lossy(bytes);
    let mut lines = text.lines();
    let toplevel = lines.next()?;
    let git_dir_str = lines.next()?;
    if toplevel.is_empty() || git_dir_str.is_empty() {
        return None;
    }
    let prefix_raw = lines.next().unwrap_or("");
    let repo_root = normalize_path(Path::new(toplevel));
    let git_dir_raw = Path::new(git_dir_str);
    let git_dir = if git_dir_raw.is_absolute() {
        normalize_path(git_dir_raw)
    } else {
        normalize_path(&cwd.join(git_dir_raw))
    };
    let ws_prefix = normalize_ws_prefix(prefix_raw);
    Some((repo_root, git_dir, ws_prefix))
}

/// `git status --porcelain=v2 --branch --ignored=matching -unormal -z` の標準出力を解析する。
pub fn parse_status(
    bytes: &[u8],
    repo_root: PathBuf,
    git_dir: PathBuf,
    ws_prefix: &str,
    operation: RepoOperation,
    truncated: bool,
) -> RepoStatus {
    let ws_prefix_clean = normalize_ws_prefix(ws_prefix);
    let ws_prefix_folded = if ws_prefix_clean.is_empty() {
        String::new()
    } else {
        format!("{}/", RepoStatus::normalize_rel(&ws_prefix_clean))
    };

    let mut branch = BranchInfo {
        operation,
        ..BranchInfo::default()
    };
    let mut short_oid = String::new();
    let mut dirty_count = 0usize;
    let mut seen_dirty: HashSet<String> = HashSet::new();
    let mut files: HashMap<String, FileStatus> = HashMap::new();
    let mut dirs: HashMap<String, DirStatus> = HashMap::new();
    let mut untracked_dirs: Vec<String> = Vec::new();
    let mut ignored_dirs: Vec<String> = Vec::new();
    let mut changes: Vec<ChangeEntry> = Vec::new();

    // 出力上限で途中切断された末尾の非 NUL 終端断片は不完全パスを防ぐため捨てる。
    let effective = if truncated && !bytes.ends_with(&[0]) {
        match bytes.iter().rposition(|&b| b == 0) {
            Some(pos) => &bytes[..=pos],
            None => &[],
        }
    } else {
        bytes
    };

    let mut iter = effective.split(|&b| b == 0);
    while let Some(rec) = iter.next() {
        if rec.is_empty() {
            continue;
        }
        let line = String::from_utf8_lossy(rec);
        if let Some(rest) = line.strip_prefix("# ") {
            parse_branch_header(rest, &mut branch, &mut short_oid);
            continue;
        }
        let tag = line.as_bytes()[0];
        if matches!(tag, b'1' | b'2' | b'u') && line.as_bytes().get(1) == Some(&b' ') {
            if tag == b'2' {
                // type 2（rename/copy）は直後に NUL 終端の <origPath> が続くため必ず消費する。
                let _orig = iter.next();
            }
            let fields = match tag {
                b'1' => 8,
                b'2' => 9,
                _ => 10,
            };
            let Some((xy, raw_path)) = split_porcelain_fields(&line, fields) else {
                continue;
            };
            let xy_b = xy.as_bytes();
            if tag != b'u' && xy_b.len() < 2 {
                continue;
            }
            let Some(ws_key) = count_dirty(
                raw_path,
                &mut seen_dirty,
                &mut dirty_count,
                &ws_prefix_folded,
            ) else {
                continue;
            };
            let (x, y) = (xy_b.first().copied(), xy_b.get(1).copied());
            let modified = matches!(y, Some(b'M' | b'T'));
            // 削除（ファイルの装飾なし・祖先のみ変更扱い）か、ファイルの状態か。
            let (file, dir) = match tag {
                b'u' => (Some(FileStatus::Conflict), DirStatus::Conflict),
                b'2' if y == Some(b'D') => (None, DirStatus::Changed),
                b'2' => (
                    Some(if modified {
                        FileStatus::Modified
                    } else {
                        FileStatus::Renamed
                    }),
                    DirStatus::Changed,
                ),
                _ if (x == Some(b'D') && y == Some(b'.')) || y == Some(b'D') => {
                    (None, DirStatus::Changed)
                }
                _ => (
                    Some(if modified || matches!(x, Some(b'M' | b'T')) {
                        FileStatus::Modified
                    } else if x == Some(b'A') {
                        FileStatus::Added
                    } else if matches!(x, Some(b'R' | b'C')) {
                        FileStatus::Renamed
                    } else {
                        FileStatus::Modified
                    }),
                    DirStatus::Changed,
                ),
            };
            if let Some(status) = file {
                merge_file(&mut files, &ws_key, status);
            }
            propagate_ancestors(&mut dirs, &ws_key, dir);
            let repo_rel = clean_rel_keep_case(raw_path);
            if let Some(ws_rel_str) = strip_ws_prefix_keep_case(&repo_rel, &ws_prefix_folded)
                && !ws_rel_str.is_empty()
            {
                let ws_rel = ws_rel_str.to_string();
                if tag == b'u' {
                    changes.push(ChangeEntry {
                        section: ChangeSection::Conflict,
                        kind: ChangeKind::Conflict,
                        repo_rel,
                        ws_rel,
                        is_dir: false,
                        tracked_in_head: false,
                    });
                } else {
                    let tracked = !branch.initial && tag == b'1' && x != Some(b'A');
                    let staged_kind = match x {
                        Some(b'.') | None => None,
                        Some(b'A') => Some(ChangeKind::Added),
                        Some(b'D') => Some(ChangeKind::Deleted),
                        Some(b'R' | b'C') => Some(ChangeKind::Renamed),
                        Some(_) => Some(ChangeKind::Modified),
                    };
                    let unstaged_kind = match y {
                        Some(b'.') | None => None,
                        Some(b'D') => Some(ChangeKind::Deleted),
                        Some(_) => Some(ChangeKind::Modified),
                    };
                    match (staged_kind, unstaged_kind) {
                        (Some(sk), Some(uk)) => {
                            changes.push(ChangeEntry {
                                section: ChangeSection::Staged,
                                kind: sk,
                                repo_rel: repo_rel.clone(),
                                ws_rel: ws_rel.clone(),
                                is_dir: false,
                                tracked_in_head: tracked,
                            });
                            changes.push(ChangeEntry {
                                section: ChangeSection::Unstaged,
                                kind: uk,
                                repo_rel,
                                ws_rel,
                                is_dir: false,
                                tracked_in_head: tracked,
                            });
                        }
                        (Some(sk), None) => {
                            changes.push(ChangeEntry {
                                section: ChangeSection::Staged,
                                kind: sk,
                                repo_rel,
                                ws_rel,
                                is_dir: false,
                                tracked_in_head: tracked,
                            });
                        }
                        (None, Some(uk)) => {
                            changes.push(ChangeEntry {
                                section: ChangeSection::Unstaged,
                                kind: uk,
                                repo_rel,
                                ws_rel,
                                is_dir: false,
                                tracked_in_head: tracked,
                            });
                        }
                        (None, None) => {}
                    }
                }
            }
        } else if let Some((raw_path, untracked)) = line
            .strip_prefix("? ")
            .map(|r| (r, true))
            .or_else(|| line.strip_prefix("! ").map(|r| (r, false)))
        {
            // `?` は未追跡（変更として数え、祖先も変更扱い）、`!` は無視（数えず祖先も変えない）。
            let is_dir = raw_path.ends_with('/');
            let norm_repo = RepoStatus::normalize_rel(raw_path);
            if norm_repo.is_empty() {
                continue;
            }
            if untracked && seen_dirty.insert(norm_repo.clone()) {
                dirty_count += 1;
            }
            let key = if is_dir {
                strip_ws_prefix_dir(&norm_repo, &ws_prefix_folded)
            } else {
                strip_ws_prefix_file(&norm_repo, &ws_prefix_folded)
            };
            let Some(key) = key else {
                continue;
            };
            if is_dir {
                let (status, list) = if untracked {
                    (DirStatus::Untracked, &mut untracked_dirs)
                } else {
                    (DirStatus::Ignored, &mut ignored_dirs)
                };
                merge_dir(&mut dirs, key, status);
                let mut prefix = String::with_capacity(key.len() + 1);
                if !key.is_empty() {
                    prefix.push_str(key);
                    prefix.push('/');
                }
                list.push(prefix);
            } else {
                let status = if untracked {
                    FileStatus::Untracked
                } else {
                    FileStatus::Ignored
                };
                merge_file(&mut files, key, status);
            }
            if untracked {
                propagate_ancestors(&mut dirs, key, DirStatus::Changed);
                let repo_rel = clean_rel_keep_case(raw_path);
                if let Some(ws_rel_str) = strip_ws_prefix_keep_case(&repo_rel, &ws_prefix_folded)
                    && !ws_rel_str.is_empty()
                {
                    let ws_rel = ws_rel_str.to_string();
                    changes.push(ChangeEntry {
                        section: ChangeSection::Unstaged,
                        kind: ChangeKind::Untracked,
                        repo_rel,
                        ws_rel,
                        is_dir,
                        tracked_in_head: false,
                    });
                }
            }
        }
    }

    if branch.initial {
        for c in &mut changes {
            c.tracked_in_head = false;
        }
    }

    if branch.detached && branch.name.is_empty() {
        branch.name = if short_oid.is_empty() {
            "HEAD".to_string()
        } else {
            short_oid
        };
    }

    sort_dedup(&mut untracked_dirs);
    sort_dedup(&mut ignored_dirs);
    sort_changes(&mut changes);

    RepoStatus {
        repo_root,
        git_dir,
        ws_prefix: ws_prefix_clean,
        branch,
        dirty_count,
        files,
        dirs,
        untracked_dirs,
        ignored_dirs,
        changes,
        truncated,
    }
}

/// `git diff --unified=0` の標準出力からハンクヘッダー行（`@@ -... +... @@`）だけを抽出する。
pub fn parse_diff_hunks(bytes: &[u8]) -> Vec<DiffHunk> {
    let mut hunks = Vec::new();
    for raw_line in bytes.split(|&b| b == b'\n') {
        let line = raw_line.strip_suffix(b"\r").unwrap_or(raw_line);
        let Some(rest) = line.strip_prefix(b"@@ -") else {
            continue;
        };
        if let Some(hunk) = parse_hunk_header(rest) {
            hunks.push(hunk);
        }
    }
    // 安定な二分挿入（汎用ソートの単相化によるコード肥大を避ける。git 出力はほぼ整列済み）。
    let key = |h: &DiffHunk| (h.start, hunk_kind_order(h.kind));
    let mut sorted: Vec<DiffHunk> = Vec::with_capacity(hunks.len());
    for h in hunks {
        let i = sorted.partition_point(|x| key(x) <= key(&h));
        sorted.insert(i, h);
    }
    sorted
}

/// 昇順に整列し重複を除く（二分挿入。汎用ソートの単相化を避けるための小さな実装）。
fn sort_dedup(v: &mut Vec<String>) {
    let mut out: Vec<String> = Vec::with_capacity(v.len());
    for s in v.drain(..) {
        if let Err(i) = out.binary_search(&s) {
            out.insert(i, s);
        }
    }
    *v = out;
}

/// 変更一覧を `(section, normalize_rel(&ws_rel))` 昇順へ安定整列する（空ならアロケーション無し）。
fn sort_changes(changes: &mut Vec<ChangeEntry>) {
    if changes.len() <= 1 {
        return;
    }
    let mut keys: Vec<(ChangeSection, String)> = Vec::with_capacity(changes.len());
    let mut out: Vec<ChangeEntry> = Vec::with_capacity(changes.len());
    for entry in changes.drain(..) {
        let key = (entry.section, RepoStatus::normalize_rel(&entry.ws_rel));
        let idx = keys.partition_point(|k| k <= &key);
        keys.insert(idx, key);
        out.insert(idx, entry);
    }
    *changes = out;
}

/// `\` を `/` に正規化し先頭・末尾の `/` を除いた元の大小文字のパスを返す。
fn clean_rel_keep_case(raw: &str) -> String {
    let trimmed = raw.trim_matches(['/', '\\']);
    let mut out = String::with_capacity(trimmed.len());
    for c in trimmed.chars() {
        out.push(slashed(c));
    }
    out
}

/// 元の大小文字を保った `repo_rel` から `ws_prefix_folded`（空または末尾 `/`・畳み込み済み）を
/// 文字単位で大文字小文字非区別に除去し、ワークスペース相対パスを返す。
fn strip_ws_prefix_keep_case<'a>(repo_rel: &'a str, ws_prefix_folded: &str) -> Option<&'a str> {
    if ws_prefix_folded.is_empty() {
        return Some(repo_rel);
    }
    let mut ri = repo_rel.char_indices();
    for pc in ws_prefix_folded.chars() {
        let (_, rc) = ri.next()?;
        if fold(rc) != pc {
            return None;
        }
    }
    let rest_start = ri.next().map_or(repo_rel.len(), |(idx, _)| idx);
    Some(&repo_rel[rest_start..])
}

/// 文字列全体を `search::fold` で大文字小文字畳み込みした文字列を返す。
fn fold_str(s: &str) -> String {
    s.chars().map(fold).collect()
}

/// 現在行（0 始まり）から次または前の変更ハンクの移動先行（0 始まり）を返す（末尾・先頭で循環）。
pub fn jump_target(hunks: &[DiffHunk], cur_line: usize, next: bool) -> Option<usize> {
    if hunks.is_empty() {
        return None;
    }
    if next {
        hunks
            .iter()
            .map(DiffHunk::jump_line)
            .find(|&line| line > cur_line)
            .or_else(|| Some(hunks[0].jump_line()))
    } else {
        hunks
            .iter()
            .rev()
            .map(DiffHunk::jump_line)
            .find(|&line| line < cur_line)
            .or_else(|| hunks.last().map(DiffHunk::jump_line))
    }
}

/// 未保存の行増減編集に追従してハンク行番号をインプレース更新する（アロケーションなし）。
pub fn shift_hunks(hunks: &mut Vec<DiffHunk>, edit_line: usize, delta: isize) {
    if delta == 0 {
        return;
    }
    if delta > 0 {
        let d = delta as usize;
        for h in hunks.iter_mut() {
            match h.kind {
                HunkKind::Added | HunkKind::Modified => {
                    if edit_line < h.start {
                        h.start = h.start.saturating_add(d);
                    } else if edit_line < h.start.saturating_add(h.count) {
                        h.count = h.count.saturating_add(d);
                    }
                }
                HunkKind::Deleted => {
                    if edit_line < h.start {
                        h.start = h.start.saturating_add(d);
                    }
                }
            }
        }
    } else {
        let d = delta.unsigned_abs();
        let del_start = edit_line;
        let del_end = edit_line.saturating_add(d);
        hunks.retain_mut(|h| match h.kind {
            HunkKind::Added | HunkKind::Modified => {
                let h_end = h.start.saturating_add(h.count);
                if h.start >= del_end {
                    h.start = h.start.saturating_sub(d);
                    true
                } else if h_end <= del_start {
                    true
                } else {
                    let before = del_start.saturating_sub(h.start);
                    let after = h_end.saturating_sub(del_end);
                    let remaining = before.saturating_add(after);
                    if remaining > 0 {
                        h.start = h.start.min(del_start);
                        h.count = remaining;
                        true
                    } else {
                        false
                    }
                }
            }
            HunkKind::Deleted => {
                if h.start >= del_end {
                    h.start = h.start.saturating_sub(d);
                } else if h.start > del_start {
                    h.start = del_start;
                }
                true
            }
        });
    }
}

/// `.git` ディレクトリ相対パスが状態再取得トリガー対象か判定する（`\` は `/` に正規化、ASCII 大文字小文字非区別）。
pub fn is_git_dir_trigger_path(rel_in_git_dir: &str) -> bool {
    let trimmed = rel_in_git_dir.trim_start_matches(['/', '\\']);
    [
        "head",
        "index",
        "merge_head",
        "rebase_head",
        "cherry_pick_head",
        "revert_head",
        "packed-refs",
    ]
    .iter()
    .any(|&l| trimmed.len() == l.len() && folded_starts_with(trimmed, l))
        || folded_starts_with(trimmed, "refs/")
        || folded_starts_with(trimmed, "rebase-merge/")
        || folded_starts_with(trimmed, "rebase-apply/")
}

/// `\` を `/`、ASCII 大文字を小文字へ畳んだ `s` が `lit`（小文字・`/` 区切り）で始まるか（文字列を作らない）。
#[inline(never)]
fn folded_starts_with(s: &str, lit: &str) -> bool {
    s.len() >= lit.len()
        && s.bytes().zip(lit.bytes()).all(|(b, l)| {
            (if b == b'\\' {
                b'/'
            } else {
                b.to_ascii_lowercase()
            }) == l
        })
}

/// `is_git_dir_trigger_path` の別名（契約書 `contracts/git-core.md` の名称互換）。
pub fn is_git_trigger_path(rel_in_git_dir: &str) -> bool {
    is_git_dir_trigger_path(rel_in_git_dir)
}

/// ワークスペース相対パスが先頭 `.git/` 配下の主要状態パスかどうかを判定する。
pub fn is_dot_git_trigger(ws_rel: &str) -> bool {
    let trimmed = ws_rel.trim_start_matches(['/', '\\']);
    let Some(sep) = trimmed.find(['/', '\\']) else {
        return false;
    };
    let (first, rest) = trimmed.split_at(sep);
    if !first.eq_ignore_ascii_case(".git") {
        return false;
    }
    is_git_dir_trigger_path(&rest[1..])
}

/// ステータスバー左端に表示する Git 要約文字列を整形する（制御文字・BiDi 制御文字は無害化）。
pub fn format_status_bar(branch: &BranchInfo, dirty_count: usize) -> String {
    fn sep(out: &mut String) {
        if !out.is_empty() {
            out.push(' ');
        }
    }
    let mut out = escape_display(&branch.name).into_owned();
    if branch.detached {
        sep(&mut out);
        out.push_str("(detached)");
    }
    if branch.operation != RepoOperation::None {
        sep(&mut out);
        let _ = write!(out, "({})", branch.operation.label());
    }
    if dirty_count > 0 {
        sep(&mut out);
        let _ = write!(out, "*{dirty_count}");
    }
    if branch.ahead > 0 {
        sep(&mut out);
        let _ = write!(out, "↑{}", branch.ahead);
    }
    if branch.behind > 0 {
        sep(&mut out);
        let _ = write!(out, "↓{}", branch.behind);
    }
    out
}

fn dir_matches_prefix(norm_dir: &str, prefix: &str) -> bool {
    if prefix.is_empty() {
        return true;
    }
    let base = prefix.strip_suffix('/').unwrap_or(prefix);
    norm_dir == base || norm_dir.starts_with(prefix)
}

fn normalize_ws_prefix(raw: &str) -> String {
    let trimmed = raw.trim_matches(['/', '\\']);
    if trimmed.is_empty() {
        return String::new();
    }
    let mut out = String::with_capacity(trimmed.len() + 1);
    out.extend(trimmed.chars().map(slashed));
    out.push('/');
    out
}

fn normalize_path(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => match out.components().next_back() {
                Some(Component::Normal(_)) => {
                    out.pop();
                }
                Some(Component::Prefix(_) | Component::RootDir) => {}
                None | Some(Component::ParentDir | Component::CurDir) => {
                    out.push(comp.as_os_str());
                }
            },
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn parse_branch_header(rest: &str, branch: &mut BranchInfo, short_oid: &mut String) {
    let rest = rest.trim_end_matches(['\r', '\n']);
    if let Some(oid) = rest.strip_prefix("branch.oid ") {
        if oid == "(initial)" {
            branch.initial = true;
        } else {
            short_oid.clear();
            short_oid.extend(oid.chars().take(7));
        }
    } else if let Some(head) = rest.strip_prefix("branch.head ") {
        if head == "(detached)" {
            branch.detached = true;
        } else {
            branch.detached = false;
            branch.name = head.to_string();
        }
    } else if let Some(ab) = rest.strip_prefix("branch.ab ") {
        let mut tokens = ab.split_ascii_whitespace();
        if let Some(a) = tokens
            .next()
            .and_then(|s| s.strip_prefix('+'))
            .and_then(|s| s.parse::<u32>().ok())
        {
            branch.ahead = a;
        }
        if let Some(b) = tokens
            .next()
            .and_then(|s| s.strip_prefix('-'))
            .and_then(|s| s.parse::<u32>().ok())
        {
            branch.behind = b;
        }
    }
}

fn split_porcelain_fields(line: &str, fields_before_path: usize) -> Option<(&str, &str)> {
    debug_assert!(fields_before_path >= 2);
    let mut parts = line.splitn(fields_before_path + 1, ' ');
    let _tag = parts.next()?;
    let xy = parts.next()?;
    let path = parts.nth(fields_before_path - 2)?;
    if path.is_empty() {
        return None;
    }
    Some((xy, path))
}

/// 変更ファイル 1 件を数え（正規化パスの重複は 1 件）、ワークスペース相対キーを返す。空・範囲外は `None`。
#[inline(never)]
fn count_dirty(
    raw_path: &str,
    seen: &mut HashSet<String>,
    dirty_count: &mut usize,
    ws_prefix_folded: &str,
) -> Option<String> {
    let mut norm = RepoStatus::normalize_rel(raw_path);
    if norm.is_empty() {
        return None;
    }
    if !seen.contains(&norm) {
        seen.insert(norm.clone());
        *dirty_count += 1;
    }
    let keep = strip_ws_prefix_file(&norm, ws_prefix_folded)?.len();
    norm.drain(..norm.len() - keep);
    Some(norm)
}

fn strip_ws_prefix_file<'a>(norm_repo: &'a str, ws_prefix_folded: &str) -> Option<&'a str> {
    if ws_prefix_folded.is_empty() {
        return Some(norm_repo);
    }
    let rel = norm_repo.strip_prefix(ws_prefix_folded)?;
    if rel.is_empty() { None } else { Some(rel) }
}

fn strip_ws_prefix_dir<'a>(norm_repo: &'a str, ws_prefix_folded: &str) -> Option<&'a str> {
    if ws_prefix_folded.is_empty() {
        return Some(norm_repo);
    }
    if let Some(rel) = norm_repo.strip_prefix(ws_prefix_folded) {
        return Some(rel);
    }
    // 親ディレクトリ（またはワークスペース自身）が未追跡／無視ならワークスペース全体（""）へ適用する。
    let ws_base = ws_prefix_folded
        .strip_suffix('/')
        .unwrap_or(ws_prefix_folded);
    if ws_base == norm_repo
        || (ws_base.starts_with(norm_repo)
            && ws_base.as_bytes().get(norm_repo.len()) == Some(&b'/'))
    {
        return Some("");
    }
    None
}

#[inline(never)]
fn merge_file(files: &mut HashMap<String, FileStatus>, key: &str, status: FileStatus) {
    if let Some(cur) = files.get_mut(key) {
        if status > *cur {
            *cur = status;
        }
    } else {
        files.insert(key.to_string(), status);
    }
}

#[inline(never)]
fn merge_dir(dirs: &mut HashMap<String, DirStatus>, key: &str, status: DirStatus) {
    if let Some(cur) = dirs.get_mut(key) {
        if status > *cur {
            *cur = status;
        }
    } else {
        dirs.insert(key.to_string(), status);
    }
}

#[inline(never)]
fn propagate_ancestors(dirs: &mut HashMap<String, DirStatus>, rel_key: &str, status: DirStatus) {
    if rel_key.is_empty() {
        return;
    }
    let mut cur = rel_key;
    while let Some((parent, _)) = cur.rsplit_once('/') {
        merge_dir(dirs, parent, status);
        cur = parent;
    }
    merge_dir(dirs, "", status);
}

fn parse_uint(bytes: &[u8]) -> Option<(usize, &[u8])> {
    let mut idx = 0usize;
    let mut val = 0usize;
    while idx < bytes.len() && bytes[idx].is_ascii_digit() {
        let d = (bytes[idx] - b'0') as usize;
        val = val.checked_mul(10)?.checked_add(d)?;
        idx += 1;
    }
    if idx == 0 {
        return None;
    }
    Some((val, &bytes[idx..]))
}

fn parse_range(bytes: &[u8]) -> Option<(usize, usize, &[u8])> {
    let (start, rest) = parse_uint(bytes)?;
    if let Some(after_comma) = rest.strip_prefix(b",") {
        let (count, rest2) = parse_uint(after_comma)?;
        Some((start, count, rest2))
    } else {
        Some((start, 1, rest))
    }
}

fn parse_hunk_header(after_prefix: &[u8]) -> Option<DiffHunk> {
    let (_old_s, old_c, rest) = parse_range(after_prefix)?;
    let rest = rest.strip_prefix(b" +")?;
    let (new_s, new_c, rest) = parse_range(rest)?;
    if !rest.starts_with(b" @@") {
        return None;
    }
    match (old_c, new_c) {
        (0, n) if n > 0 => Some(DiffHunk {
            kind: HunkKind::Added,
            start: new_s.saturating_sub(1),
            count: n,
        }),
        (o, 0) if o > 0 => Some(DiffHunk {
            kind: HunkKind::Deleted,
            start: new_s,
            count: 0,
        }),
        (o, n) if o > 0 && n > 0 => Some(DiffHunk {
            kind: HunkKind::Modified,
            start: new_s.saturating_sub(1),
            count: n,
        }),
        _ => None,
    }
}

fn hunk_kind_order(kind: HunkKind) -> u8 {
    match kind {
        HunkKind::Deleted => 0,
        HunkKind::Added => 1,
        HunkKind::Modified => 2,
    }
}

// ---- ユニファイド差分パース（単位 #22）--------------------------------------

/// 4 MiB 上限到達時にユニファイド差分末尾へ付加する案内行。
const DIFF_TRUNCATED_NOTICE: &str = "... (差分が大きいため 4 MiB で打ち切りました)";

/// ユニファイド差分ファイルヘッダ行の接頭辞一覧。
const DIFF_HEADER_PREFIXES: &[&[u8]] = &[
    b"diff --git ",
    b"index ",
    b"--- ",
    b"+++ ",
    b"new file mode ",
    b"deleted file mode ",
    b"old mode ",
    b"new mode ",
    b"rename from ",
    b"rename to ",
    b"similarity index ",
    b"copy from ",
    b"copy to ",
    b"\\ No newline at end of file",
];

/// ユニファイド差分タブの各行の種別。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffLineKind {
    Context,
    Added,
    Deleted,
    Hunk,
    Header,
}

/// [`parse_unified_diff`] の解析結果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UnifiedDiff {
    Empty,
    Binary,
    Text {
        text: String,
        line_kinds: Vec<DiffLineKind>,
        hunk_lines: Vec<usize>,
        truncated: bool,
    },
}

/// `git diff --unified=3` 等の出力をユニファイド差分表示用データへ変換する。
///
/// - 空または `\r`/`\n` のみの場合は [`UnifiedDiff::Empty`]。
/// - NUL バイト混入・`Binary files ... differ`・`GIT binary patch` を含む場合は [`UnifiedDiff::Binary`]。
/// - `\r\n` は `\n` へ正規化し、末尾の単独改行をトリムした単一の `String` と単一の `Vec<DiffLineKind>` で返す。
/// - `truncated == true` の場合は末尾の不完全な UTF-8 バイト列を安全に切り捨て、末尾に打ち切り案内行（[`DiffLineKind::Header`]）を 1 行付加する。
pub fn parse_unified_diff(bytes: &[u8], truncated: bool) -> UnifiedDiff {
    if bytes.iter().all(|&b| b == b'\r' || b == b'\n') {
        return UnifiedDiff::Empty;
    }
    if bytes.contains(&0) {
        return UnifiedDiff::Binary;
    }

    let mut raw = if truncated {
        trim_incomplete_utf8_tail(bytes)
    } else {
        bytes
    };
    if let Some(stripped) = raw.strip_suffix(b"\n") {
        raw = stripped.strip_suffix(b"\r").unwrap_or(stripped);
    }

    let cap = raw.len()
        + if truncated {
            DIFF_TRUNCATED_NOTICE.len() + 1
        } else {
            0
        };
    let mut text = String::with_capacity(cap);
    let mut line_kinds = Vec::new();
    let mut hunk_lines = Vec::new();

    if !raw.is_empty() {
        for (idx, raw_line) in raw.split(|&b| b == b'\n').enumerate() {
            let line = raw_line.strip_suffix(b"\r").unwrap_or(raw_line);
            if is_binary_diff_line(line) {
                return UnifiedDiff::Binary;
            }
            let kind = classify_diff_line(line);
            if kind == DiffLineKind::Hunk {
                hunk_lines.push(idx);
            }
            line_kinds.push(kind);
            if idx > 0 {
                text.push('\n');
            }
            match std::str::from_utf8(line) {
                Ok(s) => text.push_str(s),
                Err(_) => text.push_str(&String::from_utf8_lossy(line)),
            }
        }
    }

    if truncated {
        if !line_kinds.is_empty() {
            text.push('\n');
        }
        text.push_str(DIFF_TRUNCATED_NOTICE);
        line_kinds.push(DiffLineKind::Header);
    }

    UnifiedDiff::Text {
        text,
        line_kinds,
        hunk_lines,
        truncated,
    }
}

/// 昇順の行番号列から `cur_line` より後の最初（`next == true`）または前の最後（`next == false`）を返す（端では循環）。
pub fn jump_line_list(lines: &[usize], cur_line: usize, next: bool) -> Option<usize> {
    if lines.is_empty() {
        return None;
    }
    if next {
        let idx = lines.partition_point(|&l| l <= cur_line);
        Some(lines[if idx < lines.len() { idx } else { 0 }])
    } else {
        let idx = lines.partition_point(|&l| l < cur_line);
        Some(lines[if idx > 0 { idx - 1 } else { lines.len() - 1 }])
    }
}

fn is_binary_diff_line(line: &[u8]) -> bool {
    (line.starts_with(b"Binary files ") && line.ends_with(b" differ"))
        || line == b"GIT binary patch"
}

fn classify_diff_line(line: &[u8]) -> DiffLineKind {
    if line.starts_with(b"@@ ") && line[3..].windows(3).any(|w| w == b" @@") {
        return DiffLineKind::Hunk;
    }
    if DIFF_HEADER_PREFIXES.iter().any(|&p| line.starts_with(p)) {
        return DiffLineKind::Header;
    }
    match line.first() {
        Some(b'+') => DiffLineKind::Added,
        Some(b'-') => DiffLineKind::Deleted,
        _ => DiffLineKind::Context,
    }
}

fn trim_incomplete_utf8_tail(bytes: &[u8]) -> &[u8] {
    let len = bytes.len();
    let start = len.saturating_sub(4);
    let tail = &bytes[start..];
    if let Some(rel) = tail.iter().rposition(|&b| (b & 0b1100_0000) != 0b1000_0000) {
        let lead_pos = start + rel;
        let lead = bytes[lead_pos];
        let expected_len = if lead < 0x80 {
            1
        } else if lead & 0b1110_0000 == 0b1100_0000 {
            2
        } else if lead & 0b1111_0000 == 0b1110_0000 {
            3
        } else if lead & 0b1111_1000 == 0b1111_0000 {
            4
        } else {
            return bytes;
        };
        if len - lead_pos < expected_len {
            return &bytes[..lead_pos];
        }
    }
    bytes
}

// ---- マージコンフリクト検出・移動・簡易解決（単位 #22）------------------------

/// ファイル内の 1 つの有効なマージコンフリクト領域（0 始まり行番号）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConflictBlock {
    pub start_line: usize,
    pub base_line: Option<usize>,
    pub sep_line: usize,
    pub end_line: usize,
}

/// コンフリクト簡易解決の採用種別。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictChoice {
    Current,
    Incoming,
    Both,
}

/// エディタ描画時に 1 行の背景色を決定するためのコンフリクト行分類。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictRowKind {
    Marker,
    Current,
    Base,
    Incoming,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ConflictMarker {
    Start,
    Base,
    Sep,
    End,
}

/// 1 行が 4 種のコンフリクトマーカー（`<<<<<<<` / `|||||||` / `=======` / `>>>>>>>`）のいずれかに該当するか判定する。
///
/// 末尾の `\r`/`\n` を除いた文字列で判定するため、`Buffer` の生行スライスを渡してもそのまま判定できる。
pub fn line_might_be_conflict_marker(line: &str) -> bool {
    classify_conflict_marker_bytes(line.as_bytes()).is_some()
}

/// バッファ全行を線形走査し、有効に閉じたマージコンフリクト領域を昇順で収集する。
///
/// 先頭バイトが `<` / `|` / `=` / `>` でない行および 7 バイト未満の行は高速スキップする。
pub fn scan_conflicts(buffer: &Buffer) -> Vec<ConflictBlock> {
    enum State {
        Idle,
        InCurrent {
            start: usize,
        },
        InBase {
            start: usize,
            base: usize,
        },
        InIncoming {
            start: usize,
            base: Option<usize>,
            sep: usize,
        },
    }

    let mut blocks = Vec::new();
    let mut state = State::Idle;
    let total = buffer.line_count();

    for line in 0..total {
        let Some(marker) = classify_buffer_line(buffer, line) else {
            continue;
        };
        match (state, marker) {
            (_, ConflictMarker::Start) => {
                state = State::InCurrent { start: line };
            }
            (State::InCurrent { start }, ConflictMarker::Base) => {
                state = State::InBase { start, base: line };
            }
            (State::InCurrent { start }, ConflictMarker::Sep) => {
                state = State::InIncoming {
                    start,
                    base: None,
                    sep: line,
                };
            }
            (State::InBase { start, base }, ConflictMarker::Sep) => {
                state = State::InIncoming {
                    start,
                    base: Some(base),
                    sep: line,
                };
            }
            (State::InIncoming { start, base, sep }, ConflictMarker::End) => {
                blocks.push(ConflictBlock {
                    start_line: start,
                    base_line: base,
                    sep_line: sep,
                    end_line: line,
                });
                state = State::Idle;
            }
            (s, _) => {
                state = s;
            }
        }
    }

    blocks
}

/// 昇順の `blocks` から `line` を含むコンフリクトブロックを二分探索（O(log K)）で返す。
pub fn conflict_at_line(blocks: &[ConflictBlock], line: usize) -> Option<&ConflictBlock> {
    let idx = blocks.partition_point(|b| b.end_line < line);
    blocks
        .get(idx)
        .filter(|b| b.start_line <= line && line <= b.end_line)
}

/// 昇順の `blocks` から `line` の背景強調種別を二分探索（O(log K)）で返す。
pub fn conflict_row_kind(blocks: &[ConflictBlock], line: usize) -> Option<ConflictRowKind> {
    let b = conflict_at_line(blocks, line)?;
    if line == b.start_line || b.base_line == Some(line) || line == b.sep_line || line == b.end_line
    {
        Some(ConflictRowKind::Marker)
    } else if let Some(base) = b.base_line {
        if line < base {
            Some(ConflictRowKind::Current)
        } else if line < b.sep_line {
            Some(ConflictRowKind::Base)
        } else {
            Some(ConflictRowKind::Incoming)
        }
    } else if line < b.sep_line {
        Some(ConflictRowKind::Current)
    } else {
        Some(ConflictRowKind::Incoming)
    }
}

/// `blocks` の各開始行（`start_line`）に対し、`cur_line` から前後循環移動する。
pub fn jump_conflict(blocks: &[ConflictBlock], cur_line: usize, next: bool) -> Option<usize> {
    if blocks.is_empty() {
        return None;
    }
    if next {
        let idx = blocks.partition_point(|b| b.start_line <= cur_line);
        Some(blocks[if idx < blocks.len() { idx } else { 0 }].start_line)
    } else {
        let idx = blocks.partition_point(|b| b.start_line < cur_line);
        Some(blocks[if idx > 0 { idx - 1 } else { blocks.len() - 1 }].start_line)
    }
}

/// コンフリクトブロックの簡易解決に必要な置換範囲（UTF-8 バイトオフセット `(start, end)`）と置換後文字列を計算する。
///
/// 元の各行の改行コード（LF / CRLF）をそのまま維持し、`end_line` が最終行かつ末尾改行なしの場合は
/// 非空置換では末尾改行 1 つを除去、空置換かつ `start_line > 0` では直前行の末尾改行も含めて削除する。
pub fn resolve_conflict_edit(
    buffer: &Buffer,
    block: &ConflictBlock,
    choice: ConflictChoice,
) -> (usize, usize, String) {
    let total_lines = buffer.line_count();
    let mut start = buffer.line_start(block.start_line);
    let at_eof_no_eol = block.end_line + 1 >= total_lines;
    let end = if at_eof_no_eol {
        buffer.len()
    } else {
        buffer.line_start(block.end_line + 1)
    };

    let cur_from = block.start_line + 1;
    let cur_to = block.base_line.unwrap_or(block.sep_line);
    let inc_from = block.sep_line + 1;
    let inc_to = block.end_line;

    let mut replacement = match choice {
        ConflictChoice::Current => extract_line_range(buffer, cur_from, cur_to),
        ConflictChoice::Incoming => extract_line_range(buffer, inc_from, inc_to),
        ConflictChoice::Both => {
            let mut out = extract_line_range(buffer, cur_from, cur_to);
            if inc_from < inc_to && inc_to < total_lines {
                let s = buffer.line_start(inc_from);
                let e = buffer.line_start(inc_to);
                out.push_str(&buffer.text_range(s..e));
            }
            out
        }
    };

    if at_eof_no_eol {
        if replacement.is_empty() {
            if block.start_line > 0 {
                start = buffer.line_end(block.start_line - 1);
            }
        } else if replacement.ends_with("\r\n") {
            replacement.truncate(replacement.len() - 2);
        } else if replacement.ends_with('\n') {
            replacement.truncate(replacement.len() - 1);
        }
    }

    (start, end, replacement)
}

fn extract_line_range(buffer: &Buffer, from_line: usize, to_line: usize) -> String {
    if from_line >= to_line || to_line >= buffer.line_count() {
        return String::new();
    }
    let s = buffer.line_start(from_line);
    let e = buffer.line_start(to_line);
    buffer.text_range(s..e)
}

fn strip_eol_bytes(mut bytes: &[u8]) -> &[u8] {
    while let Some(&last) = bytes.last() {
        if last == b'\r' || last == b'\n' {
            bytes = &bytes[..bytes.len() - 1];
        } else {
            break;
        }
    }
    bytes
}

fn classify_conflict_marker_bytes(raw: &[u8]) -> Option<ConflictMarker> {
    let bytes = strip_eol_bytes(raw);
    if bytes.len() < 7 {
        return None;
    }
    let first = bytes[0];
    let marker = match first {
        b'<' => ConflictMarker::Start,
        b'|' => ConflictMarker::Base,
        b'=' => ConflictMarker::Sep,
        b'>' => ConflictMarker::End,
        _ => return None,
    };
    if bytes[..7].iter().any(|&b| b != first) {
        return None;
    }
    match marker {
        ConflictMarker::Sep => (bytes.len() == 7).then_some(marker),
        _ => (bytes.len() == 7 || matches!(bytes[7], b' ' | b'\t')).then_some(marker),
    }
}

fn classify_buffer_line(buffer: &Buffer, line: usize) -> Option<ConflictMarker> {
    let slice = buffer.line_text(line);
    let len = slice.len_bytes();
    if len < 7 {
        return None;
    }
    let first = slice.byte(0);
    if !matches!(first, b'<' | b'|' | b'=' | b'>') {
        return None;
    }
    if let Some(s) = slice.as_str() {
        return classify_conflict_marker_bytes(s.as_bytes());
    }
    // チャンク境界を跨ぐ行でもアロケーションなしで先頭 7〜8 バイトと末尾改行のみ検査する。
    let marker = match first {
        b'<' => ConflictMarker::Start,
        b'|' => ConflictMarker::Base,
        b'=' => ConflictMarker::Sep,
        _ => ConflictMarker::End,
    };
    let mut iter = slice.bytes();
    for _ in 0..7 {
        if iter.next() != Some(first) {
            return None;
        }
    }
    match marker {
        ConflictMarker::Sep => iter.all(|b| b == b'\r' || b == b'\n').then_some(marker),
        _ => match iter.next() {
            None | Some(b' ' | b'\t') => Some(marker),
            Some(b'\r' | b'\n') => iter.all(|b| b == b'\r' || b == b'\n').then_some(marker),
            _ => None,
        },
    }
}

// ---- ブランチ一覧解析・検証・絞り込み・コミット検証（単位 #23）--------------

/// ローカルブランチ 1 件の情報（`git for-each-ref` 由来）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BranchItem {
    pub name: String,
    pub current: bool,
}

/// `git for-each-ref --format=%(HEAD)%09%(refname:short) refs/heads` の標準出力を解析する。
///
/// `current == true` を先頭に、残りを大文字小文字非区別（`search::fold`）昇順・同順は元の名前辞書順で整列する。
pub fn parse_branches(bytes: &[u8]) -> Vec<BranchItem> {
    let mut out: Vec<BranchItem> = Vec::new();
    let mut keys: Vec<(bool, String)> = Vec::new();
    for raw_line in bytes.split(|&b| b == b'\n') {
        let line_bytes = raw_line.strip_suffix(b"\r").unwrap_or(raw_line);
        if line_bytes.is_empty() {
            continue;
        }
        let line = String::from_utf8_lossy(line_bytes);
        let Some((head_mark, name)) = line.split_once('\t') else {
            continue;
        };
        if name.is_empty() {
            continue;
        }
        let item = BranchItem {
            name: name.to_string(),
            current: head_mark == "*",
        };
        let key = (!item.current, fold_str(&item.name));
        let mut pos =
            keys.partition_point(|(not_cur, f)| (*not_cur, f.as_str()) < (key.0, key.1.as_str()));
        while pos < keys.len() && keys[pos] == key && out[pos].name <= item.name {
            pos += 1;
        }
        keys.insert(pos, key);
        out.insert(pos, item);
    }
    out
}

/// ローカルブランチ名として妥当か検証する（`git check-ref-format --branch` 準拠＋オプションインジェクション防止）。
pub fn validate_branch_name(name: &str) -> bool {
    if name.is_empty()
        || name.len() > 255
        || name == "@"
        || name.starts_with('-')
        || name.starts_with('/')
        || name.ends_with('/')
        || name.starts_with('.')
        || name.ends_with('.')
        || name.contains("..")
        || name.contains("@{")
        || name.contains("//")
    {
        return false;
    }
    if name.chars().any(|c| {
        c < '\x20'
            || c == '\x7f'
            || c.is_whitespace()
            || matches!(c, '~' | '^' | ':' | '?' | '*' | '[' | '\\')
    }) {
        return false;
    }
    name.split('/')
        .all(|comp| !comp.is_empty() && !comp.starts_with('.') && !comp.ends_with(".lock"))
}

/// `branches` を大文字小文字非区別（`search::fold`）部分一致で絞り込み、該当添字列を返す。
pub fn filter_branches(branches: &[BranchItem], query: &str) -> Vec<usize> {
    if query.is_empty() {
        return (0..branches.len()).collect();
    }
    let needle = fold_str(query);
    branches
        .iter()
        .enumerate()
        .filter(|(_, b)| fold_str(&b.name).contains(&needle))
        .map(|(i, _)| i)
        .collect()
}

/// コミットメッセージ（1 行、最大 500 文字）を検証・正規化する。
///
/// `\0` / `\r` / `\n` を含む・前後空白除去後に空・500 文字超の場合は `None` を返す。
pub fn validate_commit_message(raw: &str) -> Option<String> {
    if raw.contains(['\0', '\r', '\n']) {
        return None;
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().count() > 500 {
        return None;
    }
    Some(trimmed.to_string())
}

// ---- Stash・ファイル履歴・Blame 解析／整形（単位 #24）-----------------------

/// 出力上限到達時に履歴・Blame タブ末尾へ付加する案内行。
const GIT_VIEW_TRUNCATED_NOTICE: &str = "# （出力上限に達したため末尾を省略しました）";

/// `git stash list` の 1 エントリ。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StashEntry {
    /// 例: `"stash@{0}"`（[`validate_stash_ref`] 通過済み）
    pub reference: String,
    /// 例: `"2026-12-18 12:34"`（`%ci` 先頭 16 文字）
    pub date: String,
    /// 例: `"WIP on main: ..."` または `"On main: my msg"`
    pub message: String,
}

/// Stash 参照（`stash@{<1..=6 ASCII digits>}`）として妥当か厳格に検証する。
pub fn validate_stash_ref(s: &str) -> bool {
    let Some(rest) = s.strip_prefix("stash@{") else {
        return false;
    };
    let Some(digits) = rest.strip_suffix('}') else {
        return false;
    };
    (1..=6).contains(&digits.len()) && digits.bytes().all(|b| b.is_ascii_digit())
}

/// Stash メッセージを検証する（`\0` / `\r` / `\n` 不可、trim 後 500 文字以下。空文字は既定メッセージとして許可）。
pub fn validate_stash_message(msg: &str) -> bool {
    !msg.contains(['\0', '\r', '\n']) && msg.trim().chars().count() <= 500
}

/// `git stash list --format=%gd%x09%ci%x09%gs` の標準出力を解析する。
///
/// [`validate_stash_ref`] に通らない不正行・空行は無視し、`date` は先頭 16 文字（`YYYY-MM-DD HH:MM`）へ整形する。
pub fn parse_stash_list(bytes: &[u8]) -> Vec<StashEntry> {
    let mut out = Vec::new();
    for raw_line in bytes.split(|&b| b == b'\n') {
        let line_bytes = raw_line.strip_suffix(b"\r").unwrap_or(raw_line);
        if line_bytes.is_empty() {
            continue;
        }
        let line = String::from_utf8_lossy(line_bytes);
        let mut parts = line.splitn(3, '\t');
        let (Some(reference), Some(raw_date), Some(message)) =
            (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        if !validate_stash_ref(reference) {
            continue;
        }
        let date: String = raw_date.trim().chars().take(16).collect();
        out.push(StashEntry {
            reference: reference.to_string(),
            date: date.trim().to_string(),
            message: message.to_string(),
        });
    }
    out
}

/// `stashes` を `reference` または `message` に対する大文字小文字非区別（`search::fold`）部分一致で絞り込む。
///
/// `query.trim()` が空なら全インデックス `0..stashes.len()` を返す。
pub fn filter_stashes(stashes: &[StashEntry], query: &str) -> Vec<usize> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return (0..stashes.len()).collect();
    }
    let needle = fold_str(trimmed);
    stashes
        .iter()
        .enumerate()
        .filter(|(_, s)| {
            fold_str(&s.reference).contains(&needle) || fold_str(&s.message).contains(&needle)
        })
        .map(|(i, _)| i)
        .collect()
}

/// `git log --follow` の 1 コミットエントリ。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileLogEntry {
    pub oid: CommitOid,
    pub short_oid: String,
    pub date: String,
    pub author: String,
    pub subject: String,
}

/// `git log --format=%H%x09%h%x09%ad%x09%an%x09%s` の標準出力を解析する。
///
/// [`CommitOid::parse`] に通らない行やフィールド不足行はスキップする。
pub fn parse_file_log(bytes: &[u8]) -> Vec<FileLogEntry> {
    let mut out = Vec::new();
    for raw_line in bytes.split(|&b| b == b'\n') {
        let line_bytes = raw_line.strip_suffix(b"\r").unwrap_or(raw_line);
        if line_bytes.is_empty() {
            continue;
        }
        let line = String::from_utf8_lossy(line_bytes);
        let mut parts = line.splitn(5, '\t');
        let (Some(full_oid), Some(short_oid), Some(date), Some(author), Some(subject)) = (
            parts.next(),
            parts.next(),
            parts.next(),
            parts.next(),
            parts.next(),
        ) else {
            continue;
        };
        let Some(oid) = CommitOid::parse(full_oid) else {
            continue;
        };
        let short = if short_oid.is_empty() {
            oid.short().to_string()
        } else {
            short_oid.to_string()
        };
        out.push(FileLogEntry {
            oid,
            short_oid: short,
            date: date.to_string(),
            author: author.to_string(),
            subject: subject.to_string(),
        });
    }
    out
}

/// ファイル履歴エントリ一覧を仮想タブ表示用テキストと各行対応 [`CommitOid`] 列へ整形する。
///
/// 常に `text.split('\n').count() == line_oids.len()` を満たす。
pub fn format_file_history(
    repo_rel: &str,
    entries: &[FileLogEntry],
    truncated: bool,
) -> (String, Vec<CommitOid>) {
    let extra_lines = if truncated { 5 } else { 3 };
    let mut text = String::with_capacity(160 + entries.len() * 80);
    let mut line_oids = Vec::with_capacity(entries.len() + extra_lines);

    let _ = write!(
        text,
        "# ファイル履歴: {}（{} 件）",
        escape_display(repo_rel),
        entries.len()
    );
    line_oids.push(CommitOid::EMPTY);

    text.push_str(
        "\n# コミット行で Enter またはダブルクリックすると、そのコミットの差分を表示します。",
    );
    line_oids.push(CommitOid::EMPTY);

    text.push('\n');
    line_oids.push(CommitOid::EMPTY);

    for entry in entries {
        text.push('\n');
        let short_esc = escape_display(&entry.short_oid);
        let date_esc = escape_display(&entry.date);
        let author_esc = escape_display(&entry.author);
        let subject_esc = escape_display(&entry.subject);
        let _ = write!(
            text,
            "{short_esc:<8}  {date_esc}  {author_esc}  {subject_esc}"
        );
        line_oids.push(entry.oid);
    }

    if truncated {
        text.push('\n');
        line_oids.push(CommitOid::EMPTY);
        text.push('\n');
        text.push_str(GIT_VIEW_TRUNCATED_NOTICE);
        line_oids.push(CommitOid::EMPTY);
    }

    (text, line_oids)
}

/// `git blame --porcelain` の 1 行分の解析結果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlameLine {
    /// 未コミット行は [`CommitOid::EMPTY`]。
    pub oid: CommitOid,
    pub date: String,
    pub author: String,
    pub content: String,
}

/// Git のタイムゾーン表記（`+0900` / `-0530` 等）を UTC からのオフセット秒へ変換する。不正時は `0`。
pub fn parse_tz_offset(s: &str) -> i64 {
    let b = s.trim().as_bytes();
    if b.len() != 5 {
        return 0;
    }
    let sign: i64 = match b[0] {
        b'+' => 1,
        b'-' => -1,
        _ => return 0,
    };
    if !b[1..].iter().all(|c| c.is_ascii_digit()) {
        return 0;
    }
    let hours = ((b[1] - b'0') as i64) * 10 + ((b[2] - b'0') as i64);
    let mins = ((b[3] - b'0') as i64) * 10 + ((b[4] - b'0') as i64);
    if hours > 23 || mins > 59 {
        return 0;
    }
    sign * (hours * 3600 + mins * 60)
}

/// Unix エポック秒とタイムゾーンオフセット秒から `YYYY-MM-DD` 文字列へ変換する（Howard Hinnant アルゴリズム）。
pub fn unix_secs_to_ymd(unix_secs: i64, tz_offset_secs: i64) -> String {
    let local_secs = unix_secs.saturating_add(tz_offset_secs);
    let days = local_secs.div_euclid(86_400);
    let z = days.saturating_add(719_468);
    let era = z.div_euclid(146_097);
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let mut y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    if m <= 2 {
        y += 1;
    }
    format!("{y:04}-{m:02}-{d:02}")
}

/// `git blame --porcelain` の標準出力を解析する。
///
/// 同一コミットの 2 回目以降の出現（メタデータ行省略）はハッシュ単位キャッシュから `author` / `date` を補完し、
/// 全 `'0'` の 40 桁ハッシュは未コミット行（`oid = CommitOid::EMPTY`）として扱う。
pub fn parse_blame_porcelain(bytes: &[u8]) -> Vec<BlameLine> {
    #[derive(Default)]
    struct CommitMeta {
        author: String,
        date: String,
    }

    let mut out = Vec::new();
    let mut cache: HashMap<CommitOid, CommitMeta> = HashMap::new();

    let mut in_stanza = false;
    let mut cur_oid = CommitOid::EMPTY;
    let mut cur_author: Option<String> = None;
    let mut cur_time: Option<i64> = None;
    let mut cur_tz: Option<i64> = None;

    for raw_line in bytes.split(|&b| b == b'\n') {
        if !in_stanza {
            let line_bytes = raw_line.strip_suffix(b"\r").unwrap_or(raw_line);
            if line_bytes.is_empty() {
                continue;
            }
            let Ok(line) = std::str::from_utf8(line_bytes) else {
                continue;
            };
            let mut parts = line.split(' ');
            let (Some(hash), Some(orig_ln), Some(final_ln)) =
                (parts.next(), parts.next(), parts.next())
            else {
                continue;
            };
            if hash.len() != 40
                || !hash.bytes().all(|b| b.is_ascii_hexdigit())
                || orig_ln.is_empty()
                || !orig_ln.bytes().all(|b| b.is_ascii_digit())
                || final_ln.is_empty()
                || !final_ln.bytes().all(|b| b.is_ascii_digit())
            {
                continue;
            }
            cur_oid = if hash.bytes().all(|b| b == b'0') {
                CommitOid::EMPTY
            } else if let Some(oid) = CommitOid::parse(hash) {
                oid
            } else {
                continue;
            };
            in_stanza = true;
            cur_author = None;
            cur_time = None;
            cur_tz = None;
            continue;
        }

        if let Some(rest) = raw_line.strip_prefix(b"\t") {
            let content_bytes = rest.strip_suffix(b"\r").unwrap_or(rest);
            let content = String::from_utf8_lossy(content_bytes).into_owned();

            let entry = cache.entry(cur_oid).or_default();
            if let Some(a) = cur_author.take() {
                entry.author = a;
            }
            if let Some(t) = cur_time.take() {
                entry.date = unix_secs_to_ymd(t, cur_tz.unwrap_or(0));
            }
            let author = entry.author.clone();
            let date = entry.date.clone();

            out.push(BlameLine {
                oid: cur_oid,
                date,
                author,
                content,
            });
            in_stanza = false;
            cur_tz = None;
            continue;
        }

        let line_bytes = raw_line.strip_suffix(b"\r").unwrap_or(raw_line);
        let line = String::from_utf8_lossy(line_bytes);
        if let Some(a) = line.strip_prefix("author ") {
            cur_author = Some(a.to_string());
        } else if let Some(t) = line.strip_prefix("author-time ") {
            if let Ok(secs) = t.trim().parse::<i64>() {
                cur_time = Some(secs);
            }
        } else if let Some(tz) = line.strip_prefix("author-tz ") {
            cur_tz = Some(parse_tz_offset(tz));
        }
    }

    out
}

/// Blame 行列を元ファイルと 1 対 1 対応する表示用テキストと [`CommitOid`] 列へ整形する（先頭ヘッダ行なし）。
pub fn format_blame(lines: &[BlameLine], truncated: bool) -> (String, Vec<CommitOid>) {
    let mut text = String::with_capacity(lines.len() * 64 + if truncated { 64 } else { 0 });
    let mut line_oids = Vec::with_capacity(lines.len() + usize::from(truncated));

    for (idx, line) in lines.iter().enumerate() {
        if idx > 0 {
            text.push('\n');
        }
        if line.oid.is_empty() {
            text.push_str("00000000 (未コミット)            | ");
        } else {
            let short = line.oid.short();
            let date_esc = escape_display(&line.date);
            let author_esc = escape_display(&line.author);
            let author_col = fit_display_column(&author_esc, 12);
            let _ = write!(text, "{short:<8} {date_esc:<10} {author_col} | ");
        }
        push_blame_content(&mut text, &line.content);
        line_oids.push(line.oid);
    }

    if truncated {
        if !line_oids.is_empty() {
            text.push('\n');
        }
        text.push_str(GIT_VIEW_TRUNCATED_NOTICE);
        line_oids.push(CommitOid::EMPTY);
    }

    (text, line_oids)
}

fn push_blame_content(out: &mut String, content: &str) {
    if !content.contains(['\r', '\n']) {
        out.push_str(content);
        return;
    }
    for c in content.chars() {
        match c {
            '\r' => {}
            '\n' => out.push(' '),
            _ => out.push(c),
        }
    }
}

/// 文字列を等幅表示幅 `width` カラムへ切り詰め＋半角空白パディングする（CJK・全角＝2、その他＝1）。
fn fit_display_column(s: &str, width: usize) -> String {
    let mut out = String::with_capacity(width);
    let mut used = 0usize;
    for c in s.chars() {
        let w = char_display_width(c);
        if used + w > width {
            break;
        }
        out.push(c);
        used += w;
    }
    while used < width {
        out.push(' ');
        used += 1;
    }
    out
}

fn char_display_width(c: char) -> usize {
    let u = c as u32;
    if matches!(
        u,
        0x1100..=0x115F
            | 0x2E80..=0x303E
            | 0x3040..=0xA4CF
            | 0xAC00..=0xD7A3
            | 0xF900..=0xFAFF
            | 0xFE10..=0xFE6F
            | 0xFF00..=0xFF60
            | 0xFFE0..=0xFFE6
            | 0x20000..=0x3FFFD
    ) {
        2
    } else {
        1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status_of(raw: &[u8]) -> RepoStatus {
        parse_status(
            raw,
            PathBuf::from(r"C:\repo"),
            PathBuf::from(r"C:\repo\.git"),
            "",
            RepoOperation::None,
            false,
        )
    }

    fn status_sub(raw: &[u8], prefix: &str) -> RepoStatus {
        parse_status(
            raw,
            PathBuf::from(r"C:\repo"),
            PathBuf::from(r"C:\repo\.git"),
            prefix,
            RepoOperation::None,
            false,
        )
    }

    #[test]
    fn gs01_to_gs04_branch_headers() {
        struct BranchCase {
            label: &'static str,
            raw: &'static [u8],
            name: &'static str,
            detached: bool,
            initial: bool,
            ahead: u32,
            behind: u32,
        }
        let cases = [
            BranchCase {
                label: "GS01 normal branch",
                raw: b"# branch.oid 0123456789abcdef0123456789abcdef01234567\0# branch.head main\0",
                name: "main",
                detached: false,
                initial: false,
                ahead: 0,
                behind: 0,
            },
            BranchCase {
                label: "GS02 initial commit",
                raw: b"# branch.oid (initial)\0# branch.head main\0",
                name: "main",
                detached: false,
                initial: true,
                ahead: 0,
                behind: 0,
            },
            BranchCase {
                label: "GS03 detached head",
                raw: b"# branch.oid 1234567890abcdef1234567890abcdef12345678\0# branch.head (detached)\0",
                name: "1234567",
                detached: true,
                initial: false,
                ahead: 0,
                behind: 0,
            },
            BranchCase {
                label: "GS03 detached head reverse order",
                raw: b"# branch.head (detached)\0# branch.oid fedcba9876543210\0",
                name: "fedcba9",
                detached: true,
                initial: false,
                ahead: 0,
                behind: 0,
            },
            BranchCase {
                label: "GS03 detached head missing oid fallback",
                raw: b"# branch.head (detached)\0",
                name: "HEAD",
                detached: true,
                initial: false,
                ahead: 0,
                behind: 0,
            },
            BranchCase {
                label: "GS04 ahead and behind",
                raw: b"# branch.oid 0123456789abcdef\0# branch.head feat/git\0# branch.upstream origin/feat/git\0# branch.ab +3 -2\0",
                name: "feat/git",
                detached: false,
                initial: false,
                ahead: 3,
                behind: 2,
            },
        ];
        for c in cases {
            let st = status_of(c.raw);
            assert_eq!(st.branch.name, c.name, "{}", c.label);
            assert_eq!(st.branch.detached, c.detached, "{}", c.label);
            assert_eq!(st.branch.initial, c.initial, "{}", c.label);
            assert_eq!(st.branch.ahead, c.ahead, "{}", c.label);
            assert_eq!(st.branch.behind, c.behind, "{}", c.label);
            assert!(!st.has_conflict(), "{}", c.label);
        }

        // 進行中操作ありならファイル競合が無くても has_conflict() == true
        let merging = parse_status(
            b"# branch.head main\0",
            PathBuf::from(r"C:\repo"),
            PathBuf::from(r"C:\repo\.git"),
            "",
            RepoOperation::Merge,
            false,
        );
        assert_eq!(merging.branch.operation, RepoOperation::Merge);
        assert!(merging.has_conflict());
    }

    #[test]
    fn gs05_and_gs06_ordinary_entries_and_ancestors() {
        let raw = concat!(
            "# branch.oid 1111111111111111111111111111111111111111\0",
            "# branch.head main\0",
            "1 .M N... 100644 100644 100644 aaa bbb src/main.rs\0",
            "1 A. N... 000000 100644 100644 000 bbb src/new.rs\0",
            "1 AM N... 000000 100644 100644 000 bbb src/new_mod.rs\0",
            "1 T. N... 100644 120000 120000 aaa bbb src/link.rs\0",
            "1 R. N... 100644 100644 100644 aaa bbb src/ren.rs\0",
        );
        let st = status_of(raw.as_bytes());
        assert_eq!(st.dirty_count, 5);
        assert_eq!(st.file_status("src/main.rs"), Some(FileStatus::Modified));
        assert_eq!(st.file_status("src/new.rs"), Some(FileStatus::Added));
        assert_eq!(st.file_status("src/new_mod.rs"), Some(FileStatus::Modified));
        assert_eq!(st.file_status("src/link.rs"), Some(FileStatus::Modified));
        assert_eq!(st.file_status("src/ren.rs"), Some(FileStatus::Renamed));
        assert_eq!(st.dir_status("src"), Some(DirStatus::Changed));
        assert_eq!(st.dir_status(""), Some(DirStatus::Changed));
        assert_eq!(st.file_status("src/clean.rs"), None);
    }

    #[test]
    fn gs07_rename_consumes_orig_path() {
        let raw = concat!(
            "2 R. N... 100644 100644 100644 aaa bbb R100 new.rs\0old.rs\0",
            "2 RM N... 100644 100644 100644 aaa bbb R95 sub/mod_ren.rs\0sub/old2.rs\0",
            "2 RD N... 100644 100644 000000 aaa bbb R100 del/gone_ren.rs\0del/old3.rs\0",
            "? after.txt\0",
        );
        let st = status_of(raw.as_bytes());
        assert_eq!(st.dirty_count, 4);
        assert_eq!(st.file_status("new.rs"), Some(FileStatus::Renamed));
        assert_eq!(st.file_status("old.rs"), None);
        assert_eq!(st.file_status("sub/mod_ren.rs"), Some(FileStatus::Modified));
        assert_eq!(st.file_status("sub/old2.rs"), None);
        assert_eq!(st.file_status("del/gone_ren.rs"), None);
        assert_eq!(st.dir_status("del"), Some(DirStatus::Changed));
        assert_eq!(st.file_status("after.txt"), Some(FileStatus::Untracked));
    }

    #[test]
    fn gs08_conflict_overrides_changed_on_ancestors() {
        let raw = concat!(
            "1 .M N... 100644 100644 100644 aaa bbb src/a/ok.rs\0",
            "u UU N... 100644 100644 100644 100644 aaa bbb ccc src/a/conflict.rs\0",
            "1 .M N... 100644 100644 100644 aaa bbb src/b/other.rs\0",
        );
        let st = status_of(raw.as_bytes());
        assert_eq!(st.dirty_count, 3);
        assert_eq!(
            st.file_status("src/a/conflict.rs"),
            Some(FileStatus::Conflict)
        );
        assert_eq!(st.dir_status("src/a"), Some(DirStatus::Conflict));
        assert_eq!(st.dir_status("src"), Some(DirStatus::Conflict));
        assert_eq!(st.dir_status(""), Some(DirStatus::Conflict));
        assert_eq!(st.dir_status("src/b"), Some(DirStatus::Changed));
        assert!(st.has_conflict());
    }

    #[test]
    fn gs09_deleted_entries_propagate_but_not_in_files() {
        let raw = concat!(
            "1 D. N... 100644 000000 000000 aaa 000 a/gone_staged.rs\0",
            "1 .D N... 100644 100644 000000 aaa aaa b/gone_wt.rs\0",
            "1 AD N... 000000 100644 000000 000 bbb c/add_del.rs\0",
            "1 DM N... 100644 000000 100644 aaa 000 d/recreated.rs\0",
        );
        let st = status_of(raw.as_bytes());
        assert_eq!(st.dirty_count, 4);
        assert_eq!(st.file_status("a/gone_staged.rs"), None);
        assert_eq!(st.file_status("b/gone_wt.rs"), None);
        assert_eq!(st.file_status("c/add_del.rs"), None);
        assert_eq!(st.file_status("d/recreated.rs"), Some(FileStatus::Modified));
        assert_eq!(st.dir_status("a"), Some(DirStatus::Changed));
        assert_eq!(st.dir_status("b"), Some(DirStatus::Changed));
        assert_eq!(st.dir_status("c"), Some(DirStatus::Changed));
        assert_eq!(st.dir_status("d"), Some(DirStatus::Changed));
        assert_eq!(st.dir_status(""), Some(DirStatus::Changed));
    }

    #[test]
    fn gs10_to_gs12_untracked_and_ignored() {
        let raw = concat!(
            "? untracked.txt\0",
            "? newdir/\0",
            "? nested/subnew/\0",
            "! target/\0",
            "! .env\0",
        );
        let st = status_of(raw.as_bytes());
        // GS10 + GS11: ignored は dirty_count に含めない
        assert_eq!(st.dirty_count, 3);
        assert_eq!(st.file_status("untracked.txt"), Some(FileStatus::Untracked));
        // GS11: 未追跡ディレクトリと子継承・厳密祖先への Changed 伝播
        assert_eq!(st.dir_status("newdir"), Some(DirStatus::Untracked));
        assert_eq!(st.file_status("newdir/a.rs"), Some(FileStatus::Untracked));
        assert_eq!(st.dir_status("newdir/deep"), Some(DirStatus::Untracked));
        assert_eq!(st.file_status("newdir2/a.rs"), None);
        assert_eq!(st.dir_status("nested/subnew"), Some(DirStatus::Untracked));
        assert_eq!(st.dir_status("nested"), Some(DirStatus::Changed));
        assert_eq!(st.dir_status(""), Some(DirStatus::Changed));
        // GS12: 無視ディレクトリと子継承（dirty_count・祖先伝播なし）
        assert_eq!(st.dir_status("target"), Some(DirStatus::Ignored));
        assert_eq!(
            st.file_status("target/debug/app.exe"),
            Some(FileStatus::Ignored)
        );
        assert_eq!(st.dir_status("target/debug"), Some(DirStatus::Ignored));
        assert_eq!(st.file_status(".env"), Some(FileStatus::Ignored));
        // tree_marked_count: untracked.txt (1) + newdir/ (1) + nested/subnew/ (1) = 3（ignored 除外）
        assert_eq!(st.tree_marked_count(), 3);

        // 無視項目だけのときはルートも Changed にならない
        let only_ignored = status_of(b"! target/\0! sub/out.log\0");
        assert_eq!(only_ignored.dirty_count, 0);
        assert_eq!(only_ignored.dir_status(""), None);
        assert_eq!(only_ignored.dir_status("sub"), None);
        assert_eq!(only_ignored.tree_marked_count(), 0);
    }

    #[test]
    fn gs13_priority_and_case_folding() {
        let raw = concat!(
            "? Src/Dup.rs\0",
            "1 R. N... 100644 100644 100644 aaa bbb src/dup.rs\0",
            "1 A. N... 000000 100644 100644 000 bbb SRC/DUP.RS\0",
            "1 .M N... 100644 100644 100644 aaa bbb Src/dup.Rs\0",
            "! src/dup.rs\0",
        );
        let st = status_of(raw.as_bytes());
        assert_eq!(st.dirty_count, 1);
        assert_eq!(st.file_status(r"SRC\DUP.RS"), Some(FileStatus::Modified));
        assert_eq!(st.file_status("src/dup.rs"), Some(FileStatus::Modified));

        // 競合は Modified より優先
        let raw2 = concat!(
            "1 .M N... 100644 100644 100644 aaa bbb src/Foo.rs\0",
            "u UU N... 100644 100644 100644 100644 aaa bbb ccc src/foo.rs\0",
            "1 .M N... 100644 100644 100644 aaa bbb SRC/FOO.RS\0",
        );
        let st2 = status_of(raw2.as_bytes());
        assert_eq!(st2.dirty_count, 1);
        assert_eq!(st2.file_status("src/foo.rs"), Some(FileStatus::Conflict));
    }

    #[test]
    fn gs14_subfolder_workspace_prefix() {
        let raw = concat!(
            "# branch.oid 1111111111111111\0",
            "# branch.head main\0",
            "1 .M N... 100644 100644 100644 aaa bbb Crates/App/src/Main.rs\0",
            "1 .M N... 100644 100644 100644 aaa bbb crates/core/src/lib.rs\0",
            "? crates/app/tmp/\0",
            "! crates/app/target/\0",
            "! other/target/\0",
        );
        let st = status_sub(raw.as_bytes(), "Crates/App/");
        assert_eq!(st.ws_prefix, "Crates/App/");
        // ワークスペース外の変更もリポジトリ全体件数に含める
        assert_eq!(st.dirty_count, 3);
        assert_eq!(st.file_status("src/main.rs"), Some(FileStatus::Modified));
        assert_eq!(st.file_status("crates/core/src/lib.rs"), None);
        assert_eq!(st.dir_status("src"), Some(DirStatus::Changed));
        assert_eq!(st.dir_status("tmp"), Some(DirStatus::Untracked));
        assert_eq!(st.file_status("tmp/x.txt"), Some(FileStatus::Untracked));
        assert_eq!(st.dir_status("target"), Some(DirStatus::Ignored));
        assert_eq!(st.file_status("target/a.exe"), Some(FileStatus::Ignored));
        // 元の大小文字を保ってリポジトリ相対パスへ戻す
        assert_eq!(
            st.repo_rel_for_ws_rel(r"src\Main.rs"),
            "Crates/App/src/Main.rs"
        );

        // 親ディレクトリが無視されているサブフォルダを開いた場合
        let st_ign = status_sub(b"! target/\0", "target/debug/");
        assert_eq!(st_ign.dir_status(""), Some(DirStatus::Ignored));
        assert_eq!(st_ign.file_status("app.exe"), Some(FileStatus::Ignored));
        assert_eq!(st_ign.dir_status("deps"), Some(DirStatus::Ignored));
    }

    #[test]
    fn gs15_unicode_spaces_and_symbols_in_paths() {
        let raw = concat!(
            "1 .M N... 100644 100644 100644 aaa bbb ドキュメント/設計 (案) #1.md\0",
            "?  leading space/file [a+b].txt\0",
        );
        let st = status_of(raw.as_bytes());
        assert_eq!(st.dirty_count, 2);
        assert_eq!(
            st.file_status("ドキュメント/設計 (案) #1.md"),
            Some(FileStatus::Modified)
        );
        assert_eq!(
            st.file_status(" leading space/file [a+b].txt"),
            Some(FileStatus::Untracked)
        );
        assert_eq!(st.dir_status("ドキュメント"), Some(DirStatus::Changed));
    }

    #[test]
    fn gs16_malformed_truncated_and_non_utf8_do_not_panic() {
        let mut raw = Vec::new();
        raw.extend_from_slice(b"# branch.head main\0");
        raw.extend_from_slice(b"# branch.ab +bad -nope\0");
        raw.extend_from_slice(b"1 .M short\0");
        raw.extend_from_slice(b"1 X N... 100644 100644 100644 aaa bbb bad_xy.rs\0");
        raw.extend_from_slice(b"2 R. short\0");
        raw.extend_from_slice(b"u UU short\0");
        raw.extend_from_slice(b"? \xFF\xFE/bad_utf8.txt\0");
        raw.extend_from_slice(b"1 .M N... 100644 100644 100644 aaa bbb ok.rs\0");
        raw.extend_from_slice(b"? partial_cut");

        // truncated = true のときは未終端の末尾断片を捨てる
        let st = parse_status(
            &raw,
            PathBuf::from(r"C:\repo"),
            PathBuf::from(r"C:\repo\.git"),
            "",
            RepoOperation::None,
            true,
        );
        assert!(st.truncated);
        assert_eq!(st.branch.name, "main");
        assert_eq!(st.branch.ahead, 0);
        assert_eq!(st.branch.behind, 0);
        assert_eq!(st.file_status("ok.rs"), Some(FileStatus::Modified));
        assert_eq!(st.file_status("partial_cut"), None);
    }

    #[test]
    fn gd01_to_gd08_parse_diff_hunks() {
        let cases: &[(&str, &[u8], &[DiffHunk])] = &[
            ("GD01 empty", b"", &[]),
            (
                "GD02 added multi",
                b"@@ -5,0 +6,3 @@\n+a\n+b\n+c\n",
                &[DiffHunk {
                    kind: HunkKind::Added,
                    start: 5,
                    count: 3,
                }],
            ),
            (
                "GD03 added single omitted count",
                b"@@ -5,0 +6 @@ fn f()\r\n+a\r\n",
                &[DiffHunk {
                    kind: HunkKind::Added,
                    start: 5,
                    count: 1,
                }],
            ),
            (
                "GD04 deleted after line 9",
                b"@@ -10,2 +10,0 @@\n-x\n-y\n",
                &[DiffHunk {
                    kind: HunkKind::Deleted,
                    start: 10,
                    count: 0,
                }],
            ),
            (
                "GD05 deleted at top of file",
                b"@@ -1,3 +0,0 @@\n-a\n-b\n-c\n",
                &[DiffHunk {
                    kind: HunkKind::Deleted,
                    start: 0,
                    count: 0,
                }],
            ),
            (
                "GD06 modified multi",
                b"@@ -3,2 +3,4 @@\n-a\n-b\n+1\n+2\n+3\n+4\n",
                &[DiffHunk {
                    kind: HunkKind::Modified,
                    start: 2,
                    count: 4,
                }],
            ),
            (
                "GD07 modified single omitted both",
                b"@@ -3 +3 @@\n-a\n+b\n",
                &[DiffHunk {
                    kind: HunkKind::Modified,
                    start: 2,
                    count: 1,
                }],
            ),
            (
                "GD08 ignore binary, body lines, malformed, non-utf8",
                b"diff --git a/f b/f\nBinary files a/f and b/f differ\n+@@ -1,0 +1,2 @@\n-@@ -2 +2 @@\n@@ -bad +1 @@\n@@ -99999999999999999999999999 +1 @@\n@@ -1,0 +1,0 @@\n\xFF\xFE\n@@ -2 +2 @@ ctx\n+ok\n",
                &[DiffHunk {
                    kind: HunkKind::Modified,
                    start: 1,
                    count: 1,
                }],
            ),
        ];
        for &(label, raw, expected) in cases {
            assert_eq!(parse_diff_hunks(raw), expected, "{label}");
        }
    }

    #[test]
    fn gd09_jump_target_and_wrap() {
        assert_eq!(jump_target(&[], 0, true), None);
        assert_eq!(jump_target(&[], 0, false), None);

        let hunks = [
            DiffHunk {
                kind: HunkKind::Deleted,
                start: 0,
                count: 0,
            }, // jump_line = 0
            DiffHunk {
                kind: HunkKind::Added,
                start: 5,
                count: 2,
            }, // jump_line = 5
            DiffHunk {
                kind: HunkKind::Deleted,
                start: 10,
                count: 0,
            }, // jump_line = 9
            DiffHunk {
                kind: HunkKind::Modified,
                start: 20,
                count: 3,
            }, // jump_line = 20
        ];
        let cases: &[(usize, bool, Option<usize>)] = &[
            (0, true, Some(5)),
            (4, true, Some(5)),
            (5, true, Some(9)),
            (9, true, Some(20)),
            (20, true, Some(0)), // 末尾から先頭へ循環
            (99, true, Some(0)), // 末尾超過から先頭へ循環
            (99, false, Some(20)),
            (20, false, Some(9)),
            (9, false, Some(5)),
            (6, false, Some(5)),
            (5, false, Some(0)),
            (0, false, Some(20)), // 先頭から末尾へ循環
        ];
        for &(cur, next, expected) in cases {
            assert_eq!(
                jump_target(&hunks, cur, next),
                expected,
                "cur={cur}, next={next}"
            );
        }
    }

    #[test]
    fn gd10_shift_hunks() {
        let base = vec![
            DiffHunk {
                kind: HunkKind::Deleted,
                start: 0,
                count: 0,
            },
            DiffHunk {
                kind: HunkKind::Added,
                start: 5,
                count: 3,
            },
            DiffHunk {
                kind: HunkKind::Deleted,
                start: 10,
                count: 0,
            },
            DiffHunk {
                kind: HunkKind::Modified,
                start: 12,
                count: 4,
            },
        ];

        // delta == 0 は無変更
        let mut h = base.clone();
        shift_hunks(&mut h, 3, 0);
        assert_eq!(h, base);

        // 先頭付近の挿入: 以降のハンクが +2
        let mut h = base.clone();
        shift_hunks(&mut h, 2, 2);
        assert_eq!(
            h,
            vec![
                DiffHunk {
                    kind: HunkKind::Deleted,
                    start: 0,
                    count: 0
                },
                DiffHunk {
                    kind: HunkKind::Added,
                    start: 7,
                    count: 3
                },
                DiffHunk {
                    kind: HunkKind::Deleted,
                    start: 12,
                    count: 0
                },
                DiffHunk {
                    kind: HunkKind::Modified,
                    start: 14,
                    count: 4
                },
            ]
        );

        // ハンク範囲内の挿入: Added(5, 3) の行 6 に 2 行挿入 -> Added(5, 5)、以降 +2
        let mut h = base.clone();
        shift_hunks(&mut h, 6, 2);
        assert_eq!(
            h,
            vec![
                DiffHunk {
                    kind: HunkKind::Deleted,
                    start: 0,
                    count: 0
                },
                DiffHunk {
                    kind: HunkKind::Added,
                    start: 5,
                    count: 5
                },
                DiffHunk {
                    kind: HunkKind::Deleted,
                    start: 12,
                    count: 0
                },
                DiffHunk {
                    kind: HunkKind::Modified,
                    start: 14,
                    count: 4
                },
            ]
        );

        // ハンク範囲内の部分削除: Modified(12, 4) の行 13..15 (2行) 削除 -> Modified(12, 2)
        let mut h = base.clone();
        shift_hunks(&mut h, 13, -2);
        assert_eq!(
            h[3],
            DiffHunk {
                kind: HunkKind::Modified,
                start: 12,
                count: 2
            }
        );

        // ハンク先頭に重なる削除: Added(5, 3) に対し 3..7 (4行) 削除 -> start=3, count=1 (行7のみ残る)
        let mut h = vec![DiffHunk {
            kind: HunkKind::Added,
            start: 5,
            count: 3,
        }];
        shift_hunks(&mut h, 3, -4);
        assert_eq!(
            h,
            vec![DiffHunk {
                kind: HunkKind::Added,
                start: 3,
                count: 1
            }]
        );

        // ハンク全体を覆う削除は除去、Deleted 境界はアンダーフローせず del_start へ寄る
        let mut h = base.clone();
        shift_hunks(&mut h, 0, -11);
        assert_eq!(
            h,
            vec![
                DiffHunk {
                    kind: HunkKind::Deleted,
                    start: 0,
                    count: 0
                },
                DiffHunk {
                    kind: HunkKind::Deleted,
                    start: 0,
                    count: 0
                },
                DiffHunk {
                    kind: HunkKind::Modified,
                    start: 1,
                    count: 4
                },
            ]
        );
    }

    #[test]
    fn gt01_to_gt05_git_trigger_paths() {
        let dir_cases: &[(&str, bool)] = &[
            // GT01
            ("HEAD", true),
            ("head", true),
            ("index", true),
            ("INDEX", true),
            ("MERGE_HEAD", true),
            ("REBASE_HEAD", true),
            ("CHERRY_PICK_HEAD", true),
            ("REVERT_HEAD", true),
            ("packed-refs", true),
            ("/HEAD", true),
            (r"\index", true),
            // GT02
            ("refs/heads/main", true),
            (r"refs\remotes\origin\main", true),
            ("REFS/TAGS/v1.0", true),
            // GT03
            ("rebase-merge/msgnum", true),
            (r"rebase-apply\next", true),
            // GT04
            ("objects/ab/cdef0123", false),
            ("logs/HEAD", false),
            ("COMMIT_EDITMSG", false),
            ("index.lock", false),
            ("HEAD.lock", false),
            ("config", false),
            ("FETCH_HEAD", false),
            ("", false),
        ];
        for &(path, expected) in dir_cases {
            assert_eq!(is_git_dir_trigger_path(path), expected, "dir path: {path}");
            assert_eq!(is_git_trigger_path(path), expected, "alias: {path}");
        }

        // GT05
        let ws_cases: &[(&str, bool)] = &[
            (".git/HEAD", true),
            (r".GIT\refs\heads\main", true),
            (r"\.git\index", true),
            (".git/rebase-merge/msgnum", true),
            (".git/objects/ab/cd", false),
            (".git/index.lock", false),
            (".gitignore", false),
            (".git", false),
            (".git/", false),
            ("sub/.git/HEAD", false),
        ];
        for &(path, expected) in ws_cases {
            assert_eq!(is_dot_git_trigger(path), expected, "ws path: {path}");
        }
    }

    #[test]
    fn gt06_format_status_bar_and_badges() {
        let cases: &[(BranchInfo, usize, &str)] = &[
            (
                BranchInfo {
                    name: "main".into(),
                    ..Default::default()
                },
                0,
                "main",
            ),
            (
                BranchInfo {
                    name: "main".into(),
                    ..Default::default()
                },
                3,
                "main *3",
            ),
            (
                BranchInfo {
                    name: "main".into(),
                    ahead: 2,
                    behind: 1,
                    ..Default::default()
                },
                3,
                "main *3 ↑2 ↓1",
            ),
            (
                BranchInfo {
                    name: "a1b2c3d".into(),
                    detached: true,
                    ..Default::default()
                },
                0,
                "a1b2c3d (detached)",
            ),
            (
                BranchInfo {
                    name: "main".into(),
                    operation: RepoOperation::Merge,
                    ..Default::default()
                },
                2,
                "main (マージ中) *2",
            ),
            (
                BranchInfo {
                    name: "main".into(),
                    operation: RepoOperation::Rebase,
                    ..Default::default()
                },
                0,
                "main (リベース中)",
            ),
            (
                BranchInfo {
                    name: "main".into(),
                    operation: RepoOperation::CherryPick,
                    ..Default::default()
                },
                0,
                "main (チェリーピック中)",
            ),
            (
                BranchInfo {
                    name: "main".into(),
                    operation: RepoOperation::Revert,
                    ..Default::default()
                },
                0,
                "main (リバート中)",
            ),
            (
                BranchInfo {
                    name: "feat\x1b[31m\u{202E}bad".into(),
                    ..Default::default()
                },
                0,
                "feat\\u{001B}[31m\\u{202E}bad",
            ),
        ];
        for (branch, dirty, expected) in cases {
            assert_eq!(format_status_bar(branch, *dirty), *expected);
        }

        assert_eq!(RepoOperation::None.probe_name(), "none");
        assert_eq!(RepoOperation::Merge.probe_name(), "merge");
        assert_eq!(RepoOperation::Rebase.probe_name(), "rebase");
        assert_eq!(RepoOperation::CherryPick.probe_name(), "cherry_pick");
        assert_eq!(RepoOperation::Revert.probe_name(), "revert");

        assert_eq!(FileStatus::Conflict.badge(), Some("C"));
        assert_eq!(FileStatus::Modified.badge(), Some("M"));
        assert_eq!(FileStatus::Added.badge(), Some("A"));
        assert_eq!(FileStatus::Renamed.badge(), Some("R"));
        assert_eq!(FileStatus::Untracked.badge(), Some("U"));
        assert_eq!(FileStatus::Ignored.badge(), None);

        assert_eq!(DirStatus::Conflict.badge(), Some("C"));
        assert_eq!(DirStatus::Changed.badge(), Some("●"));
        assert_eq!(DirStatus::Untracked.badge(), Some("U"));
        assert_eq!(DirStatus::Ignored.badge(), None);
    }

    #[test]
    fn parse_rev_parse_cases() {
        // ルート直下（相対 .git、空 prefix）
        let out = parse_rev_parse(b"C:/work/repo\n.git\n\n", Path::new(r"C:\work\repo")).unwrap();
        assert_eq!(out.0, PathBuf::from(r"C:\work\repo"));
        assert_eq!(out.1, PathBuf::from(r"C:\work\repo\.git"));
        assert_eq!(out.2, "");

        // サブフォルダ（CRLF・相対 ../../.git・prefix 正規化）
        let out = parse_rev_parse(
            b"C:/work/repo\r\n../../.git\r\ncrates\\app\r\n",
            Path::new(r"C:\work\repo\crates\app"),
        )
        .unwrap();
        assert_eq!(out.0, PathBuf::from(r"C:\work\repo"));
        assert_eq!(out.1, PathBuf::from(r"C:\work\repo\.git"));
        assert_eq!(out.2, "crates/app/");

        // Worktree（絶対 git_dir・2 行出力）
        let out = parse_rev_parse(
            b"C:/work/wt\nC:/work/repo/.git/worktrees/wt\n",
            Path::new(r"C:\work\wt"),
        )
        .unwrap();
        assert_eq!(out.0, PathBuf::from(r"C:\work\wt"));
        assert_eq!(out.1, PathBuf::from(r"C:\work\repo\.git\worktrees\wt"));
        assert_eq!(out.2, "");

        // 空・不足出力は None
        assert_eq!(parse_rev_parse(b"", Path::new(r"C:\work")), None);
        assert_eq!(
            parse_rev_parse(b"C:/work/repo\n", Path::new(r"C:\work")),
            None
        );
        assert_eq!(parse_rev_parse(b"\n.git\n", Path::new(r"C:\work")), None);
    }

    #[test]
    fn needs_diff_rules() {
        let raw = concat!(
            "# branch.oid 1111111111111111\0",
            "# branch.head main\0",
            "1 .M N... 100644 100644 100644 aaa bbb src/mod.rs\0",
            "1 A. N... 000000 100644 100644 000 bbb src/add.rs\0",
            "2 R. N... 100644 100644 100644 aaa bbb R100 src/ren.rs\0src/old.rs\0",
            "u UU N... 100644 100644 100644 100644 aaa bbb ccc src/conf.rs\0",
            "? src/untracked.rs\0",
            "! src/ignored.rs\0",
        );
        let st = status_of(raw.as_bytes());
        assert!(st.needs_diff("src/mod.rs"));
        assert!(st.needs_diff(r"SRC\MOD.RS"));
        assert!(st.needs_diff("src/add.rs"));
        assert!(st.needs_diff("src/ren.rs"));
        assert!(st.needs_diff("src/conf.rs"));
        assert!(!st.needs_diff("src/untracked.rs"));
        assert!(!st.needs_diff("src/ignored.rs"));
        assert!(!st.needs_diff("src/clean.rs"));

        // 初期コミット前は Added 等でも false
        let init_raw = concat!(
            "# branch.oid (initial)\0",
            "# branch.head main\0",
            "1 A. N... 000000 100644 100644 000 bbb src/add.rs\0",
        );
        let st_init = status_of(init_raw.as_bytes());
        assert!(!st_init.needs_diff("src/add.rs"));
    }

    // ---- ユニファイド差分パース単体テスト（UD01〜UD08）------------------------

    #[test]
    fn ud01_empty_and_newlines_only() {
        let cases: &[(&str, &[u8])] = &[
            ("empty", b""),
            ("single lf", b"\n"),
            ("crlf only", b"\r\n\r\n"),
            ("mixed cr lf", b"\r\n\n\r"),
        ];
        for &(label, raw) in cases {
            assert_eq!(
                parse_unified_diff(raw, false),
                UnifiedDiff::Empty,
                "{label}"
            );
        }
    }

    #[test]
    fn ud02_standard_unified_diff_headers_and_two_hunks() {
        let raw = concat!(
            "diff --git a/src/lib.rs b/src/lib.rs\n",
            "old mode 100644\n",
            "new mode 100755\n",
            "index 1111111..2222222\n",
            "--- a/src/lib.rs\n",
            "+++ b/src/lib.rs\n",
            "@@ -1,3 +1,4 @@ fn first()\n",
            " ctx1\n",
            "-old1\n",
            "+new1\n",
            "+new2\n",
            "@@ -10,2 +11,2 @@ fn second()\n",
            "-old2\n",
            "+new3\n",
            "\\ No newline at end of file\n",
        );
        let parsed = parse_unified_diff(raw.as_bytes(), false);
        let UnifiedDiff::Text {
            text,
            line_kinds,
            hunk_lines,
            truncated,
        } = parsed
        else {
            panic!("expected UnifiedDiff::Text");
        };
        assert!(!truncated);
        assert!(!text.ends_with('\n'), "trailing single LF must be trimmed");
        assert_eq!(
            line_kinds,
            vec![
                DiffLineKind::Header,  // 0: diff --git
                DiffLineKind::Header,  // 1: old mode
                DiffLineKind::Header,  // 2: new mode
                DiffLineKind::Header,  // 3: index
                DiffLineKind::Header,  // 4: --- a/src/lib.rs
                DiffLineKind::Header,  // 5: +++ b/src/lib.rs
                DiffLineKind::Hunk,    // 6: @@ -1,3 +1,4 @@
                DiffLineKind::Context, // 7:  ctx1
                DiffLineKind::Deleted, // 8: -old1
                DiffLineKind::Added,   // 9: +new1
                DiffLineKind::Added,   // 10: +new2
                DiffLineKind::Hunk,    // 11: @@ -10,2 +11,2 @@
                DiffLineKind::Deleted, // 12: -old2
                DiffLineKind::Added,   // 13: +new3
                DiffLineKind::Header,  // 14: \ No newline at end of file
            ]
        );
        assert_eq!(hunk_lines, vec![6, 11]);
        let buf = Buffer::from_text(&text, crate::buffer::Eol::Lf);
        assert_eq!(buf.line_count(), line_kinds.len());
    }

    #[test]
    fn ud03_header_vs_body_plus_minus_and_meta_headers() {
        let raw = concat!(
            "diff --git a/old.rs b/new.rs\n",
            "similarity index 90%\n",
            "rename from old.rs\n",
            "rename to new.rs\n",
            "new file mode 100644\n",
            "deleted file mode 100644\n",
            "copy from a.rs\n",
            "copy to b.rs\n",
            "--- a/old.rs\n",
            "+++ b/new.rs\n",
            "@@ -1,3 +1,3 @@\n",
            "---body_no_space\n",
            "+++body_no_space\n",
            "--two_minus\n",
            "++two_plus\n",
            "-\n",
            "+\n",
            " context\n",
        );
        let UnifiedDiff::Text {
            line_kinds,
            hunk_lines,
            ..
        } = parse_unified_diff(raw.as_bytes(), false)
        else {
            panic!("expected UnifiedDiff::Text");
        };
        assert_eq!(
            line_kinds,
            vec![
                DiffLineKind::Header,  // diff --git
                DiffLineKind::Header,  // similarity index
                DiffLineKind::Header,  // rename from
                DiffLineKind::Header,  // rename to
                DiffLineKind::Header,  // new file mode
                DiffLineKind::Header,  // deleted file mode
                DiffLineKind::Header,  // copy from
                DiffLineKind::Header,  // copy to
                DiffLineKind::Header,  // --- a/old.rs
                DiffLineKind::Header,  // +++ b/new.rs
                DiffLineKind::Hunk,    // @@ -1,3 +1,3 @@
                DiffLineKind::Deleted, // ---body_no_space
                DiffLineKind::Added,   // +++body_no_space
                DiffLineKind::Deleted, // --two_minus
                DiffLineKind::Added,   // ++two_plus
                DiffLineKind::Deleted, // -
                DiffLineKind::Added,   // +
                DiffLineKind::Context, //  context
            ]
        );
        assert_eq!(hunk_lines, vec![10]);
    }

    #[test]
    fn ud04_and_ud05_binary_detection() {
        let cases: &[(&str, &[u8])] = &[
            (
                "UD04 Binary files differ",
                b"diff --git a/img.png b/img.png\nindex 111..222 100644\nBinary files a/img.png and b/img.png differ\n",
            ),
            (
                "UD04 Binary files differ CRLF",
                b"diff --git a/a.bin b/a.bin\r\nBinary files a/a.bin and b/a.bin differ\r\n",
            ),
            (
                "UD04 GIT binary patch",
                b"diff --git a/a.bin b/a.bin\nGIT binary patch\nliteral 4\n",
            ),
            ("UD05 NUL byte in diff", b"@@ -1 +1 @@\n+abc\0def\n"),
            ("UD05 single NUL", b"\0"),
        ];
        for &(label, raw) in cases {
            assert_eq!(
                parse_unified_diff(raw, false),
                UnifiedDiff::Binary,
                "{label}"
            );
        }
    }

    #[test]
    fn ud06_truncated_incomplete_utf8_tail_and_notice() {
        // 3 バイト文字「あ」(E3 81 82) の末尾 1 バイト欠損
        let mut raw = b"@@ -1 +1 @@\n+\xE3\x81\x82".to_vec();
        raw.extend_from_slice(&[0xE3, 0x81]);
        let UnifiedDiff::Text {
            text,
            line_kinds,
            hunk_lines,
            truncated,
        } = parse_unified_diff(&raw, true)
        else {
            panic!("expected UnifiedDiff::Text");
        };
        assert!(truncated);
        assert_eq!(text, format!("@@ -1 +1 @@\n+あ\n{DIFF_TRUNCATED_NOTICE}"));
        assert_eq!(
            line_kinds,
            vec![
                DiffLineKind::Hunk,
                DiffLineKind::Added,
                DiffLineKind::Header,
            ]
        );
        assert_eq!(hunk_lines, vec![0]);

        // 4 バイト絵文字 (F0 9F 98 80) の先頭 2 バイトのみ・末尾改行なし
        let mut raw4 = b"+ok".to_vec();
        raw4.extend_from_slice(&[0xF0, 0x9F]);
        let UnifiedDiff::Text {
            text: text4,
            line_kinds: kinds4,
            truncated: trunc4,
            ..
        } = parse_unified_diff(&raw4, true)
        else {
            panic!("expected UnifiedDiff::Text");
        };
        assert!(trunc4);
        assert_eq!(text4, format!("+ok\n{DIFF_TRUNCATED_NOTICE}"));
        assert_eq!(kinds4, vec![DiffLineKind::Added, DiffLineKind::Header]);

        // 末尾が完全な改行で打ち切られた場合も余分な空行を挟まない
        let UnifiedDiff::Text {
            text: text_nl,
            line_kinds: kinds_nl,
            ..
        } = parse_unified_diff(b"+line\n", true)
        else {
            panic!("expected UnifiedDiff::Text");
        };
        assert_eq!(text_nl, format!("+line\n{DIFF_TRUNCATED_NOTICE}"));
        assert_eq!(kinds_nl, vec![DiffLineKind::Added, DiffLineKind::Header]);

        // 不完全 UTF-8 バイト列のみでもパニックせず案内行 1 行になる
        let UnifiedDiff::Text {
            text: text_only_bad,
            line_kinds: kinds_only_bad,
            ..
        } = parse_unified_diff(&[0xE3, 0x81], true)
        else {
            panic!("expected UnifiedDiff::Text");
        };
        assert_eq!(text_only_bad, DIFF_TRUNCATED_NOTICE);
        assert_eq!(kinds_only_bad, vec![DiffLineKind::Header]);
    }

    #[test]
    fn ud07_crlf_normalization() {
        let raw = b"diff --git a/x b/x\r\n@@ -1,2 +1,2 @@\r\n-old\r\n+new\r\n ctx\n";
        let UnifiedDiff::Text {
            text,
            line_kinds,
            hunk_lines,
            truncated,
        } = parse_unified_diff(raw, false)
        else {
            panic!("expected UnifiedDiff::Text");
        };
        assert!(!truncated);
        assert!(!text.contains('\r'));
        assert_eq!(
            text,
            "diff --git a/x b/x\n@@ -1,2 +1,2 @@\n-old\n+new\n ctx"
        );
        assert_eq!(
            line_kinds,
            vec![
                DiffLineKind::Header,
                DiffLineKind::Hunk,
                DiffLineKind::Deleted,
                DiffLineKind::Added,
                DiffLineKind::Context,
            ]
        );
        assert_eq!(hunk_lines, vec![1]);
        assert_eq!(
            Buffer::from_text(&text, crate::buffer::Eol::Lf).line_count(),
            line_kinds.len()
        );
    }

    #[test]
    fn ud08_jump_line_list_forward_backward_wrap_empty_single() {
        assert_eq!(jump_line_list(&[], 0, true), None);
        assert_eq!(jump_line_list(&[], 0, false), None);

        let single = [7usize];
        for (cur, next, want) in [
            (0, true, Some(7)),
            (7, true, Some(7)),
            (12, true, Some(7)),
            (0, false, Some(7)),
            (7, false, Some(7)),
            (12, false, Some(7)),
        ] {
            assert_eq!(jump_line_list(&single, cur, next), want);
        }

        let lines = [2usize, 10, 25];
        let cases: &[(usize, bool, Option<usize>)] = &[
            (0, true, Some(2)),
            (2, true, Some(10)),
            (5, true, Some(10)),
            (10, true, Some(25)),
            (25, true, Some(2)),
            (99, true, Some(2)),
            (99, false, Some(25)),
            (25, false, Some(10)),
            (15, false, Some(10)),
            (10, false, Some(2)),
            (2, false, Some(25)),
            (0, false, Some(25)),
        ];
        for &(cur, next, want) in cases {
            assert_eq!(
                jump_line_list(&lines, cur, next),
                want,
                "cur={cur}, next={next}"
            );
        }
    }

    // ---- コンフリクト検出・移動・解決単体テスト（CF01〜CF12, CF14）-----------

    fn buf_lf(s: &str) -> Buffer {
        Buffer::from_text(s, crate::buffer::Eol::Lf)
    }

    fn apply_resolve(text: &str, block_idx: usize, choice: ConflictChoice) -> String {
        let mut buf = buf_lf(text);
        let blocks = scan_conflicts(&buf);
        let (start, end, rep) = resolve_conflict_edit(&buf, &blocks[block_idx], choice);
        buf.replace(start..end, &rep);
        buf.text_range(0..buf.len())
    }

    #[test]
    fn cf01_no_conflicts() {
        for text in ["", "hello\nworld\n", "line1\r\nline2\r\n"] {
            let buf = buf_lf(text);
            let blocks = scan_conflicts(&buf);
            assert!(blocks.is_empty());
            assert_eq!(conflict_at_line(&blocks, 0), None);
            assert_eq!(conflict_row_kind(&blocks, 0), None);
            assert_eq!(jump_conflict(&blocks, 0, true), None);
            assert_eq!(jump_conflict(&blocks, 0, false), None);
        }
    }

    #[test]
    fn cf02_standard_two_way_conflict() {
        let text = "top\n<<<<<<< HEAD\na\nb\n=======\nc\n>>>>>>> feat\nbot\n";
        let buf = buf_lf(text);
        let blocks = scan_conflicts(&buf);
        assert_eq!(
            blocks,
            vec![ConflictBlock {
                start_line: 1,
                base_line: None,
                sep_line: 4,
                end_line: 6,
            }]
        );
        let expected_kinds = [
            None,                            // 0: top
            Some(ConflictRowKind::Marker),   // 1: <<<<<<< HEAD
            Some(ConflictRowKind::Current),  // 2: a
            Some(ConflictRowKind::Current),  // 3: b
            Some(ConflictRowKind::Marker),   // 4: =======
            Some(ConflictRowKind::Incoming), // 5: c
            Some(ConflictRowKind::Marker),   // 6: >>>>>>> feat
            None,                            // 7: bot
        ];
        for (line, want) in expected_kinds.into_iter().enumerate() {
            assert_eq!(conflict_row_kind(&blocks, line), want, "line {line}");
            assert_eq!(conflict_at_line(&blocks, line).is_some(), want.is_some());
        }
    }

    #[test]
    fn cf03_diff3_conflict() {
        let text = concat!(
            "<<<<<<< HEAD\n",
            "ours\n",
            "||||||| merged common ancestors\n",
            "base1\n",
            "base2\n",
            "=======\n",
            "theirs\n",
            ">>>>>>> branch\n",
        );
        let buf = buf_lf(text);
        let blocks = scan_conflicts(&buf);
        assert_eq!(
            blocks,
            vec![ConflictBlock {
                start_line: 0,
                base_line: Some(2),
                sep_line: 5,
                end_line: 7,
            }]
        );
        let expected = [
            Some(ConflictRowKind::Marker),   // 0
            Some(ConflictRowKind::Current),  // 1
            Some(ConflictRowKind::Marker),   // 2
            Some(ConflictRowKind::Base),     // 3
            Some(ConflictRowKind::Base),     // 4
            Some(ConflictRowKind::Marker),   // 5
            Some(ConflictRowKind::Incoming), // 6
            Some(ConflictRowKind::Marker),   // 7
            None,                            // 8
        ];
        for (line, want) in expected.into_iter().enumerate() {
            assert_eq!(conflict_row_kind(&blocks, line), want, "line {line}");
        }
    }

    #[test]
    fn cf04_multiple_conflicts_and_jump_wrap() {
        let text = concat!(
            "line0\n",        // 0
            "<<<<<<< A\n",    // 1
            "a1\n",           // 2
            "=======\n",      // 3
            "b1\n",           // 4
            ">>>>>>> B\n",    // 5
            "mid\n",          // 6
            "<<<<<<< C\n",    // 7
            "c1\n",           // 8
            "||||||| base\n", // 9
            "o1\n",           // 10
            "=======\n",      // 11
            "d1\n",           // 12
            ">>>>>>> D\n",    // 13
        );
        let buf = buf_lf(text);
        let blocks = scan_conflicts(&buf);
        assert_eq!(blocks.len(), 2);
        assert!(blocks[0].end_line < blocks[1].start_line);
        assert_eq!(conflict_at_line(&blocks, 3), Some(&blocks[0]));
        assert_eq!(conflict_at_line(&blocks, 6), None);
        assert_eq!(conflict_at_line(&blocks, 10), Some(&blocks[1]));

        let jump_cases: &[(usize, bool, Option<usize>)] = &[
            (0, true, Some(1)),
            (1, true, Some(7)),
            (4, true, Some(7)),
            (7, true, Some(1)),
            (13, true, Some(1)),
            (13, false, Some(7)),
            (8, false, Some(7)),
            (7, false, Some(1)),
            (5, false, Some(1)),
            (1, false, Some(7)),
            (0, false, Some(7)),
        ];
        for &(cur, next, want) in jump_cases {
            assert_eq!(
                jump_conflict(&blocks, cur, next),
                want,
                "cur={cur}, next={next}"
            );
        }
    }

    #[test]
    fn cf05_unclosed_conflicts_ignored() {
        let cases = [
            "<<<<<<< HEAD\na\n=======\nb\n",
            "<<<<<<< HEAD\na\n",
            "<<<<<<< HEAD\na\n||||||| base\nb\n",
            "=======\nb\n>>>>>>> feat\n",
            ">>>>>>> feat\n",
        ];
        for text in cases {
            assert!(scan_conflicts(&buf_lf(text)).is_empty(), "text={text:?}");
        }
    }

    #[test]
    fn cf06_unclosed_followed_by_valid_conflict() {
        // InCurrent / InBase / InIncoming の各状態から新しい <<<<<<< で再開するケース
        let cases: &[(&str, &str, ConflictBlock)] = &[
            (
                "restart from InCurrent",
                "<<<<<<< orphan\na\n<<<<<<< real\nc\n=======\ni\n>>>>>>> end\n",
                ConflictBlock {
                    start_line: 2,
                    base_line: None,
                    sep_line: 4,
                    end_line: 6,
                },
            ),
            (
                "restart from InBase",
                "<<<<<<< orphan\n||||||| b\n<<<<<<< real\nc\n=======\ni\n>>>>>>> end\n",
                ConflictBlock {
                    start_line: 2,
                    base_line: None,
                    sep_line: 4,
                    end_line: 6,
                },
            ),
            (
                "restart from InIncoming",
                "<<<<<<< orphan\na\n=======\nb\n<<<<<<< real\nc\n||||||| base\no\n=======\ni\n>>>>>>> end\n",
                ConflictBlock {
                    start_line: 4,
                    base_line: Some(6),
                    sep_line: 8,
                    end_line: 10,
                },
            ),
        ];
        for (label, text, expected) in cases {
            assert_eq!(scan_conflicts(&buf_lf(text)), vec![*expected], "{label}");
        }
    }

    #[test]
    fn cf07_indented_inline_and_nonstandard_markers_not_detected() {
        let cases = [
            "  <<<<<<< HEAD\na\n  =======\nb\n  >>>>>>> feat\n",
            "foo <<<<<<< HEAD\na\n=======\nb\n>>>>>>> feat\n",
            "<<<<<<<< HEAD\na\n=======\nb\n>>>>>>> feat\n",
            "<<<<<<<HEAD\na\n=======\nb\n>>>>>>> feat\n",
            "<<<<<<< HEAD\na\n======= \nb\n>>>>>>> feat\n",
            "<<<<<<< HEAD\na\n========\nb\n>>>>>>> feat\n",
            "<<<<<<< HEAD\na\n=======\nb\n>>>>>>>feat\n",
            "<<<<<<< HEAD\na\n=======\nb\n>>>>>>>> feat\n",
        ];
        for text in cases {
            assert!(scan_conflicts(&buf_lf(text)).is_empty(), "text={text:?}");
        }
    }

    #[test]
    fn cf08_resolve_lf_and_multibyte_utf8() {
        let text = "先頭\n<<<<<<< HEAD\n現在1\n現在2\n=======\n取込🎉\n>>>>>>> feat\n末尾\n";
        let cases = [
            (ConflictChoice::Current, "先頭\n現在1\n現在2\n末尾\n"),
            (ConflictChoice::Incoming, "先頭\n取込🎉\n末尾\n"),
            (ConflictChoice::Both, "先頭\n現在1\n現在2\n取込🎉\n末尾\n"),
        ];
        for (choice, want) in cases {
            assert_eq!(apply_resolve(text, 0, choice), want, "{choice:?}");
        }
    }

    #[test]
    fn cf09_resolve_preserves_crlf() {
        let text = "top\r\n<<<<<<< HEAD\r\nc1\r\nc2\r\n=======\r\ni1\r\n>>>>>>> feat\r\nbot\r\n";
        let cases = [
            (ConflictChoice::Current, "top\r\nc1\r\nc2\r\nbot\r\n"),
            (ConflictChoice::Incoming, "top\r\ni1\r\nbot\r\n"),
            (ConflictChoice::Both, "top\r\nc1\r\nc2\r\ni1\r\nbot\r\n"),
        ];
        for (choice, want) in cases {
            assert_eq!(apply_resolve(text, 0, choice), want, "{choice:?}");
        }
    }

    #[test]
    fn cf10_resolve_diff3_strips_base_in_all_choices() {
        let text_lf = concat!(
            "a\n",
            "<<<<<<< HEAD\n",
            "ours\n",
            "||||||| base\n",
            "orig1\n",
            "orig2\n",
            "=======\n",
            "theirs\n",
            ">>>>>>> feat\n",
            "z\n",
        );
        for (choice, want) in [
            (ConflictChoice::Current, "a\nours\nz\n"),
            (ConflictChoice::Incoming, "a\ntheirs\nz\n"),
            (ConflictChoice::Both, "a\nours\ntheirs\nz\n"),
        ] {
            assert_eq!(apply_resolve(text_lf, 0, choice), want, "lf {choice:?}");
        }

        let text_crlf =
            "<<<<<<< HEAD\r\nours\r\n||||||| base\r\norig\r\n=======\r\ntheirs\r\n>>>>>>> feat\r\n";
        for (choice, want) in [
            (ConflictChoice::Current, "ours\r\n"),
            (ConflictChoice::Incoming, "theirs\r\n"),
            (ConflictChoice::Both, "ours\r\ntheirs\r\n"),
        ] {
            assert_eq!(apply_resolve(text_crlf, 0, choice), want, "crlf {choice:?}");
        }
    }

    #[test]
    fn cf11_resolve_empty_sides_leave_no_extra_blank_lines() {
        // Current が 0 行
        let cur_empty = "top\n<<<<<<< HEAD\n=======\ninc\n>>>>>>> feat\nbot\n";
        assert_eq!(
            apply_resolve(cur_empty, 0, ConflictChoice::Current),
            "top\nbot\n"
        );
        assert_eq!(
            apply_resolve(cur_empty, 0, ConflictChoice::Incoming),
            "top\ninc\nbot\n"
        );
        assert_eq!(
            apply_resolve(cur_empty, 0, ConflictChoice::Both),
            "top\ninc\nbot\n"
        );

        // Incoming が 0 行
        let inc_empty = "top\n<<<<<<< HEAD\ncur\n=======\n>>>>>>> feat\nbot\n";
        assert_eq!(
            apply_resolve(inc_empty, 0, ConflictChoice::Current),
            "top\ncur\nbot\n"
        );
        assert_eq!(
            apply_resolve(inc_empty, 0, ConflictChoice::Incoming),
            "top\nbot\n"
        );
        assert_eq!(
            apply_resolve(inc_empty, 0, ConflictChoice::Both),
            "top\ncur\nbot\n"
        );

        // 両方 0 行
        let both_empty = "top\n<<<<<<< HEAD\n=======\n>>>>>>> feat\nbot\n";
        assert_eq!(
            apply_resolve(both_empty, 0, ConflictChoice::Both),
            "top\nbot\n"
        );
    }

    #[test]
    fn cf12_resolve_file_start_and_eof_with_and_without_trailing_eol() {
        let cases: &[(&str, &str, ConflictChoice, &str)] = &[
            // 先頭〜末尾（末尾 LF あり）
            (
                "whole file LF current",
                "<<<<<<< HEAD\ncur\n=======\ninc\n>>>>>>> feat\n",
                ConflictChoice::Current,
                "cur\n",
            ),
            (
                "whole file LF empty side",
                "<<<<<<< HEAD\n=======\ninc\n>>>>>>> feat\n",
                ConflictChoice::Current,
                "",
            ),
            // 先頭〜末尾（末尾改行なし）
            (
                "whole file no-eol current",
                "<<<<<<< HEAD\ncur\n=======\ninc\n>>>>>>> feat",
                ConflictChoice::Current,
                "cur",
            ),
            (
                "whole file no-eol incoming",
                "<<<<<<< HEAD\ncur\n=======\ninc\n>>>>>>> feat",
                ConflictChoice::Incoming,
                "inc",
            ),
            (
                "whole file no-eol both",
                "<<<<<<< HEAD\ncur\n=======\ninc\n>>>>>>> feat",
                ConflictChoice::Both,
                "cur\ninc",
            ),
            (
                "whole file no-eol CRLF both",
                "<<<<<<< HEAD\r\ncur\r\n=======\r\ninc\r\n>>>>>>> feat",
                ConflictChoice::Both,
                "cur\r\ninc",
            ),
            (
                "whole file no-eol empty side",
                "<<<<<<< HEAD\n=======\ninc\n>>>>>>> feat",
                ConflictChoice::Current,
                "",
            ),
            // 前行あり＋最終行（末尾改行なし）
            (
                "after line eof no-eol current",
                "top\n<<<<<<< HEAD\ncur\n=======\ninc\n>>>>>>> feat",
                ConflictChoice::Current,
                "top\ncur",
            ),
            (
                "after line eof no-eol empty side LF",
                "top\n<<<<<<< HEAD\n=======\ninc\n>>>>>>> feat",
                ConflictChoice::Current,
                "top",
            ),
            (
                "after line eof no-eol empty side CRLF",
                "top\r\n<<<<<<< HEAD\r\n=======\r\ninc\r\n>>>>>>> feat",
                ConflictChoice::Current,
                "top",
            ),
            // 前行あり＋最終行（末尾改行あり）＋空側
            (
                "after line eof with-eol empty side",
                "top\n<<<<<<< HEAD\n=======\ninc\n>>>>>>> feat\n",
                ConflictChoice::Current,
                "top\n",
            ),
            // 最終行（末尾改行なし）で採用側が 1 行の空行を持つ場合
            (
                "after line eof no-eol single blank line in current",
                "top\n<<<<<<< HEAD\n\n=======\ninc\n>>>>>>> feat",
                ConflictChoice::Current,
                "top\n",
            ),
        ];
        for &(label, text, choice, want) in cases {
            assert_eq!(apply_resolve(text, 0, choice), want, "{label}");
        }
    }

    #[test]
    fn cf14_line_might_be_conflict_marker() {
        let cases: &[(&str, bool)] = &[
            ("<<<<<<<", true),
            ("<<<<<<< HEAD", true),
            ("<<<<<<<\tHEAD", true),
            ("<<<<<<< HEAD\r\n", true),
            ("<<<<<<< HEAD\n", true),
            ("|||||||", true),
            ("||||||| base", true),
            ("|||||||\tbase\r\n", true),
            ("=======", true),
            ("=======\n", true),
            ("=======\r\n", true),
            (">>>>>>>", true),
            (">>>>>>> feat", true),
            (">>>>>>>\tfeat\n", true),
            // 偽陽性にならないケース
            ("", false),
            ("normal code", false),
            ("<<<<<<", false),
            ("<<<<<<<<", false),
            ("<<<<<<<HEAD", false),
            ("  <<<<<<< HEAD", false),
            ("||||||", false),
            ("|||||||base", false),
            ("======", false),
            ("======= ", false),
            ("=======\t", false),
            ("========", false),
            (">>>>>>", false),
            (">>>>>>>feat", false),
            (">>>>>>>>", false),
        ];
        for &(line, want) in cases {
            assert_eq!(line_might_be_conflict_marker(line), want, "line={line:?}");
        }
    }

    // ---- ソース管理パネル・ブランチ操作（単位 #23：SC01〜SC10 / BR01〜BR10）----

    #[test]
    fn sc01_clean_repo_has_zero_capacity_changes() {
        let st = status_of(
            b"# branch.oid 1111111111111111111111111111111111111111\0# branch.head main\0",
        );
        assert!(st.changes.is_empty());
        assert_eq!(st.changes.capacity(), 0);
        assert_eq!(st.staged_count(), 0);
        assert_eq!(st.unstaged_count(), 0);
        assert_eq!(st.conflict_count(), 0);
        assert!(!st.has_staged());
        assert!(!st.has_conflicts_entries());
        assert!(!st.is_staged_ws_rel("a.rs"));
        assert!(!st.is_unstaged_ws_rel("a.rs"));
        assert!(!st.can_discard_ws_rel("a.rs"));
    }

    #[test]
    fn sc02_to_sc08_porcelain_change_entries_and_helpers() {
        // SC02: 1 M.
        let st = status_of(
            concat!(
                "# branch.oid 1111\0# branch.head main\0",
                "1 M. N... 100644 100644 100644 aaa bbb src/Staged.rs\0",
            )
            .as_bytes(),
        );
        assert_eq!(st.staged_count(), 1);
        assert_eq!(st.unstaged_count(), 0);
        assert!(st.has_staged());
        assert!(st.is_staged_ws_rel("SRC\\staged.rs"));
        assert!(!st.is_unstaged_ws_rel("src/Staged.rs"));
        assert!(st.can_discard_ws_rel("src/Staged.rs"));
        assert_eq!(
            st.changes,
            vec![ChangeEntry {
                section: ChangeSection::Staged,
                kind: ChangeKind::Modified,
                repo_rel: "src/Staged.rs".into(),
                ws_rel: "src/Staged.rs".into(),
                is_dir: false,
                tracked_in_head: true,
            }]
        );

        // SC03: 1 .M
        let st = status_of(
            concat!(
                "# branch.oid 1111\0# branch.head main\0",
                "1 .M N... 100644 100644 100644 aaa bbb src/Work.rs\0",
            )
            .as_bytes(),
        );
        assert_eq!(st.staged_count(), 0);
        assert_eq!(st.unstaged_count(), 1);
        assert!(!st.has_staged());
        assert!(!st.is_staged_ws_rel("src/Work.rs"));
        assert!(st.is_unstaged_ws_rel("src/work.rs"));
        assert!(st.can_discard_ws_rel("src/Work.rs"));
        assert_eq!(st.changes[0].section, ChangeSection::Unstaged);
        assert_eq!(st.changes[0].kind, ChangeKind::Modified);
        assert!(st.changes[0].tracked_in_head);

        // SC04: 1 MM
        let st = status_of(
            concat!(
                "# branch.oid 1111\0# branch.head main\0",
                "1 MM N... 100644 100644 100644 aaa bbb both.rs\0",
            )
            .as_bytes(),
        );
        assert_eq!(st.staged_count(), 1);
        assert_eq!(st.unstaged_count(), 1);
        assert!(st.is_staged_ws_rel("both.rs"));
        assert!(st.is_unstaged_ws_rel("both.rs"));
        assert!(st.can_discard_ws_rel("both.rs"));
        assert_eq!(st.changes.len(), 2);
        assert_eq!(st.changes[0].section, ChangeSection::Staged);
        assert_eq!(st.changes[1].section, ChangeSection::Unstaged);
        assert!(st.changes[0].tracked_in_head && st.changes[1].tracked_in_head);

        // SC05: 1 A. / 1 AM
        let st = status_of(
            concat!(
                "# branch.oid 1111\0# branch.head main\0",
                "1 A. N... 000000 100644 100644 000 bbb added.rs\0",
                "1 AM N... 000000 100644 100644 000 bbb added_mod.rs\0",
            )
            .as_bytes(),
        );
        assert_eq!(st.staged_count(), 2);
        assert_eq!(st.unstaged_count(), 1);
        assert!(!st.can_discard_ws_rel("added.rs"));
        assert!(!st.can_discard_ws_rel("added_mod.rs"));
        assert_eq!(
            st.changes,
            vec![
                ChangeEntry {
                    section: ChangeSection::Staged,
                    kind: ChangeKind::Added,
                    repo_rel: "added.rs".into(),
                    ws_rel: "added.rs".into(),
                    is_dir: false,
                    tracked_in_head: false,
                },
                ChangeEntry {
                    section: ChangeSection::Staged,
                    kind: ChangeKind::Added,
                    repo_rel: "added_mod.rs".into(),
                    ws_rel: "added_mod.rs".into(),
                    is_dir: false,
                    tracked_in_head: false,
                },
                ChangeEntry {
                    section: ChangeSection::Unstaged,
                    kind: ChangeKind::Modified,
                    repo_rel: "added_mod.rs".into(),
                    ws_rel: "added_mod.rs".into(),
                    is_dir: false,
                    tracked_in_head: false,
                },
            ]
        );

        // SC06: 1 D. / 1 .D
        let st = status_of(
            concat!(
                "# branch.oid 1111\0# branch.head main\0",
                "1 D. N... 100644 000000 000000 aaa 000 del_staged.rs\0",
                "1 .D N... 100644 100644 000000 aaa aaa del_work.rs\0",
            )
            .as_bytes(),
        );
        assert_eq!(st.staged_count(), 1);
        assert_eq!(st.unstaged_count(), 1);
        assert!(st.can_discard_ws_rel("del_staged.rs"));
        assert!(st.can_discard_ws_rel("del_work.rs"));
        assert_eq!(st.changes[0].kind, ChangeKind::Deleted);
        assert_eq!(st.changes[0].section, ChangeSection::Staged);
        assert_eq!(st.changes[1].kind, ChangeKind::Deleted);
        assert_eq!(st.changes[1].section, ChangeSection::Unstaged);

        // SC07: 2 R. / 2 RM
        let st = status_of(
            concat!(
                "# branch.oid 1111\0# branch.head main\0",
                "2 R. N... 100644 100644 100644 aaa bbb R100 ren.rs\0old1.rs\0",
                "2 RM N... 100644 100644 100644 aaa bbb R90 ren_mod.rs\0old2.rs\0",
            )
            .as_bytes(),
        );
        assert_eq!(st.staged_count(), 2);
        assert_eq!(st.unstaged_count(), 1);
        assert!(!st.can_discard_ws_rel("ren.rs"));
        assert!(!st.can_discard_ws_rel("ren_mod.rs"));
        assert_eq!(st.changes[0].kind, ChangeKind::Renamed);
        assert_eq!(st.changes[0].ws_rel, "ren.rs");
        assert_eq!(st.changes[1].kind, ChangeKind::Renamed);
        assert_eq!(st.changes[1].ws_rel, "ren_mod.rs");
        assert_eq!(st.changes[2].kind, ChangeKind::Modified);
        assert_eq!(st.changes[2].section, ChangeSection::Unstaged);

        // SC08: u UU（Conflict セクションが Staged / Unstaged より先頭に整列される）
        let st = status_of(
            concat!(
                "# branch.oid 1111\0# branch.head main\0",
                "1 .M N... 100644 100644 100644 aaa bbb z_work.rs\0",
                "1 M. N... 100644 100644 100644 aaa bbb m_staged.rs\0",
                "u UU N... 100644 100644 100644 100644 aaa bbb ccc c_conflict.rs\0",
            )
            .as_bytes(),
        );
        assert_eq!(st.conflict_count(), 1);
        assert!(st.has_conflicts_entries());
        assert!(!st.can_discard_ws_rel("c_conflict.rs"));
        assert_eq!(st.changes[0].section, ChangeSection::Conflict);
        assert_eq!(st.changes[0].kind, ChangeKind::Conflict);
        assert!(!st.changes[0].tracked_in_head);
        assert_eq!(st.changes[1].section, ChangeSection::Staged);
        assert_eq!(st.changes[2].section, ChangeSection::Unstaged);

        // ChangeKind::badge
        assert_eq!(ChangeKind::Modified.badge(), "M");
        assert_eq!(ChangeKind::Added.badge(), "A");
        assert_eq!(ChangeKind::Deleted.badge(), "D");
        assert_eq!(ChangeKind::Renamed.badge(), "R");
        assert_eq!(ChangeKind::Untracked.badge(), "U");
        assert_eq!(ChangeKind::Conflict.badge(), "C");
    }

    #[test]
    fn sc09_untracked_file_dir_and_ignored_excluded() {
        let raw = concat!(
            "# branch.oid 1111\0# branch.head main\0",
            "? New.rs\0",
            "? Dir/\0",
            "! ignored.log\0",
            "! target/\0",
        );
        let st = status_of(raw.as_bytes());
        assert_eq!(st.unstaged_count(), 2);
        assert_eq!(st.staged_count(), 0);
        assert_eq!(
            st.changes,
            vec![
                ChangeEntry {
                    section: ChangeSection::Unstaged,
                    kind: ChangeKind::Untracked,
                    repo_rel: "Dir".into(),
                    ws_rel: "Dir".into(),
                    is_dir: true,
                    tracked_in_head: false,
                },
                ChangeEntry {
                    section: ChangeSection::Unstaged,
                    kind: ChangeKind::Untracked,
                    repo_rel: "New.rs".into(),
                    ws_rel: "New.rs".into(),
                    is_dir: false,
                    tracked_in_head: false,
                },
            ]
        );
        assert!(!st.can_discard_ws_rel("New.rs"));
        assert!(!st.can_discard_ws_rel("Dir"));
    }

    #[test]
    fn sc10_subfolder_workspace_and_initial_commit() {
        let raw = concat!(
            "# branch.oid 1111\0# branch.head main\0",
            "1 .M N... 100644 100644 100644 aaa bbb other/outside.rs\0",
            "1 .M N... 100644 100644 100644 aaa bbb Sub/Src/App.rs\0",
            "? Sub/NewDir/\0",
            "? other/untracked.txt\0",
        );
        let st = status_sub(raw.as_bytes(), "sub/");
        assert_eq!(st.changes.len(), 2);
        assert_eq!(
            st.changes,
            vec![
                ChangeEntry {
                    section: ChangeSection::Unstaged,
                    kind: ChangeKind::Untracked,
                    repo_rel: "Sub/NewDir".into(),
                    ws_rel: "NewDir".into(),
                    is_dir: true,
                    tracked_in_head: false,
                },
                ChangeEntry {
                    section: ChangeSection::Unstaged,
                    kind: ChangeKind::Modified,
                    repo_rel: "Sub/Src/App.rs".into(),
                    ws_rel: "Src/App.rs".into(),
                    is_dir: false,
                    tracked_in_head: true,
                },
            ]
        );

        // 初期コミット前（branch.initial == true）は全項目 tracked_in_head = false
        let raw_init = concat!(
            "# branch.oid (initial)\0# branch.head main\0",
            "1 A. N... 000000 100644 100644 000 bbb sub/a.rs\0",
            "1 AM N... 000000 100644 100644 000 bbb sub/am.rs\0",
            "1 .M N... 100644 100644 100644 aaa bbb sub/b.rs\0",
            "? sub/u.rs\0",
        );
        let st_init = status_sub(raw_init.as_bytes(), "sub/");
        assert!(st_init.branch.initial);
        assert_eq!(st_init.changes.len(), 5);
        assert!(st_init.changes.iter().all(|c| !c.tracked_in_head));
        assert!(!st_init.can_discard_ws_rel("a.rs"));
        assert!(!st_init.can_discard_ws_rel("am.rs"));
        assert!(!st_init.can_discard_ws_rel("b.rs"));
        // 作業ツリー破棄（checkout --）はインデックス基準のため AM/.M は可、A./? は不可
        assert!(!st_init.can_discard_worktree_ws_rel("a.rs"));
        assert!(st_init.can_discard_worktree_ws_rel("am.rs"));
        assert!(st_init.can_discard_worktree_ws_rel("b.rs"));
        assert!(!st_init.can_discard_worktree_ws_rel("u.rs"));

        // 競合ファイルは作業ツリー破棄でも必ず不可
        let raw_conf = concat!(
            "# branch.oid 1111\0# branch.head main\0",
            "u UU N... 100644 100644 100644 100644 aaa bbb ccc conf.rs\0",
            "1 MM N... 100644 100644 100644 aaa bbb both.rs\0",
            "1 M. N... 100644 100644 100644 aaa bbb staged.rs\0",
        );
        let st_conf = status_sub(raw_conf.as_bytes(), "");
        assert!(!st_conf.can_discard_worktree_ws_rel("conf.rs"));
        assert!(st_conf.can_discard_worktree_ws_rel("both.rs"));
        assert!(!st_conf.can_discard_worktree_ws_rel("staged.rs"));
    }

    #[test]
    fn br01_to_br03_parse_branches() {
        // BR01: current 先頭、残りは大文字小文字非区別昇順（同順は辞書順）
        let list = parse_branches(b" \tfeat/a\n*\tmain\n \tAlpha\n \talpha\n");
        assert_eq!(
            list,
            vec![
                BranchItem {
                    name: "main".into(),
                    current: true,
                },
                BranchItem {
                    name: "Alpha".into(),
                    current: false,
                },
                BranchItem {
                    name: "alpha".into(),
                    current: false,
                },
                BranchItem {
                    name: "feat/a".into(),
                    current: false,
                },
            ]
        );

        // BR02: 空出力および Detached HEAD（* なし）
        let empty = parse_branches(b"");
        assert!(empty.is_empty());
        assert_eq!(empty.capacity(), 0);

        let detached = parse_branches(b" \tzebra\n \tAlpha\n \tbeta\n");
        assert_eq!(
            detached,
            vec![
                BranchItem {
                    name: "Alpha".into(),
                    current: false,
                },
                BranchItem {
                    name: "beta".into(),
                    current: false,
                },
                BranchItem {
                    name: "zebra".into(),
                    current: false,
                },
            ]
        );

        // BR03: CRLF・タブ欠損行・空行・空ブランチ名を安全に無視
        let messy = b"\r\nmalformed_line\r\n \t\r\n*\tmain\r\n \tdev\r\n\n";
        assert_eq!(
            parse_branches(messy),
            vec![
                BranchItem {
                    name: "main".into(),
                    current: true,
                },
                BranchItem {
                    name: "dev".into(),
                    current: false,
                },
            ]
        );
    }

    #[test]
    fn br04_to_br07_validate_branch_name() {
        // BR04: 正常系
        for ok in [
            "main",
            "feature/login",
            "fix-123",
            "v0.1.0",
            "日本語ブランチ",
            "a/b.lock2",
        ] {
            assert!(validate_branch_name(ok), "expected valid: {ok:?}");
        }
        assert!(validate_branch_name(&"a".repeat(255)));

        // BR05: 先頭 -・単独 @・空・256 B 超
        for ng in ["-b", "--force", "@", ""] {
            assert!(!validate_branch_name(ng), "expected invalid: {ng:?}");
        }
        assert!(!validate_branch_name(&"a".repeat(256)));

        // BR06: 禁止記号・制御文字・空白
        for ng in [
            "a b", "a\0b", "a\nb", "a\tb", "a\x1fb", "a\x7fb", "a~1", "a^1", "a:b", "a?b", "a*b",
            "a[b", "a\\b", "a@{0}", "a..b", "a//b",
        ] {
            assert!(!validate_branch_name(ng), "expected invalid: {ng:?}");
        }

        // BR07: / と . と .lock 境界
        for ng in [
            "/a", "a/", ".a", "a.", "a/.b", "a.lock", "a/b.lock", "a.lock/b",
        ] {
            assert!(!validate_branch_name(ng), "expected invalid: {ng:?}");
        }
    }

    #[test]
    fn br08_filter_branches() {
        let branches = vec![
            BranchItem {
                name: "main".into(),
                current: true,
            },
            BranchItem {
                name: "feature/login".into(),
                current: false,
            },
            BranchItem {
                name: "hotfix/FEAT-2".into(),
                current: false,
            },
        ];
        assert_eq!(filter_branches(&branches, ""), vec![0, 1, 2]);
        assert_eq!(filter_branches(&branches, "FEAT"), vec![1, 2]);
        assert_eq!(
            filter_branches(&branches, "nonexistent"),
            Vec::<usize>::new()
        );
    }

    #[test]
    fn br09_validate_commit_message() {
        assert_eq!(
            validate_commit_message("  fix bug  "),
            Some("fix bug".to_string())
        );
        assert_eq!(validate_commit_message("   "), None);
        assert_eq!(validate_commit_message(""), None);
        assert_eq!(validate_commit_message("a\nb"), None);
        assert_eq!(validate_commit_message("a\r\nb"), None);
        assert_eq!(validate_commit_message("a\0b"), None);
        assert_eq!(validate_commit_message("\nfix"), None);

        let exact_500 = "あ".repeat(500);
        assert_eq!(validate_commit_message(&exact_500), Some(exact_500));
        let over_500 = "あ".repeat(501);
        assert_eq!(validate_commit_message(&over_500), None);
    }

    #[test]
    fn br10_diff_scope_tab_suffix() {
        assert_eq!(DiffScope::default(), DiffScope::Head);
        assert_eq!(DiffScope::Head.tab_suffix(), "（差分）");
        assert_eq!(DiffScope::Staged.tab_suffix(), "（ステージ差分）");
        assert_eq!(DiffScope::Unstaged.tab_suffix(), "（作業差分）");
        assert_eq!(DiffScope::History.tab_suffix(), "（履歴）");
        assert_eq!(DiffScope::Blame.tab_suffix(), "（Blame）");
        let oid = CommitOid::parse("0123456789abcdef").unwrap();
        assert_eq!(DiffScope::Commit(oid).tab_suffix(), "（差分）");
        assert_eq!(DiffScope::Commit(oid).format_tab_suffix(), "（01234567）");
        assert_eq!(
            DiffScope::Commit(CommitOid::EMPTY).format_tab_suffix(),
            "（差分）"
        );
        assert_eq!(DiffScope::History.format_tab_suffix(), "（履歴）");
        assert_eq!(DiffScope::Blame.format_tab_suffix(), "（Blame）");

        assert!(DiffScope::Head.uses_diff_colors());
        assert!(DiffScope::Staged.uses_diff_colors());
        assert!(DiffScope::Unstaged.uses_diff_colors());
        assert!(DiffScope::Commit(oid).uses_diff_colors());
        assert!(!DiffScope::History.uses_diff_colors());
        assert!(!DiffScope::Blame.uses_diff_colors());

        assert!(!DiffScope::Head.supports_commit_drilldown());
        assert!(!DiffScope::Staged.supports_commit_drilldown());
        assert!(!DiffScope::Unstaged.supports_commit_drilldown());
        assert!(!DiffScope::Commit(oid).supports_commit_drilldown());
        assert!(DiffScope::History.supports_commit_drilldown());
        assert!(DiffScope::Blame.supports_commit_drilldown());

        assert_eq!(DiffScope::Head.probe_view_name(), "diff");
        assert_eq!(DiffScope::Staged.probe_view_name(), "diff");
        assert_eq!(DiffScope::Unstaged.probe_view_name(), "diff");
        assert_eq!(DiffScope::History.probe_view_name(), "history");
        assert_eq!(DiffScope::Blame.probe_view_name(), "blame");
        assert_eq!(DiffScope::Commit(oid).probe_view_name(), "commit_diff");
    }

    // ---- 単位 #24（T002）：CommitOid / Stash / FileLog / Blame --------------

    #[test]
    fn oid01_to_oid06_commit_oid_parse_and_layout() {
        // OID01: 固定サイズ 41 B と EMPTY / Default
        assert_eq!(std::mem::size_of::<CommitOid>(), 41);
        assert_eq!(CommitOid::default(), CommitOid::EMPTY);
        assert!(CommitOid::EMPTY.is_empty());
        assert_eq!(CommitOid::EMPTY.as_str(), "");
        assert_eq!(CommitOid::EMPTY.short(), "");

        // OID02: 7 桁〜40 桁の有効な小文字・大文字 16 進
        let o7 = CommitOid::parse("1234567").unwrap();
        assert!(!o7.is_empty());
        assert_eq!(o7.as_str(), "1234567");
        assert_eq!(o7.short(), "1234567");

        let o40_str = "0123456789abcdefABCDEF0123456789abcdef01";
        let o40 = CommitOid::parse(o40_str).unwrap();
        assert_eq!(o40.as_str(), o40_str);
        assert_eq!(o40.short(), "01234567");

        // OID03: 全 '0'（7 桁・40 桁）は未コミット扱いとして None
        assert_eq!(CommitOid::parse("0000000"), None);
        assert_eq!(
            CommitOid::parse("0000000000000000000000000000000000000000"),
            None
        );

        // OID04〜OID06: 長さ境界・空白・ハイフン・改行・非 ASCII・非 16 進を拒否
        let invalid = [
            "",
            "123456",
            "0123456789abcdef0123456789abcdef012345678",
            " 1234567",
            "1234567 ",
            "-1234567",
            "1234567\n",
            "1234567\0",
            "123456g",
            "１２３４５６７",
            "HEAD~10",
        ];
        for s in invalid {
            assert_eq!(CommitOid::parse(s), None, "should reject {s:?}");
        }
    }

    #[test]
    fn st01_to_st08_stash_validation_parse_and_filter() {
        // ST01〜ST03: validate_stash_ref
        for ok in ["stash@{0}", "stash@{1}", "stash@{42}", "stash@{999999}"] {
            assert!(validate_stash_ref(ok), "should accept {ok:?}");
        }
        for ng in [
            "",
            "stash@{}",
            "stash@{1234567}",
            "stash@{-1}",
            "-stash@{0}",
            "stash@{0} extra",
            " stash@{0}",
            "stash@{0a}",
            "stash@{０}",
            "refs/stash",
            "--all",
        ] {
            assert!(!validate_stash_ref(ng), "should reject {ng:?}");
        }

        // ST04〜ST05: validate_stash_message
        assert!(validate_stash_message(""));
        assert!(validate_stash_message("   "));
        assert!(validate_stash_message("WIP: login form"));
        assert!(validate_stash_message(&"あ".repeat(500)));
        assert!(!validate_stash_message(&"あ".repeat(501)));
        assert!(!validate_stash_message("line1\nline2"));
        assert!(!validate_stash_message("line1\rline2"));
        assert!(!validate_stash_message("a\0b"));

        // ST06〜ST07: parse_stash_list（CRLF 混在・不正行スキップ・タブ含むメッセージ・日付 16 文字）
        let raw = concat!(
            "stash@{0}\t2026-12-18 12:34:56 +0900\tOn main: fix\ttab\r\n",
            "invalid@{1}\t2026-12-18 10:00:00 +0900\tignored\n",
            "malformed_no_tabs\n",
            "\n",
            "stash@{1}\t2026-12-17 09:05:11 -0500\tWIP on feat/auth: login\n",
        );
        let stashes = parse_stash_list(raw.as_bytes());
        assert_eq!(stashes.len(), 2);
        assert_eq!(
            stashes[0],
            StashEntry {
                reference: "stash@{0}".into(),
                date: "2026-12-18 12:34".into(),
                message: "On main: fix\ttab".into(),
            }
        );
        assert_eq!(
            stashes[1],
            StashEntry {
                reference: "stash@{1}".into(),
                date: "2026-12-17 09:05".into(),
                message: "WIP on feat/auth: login".into(),
            }
        );

        // ST08: filter_stashes（空／空白のみ・大文字小文字非区別・reference / message 一致）
        assert_eq!(filter_stashes(&stashes, ""), vec![0, 1]);
        assert_eq!(filter_stashes(&stashes, "   \t "), vec![0, 1]);
        assert_eq!(filter_stashes(&stashes, "LOGIN"), vec![1]);
        assert_eq!(filter_stashes(&stashes, "STASH@{0}"), vec![0]);
        assert_eq!(filter_stashes(&stashes, "on"), vec![0, 1]);
        assert_eq!(filter_stashes(&stashes, "nonexistent"), Vec::<usize>::new());
    }

    #[test]
    fn hl01_to_hl06_file_log_parse_and_format() {
        // HL01〜HL02: parse_file_log（正常・CRLF・不正 OID・フィールド不足スキップ・タブ含む件名）
        let raw = concat!(
            "1111111111111111111111111111111111111111\t1111111\t2026-12-18\tAlice\tfeat: add\thistory\r\n",
            "0000000000000000000000000000000000000000\t0000000\t2026-12-18\tZero\tinvalid\n",
            "bad_oid\tbad\t2026-12-18\tBob\tinvalid\n",
            "missing\tfields\n",
            "2222222222222222222222222222222222222222\t\t2026-12-17\tBob\u{202E}X\tfix\x07bell\n",
        );
        let entries = parse_file_log(raw.as_bytes());
        assert_eq!(entries.len(), 2);
        assert_eq!(
            entries[0].oid,
            CommitOid::parse("1111111111111111111111111111111111111111").unwrap()
        );
        assert_eq!(entries[0].short_oid, "1111111");
        assert_eq!(entries[0].subject, "feat: add\thistory");
        // short_oid が空の場合は oid.short() へフォールバック
        assert_eq!(entries[1].short_oid, "22222222");

        // HL03〜HL05: format_file_history（ヘッダ 3 行・行数一致・Bidi/制御文字エスケープ）
        let (text, oids) = format_file_history("src/a\u{202E}.rs", &entries, false);
        let lines: Vec<&str> = text.split('\n').collect();
        assert_eq!(lines.len(), oids.len());
        assert_eq!(lines.len(), 5);
        assert_eq!(lines[0], "# ファイル履歴: src/a\\u{202E}.rs（2 件）");
        assert!(lines[1].starts_with("# コミット行で Enter"));
        assert_eq!(lines[2], "");
        assert_eq!(oids[0], CommitOid::EMPTY);
        assert_eq!(oids[1], CommitOid::EMPTY);
        assert_eq!(oids[2], CommitOid::EMPTY);
        assert_eq!(oids[3], entries[0].oid);
        assert_eq!(oids[4], entries[1].oid);
        assert!(lines[3].contains("1111111 "));
        assert!(lines[3].contains("Alice"));
        assert!(lines[3].contains("feat: add\\u{0009}history"));
        assert!(lines[4].contains("Bob\\u{202E}X"));
        assert!(lines[4].contains("fix\\u{0007}bell"));

        // HL06: truncated == true と entries 空ケース
        let (text_trunc, oids_trunc) = format_file_history("src/lib.rs", &entries, true);
        let lines_trunc: Vec<&str> = text_trunc.split('\n').collect();
        assert_eq!(lines_trunc.len(), oids_trunc.len());
        assert_eq!(lines_trunc.len(), 7);
        assert_eq!(lines_trunc[5], "");
        assert_eq!(lines_trunc[6], GIT_VIEW_TRUNCATED_NOTICE);
        assert_eq!(oids_trunc[5], CommitOid::EMPTY);
        assert_eq!(oids_trunc[6], CommitOid::EMPTY);

        let (text_empty, oids_empty) = format_file_history("empty.rs", &[], false);
        assert_eq!(text_empty.split('\n').count(), oids_empty.len());
        assert_eq!(oids_empty.len(), 3);
    }

    #[test]
    fn bl01_to_bl08_blame_date_parse_and_format() {
        // BL01〜BL03: parse_tz_offset & unix_secs_to_ymd（エポック・うるう年・TZ 繰り上がり・負タイムスタンプ）
        assert_eq!(parse_tz_offset("+0900"), 9 * 3600);
        assert_eq!(parse_tz_offset("-0530"), -(5 * 3600 + 30 * 60));
        assert_eq!(parse_tz_offset("+0000"), 0);
        assert_eq!(parse_tz_offset("invalid"), 0);
        assert_eq!(parse_tz_offset("+2500"), 0);
        assert_eq!(parse_tz_offset("+0960"), 0);

        assert_eq!(unix_secs_to_ymd(0, 0), "1970-01-01");
        assert_eq!(unix_secs_to_ymd(-1, 0), "1969-12-31");
        assert_eq!(unix_secs_to_ymd(16 * 3600, 9 * 3600), "1970-01-02");
        assert_eq!(unix_secs_to_ymd(951_782_400, 0), "2000-02-29");
        assert_eq!(unix_secs_to_ymd(1_709_164_800, 0), "2024-02-29");
        assert_eq!(unix_secs_to_ymd(1_709_251_200, 0), "2024-03-01");

        // BL04〜BL06: parse_blame_porcelain（同一コミットのキャッシュ補完・未コミット・CRLF・空行）
        let h1 = "abcdef0123456789abcdef0123456789abcdef01";
        let h0 = "0000000000000000000000000000000000000000";
        let raw = format!(
            concat!(
                "{h1} 1 1 2\n",
                "author A\u{202E}B\n",
                "author-mail <alice@example.com>\n",
                "author-time 1709164800\n",
                "author-tz +0900\n",
                "committer Alice\n",
                "summary init\n",
                "filename src/main.rs\n",
                "\tfn main() {{\r\n",
                "{h1} 2 2\n",
                "\t    println!(\"hi\");\n",
                "{h0} 3 3 1\n",
                "author Not Committed Yet\n",
                "author-time 1709251200\n",
                "author-tz +0000\n",
                "filename src/main.rs\n",
                "\t// wip\n",
                "{h1} 4 4\n",
                "\t\n",
            ),
            h1 = h1,
            h0 = h0,
        );
        let parsed = parse_blame_porcelain(raw.as_bytes());
        assert_eq!(parsed.len(), 4);
        let oid1 = CommitOid::parse(h1).unwrap();
        assert_eq!(parsed[0].oid, oid1);
        assert_eq!(parsed[0].date, "2024-02-29");
        assert_eq!(parsed[0].author, "A\u{202E}B");
        assert_eq!(parsed[0].content, "fn main() {");
        // 2 回目はメタ省略だがキャッシュから復元
        assert_eq!(parsed[1].oid, oid1);
        assert_eq!(parsed[1].date, "2024-02-29");
        assert_eq!(parsed[1].author, "A\u{202E}B");
        assert_eq!(parsed[1].content, "    println!(\"hi\");");
        // 未コミット行
        assert_eq!(parsed[2].oid, CommitOid::EMPTY);
        assert_eq!(parsed[2].content, "// wip");
        // 空のソース行
        assert_eq!(parsed[3].oid, oid1);
        assert_eq!(parsed[3].content, "");

        // BL07〜BL08: format_blame（元ファイルと 1 対 1 対応・未コミット表示・制御文字無害化・打ち切り）
        let (text, oids) = format_blame(&parsed, false);
        let lines: Vec<&str> = text.split('\n').collect();
        assert_eq!(lines.len(), 4);
        assert_eq!(oids, vec![oid1, oid1, CommitOid::EMPTY, oid1]);
        assert!(lines[0].starts_with("abcdef01 2024-02-29 "));
        assert!(!lines[0].contains('\u{202E}'));
        assert!(lines[0].contains("A\\u{202E}B"));
        assert!(lines[0].ends_with(" | fn main() {"));
        assert!(lines[1].ends_with(" |     println!(\"hi\");"));
        assert!(lines[2].starts_with("00000000 (未コミット)"));
        assert!(lines[2].ends_with(" | // wip"));
        assert!(lines[3].ends_with(" | "));

        // タブ等のソース内容は保持しつつ CJK 幅・長大作者名切り詰め・打ち切り行を確認
        let with_tab = vec![
            BlameLine {
                oid: oid1,
                date: "2026-12-18".into(),
                author: "山田太郎".into(),
                content: "\tlet x = 1;".into(),
            },
            BlameLine {
                oid: oid1,
                date: "2026-12-18".into(),
                author: "VeryLongAuthorName".into(),
                content: "let y = 2;".into(),
            },
        ];
        let (t_trunc, o_trunc) = format_blame(&with_tab, true);
        let lt: Vec<&str> = t_trunc.split('\n').collect();
        assert_eq!(lt.len(), 3);
        assert_eq!(o_trunc, vec![oid1, oid1, CommitOid::EMPTY]);
        assert_eq!(lt[0], "abcdef01 2026-12-18 山田太郎     | \tlet x = 1;");
        assert_eq!(lt[1], "abcdef01 2026-12-18 VeryLongAuth | let y = 2;");
        assert_eq!(lt[2], GIT_VIEW_TRUNCATED_NOTICE);

        // 空入力
        let (t_empty, o_empty) = format_blame(&[], false);
        assert!(t_empty.is_empty());
        assert!(o_empty.is_empty());
    }
}
