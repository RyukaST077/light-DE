//! ファイル名の一覧（NAME_INDEX、M-011 §4.7、R-07、M-10、M-25、S-17、S-32、A-006）。
//!
//! 一覧は不変の塊（`IndexChunk`）を `Arc` で並べたもの。塊はワーカーが `scan_slice` で幅優先に作り、UI スレッドが
//! `push` で足す。検索（`query`・`query_chunks`）は `Arc` の複製だけでワーカーとも共有できる。名前は 1 つの
//! `String`（`names`）に、`fold` 済みの名前は別の `String`（`lower`）にまとめ、項目は 16 バイトのオフセットだけ
//! （1 件ごとの確保が無い）。同じフォルダのファイルは相対パス（`dirs`）を共有する。

use std::collections::{BinaryHeap, VecDeque};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use ulide_platform::fs::FsOps;

use super::exclude::ExcludeRules;
use crate::search::fold;

/// 件数がこれ以下なら UI スレッドで同期検索、超えたらワーカー（S-32）。
pub const SYNC_QUERY_MAX: usize = 100_000;
/// 1 スライスの予算（フォルダの列挙の区切りで確認する：R-01）。
pub const SLICE_BUDGET: Duration = Duration::from_millis(100);
/// 一覧に入れる件数の上限（M-10）。
pub const INDEX_CAP: usize = 1_000_000;
/// 候補の最大数（S-17）。`total` は `CANDIDATE_LIMIT + 1` で頭打ち。
pub const CANDIDATE_LIMIT: usize = 200;
/// 検索語の最大文字数（これを超える分は無視する）。
pub const QUERY_MAX_CHARS: usize = 260;
/// 1 つの名前の最大バイト数（`u16` の長さに収める。NTFS の名前は 255 文字なので実際には切れない）。
const NAME_MAX_BYTES: usize = 20_000;

/// 一覧の作成状況。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IndexState {
    /// 作成中（作成済みの範囲は検索できる）
    Building,
    Complete,
    /// `INDEX_CAP` で打ち切った（M-10）
    Truncated,
}

/// 項目 1 つ（16 バイト）。`name_len = 0` は削除済み（墓標）。
#[derive(Clone, Copy, Debug)]
struct IndexEntry {
    lower_off: u32,
    name_off: u32,
    lower_len: u16,
    name_len: u16,
    /// `dirs` の添字
    dir: u32,
}

/// 不変の塊（R-07）。`dirs` は `/` 区切りの相対フォルダ（ルートは `""`）。
/// フォルダ名が UTF-8 でないときは置換文字入りの表示名で持つ（`odd` はファイル名だけ）。
#[derive(Clone, Debug, Default)]
pub struct IndexChunk {
    lower: String,
    names: String,
    dirs: Vec<Box<str>>,
    entries: Vec<IndexEntry>,
    /// UTF-8 でないファイル名の元の `OsString`（項目の添字の昇順）
    odd: Vec<(u32, OsString)>,
}

fn clamp_name(s: &str) -> &str {
    let mut n = NAME_MAX_BYTES;
    if s.len() <= n {
        return s;
    }
    while !s.is_char_boundary(n) {
        n -= 1;
    }
    &s[..n]
}

impl IndexChunk {
    /// 項目（墓標を含む）の数。
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// 1 件足す。`orig` は UTF-8 でない名前の元の `OsStr`。
    fn add(&mut self, dir: u32, name: &str, orig: Option<&OsStr>) {
        let name = clamp_name(name);
        let lower_off = self.lower.len() as u32;
        self.lower.extend(name.chars().map(fold));
        let name_off = self.names.len() as u32;
        self.names.push_str(name);
        let idx = self.entries.len() as u32;
        self.entries.push(IndexEntry {
            lower_off,
            name_off,
            lower_len: (self.lower.len() as u32 - lower_off) as u16,
            name_len: name.len() as u16,
            dir,
        });
        if let Some(o) = orig {
            self.odd.push((idx, o.to_os_string()));
        }
    }

    /// 相対フォルダの番号（無ければ作る）。新しいものから探す（直前に足したフォルダが多い）。
    fn dir_index(&mut self, rel_dir: &str) -> u32 {
        match self.dirs.iter().rposition(|d| &**d == rel_dir) {
            Some(i) => i as u32,
            None => {
                self.dirs.push(rel_dir.into());
                (self.dirs.len() - 1) as u32
            }
        }
    }

    /// 相対フォルダを指定して 1 件足す。
    fn insert(&mut self, rel_dir: &str, name: &str) {
        let d = self.dir_index(rel_dir);
        self.add(d, name, None);
    }

    fn lower_of(&self, e: &IndexEntry) -> &str {
        let o = e.lower_off as usize;
        &self.lower[o..o + e.lower_len as usize]
    }

    fn name_of(&self, e: &IndexEntry) -> &str {
        let o = e.name_off as usize;
        &self.names[o..o + e.name_len as usize]
    }

    fn shrink(&mut self) {
        self.lower.shrink_to_fit();
        self.names.shrink_to_fit();
        self.dirs.shrink_to_fit();
        self.entries.shrink_to_fit();
        self.odd.shrink_to_fit();
    }

    fn heap_bytes(&self) -> usize {
        use std::mem::size_of;
        self.lower.capacity()
            + self.names.capacity()
            + self.dirs.capacity() * size_of::<Box<str>>()
            + self.dirs.iter().map(|d| d.len()).sum::<usize>()
            + self.entries.capacity() * size_of::<IndexEntry>()
            + self.odd.capacity() * size_of::<(u32, OsString)>()
            + self.odd.iter().map(|(_, s)| s.capacity()).sum::<usize>()
    }
}

/// 作成の続き（幅優先の待ち行列）。ワーカーが `scan_slice` ごとに受け渡す。
#[derive(Debug, Clone)]
pub struct IndexCursor {
    /// これから列挙するフォルダ（実パス、`/` 区切りの相対パス）
    queue: VecDeque<(PathBuf, String)>,
    /// 列挙したフォルダの数（診断用）
    seen: usize,
}

impl IndexCursor {
    /// ルートから始める。
    pub fn new(root: PathBuf) -> IndexCursor {
        IndexCursor {
            queue: VecDeque::from([(root, String::new())]),
            seen: 0,
        }
    }

    /// ワークスペース内の追加フォルダを既存の相対パスから列挙する（R-09）。
    pub fn for_subtree(root: &Path, relative: String) -> Self {
        Self {
            queue: VecDeque::from([(root.join(&relative), relative)]),
            seen: 0,
        }
    }

    /// これまでに列挙したフォルダの数。
    pub fn seen(&self) -> usize {
        self.seen
    }
}

fn join_rel(rel: &str, name: &str) -> String {
    if rel.is_empty() {
        name.to_string()
    } else {
        format!("{rel}/{name}")
    }
}

/// 一覧の作成を 1 スライス進める（ワーカーで実行：R-01、R-07）。幅優先で 1 フォルダずつ列挙し、除外・
/// 再解析ポイントのフォルダ・列挙に失敗したフォルダは飛ばす。ファイルだけを項目にする（A-006）。
/// 予算を超えたフォルダの後・待ち行列が空・`cap` 件に達した（`truncated`）・取り消されたときに返す。
/// 必ず 1 フォルダは進む（Q17）。戻り値のカーソルが `None` なら作成は終わり（または打ち切り・取り消し）。
pub fn scan_slice(
    fs: &dyn FsOps,
    rules: &ExcludeRules,
    mut cursor: IndexCursor,
    budget: Duration,
    cap: usize,
    cancel: &AtomicBool,
) -> (IndexChunk, Option<IndexCursor>, bool) {
    let start = Instant::now();
    let mut chunk = IndexChunk::default();
    let mut truncated = cap == 0;
    let mut more = !truncated;
    while more && !truncated {
        if cancel.load(Ordering::Relaxed) {
            more = false;
            break;
        }
        let Some((dir, rel)) = cursor.queue.pop_front() else {
            more = false;
            break;
        };
        cursor.seen += 1;
        let mut dir_idx: Option<u32> = None;
        let queue = &mut cursor.queue;
        // 列挙の失敗（読み取り不可・消えた）は飛ばす（AC-020）。途中まで届いた塊は使う
        let _ = fs.list_dir(&dir, &mut |entries| {
            for e in entries {
                if truncated {
                    break;
                }
                let name = e.name.to_string_lossy();
                if rules.is_excluded(&rel, &name) {
                    continue;
                }
                if e.is_dir {
                    if !e.is_reparse {
                        queue.push_back((dir.join(&e.name), join_rel(&rel, &name)));
                    }
                } else {
                    let d = *dir_idx.get_or_insert_with(|| {
                        chunk.dirs.push(rel.as_str().into());
                        (chunk.dirs.len() - 1) as u32
                    });
                    let orig = e.name.to_str().is_none().then_some(e.name.as_os_str());
                    chunk.add(d, &name, orig);
                    if chunk.entries.len() >= cap {
                        truncated = true;
                    }
                }
            }
        });
        if truncated || cursor.queue.is_empty() {
            more = false;
        } else if start.elapsed() >= budget {
            break;
        }
    }
    chunk.shrink();
    if more {
        (chunk, Some(cursor), false)
    } else {
        (chunk, None, truncated)
    }
}

/// 検索結果の候補 1 件（塊の番号・項目の番号で名前・相対フォルダを引く）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Candidate {
    pub chunk: u32,
    pub entry: u32,
    /// 名前の中の一致の文字範囲（`fold` は 1 文字 → 1 文字なので元の名前でも同じ位置）
    pub hit: (u16, u16),
    /// 名前の先頭で一致した
    pub prefix: bool,
    pub name_chars: u16,
}

/// 検索結果。`cands` は順位の昇順、`total` は一致の件数（`limit + 1` で頭打ち）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct QueryResult {
    pub cands: Vec<Candidate>,
    pub total: usize,
}

/// 順位の鍵（前方一致でない → 名前の文字数 → 相対フォルダ → 名前）。同じ鍵のときだけ位置で決める。
/// `hit` は鍵に入れない（位置から決まる）ので最後に置く。
#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Ranked<'a> {
    not_prefix: bool,
    chars: u16,
    dir: &'a str,
    name: &'a str,
    chunk: u32,
    entry: u32,
    hit: (u16, u16),
}

fn sat_u16(n: usize) -> u16 {
    n.min(u16::MAX as usize) as u16
}

/// 相対フォルダ `dir` が `rel` と同じか配下（`rel/…`）なら、`rel` の後ろの部分のバイト位置。
/// 要素は大文字小文字を区別しない（`fold`）。前方一致は `/` の区切りまで（`src2` は `src` の配下でない）。
fn under_rel(dir: &str, rel: &str) -> Option<usize> {
    let mut it = dir.char_indices();
    for r in rel.chars() {
        let (_, d) = it.next()?;
        if fold(d) != fold(r) {
            return None;
        }
    }
    let rest = it.next().map_or(dir.len(), |(i, _)| i);
    (rest == dir.len() || dir[rest..].starts_with('/')).then_some(rest)
}

/// 塊の並びを検索する（UI スレッドの同期検索とワーカーで同じ関数：Q20）。空の検索語は候補なし（Q05）。
/// 名前だけを対象にする（パスは対象外：Q03）。`fold` した検索語を、各項目の `fold` 済みの名前から
/// `str::find` で探す。上位 `limit` 件を固定容量の二分ヒープに保つ（入力ごとの大きな確保をしない）。
pub fn query_chunks(chunks: &[Arc<IndexChunk>], term: &str, limit: usize) -> QueryResult {
    if term.is_empty() {
        return QueryResult::default();
    }
    let needle: String = term.chars().take(QUERY_MAX_CHARS).map(fold).collect();
    let needle_chars = needle.chars().count();
    let mut heap: BinaryHeap<Ranked<'_>> = BinaryHeap::with_capacity(limit.min(1024));
    let mut total = 0usize;
    for (ci, chunk) in chunks.iter().enumerate() {
        for (ei, e) in chunk.entries.iter().enumerate() {
            if e.name_len == 0 {
                continue;
            }
            let lower = chunk.lower_of(e);
            let Some(pos) = lower.find(needle.as_str()) else {
                continue;
            };
            if total <= limit {
                total += 1;
            }
            if limit == 0 {
                continue;
            }
            let mut item = Ranked {
                not_prefix: pos != 0,
                chars: sat_u16(lower.chars().count()),
                dir: &chunk.dirs[e.dir as usize],
                name: chunk.name_of(e),
                chunk: ci as u32,
                entry: ei as u32,
                hit: (0, 0),
            };
            let enters = heap.len() < limit || heap.peek().is_some_and(|top| item < *top);
            if !enters {
                continue;
            }
            let start = lower[..pos].chars().count();
            item.hit = (sat_u16(start), sat_u16(start + needle_chars));
            if heap.len() < limit {
                heap.push(item);
            } else if let Some(mut top) = heap.peek_mut() {
                *top = item;
            }
        }
    }
    let cands = heap
        .into_sorted_vec()
        .into_iter()
        .map(|r| Candidate {
            chunk: r.chunk,
            entry: r.entry,
            hit: r.hit,
            prefix: !r.not_prefix,
            name_chars: r.chars,
        })
        .collect();
    QueryResult { cands, total }
}

/// ファイル名の一覧（R-07）。
pub struct NameIndex {
    chunks: Vec<Arc<IndexChunk>>,
    /// 生きている項目の数（墓標を除く）
    len: usize,
    state: IndexState,
}

impl Default for NameIndex {
    fn default() -> Self {
        Self::new()
    }
}

impl NameIndex {
    /// 空の一覧（`Building`）。
    pub fn new() -> NameIndex {
        NameIndex {
            chunks: Vec::new(),
            len: 0,
            state: IndexState::Building,
        }
    }

    /// 塊を足す（UI スレッド）。`INDEX_CAP` を超える分は捨てて `Truncated`（M-10）。空の塊は足さない。
    pub fn push(&mut self, mut chunk: IndexChunk) {
        let room = INDEX_CAP.saturating_sub(self.len);
        if chunk.entries.len() > room {
            chunk.entries.truncate(room);
            chunk.odd.retain(|(i, _)| (*i as usize) < room);
            self.state = IndexState::Truncated;
        }
        if chunk.entries.is_empty() {
            return;
        }
        self.len += chunk.entries.len();
        if self.len >= INDEX_CAP {
            self.state = IndexState::Truncated;
        }
        self.chunks.push(Arc::new(chunk));
    }

    /// 作成の終わり。`Building` → `Complete`（`truncated` なら `Truncated`）。`Truncated` はそのまま。
    pub fn finish(&mut self, truncated: bool) {
        if self.state == IndexState::Building {
            self.state = if truncated {
                IndexState::Truncated
            } else {
                IndexState::Complete
            };
        }
    }

    /// 生きている項目の数。
    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn state(&self) -> IndexState {
        self.state
    }

    /// 塊の並び（ワーカーの検索へ `Arc` の複製で渡す）。
    pub fn chunks(&self) -> &[Arc<IndexChunk>] {
        &self.chunks
    }

    /// 検索（`query_chunks` と同じ）。
    pub fn query(&self, term: &str, limit: usize) -> QueryResult {
        query_chunks(&self.chunks, term, limit)
    }

    fn entry(&self, c: &Candidate) -> (&IndexChunk, &IndexEntry) {
        let ch = &self.chunks[c.chunk as usize];
        (ch, &ch.entries[c.entry as usize])
    }

    /// 候補の表示用の名前（UTF-8 でなければ置換文字入り）。
    pub fn name(&self, c: &Candidate) -> &str {
        let (ch, e) = self.entry(c);
        ch.name_of(e)
    }

    /// 候補の相対フォルダ（`/` 区切り、ルートは `""`）。
    pub fn rel_dir(&self, c: &Candidate) -> &str {
        let (ch, e) = self.entry(c);
        &ch.dirs[e.dir as usize]
    }

    /// 候補の実パス（ルート → 相対フォルダの各要素 → 名前を要素ごとに `push`。UTF-8 でない名前は元の名前）。
    pub fn path_of(&self, root: &Path, c: &Candidate) -> PathBuf {
        let (ch, e) = self.entry(c);
        let mut p = root.to_path_buf();
        for comp in ch.dirs[e.dir as usize].split('/').filter(|s| !s.is_empty()) {
            p.push(comp);
        }
        match ch.odd.binary_search_by_key(&c.entry, |(i, _)| *i) {
            Ok(k) => p.push(&ch.odd[k].1),
            Err(_) => p.push(ch.name_of(e)),
        }
        p
    }

    /// 保存・新規作成で増えたファイルを足す（FR-031）。最後の塊に足す（共有されていれば複製される）。
    pub fn insert(&mut self, rel_dir: &str, name: &str) {
        if self.chunks.is_empty() {
            self.chunks.push(Arc::new(IndexChunk::default()));
        }
        if let Some(last) = self.chunks.last_mut() {
            Arc::make_mut(last).insert(rel_dir, name);
            self.len += 1;
        }
    }

    /// 一覧に含まれていない変更だけを反映する（M-011 §4.8、R-09）。
    pub fn insert_if_absent(&mut self, rel_dir: &str, name: &str) -> bool {
        if self.len >= INDEX_CAP || name.is_empty() {
            return false;
        }
        let exists = self.chunks.iter().any(|chunk| {
            chunk
                .dirs
                .iter()
                .position(|dir| &**dir == rel_dir)
                .is_some_and(|dir| {
                    chunk.entries.iter().any(|entry| {
                        entry.dir as usize == dir
                            && entry.name_len != 0
                            && chunk.name_of(entry) == name
                    })
                })
        });
        if !exists {
            self.insert(rel_dir, name);
        }
        !exists
    }

    /// 追加フォルダの走査結果を、既存の項目と重複させずに反映する（R-09）。
    pub fn merge_missing(&mut self, source: IndexChunk) {
        use std::collections::{HashMap, HashSet};
        let mut candidates: HashMap<&str, HashSet<&str>> = HashMap::new();
        for entry in &source.entries {
            if entry.name_len != 0 {
                candidates
                    .entry(&source.dirs[entry.dir as usize])
                    .or_default()
                    .insert(source.name_of(entry));
            }
        }
        for chunk in &self.chunks {
            let dirs: Vec<_> = chunk
                .dirs
                .iter()
                .map(|dir| candidates.contains_key(dir.as_ref()))
                .collect();
            if !dirs.iter().any(|value| *value) {
                continue;
            }
            for entry in &chunk.entries {
                if entry.name_len != 0
                    && dirs[entry.dir as usize]
                    && let Some(names) = candidates.get_mut(chunk.dirs[entry.dir as usize].as_ref())
                {
                    names.remove(chunk.name_of(entry));
                }
            }
        }
        let mut filtered = IndexChunk::default();
        let mut odd = source.odd.iter().peekable();
        for (i, entry) in source.entries.iter().enumerate() {
            let original = if odd.peek().is_some_and(|(idx, _)| *idx as usize == i) {
                odd.next().map(|(_, name)| name.as_os_str())
            } else {
                None
            };
            let dir = source.dirs[entry.dir as usize].as_ref();
            let name = source.name_of(entry);
            if candidates
                .get_mut(dir)
                .is_some_and(|names| names.remove(name))
            {
                let index = filtered.dir_index(dir);
                filtered.add(index, name, original);
            }
        }
        self.push(filtered);
    }

    /// 消えたファイルを墓標にする（FR-031）。見つかれば true。
    pub fn remove(&mut self, rel_dir: &str, name: &str) -> bool {
        for chunk in self.chunks.iter_mut() {
            let Some(d) = chunk.dirs.iter().position(|d| &**d == rel_dir) else {
                continue;
            };
            let found = chunk
                .entries
                .iter()
                .position(|e| e.dir as usize == d && e.name_len != 0 && chunk.name_of(e) == name);
            if let Some(i) = found {
                Arc::make_mut(chunk).entries[i].name_len = 0;
                self.len -= 1;
                return true;
            }
        }
        false
    }

    /// フォルダの名前変更（単位 #9：R-07、Q23）。各塊の相対フォルダ表のうち `old_rel` と同じ・`old_rel/` で
    /// 始まるものを `new_rel` ＋ 残りに書き換える（項目は触らない。共有されている塊だけ複製される）。
    /// `old_rel` が `""`（ルート）なら何もしない。
    pub fn rename_dir(&mut self, old_rel: &str, new_rel: &str) {
        if old_rel.is_empty() {
            return;
        }
        for chunk in self.chunks.iter_mut() {
            if !chunk.dirs.iter().any(|d| under_rel(d, old_rel).is_some()) {
                continue;
            }
            for d in Arc::make_mut(chunk).dirs.iter_mut() {
                if let Some(k) = under_rel(d, old_rel) {
                    *d = format!("{new_rel}{}", &d[k..]).into_boxed_str();
                }
            }
        }
    }

    /// フォルダの削除（単位 #9：R-07、Q25）。相対フォルダが `rel` と同じ・`rel/` で始まる項目を墓標にし、
    /// 墓標にした数を返す。`rel` が `""`（ルート）なら何もしない。
    pub fn remove_dir(&mut self, rel: &str) -> usize {
        if rel.is_empty() {
            return 0;
        }
        let mut removed = 0;
        for chunk in self.chunks.iter_mut() {
            let hit: Vec<bool> = chunk
                .dirs
                .iter()
                .map(|d| under_rel(d, rel).is_some())
                .collect();
            let live_hit = |e: &IndexEntry| e.name_len != 0 && hit[e.dir as usize];
            if !chunk.entries.iter().any(live_hit) {
                continue;
            }
            for e in Arc::make_mut(chunk).entries.iter_mut() {
                if live_hit(e) {
                    e.name_len = 0;
                    removed += 1;
                }
            }
        }
        self.len -= removed;
        removed
    }

    /// 確保量（容量ベース）のバイト数（SC-012：1 件あたり 64 バイト以下）。
    pub fn heap_bytes(&self) -> usize {
        self.chunks.capacity() * std::mem::size_of::<Arc<IndexChunk>>()
            + self
                .chunks
                .iter()
                .map(|c| c.heap_bytes() + 16 + std::mem::size_of::<IndexChunk>())
                .sum::<usize>()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::ffi::OsStringExt;
    use std::sync::atomic::AtomicUsize;
    use ulide_platform::fake::FakeFs;
    use ulide_platform::fs::{Baseline, DirEntry, FileRead, FileStat, SaveOutcome};
    use ulide_platform::{ErrorKind, PlatformError};

    const ROOT: &str = r"C:\ws";

    fn rules() -> ExcludeRules {
        ExcludeRules::default()
    }

    /// 契約 §4 のワークスペース。
    fn ws_fs() -> FakeFs {
        let fs = FakeFs::new();
        for p in [
            r"C:\ws\src\main.rs",
            r"C:\ws\src\lib.rs",
            r"C:\ws\src\model\domain.rs",
            r"C:\ws\docs\MAIN_notes.txt",
            r"C:\ws\target\debug.txt",
            r"C:\ws\.git\HEAD",
            r"C:\ws\locked\secret.rs",
            r"C:\ws\README.md",
        ] {
            fs.put(p, "x");
        }
        fs.deny_dir(r"C:\ws\locked");
        fs.put_link_dir(r"C:\ws\loop", ROOT);
        fs
    }

    /// 完了まで（ワーカーの作成 → UI スレッドの `push` と同じ手順）。
    fn scan_all(fs: &dyn FsOps, rules: &ExcludeRules, budget: Duration) -> NameIndex {
        let cancel = AtomicBool::new(false);
        let mut idx = NameIndex::new();
        let mut cur = Some(IndexCursor::new(PathBuf::from(ROOT)));
        while let Some(c) = cur.take() {
            let (chunk, next, trunc) =
                scan_slice(fs, rules, c, budget, INDEX_CAP - idx.len(), &cancel);
            idx.push(chunk);
            if trunc {
                idx.finish(true);
                return idx;
            }
            cur = next;
        }
        idx.finish(false);
        idx
    }

    fn q<'a>(idx: &'a NameIndex, term: &str) -> (Vec<&'a str>, usize) {
        let r = idx.query(term, CANDIDATE_LIMIT);
        (r.cands.iter().map(|c| idx.name(c)).collect(), r.total)
    }

    #[test]
    fn entry_is_16_bytes() {
        assert_eq!(std::mem::size_of::<IndexEntry>(), 16);
    }

    #[test]
    fn q01_scan_counts_files_only() {
        let idx = scan_all(&ws_fs(), &rules(), SLICE_BUDGET);
        // 契約は 7 だが、列挙できるファイルは 6（main.rs・lib.rs・domain.rs・MAIN_notes.txt・debug.txt・README.md）
        assert_eq!(idx.len(), 6);
        assert_eq!(idx.state(), IndexState::Complete);
        for t in ["model", "docs", "loop", "locked", "HEAD", "secret"] {
            assert_eq!(q(&idx, t).1, 0, "{t}");
        }
    }

    #[test]
    fn q02_main_prefix_then_shorter() {
        let idx = scan_all(&ws_fs(), &rules(), SLICE_BUDGET);
        let r = idx.query("main", 200);
        // `domain.rs` も "main" を含む（途中一致なので最後）
        assert_eq!(
            r.cands.iter().map(|c| idx.name(c)).collect::<Vec<_>>(),
            ["main.rs", "MAIN_notes.txt", "domain.rs"]
        );
        assert_eq!(r.total, 3);
        assert!(r.cands[0].prefix && r.cands[1].prefix && !r.cands[2].prefix);
        assert_eq!(r.cands[0].hit, (0, 4));
        assert_eq!(r.cands[0].name_chars, 7);
        assert_eq!(idx.rel_dir(&r.cands[0]), "src");
        assert_eq!(idx.rel_dir(&r.cands[1]), "docs");
        assert_eq!(idx.rel_dir(&r.cands[2]), "src/model");
    }

    #[test]
    fn q03_path_is_not_searched() {
        let idx = scan_all(&ws_fs(), &rules(), SLICE_BUDGET);
        assert_eq!(q(&idx, "src"), (vec![], 0));
        assert_eq!(q(&idx, "docs/").1, 0);
    }

    #[test]
    fn q04_no_match() {
        let idx = scan_all(&ws_fs(), &rules(), SLICE_BUDGET);
        assert_eq!(idx.query("zzz", 200), QueryResult::default());
    }

    #[test]
    fn q05_empty_term() {
        let idx = scan_all(&ws_fs(), &rules(), SLICE_BUDGET);
        assert_eq!(idx.query("", 200), QueryResult::default());
    }

    #[test]
    fn q06_infix_by_length_with_hit() {
        let idx = scan_all(&ws_fs(), &rules(), SLICE_BUDGET);
        let r = idx.query("ain", 200);
        assert_eq!(
            r.cands.iter().map(|c| idx.name(c)).collect::<Vec<_>>(),
            ["main.rs", "domain.rs", "MAIN_notes.txt"]
        );
        assert!(r.cands.iter().all(|c| !c.prefix));
        assert_eq!(r.cands[0].hit, (1, 4));
        assert_eq!(r.cands[1].hit, (3, 6));
        assert_eq!(r.cands[2].hit, (1, 4));
    }

    #[test]
    fn q07_target_is_included_by_default() {
        let idx = scan_all(&ws_fs(), &rules(), SLICE_BUDGET);
        assert_eq!(q(&idx, "debug"), (vec!["debug.txt"], 1));
    }

    #[test]
    fn q08_git_and_q09_unreadable_are_skipped() {
        let idx = scan_all(&ws_fs(), &rules(), SLICE_BUDGET);
        assert_eq!(q(&idx, "HEAD").1, 0);
        assert_eq!(q(&idx, "secret").1, 0);
    }

    #[test]
    fn q10_separators_never_match() {
        let idx = scan_all(&ws_fs(), &rules(), SLICE_BUDGET);
        assert_eq!(q(&idx, "a/b").1, 0);
        assert_eq!(q(&idx, "a\\b").1, 0);
        assert_eq!(q(&idx, "src/main").1, 0);
    }

    #[test]
    fn q11_same_name_sorted_by_dir() {
        let fs = FakeFs::new();
        fs.put(r"C:\ws\b\mod.rs", "x");
        fs.put(r"C:\ws\a\mod.rs", "x");
        let idx = scan_all(&fs, &rules(), SLICE_BUDGET);
        let r = idx.query("mod", 200);
        let dirs: Vec<&str> = r.cands.iter().map(|c| idx.rel_dir(c)).collect();
        assert_eq!(dirs, ["a", "b"]);
    }

    #[test]
    fn q12_cap_at_201() {
        let fs = FakeFs::new();
        for i in 0..300 {
            fs.put(format!(r"C:\ws\d{}\m{i}.rs", i % 7), "x");
        }
        let idx = scan_all(&fs, &rules(), SLICE_BUDGET);
        let r = idx.query("m", 200);
        assert_eq!(r.cands.len(), 200);
        assert_eq!(r.total, 201);
        // 上位は短い名前（m0〜m9）
        assert_eq!(idx.name(&r.cands[0]), "m0.rs");
        let chars: Vec<u16> = r.cands.iter().map(|c| c.name_chars).collect();
        assert!(chars.windows(2).all(|w| w[0] <= w[1]));
        // 件数が上限ちょうどなら total は limit
        assert_eq!(idx.query("m", 300).total, 300);
        assert_eq!(
            idx.query("m", 0),
            QueryResult {
                cands: vec![],
                total: 1
            }
        );
    }

    #[test]
    fn q13_prefix_before_infix() {
        let fs = FakeFs::new();
        for n in ["xab.txt", "ab.txt", "abcdefghijk.txt", "zab"] {
            fs.put(format!(r"C:\ws\{n}"), "x");
        }
        let idx = scan_all(&fs, &rules(), SLICE_BUDGET);
        assert_eq!(
            q(&idx, "ab").0,
            ["ab.txt", "abcdefghijk.txt", "zab", "xab.txt"]
        );
    }

    #[test]
    fn q14_fullwidth_fold() {
        let fs = FakeFs::new();
        fs.put(r"C:\ws\ｍａｉｎ.txt", "x");
        fs.put(r"C:\ws\main.txt", "x");
        let idx = scan_all(&fs, &rules(), SLICE_BUDGET);
        let r = idx.query("Ｍａｉｎ", 200);
        assert_eq!(r.total, 1);
        assert_eq!(idx.name(&r.cands[0]), "ｍａｉｎ.txt");
        assert_eq!(r.cands[0].hit, (0, 4));
        // 半角の検索語は半角の名前だけ
        assert_eq!(q(&idx, "MAIN"), (vec!["main.txt"], 1));
    }

    #[test]
    fn q15_partial_index_is_searchable() {
        let fs = ws_fs();
        let cancel = AtomicBool::new(false);
        let (chunk, next, trunc) = scan_slice(
            &fs,
            &rules(),
            IndexCursor::new(PathBuf::from(ROOT)),
            Duration::ZERO,
            INDEX_CAP,
            &cancel,
        );
        assert!(next.is_some() && !trunc);
        let mut idx = NameIndex::new();
        idx.push(chunk);
        assert_eq!(idx.state(), IndexState::Building);
        // ルート直下の README.md だけ作成済み
        assert_eq!(q(&idx, "readme"), (vec!["README.md"], 1));
        assert_eq!(q(&idx, "main").1, 0);
    }

    /// `2,000 フォルダ × 1,000 ファイル` をその場で作る列挙（FakeFs に 2M 件置かない）。
    struct Gen {
        folders: usize,
        files: usize,
        list_calls: AtomicUsize,
    }

    impl FsOps for Gen {
        fn read_file(
            &self,
            _: &Path,
            _: u64,
            _: &dyn Fn(u64, u64),
        ) -> Result<FileRead, PlatformError> {
            Err(PlatformError::new(ErrorKind::Internal, 0, None))
        }
        fn stat(&self, _: &Path) -> Result<FileStat, PlatformError> {
            Err(PlatformError::new(ErrorKind::Internal, 0, None))
        }
        fn write_atomic(
            &self,
            _: &Path,
            _: &[u8],
            _: Option<Baseline>,
        ) -> Result<SaveOutcome, PlatformError> {
            Err(PlatformError::new(ErrorKind::Internal, 0, None))
        }
        fn list_dir(
            &self,
            p: &Path,
            chunk: &mut dyn FnMut(Vec<DirEntry>),
        ) -> Result<(), PlatformError> {
            self.list_calls.fetch_add(1, Ordering::Relaxed);
            if p == Path::new(ROOT) {
                chunk(
                    (0..self.folders)
                        .map(|i| DirEntry {
                            name: OsString::from(format!("d{i:04}")),
                            is_dir: true,
                            is_reparse: false,
                        })
                        .collect(),
                );
                Ok(())
            } else if p.parent() == Some(Path::new(ROOT)) {
                let d = p.file_name().unwrap().to_string_lossy().into_owned();
                chunk(
                    (0..self.files)
                        .map(|j| DirEntry {
                            name: OsString::from(format!("{d}_{j:03}.rs")),
                            is_dir: false,
                            is_reparse: false,
                        })
                        .collect(),
                );
                Ok(())
            } else {
                Err(PlatformError::new(ErrorKind::NotFound, 2, None))
            }
        }
    }

    #[test]
    fn q16_two_million_files_stop_at_cap() {
        let fs = Gen {
            folders: 2000,
            files: 1000,
            list_calls: AtomicUsize::new(0),
        };
        let cancel = AtomicBool::new(false);
        let r = rules();
        let mut idx = NameIndex::new();
        let mut cur = Some(IndexCursor::new(PathBuf::from(ROOT)));
        let (mut slices, mut truncated) = (0, false);
        while let Some(c) = cur.take() {
            assert!(!truncated, "no slice after truncation");
            let (chunk, next, t) =
                scan_slice(&fs, &r, c, SLICE_BUDGET, INDEX_CAP - idx.len(), &cancel);
            slices += 1;
            idx.push(chunk);
            truncated = t;
            cur = next;
            if t {
                assert!(cur.is_none());
            }
        }
        idx.finish(truncated);
        assert_eq!(idx.len(), INDEX_CAP);
        assert_eq!(idx.state(), IndexState::Truncated);
        assert!(slices >= 2, "{slices}");
        // ルート 1 回 ＋ 1,000 フォルダだけ列挙して止まる
        assert_eq!(fs.list_calls.load(Ordering::Relaxed), 1 + 1000);
        // 検索は上限の範囲で動く
        let res = idx.query("d0999_999", 200);
        assert_eq!(res.total, 1);
        assert_eq!(idx.query("d1000_", 200).total, 0);
    }

    #[test]
    fn q16_push_drops_excess_entries() {
        let mut idx = NameIndex::new();
        let mut c = IndexChunk::default();
        for i in 0..INDEX_CAP - 1 {
            // 小さい名前で INDEX_CAP - 1 件
            c.insert("", if i % 2 == 0 { "a" } else { "b" });
        }
        idx.push(c);
        assert_eq!(idx.state(), IndexState::Building);
        let mut c2 = IndexChunk::default();
        for n in ["x", "y", "z"] {
            c2.insert("", n);
        }
        idx.push(c2);
        assert_eq!(idx.len(), INDEX_CAP);
        assert_eq!(idx.state(), IndexState::Truncated);
        assert_eq!(q(&idx, "x").1, 1);
        assert_eq!(q(&idx, "y").1, 0);
        idx.finish(false);
        assert_eq!(idx.state(), IndexState::Truncated);
    }

    #[test]
    fn q17_zero_budget_advances_one_folder_each() {
        let fs = ws_fs();
        let cancel = AtomicBool::new(false);
        let mut cur = IndexCursor::new(PathBuf::from(ROOT));
        let mut last_calls = 0;
        let mut slices = 0;
        loop {
            let (_, next, trunc) =
                scan_slice(&fs, &rules(), cur, Duration::ZERO, INDEX_CAP, &cancel);
            slices += 1;
            assert!(!trunc);
            assert_eq!(fs.list_calls(), last_calls + 1, "one folder per slice");
            last_calls = fs.list_calls();
            match next {
                Some(c) => cur = c,
                None => break,
            }
        }
        // ルート・src・docs・target・locked（失敗）・src/model（`.git`・`loop` は列挙しない）
        assert_eq!(slices, 6);
        assert_eq!(last_calls, 6);
    }

    #[test]
    fn scan_cancel_and_cap() {
        let fs = ws_fs();
        let cancel = AtomicBool::new(true);
        let (chunk, next, trunc) = scan_slice(
            &fs,
            &rules(),
            IndexCursor::new(PathBuf::from(ROOT)),
            SLICE_BUDGET,
            INDEX_CAP,
            &cancel,
        );
        assert!(chunk.is_empty() && next.is_none() && !trunc);
        assert_eq!(fs.list_calls(), 0);
        // `cap` 件で打ち切る
        let cancel = AtomicBool::new(false);
        let (chunk, next, trunc) = scan_slice(
            &fs,
            &rules(),
            IndexCursor::new(PathBuf::from(ROOT)),
            Duration::from_secs(60),
            3,
            &cancel,
        );
        assert_eq!(chunk.len(), 3);
        assert!(next.is_none() && trunc);
        let (chunk, next, trunc) = scan_slice(
            &fs,
            &rules(),
            IndexCursor::new(PathBuf::from(ROOT)),
            Duration::from_secs(60),
            0,
            &cancel,
        );
        assert!(chunk.is_empty() && next.is_none() && trunc);
    }

    #[test]
    fn scan_honors_exclude_rules() {
        let fs = ws_fs();
        let r = ExcludeRules::from_list(&["target".to_string(), "src/*.rs".to_string()]);
        let idx = scan_all(&fs, &r, SLICE_BUDGET);
        assert_eq!(q(&idx, "debug").1, 0);
        assert_eq!(q(&idx, "main").0, ["MAIN_notes.txt", "domain.rs"]);
        assert_eq!(q(&idx, "lib").1, 0);
    }

    #[test]
    fn q18_insert_is_searchable() {
        let mut idx = scan_all(&ws_fs(), &rules(), SLICE_BUDGET);
        let n = idx.len();
        idx.insert("src", "new_file.rs");
        assert_eq!(idx.len(), n + 1);
        let r = idx.query("new_file", 200);
        assert_eq!(r.total, 1);
        assert_eq!(idx.name(&r.cands[0]), "new_file.rs");
        assert_eq!(idx.rel_dir(&r.cands[0]), "src");
        assert_eq!(
            idx.path_of(Path::new(ROOT), &r.cands[0]),
            PathBuf::from(r"C:\ws\src\new_file.rs")
        );
        // 空の一覧にも足せる
        let mut e = NameIndex::new();
        e.insert("", "a.txt");
        assert_eq!(q(&e, "a.t"), (vec!["a.txt"], 1));
    }

    #[test]
    fn ip09_insert_if_absent_only_counts_the_first_live_name() {
        let mut index = NameIndex::new();
        assert!(index.insert_if_absent("src", "a.rs"));
        assert!(!index.insert_if_absent("src", "a.rs"));
        assert_eq!(index.len(), 1);
        assert!(index.remove("src", "a.rs"));
        assert!(index.insert_if_absent("src", "a.rs"));
        assert_eq!(index.len(), 1);
    }

    #[test]
    fn q18_insert_does_not_disturb_shared_chunks() {
        let mut idx = scan_all(&ws_fs(), &rules(), SLICE_BUDGET);
        let shared = idx.chunks().to_vec(); // ワーカーが握っている塊
        idx.insert("src", "added.rs");
        assert_eq!(query_chunks(&shared, "added", 200).total, 0);
        assert_eq!(idx.query("added", 200).total, 1);
        // 同じフォルダの相対パスは共有される
        let last = idx.chunks().last().unwrap();
        assert_eq!(last.dirs.iter().filter(|d| &***d == "src").count(), 1);
    }

    #[test]
    fn q19_remove_tombstones() {
        let mut idx = scan_all(&ws_fs(), &rules(), SLICE_BUDGET);
        let n = idx.len();
        assert!(idx.remove("src", "main.rs"));
        assert_eq!(idx.len(), n - 1);
        assert_eq!(q(&idx, "main").0, ["MAIN_notes.txt", "domain.rs"]);
        assert!(!idx.remove("src", "main.rs"));
        assert!(!idx.remove("nope", "lib.rs"));
        assert!(!idx.remove("src", "MAIN.rs"));
    }

    #[test]
    fn q20_query_chunks_equals_query() {
        let idx = scan_all(&ws_fs(), &rules(), SLICE_BUDGET);
        for t in ["main", "ain", "s", "zzz", ""] {
            assert_eq!(query_chunks(idx.chunks(), t, 200), idx.query(t, 200), "{t}");
        }
    }

    // ---- 単位 #9：contracts/core-fileops.md §5（Q23〜Q27） ----

    /// (名前, 相対フォルダ) の組（順位の順）。
    fn hits<'a>(idx: &'a NameIndex, term: &str) -> Vec<(&'a str, &'a str)> {
        idx.query(term, CANDIDATE_LIMIT)
            .cands
            .iter()
            .map(|c| (idx.name(c), idx.rel_dir(c)))
            .collect()
    }

    #[test]
    fn q23_rename_dir_rewrites_dir_and_descendants() {
        let mut idx = scan_all(&ws_fs(), &rules(), SLICE_BUDGET);
        idx.rename_dir("src", "source");
        assert_eq!(
            hits(&idx, "main"),
            [
                ("main.rs", "source"),
                ("MAIN_notes.txt", "docs"),
                ("domain.rs", "source/model"),
            ]
        );
        assert_eq!(idx.len(), 6);
        let r = idx.query("domain", CANDIDATE_LIMIT);
        assert_eq!(
            idx.path_of(Path::new(ROOT), &r.cands[0]),
            PathBuf::from(r"C:\ws\source\model\domain.rs")
        );
        // 大文字小文字だけの名前変更も（区別なしで一致）
        idx.rename_dir("SOURCE", "Source");
        assert_eq!(hits(&idx, "lib"), [("lib.rs", "Source")]);
    }

    #[test]
    fn q24_rename_dir_leaves_siblings() {
        let fs = ws_fs();
        fs.put(r"C:\ws\src2\other.rs", "x");
        let mut idx = scan_all(&fs, &rules(), SLICE_BUDGET);
        let shared = idx.chunks().to_vec(); // ワーカーが持っている複製
        idx.rename_dir("src", "source");
        assert_eq!(hits(&idx, "other"), [("other.rs", "src2")]);
        assert_eq!(hits(&idx, "notes"), [("MAIN_notes.txt", "docs")]);
        assert_eq!(hits(&idx, "README"), [("README.md", "")]);
        // 共有されていた塊は書き換わらない（複製される）
        let r = query_chunks(&shared, "lib", CANDIDATE_LIMIT);
        let c = &shared[r.cands[0].chunk as usize];
        let e = &c.entries[r.cands[0].entry as usize];
        assert_eq!(&*c.dirs[e.dir as usize], "src");
    }

    #[test]
    fn q25_remove_dir_tombstones_dir_and_descendants() {
        let mut idx = scan_all(&ws_fs(), &rules(), SLICE_BUDGET);
        assert_eq!(idx.remove_dir("src"), 3); // main.rs・lib.rs・model/domain.rs
        assert_eq!(hits(&idx, "main"), [("MAIN_notes.txt", "docs")]);
        assert_eq!(idx.query("domain", CANDIDATE_LIMIT).total, 0);
        assert_eq!(idx.len(), 3);
        // もう一度は何もしない
        assert_eq!(idx.remove_dir("src"), 0);
        assert_eq!(idx.len(), 3);
    }

    #[test]
    fn q26_remove_dir_prefix_stops_at_separator() {
        let mut idx = scan_all(&ws_fs(), &rules(), SLICE_BUDGET);
        assert_eq!(idx.remove_dir("sr"), 0);
        assert_eq!(idx.remove_dir("src/mod"), 0);
        assert_eq!(idx.remove_dir(""), 0);
        idx.rename_dir("sr", "x");
        idx.rename_dir("", "x");
        assert_eq!(idx.len(), 6);
        assert_eq!(hits(&idx, "main").len(), 3);
        assert_eq!(hits(&idx, "main")[0], ("main.rs", "src"));
        // 子のフォルダだけ
        assert_eq!(idx.remove_dir("SRC/Model"), 1);
        assert_eq!(hits(&idx, "main").len(), 2);
    }

    #[test]
    fn q27_query_chunks_after_rename_equals_query() {
        let mut idx = scan_all(&ws_fs(), &rules(), SLICE_BUDGET);
        idx.rename_dir("src", "source");
        for term in ["main", "domain", "rs", "md", "zzz"] {
            assert_eq!(
                query_chunks(idx.chunks(), term, CANDIDATE_LIMIT),
                idx.query(term, CANDIDATE_LIMIT),
                "{term}"
            );
        }
    }

    #[test]
    fn under_rel_cases() {
        assert_eq!(under_rel("src", "src"), Some(3));
        assert_eq!(under_rel("src/model", "src"), Some(3));
        assert_eq!(under_rel("SRC/model", "src"), Some(3));
        assert_eq!(under_rel("src2", "src"), None);
        assert_eq!(under_rel("sr", "src"), None);
        assert_eq!(under_rel("", "src"), None);
        assert_eq!(under_rel("ｓｒｃ/a", "ＳＲＣ"), Some("ｓｒｃ".len()));
    }

    #[test]
    fn q21_memory_per_entry() {
        let fs = Gen {
            folders: 1000,
            files: 100,
            list_calls: AtomicUsize::new(0),
        };
        let mut idx = NameIndex::new();
        let cancel = AtomicBool::new(false);
        let (chunk, next, _) = scan_slice(
            &fs,
            &rules(),
            IndexCursor::new(PathBuf::from(ROOT)),
            Duration::from_secs(3600),
            INDEX_CAP,
            &cancel,
        );
        assert!(next.is_none());
        idx.push(chunk);
        assert_eq!(idx.len(), 100_000);
        let per = idx.heap_bytes() as f64 / 100_000.0;
        eprintln!("Q21 heap_bytes/100000 (12-byte names via scan) = {per:.2}");
        assert!(idx.heap_bytes() / 100_000 <= 64);
    }

    #[test]
    fn q21_memory_per_entry_12_byte_names_via_insert() {
        // 平均 12 バイトの名前・1,000 フォルダ・10 万件（塊を 1 つに揃えて確保の余りを詰める）
        let mut c = IndexChunk::default();
        for d in 0..1000 {
            let dir = format!("crates/mod{d:04}");
            for f in 0..100 {
                c.insert(&dir, &format!("f{d:04}_{f:03}.rs"));
            }
        }
        c.shrink();
        let mut idx = NameIndex::new();
        idx.push(c);
        assert_eq!(idx.len(), 100_000);
        let per = idx.heap_bytes() as f64 / 100_000.0;
        eprintln!("Q21 heap_bytes/100000 (12-byte names) = {per:.2}");
        assert!(idx.heap_bytes() / 100_000 <= 64);
    }

    struct Xs(u64);
    impl Xs {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
        fn below(&mut self, n: usize) -> usize {
            (self.next() % n as u64) as usize
        }
    }

    #[test]
    fn q22_random_names_match_naive_reference() {
        // `K`（ケルビン記号 U+212A）は fold で 1 バイトに縮む、`İ` は fold で変わらない：バイト位置のずれの確認
        let alpha: Vec<char> = "aAbB1_.ｑＱKkéÉİß日".chars().collect();
        let dirs = ["", "a", "a/b", "z", "Z"];
        let mut rng = Xs(0x9E37_79B9_7F4A_7C15);
        let mut chunks: Vec<IndexChunk> = (0..4).map(|_| IndexChunk::default()).collect();
        let mut all: Vec<(usize, usize, &str, String)> = Vec::new(); // (chunk, entry, dir, name)
        for i in 0..2000 {
            let len = 1 + rng.below(8);
            let name: String = (0..len).map(|_| alpha[rng.below(alpha.len())]).collect();
            let dir = dirs[rng.below(dirs.len())];
            let ci = i / 500;
            chunks[ci].insert(dir, &name);
            all.push((ci, chunks[ci].len() - 1, dir, name));
        }
        let arcs: Vec<Arc<IndexChunk>> = chunks.into_iter().map(Arc::new).collect();
        let mut hits = 0;
        for k in 0..500 {
            let term: String = if k % 2 == 0 {
                // 実在する名前の一部（大文字小文字をランダムに反転）
                let n = &all[rng.below(all.len())].3;
                let cs: Vec<char> = n.chars().collect();
                let a = rng.below(cs.len());
                let b = a + 1 + rng.below(cs.len() - a);
                cs[a..b]
                    .iter()
                    .map(|&c| {
                        if rng.below(2) == 0 {
                            c.to_uppercase().next().unwrap_or(c)
                        } else {
                            c
                        }
                    })
                    .collect()
            } else {
                (0..1 + rng.below(3))
                    .map(|_| alpha[rng.below(alpha.len())])
                    .collect()
            };
            let needle: String = term.chars().map(fold).collect();
            let mut want: Vec<(bool, usize, &str, &str, usize, usize)> = all
                .iter()
                .filter_map(|(ci, ei, dir, name)| {
                    let lower: String = name.chars().map(fold).collect();
                    lower.contains(&needle).then(|| {
                        (
                            !lower.starts_with(&needle),
                            name.chars().count(),
                            *dir,
                            name.as_str(),
                            *ci,
                            *ei,
                        )
                    })
                })
                .collect();
            want.sort();
            let total = want.len().min(201);
            want.truncate(200);
            let got = query_chunks(&arcs, &term, 200);
            assert_eq!(got.total, total, "term {term:?}");
            let got_keys: Vec<(usize, usize)> = got
                .cands
                .iter()
                .map(|c| (c.chunk as usize, c.entry as usize))
                .collect();
            let want_keys: Vec<(usize, usize)> = want.iter().map(|w| (w.4, w.5)).collect();
            assert_eq!(got_keys, want_keys, "term {term:?}");
            // 一致範囲は fold 後の名前の最初の一致（文字位置）
            for (c, w) in got.cands.iter().zip(&want) {
                let lower: String = w.3.chars().map(fold).collect();
                let start = lower[..lower.find(&needle).unwrap()].chars().count();
                assert_eq!(
                    c.hit,
                    (start as u16, (start + needle.chars().count()) as u16)
                );
                assert_eq!(c.prefix, !w.0);
                assert_eq!(c.name_chars as usize, w.1);
            }
            hits += got.total;
        }
        assert!(hits > 500, "the test should exercise real matches: {hits}");
    }

    #[test]
    fn long_term_is_truncated_to_260_chars() {
        let mut idx = NameIndex::new();
        idx.insert("", &"a".repeat(260));
        let r = idx.query(&"a".repeat(300), 200);
        assert_eq!(r.total, 1);
        assert_eq!(r.cands[0].hit, (0, 260));
    }

    #[test]
    fn odd_file_name_keeps_original_for_path() {
        let odd = OsString::from_wide(&[0x61, 0xD800, 0x2E, 0x72, 0x73]);
        let fs = FakeFs::new();
        fs.put(PathBuf::from(ROOT).join("src").join(&odd), "x");
        fs.put(r"C:\ws\src\ok.rs", "x");
        let idx = scan_all(&fs, &rules(), SLICE_BUDGET);
        let r = idx.query("a\u{FFFD}", 200);
        assert_eq!(r.total, 1);
        let c = &r.cands[0];
        assert_eq!(idx.name(c), "a\u{FFFD}.rs");
        assert_eq!(
            idx.path_of(Path::new(ROOT), c),
            PathBuf::from(ROOT).join("src").join(&odd)
        );
        let ok = idx.query("ok", 200);
        assert_eq!(
            idx.path_of(Path::new(r"\\?\C:\ws"), &ok.cands[0]),
            PathBuf::from(r"\\?\C:\ws").join("src").join("ok.rs")
        );
    }

    /// オフスクリーンの測定（`cargo test -p ulide-core --release -- --ignored bench_workspace_offscreen
    /// --nocapture`）：合成の 10 万件の名前一覧の作成・検索の時間、自然順の並べ替え（2 万件）。
    #[test]
    #[ignore]
    fn bench_workspace_offscreen() {
        use crate::workspace::natural::sort_entries;
        let fs = Gen {
            folders: 100,
            files: 1000,
            list_calls: AtomicUsize::new(0),
        };
        let cancel = AtomicBool::new(false);
        let r = rules();
        let t = Instant::now();
        let mut idx = NameIndex::new();
        let mut cur = Some(IndexCursor::new(PathBuf::from(ROOT)));
        let mut slices = 0;
        while let Some(c) = cur.take() {
            let (chunk, next, tr) = scan_slice(&fs, &r, c, SLICE_BUDGET, INDEX_CAP, &cancel);
            idx.push(chunk);
            slices += 1;
            cur = next;
            if tr {
                break;
            }
        }
        idx.finish(false);
        let build = t.elapsed();
        assert_eq!(idx.len(), 100_000);
        let mut lat: Vec<Duration> = ["d", "d00", "0042", "zzz", "_123", "d0099_999", "1", ".rs"]
            .iter()
            .cycle()
            .take(80)
            .map(|q| {
                let t = Instant::now();
                std::hint::black_box(idx.query(q, CANDIDATE_LIMIT));
                t.elapsed()
            })
            .collect();
        lat.sort();
        let p95 = lat[(lat.len() * 95).div_ceil(100) - 1];
        let mut names: Vec<(DirEntry, String)> = (0..20_000)
            .rev()
            .map(|i| {
                let n = format!("File{i}.txt");
                (
                    DirEntry {
                        name: OsString::from(&n),
                        is_dir: i % 7 == 0,
                        is_reparse: false,
                    },
                    n,
                )
            })
            .collect();
        let t = Instant::now();
        sort_entries(&mut names);
        let sort = t.elapsed();
        eprintln!(
            "index_build_100k={build:?} slices={slices} heap_per_entry={:.1}B query_p95={p95:?} query_max={:?} natural_sort_20k={sort:?}",
            idx.heap_bytes() as f64 / 100_000.0,
            lat.last().unwrap()
        );
    }
}
