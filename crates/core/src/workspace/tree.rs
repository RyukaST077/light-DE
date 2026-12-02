//! ファイルツリーのモデル（M-011 §5、R-05、A-005、A-014）。
//!
//! 名前は 1 本の `String` の領域（`names`）にまとめ、項目は 20 バイトの `Node`、子の一覧は読み込み済みの
//! フォルダだけが持つ（`child_lists`）。列挙の塊は呼び出し側（ワーカー）が `natural::sort_entries` で並べてから
//! 渡し、ここでは既存の子と O(n) でマージする。UTF-8 でない名前は元の `OsString` を `odd` に持つ
//! （`core` は `unsafe` を使えない）。読み込み直し（FR-031）は新しい一覧を別に作って差し替え、使われなくなった
//! 項目は `garbage` に数えて、半分を超えたら作り直す。

use std::borrow::Cow;
use std::cmp::Ordering;
use std::ffi::{OsStr, OsString};
use std::path::{Component, Path, PathBuf};

use ulide_platform::ErrorKind;
use ulide_platform::fs::DirEntry;

use super::natural;
use crate::search::fold;

/// 項目の番号（`nodes` の添字）。
pub type NodeId = u32;
/// ルートの項目。
pub const ROOT: NodeId = 0;

/// 「無し」を表す u32（親・子の一覧の添字・作り直しの対応表）。
const NONE: u32 = u32::MAX;
/// この件数以上の塊は `reserve_exact`（倍々の余りを出さない：W15）。小さい塊は通常の `reserve`
/// （小さいフォルダが多数あるときに再確保が二乗にならないように）。
const EXACT_MIN: usize = 256;

/// 項目の種類。リンクのフォルダ（ジャンクション等）はツリーでは辿る（M-011 §4.2）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NodeKind {
    File,
    Dir,
    DirLink,
}

/// フォルダの読み込み状態（`File` は常に `NotLoaded`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DirState {
    NotLoaded,
    Loading,
    Loaded,
    Unreadable,
}

/// `Node::flags`：「削除中…」の表示（単位 #9：R-04、W20）。
const FLAG_DELETING: u8 = 1;

/// 項目 1 つ（20 バイト）。
#[derive(Clone, Copy, Debug)]
struct Node {
    name_off: u32,
    /// 親（ルートは `NONE`）
    parent: u32,
    /// `child_lists` の添字（`NONE`＝まだ無い）
    children: u32,
    name_len: u16,
    kind: NodeKind,
    state: DirState,
    expanded: bool,
    /// 表示の印（`FLAG_*`。20 バイトの余りに収める）
    flags: u8,
}

/// 表示用の置き換え（S-13）：制御文字（U+0000〜001F・007F・0080〜009F）と双方向制御文字
/// （U+202A〜202E・2066〜2069）を `\u{XXXX}`（大文字 16 進、4 桁以上）の文字列にする。無ければ借用のまま返す。
pub fn escape_display(s: &str) -> Cow<'_, str> {
    fn needs(c: char) -> bool {
        c.is_control() || matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
    }
    if !s.chars().any(needs) {
        return Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len() + 16);
    for c in s.chars() {
        if needs(c) {
            out.push_str(&format!("\\u{{{:04X}}}", c as u32));
        } else {
            out.push(c);
        }
    }
    Cow::Owned(out)
}

/// 名前を `u16` の長さに収める（NTFS の名前は 255 文字までなので実際には切れない）。
fn clamp_name(s: &str) -> &str {
    let mut n = u16::MAX as usize;
    if s.len() <= n {
        return s;
    }
    while !s.is_char_boundary(n) {
        n -= 1;
    }
    &s[..n]
}

fn eq_fold(a: &str, b: &str) -> bool {
    a.chars().map(fold).eq(b.chars().map(fold))
}

/// パスの要素の比較（大文字小文字を区別しない。ドライブは `C:` と `\\?\C:` を同じとみなす）。
fn eq_component(a: Component<'_>, b: Component<'_>) -> bool {
    use std::path::Prefix::{Disk, VerbatimDisk};
    if let (Component::Prefix(pa), Component::Prefix(pb)) = (a, b)
        && let (Disk(x) | VerbatimDisk(x), Disk(y) | VerbatimDisk(y)) = (pa.kind(), pb.kind())
    {
        return x.eq_ignore_ascii_case(&y);
    }
    eq_fold(
        &a.as_os_str().to_string_lossy(),
        &b.as_os_str().to_string_lossy(),
    )
}

/// ファイルツリー（M-011 §5、R-05）。
pub struct Tree {
    root: PathBuf,
    nodes: Vec<Node>,
    names: String,
    child_lists: Vec<Vec<NodeId>>,
    /// UTF-8 でない名前の元の `OsString`（`NodeId` の昇順）
    odd: Vec<(NodeId, OsString)>,
    garbage: usize,
    /// 読み込み直しの最中のフォルダと、集めている新しい子の一覧（見える子は完了まで古いまま）
    reloads: Vec<(NodeId, Vec<NodeId>)>,
}

impl Tree {
    /// ルート 1 つの木（`Loading`・展開済み）。ルートの名前はパスの最後の要素、無ければ（ドライブ直下）パス全体。
    pub fn new(root: PathBuf) -> Tree {
        let name = match root.file_name() {
            Some(n) => n.to_string_lossy().into_owned(),
            None => root.to_string_lossy().into_owned(),
        };
        let mut t = Tree {
            root,
            nodes: Vec::with_capacity(1),
            names: String::new(),
            child_lists: Vec::new(),
            odd: Vec::new(),
            garbage: 0,
            reloads: Vec::new(),
        };
        let id = t.add_node(NONE, NodeKind::Dir, &name);
        let n = &mut t.nodes[id as usize];
        n.state = DirState::Loading;
        n.expanded = true;
        t
    }

    fn add_node(&mut self, parent: u32, kind: NodeKind, name: &str) -> NodeId {
        let name = clamp_name(name);
        let id = self.nodes.len() as NodeId;
        let name_off = self.names.len() as u32;
        self.names.push_str(name);
        self.nodes.push(Node {
            name_off,
            parent,
            children: NONE,
            name_len: name.len() as u16,
            kind,
            state: DirState::NotLoaded,
            expanded: false,
            flags: 0,
        });
        id
    }

    fn node(&self, id: NodeId) -> &Node {
        &self.nodes[id as usize]
    }

    /// ルートのパス。
    pub fn root_path(&self) -> &Path {
        &self.root
    }

    /// 作った項目の数（作り直しまでは使われなくなった項目も含む）。
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    /// 常に false（ルートがある）。`len` と対。
    pub fn is_empty(&self) -> bool {
        false
    }

    pub fn kind(&self, id: NodeId) -> NodeKind {
        self.node(id).kind
    }

    /// `File` は常に `NotLoaded`。
    pub fn state(&self, id: NodeId) -> DirState {
        self.node(id).state
    }

    pub fn is_expanded(&self, id: NodeId) -> bool {
        self.node(id).expanded
    }

    pub fn parent(&self, id: NodeId) -> Option<NodeId> {
        match self.node(id).parent {
            NONE => None,
            p => Some(p),
        }
    }

    /// 子（フォルダが先 → 自然順）。無ければ空。読み込み直しの最中は古い一覧のまま。
    pub fn children(&self, id: NodeId) -> &[NodeId] {
        match self.node(id).children {
            NONE => &[],
            c => &self.child_lists[c as usize],
        }
    }

    /// 名前（UTF-8。対でないサロゲートは U+FFFD）。
    pub fn name(&self, id: NodeId) -> &str {
        let n = self.node(id);
        let off = n.name_off as usize;
        &self.names[off..off + n.name_len as usize]
    }

    /// 表示用の名前（S-13 の置き換え済み）。
    pub fn display_name(&self, id: NodeId) -> Cow<'_, str> {
        escape_display(self.name(id))
    }

    /// 元の名前（UTF-8 でなければ `odd` から）。
    fn os_name(&self, id: NodeId) -> &OsStr {
        match self.odd.binary_search_by_key(&id, |(i, _)| *i) {
            Ok(k) => &self.odd[k].1,
            Err(_) => OsStr::new(self.name(id)),
        }
    }

    /// `NotLoaded` → `Loading`（読み込みを出すべきなら true）。それ以外は何もしない。
    pub fn begin_load(&mut self, id: NodeId) -> bool {
        let n = &mut self.nodes[id as usize];
        if n.kind != NodeKind::File && n.state == DirState::NotLoaded {
            n.state = DirState::Loading;
            true
        } else {
            false
        }
    }

    /// 読み込み直しを始める（FR-031）。`Loaded` のフォルダだけ。新しい子の一覧を集め始め、状態は `Loading`
    /// （`expanded` はそのまま）。見える子は `finish_load` まで古いまま。
    pub fn reload_begin(&mut self, id: NodeId) -> bool {
        let n = &mut self.nodes[id as usize];
        if n.kind == NodeKind::File
            || n.state != DirState::Loaded
            || self.reloads.iter().any(|r| r.0 == id)
        {
            return false;
        }
        n.state = DirState::Loading;
        self.reloads.push((id, Vec::new()));
        true
    }

    /// 項目の並びのキー：フォルダ（リンク含む）が先 → 自然順。
    fn key_cmp(&self, x: NodeId, y: NodeId) -> Ordering {
        (self.node(x).kind == NodeKind::File)
            .cmp(&(self.node(y).kind == NodeKind::File))
            .then_with(|| natural::cmp(self.name(x), self.name(y)))
    }

    /// 並べ済みの 2 つの一覧を O(n) でマージする（ちょうどの容量で確保）。
    fn merge(&self, a: Vec<NodeId>, b: Vec<NodeId>) -> Vec<NodeId> {
        let mut out = Vec::new();
        out.reserve_exact(a.len() + b.len());
        let (mut i, mut j) = (0, 0);
        while i < a.len() && j < b.len() {
            if self.key_cmp(a[i], b[j]) != Ordering::Greater {
                out.push(a[i]);
                i += 1;
            } else {
                out.push(b[j]);
                j += 1;
            }
        }
        out.extend_from_slice(&a[i..]);
        out.extend_from_slice(&b[j..]);
        out
    }

    /// 並べ済みの塊を `id` の子にマージする。`String` は `name.to_string_lossy()`。読み込み直しの最中は
    /// 見える子ではなく新しい一覧のほうに足す。
    pub fn append_sorted(&mut self, id: NodeId, chunk: Vec<(DirEntry, String)>) {
        if chunk.is_empty() || self.node(id).kind == NodeKind::File {
            return;
        }
        let n = chunk.len();
        let name_bytes: usize = chunk.iter().map(|(_, s)| clamp_name(s).len()).sum();
        if n >= EXACT_MIN {
            self.nodes.reserve_exact(n);
            self.names.reserve_exact(name_bytes);
        } else {
            self.nodes.reserve(n);
            self.names.reserve(name_bytes);
        }
        let mut new_ids: Vec<NodeId> = Vec::new();
        new_ids.reserve_exact(n);
        for (e, s) in chunk {
            let kind = match (e.is_dir, e.is_reparse) {
                (true, true) => NodeKind::DirLink,
                (true, false) => NodeKind::Dir,
                _ => NodeKind::File,
            };
            let nid = self.add_node(id, kind, &s);
            if e.name.to_str().is_none() {
                self.odd.push((nid, e.name));
            }
            new_ids.push(nid);
        }
        let pos = self.reloads.iter().position(|r| r.0 == id);
        let ci = self.node(id).children;
        let existing = match pos {
            Some(p) => std::mem::take(&mut self.reloads[p].1),
            None if ci != NONE => std::mem::take(&mut self.child_lists[ci as usize]),
            None => Vec::new(),
        };
        let merged = if existing.is_empty() {
            new_ids
        } else {
            self.merge(existing, new_ids)
        };
        match pos {
            Some(p) => self.reloads[p].1 = merged,
            None if ci != NONE => self.child_lists[ci as usize] = merged,
            None => {
                self.nodes[id as usize].children = self.child_lists.len() as u32;
                self.child_lists.push(merged);
            }
        }
    }

    /// 読み込みの完了（全部の塊を渡した後）。`Ok` → `Loaded`（初回は展開）、`Err`（種類は問わない）→
    /// `Unreadable`・子なし・折りたたみ（A-005）。読み込み直しの完了では新しい一覧に差し替え、名前と種類が
    /// 同じ古い子は古い `NodeId` を引き継ぐ（展開状態・子・選択が残る）。読み込み直しの `Err` は古い子を残す。
    /// 作り直した（`garbage` が半分を超えた）ときは、古い番号 → 新しい番号の対応表（落とした項目は
    /// `u32::MAX`）を返す。呼び出し側は持っている `NodeId` を付け替える。
    pub fn finish_load(
        &mut self,
        id: NodeId,
        result: Result<(), ErrorKind>,
    ) -> Option<Vec<NodeId>> {
        if let Some(p) = self.reloads.iter().position(|r| r.0 == id) {
            let (_, new_list) = self.reloads.swap_remove(p);
            self.nodes[id as usize].state = DirState::Loaded;
            match result {
                Ok(()) => self.swap_in(id, new_list),
                // 作りかけの新しい項目は使われない
                Err(_) => self.garbage += new_list.len(),
            }
        } else {
            let n = self.node(id);
            if n.kind == NodeKind::File
                || !matches!(n.state, DirState::Loading | DirState::NotLoaded)
            {
                return None;
            }
            match result {
                Ok(()) => {
                    let n = &mut self.nodes[id as usize];
                    n.state = DirState::Loaded;
                    n.expanded = true;
                }
                Err(_) => {
                    let ci = self.node(id).children;
                    if ci != NONE {
                        self.garbage += self.child_lists[ci as usize].len();
                        self.child_lists[ci as usize] = Vec::new();
                    }
                    let n = &mut self.nodes[id as usize];
                    n.state = DirState::Unreadable;
                    n.expanded = false;
                }
            }
            return None;
        }
        if self.garbage > self.nodes.len() / 2 && self.reloads.is_empty() {
            Some(self.compact())
        } else {
            None
        }
    }

    /// 読み込み直しの新しい一覧を差し替える。名前と種類が同じ古い子の `NodeId` を引き継ぐ。
    fn swap_in(&mut self, id: NodeId, mut new_list: Vec<NodeId>) {
        let ci = self.node(id).children;
        let old = if ci == NONE {
            Vec::new()
        } else {
            std::mem::take(&mut self.child_lists[ci as usize])
        };
        // 両方とも同じキーで並んでいるので、2 つの指で 1 回なぞる
        let mut oi = 0;
        let mut garbage = 0;
        for slot in new_list.iter_mut() {
            let cur = *slot;
            while oi < old.len() && self.key_cmp(old[oi], cur) == Ordering::Less {
                oi += 1;
                garbage += 1; // もう無い
            }
            if oi < old.len() && self.key_cmp(old[oi], cur) == Ordering::Equal {
                if self.node(old[oi]).kind == self.node(cur).kind {
                    *slot = old[oi];
                    garbage += 1; // 新しい重複を捨てる
                } else {
                    garbage += 1; // 同名で種類が変わった古い項目
                }
                oi += 1;
            }
        }
        garbage += old.len() - oi;
        self.garbage += garbage;
        if ci == NONE {
            self.nodes[id as usize].children = self.child_lists.len() as u32;
            self.child_lists.push(new_list);
        } else {
            self.child_lists[ci as usize] = new_list;
        }
    }

    /// ルートから辿れる項目だけで作り直す（幅優先で番号を振り直す）。`garbage = 0`。
    fn compact(&mut self) -> Vec<u32> {
        let mut remap = vec![NONE; self.nodes.len()];
        let mut order: Vec<NodeId> = vec![ROOT];
        remap[ROOT as usize] = 0;
        let (mut i, mut name_bytes, mut lists) = (0, 0, 0);
        while i < order.len() {
            let n = self.node(order[i]);
            i += 1;
            name_bytes += n.name_len as usize;
            if n.children != NONE {
                lists += 1;
                for &c in &self.child_lists[n.children as usize] {
                    remap[c as usize] = order.len() as u32;
                    order.push(c);
                }
            }
        }
        let mut nodes: Vec<Node> = Vec::new();
        nodes.reserve_exact(order.len());
        let mut names = String::new();
        names.reserve_exact(name_bytes);
        let mut child_lists: Vec<Vec<NodeId>> = Vec::new();
        child_lists.reserve_exact(lists);
        for &old in &order {
            let mut n = *self.node(old);
            n.name_off = names.len() as u32;
            names.push_str(self.name(old));
            if n.parent != NONE {
                n.parent = remap[n.parent as usize];
            }
            if n.children != NONE {
                let mut l: Vec<NodeId> = Vec::new();
                l.reserve_exact(self.child_lists[n.children as usize].len());
                l.extend(
                    self.child_lists[n.children as usize]
                        .iter()
                        .map(|&c| remap[c as usize]),
                );
                n.children = child_lists.len() as u32;
                child_lists.push(l);
            }
            nodes.push(n);
        }
        let mut odd: Vec<(NodeId, OsString)> = std::mem::take(&mut self.odd)
            .into_iter()
            .filter(|(i, _)| remap[*i as usize] != NONE)
            .map(|(i, s)| (remap[i as usize], s))
            .collect();
        odd.sort_by_key(|(i, _)| *i);
        odd.shrink_to_fit();
        self.nodes = nodes;
        self.names = names;
        self.child_lists = child_lists;
        self.odd = odd;
        self.garbage = 0;
        remap
    }

    /// 折りたたみ・展開を反転して新しい値を返す。`Unreadable` と `File` は展開しない（false のまま）。
    /// 子には触らない（FR-009）。
    pub fn toggle(&mut self, id: NodeId) -> bool {
        let on = !self.node(id).expanded;
        self.set_expanded(id, on);
        self.node(id).expanded
    }

    /// 展開状態を決める（`Unreadable`・`File` は無視）。
    pub fn set_expanded(&mut self, id: NodeId, on: bool) {
        let n = &mut self.nodes[id as usize];
        if n.kind != NodeKind::File && n.state != DirState::Unreadable {
            n.expanded = on;
        }
    }

    /// 名前だけを付け替える（名前の変更の成功：R-04、W18）。子・読み込み状態・展開状態・番号はそのまま。
    /// 新しい名前は `names` に追記し、古い名前は `garbage` に数える（作り直しで消える）。親の子の並びを
    /// 並べ直す（フォルダが先 → 自然順）。ルートは何もしない。
    pub fn rename_node(&mut self, id: NodeId, new_name: &str) {
        let Some(parent) = self.parent(id) else {
            return;
        };
        let name = clamp_name(new_name);
        let name_off = self.names.len() as u32;
        self.names.push_str(name);
        let n = &mut self.nodes[id as usize];
        n.name_off = name_off;
        n.name_len = name.len() as u16;
        self.garbage += 1;
        // 新しい名前は UTF-8 なので、元の `OsString` は要らない
        if let Ok(k) = self.odd.binary_search_by_key(&id, |(i, _)| *i) {
            self.odd.remove(k);
        }
        let ci = self.node(parent).children;
        if ci != NONE {
            let mut list = std::mem::take(&mut self.child_lists[ci as usize]);
            list.sort_by(|&a, &b| self.key_cmp(a, b));
            self.child_lists[ci as usize] = list;
        }
    }

    /// 「削除中…」の表示の印を立てる・外す（W20）。
    pub fn set_deleting(&mut self, id: NodeId, on: bool) {
        let n = &mut self.nodes[id as usize];
        if on {
            n.flags |= FLAG_DELETING;
        } else {
            n.flags &= !FLAG_DELETING;
        }
    }

    /// 「削除中…」の表示の印が立っているか。
    pub fn is_deleting(&self, id: NodeId) -> bool {
        self.node(id).flags & FLAG_DELETING != 0
    }

    /// 項目を除いた後に選ぶ項目：次の兄弟 → 前の兄弟 → 親（SCR-012 §4、W19）。ルートは `None`。
    pub fn sibling_after_removal(&self, id: NodeId) -> Option<NodeId> {
        let parent = self.parent(id)?;
        let list = self.children(parent);
        let Some(i) = list.iter().position(|&c| c == id) else {
            return Some(parent);
        };
        list.get(i + 1)
            .or_else(|| i.checked_sub(1).and_then(|j| list.get(j)))
            .copied()
            .or(Some(parent))
    }

    /// ルートの下の祖先を含む名前の列（ルート側が後ろ）。
    fn chain(&self, id: NodeId) -> Vec<NodeId> {
        let mut v = Vec::with_capacity(8);
        let mut cur = id;
        while let Some(p) = self.parent(cur) {
            v.push(cur);
            cur = p;
        }
        v
    }

    /// 項目の実パス。要素ごとに `push` する（ルートが `\\?\` の接頭辞を持つので `/` 区切りの文字列は渡さない）。
    pub fn path_of(&self, id: NodeId) -> PathBuf {
        let mut p = self.root.clone();
        for &c in self.chain(id).iter().rev() {
            p.push(self.os_name(c));
        }
        p
    }

    /// ルートからの `/` 区切りのパス（ルートは `""`）。`id` の子を `is_excluded` に渡すときの `rel_dir`。
    pub fn rel_dir_of(&self, id: NodeId) -> String {
        let chain = self.chain(id);
        let mut s = String::with_capacity(
            chain
                .iter()
                .map(|&c| self.node(c).name_len as usize + 1)
                .sum(),
        );
        for (i, &c) in chain.iter().rev().enumerate() {
            if i > 0 {
                s.push('/');
            }
            s.push_str(self.name(c));
        }
        s
    }

    /// パスに対応する項目（作ってある範囲だけ。ルートの接頭辞と各要素は大文字小文字を区別しない：W14）。
    pub fn node_by_path(&self, p: &Path) -> Option<NodeId> {
        let mut pc = p.components();
        for r in self.root.components() {
            if !eq_component(r, pc.next()?) {
                return None;
            }
        }
        let mut cur = ROOT;
        for c in pc {
            let want = c.as_os_str().to_string_lossy();
            cur = self
                .children(cur)
                .iter()
                .copied()
                .find(|&k| eq_fold(self.name(k), &want))?;
        }
        Some(cur)
    }

    /// 深さ（ルートは 0）。
    pub fn depth(&self, id: NodeId) -> u16 {
        let mut d = 0;
        let mut cur = id;
        while let Some(p) = self.parent(cur) {
            d += 1;
            cur = p;
        }
        d
    }

    /// 使われなくなった項目の数（読み込み直しで増える）。
    pub fn garbage(&self) -> usize {
        self.garbage
    }

    /// 確保量（容量ベース）のバイト数（SC-012：1 項目あたり 64 バイト以下）。
    pub fn heap_bytes(&self) -> usize {
        use std::mem::size_of;
        let lists = |v: &Vec<Vec<NodeId>>| {
            v.capacity() * size_of::<Vec<NodeId>>()
                + v.iter()
                    .map(|l| l.capacity() * size_of::<NodeId>())
                    .sum::<usize>()
        };
        self.nodes.capacity() * size_of::<Node>()
            + self.names.capacity()
            + lists(&self.child_lists)
            + self.reloads.capacity() * size_of::<(NodeId, Vec<NodeId>)>()
            + self
                .reloads
                .iter()
                .map(|r| r.1.capacity() * size_of::<NodeId>())
                .sum::<usize>()
            + self.odd.capacity() * size_of::<(NodeId, OsString)>()
            + self.odd.iter().map(|(_, s)| s.capacity()).sum::<usize>()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::exclude::ExcludeRules;
    use std::os::windows::ffi::OsStringExt;
    use ulide_platform::fake::FakeFs;
    use ulide_platform::fs::FsOps;

    const WS: &str = r"C:\ws";

    /// ワーカーと同じ手順：列挙 → 除外 → 並べ替え → `append_sorted`。
    fn feed(fs: &FakeFs, tree: &mut Tree, id: NodeId) -> Result<(), ErrorKind> {
        let path = tree.path_of(id);
        let rel = tree.rel_dir_of(id);
        let rules = ExcludeRules::default();
        fs.list_dir(&path, &mut |chunk| {
            let mut v: Vec<(DirEntry, String)> = chunk
                .into_iter()
                .filter(|e| !rules.is_excluded(&rel, &e.name.to_string_lossy()))
                .map(|e| {
                    let s = e.name.to_string_lossy().into_owned();
                    (e, s)
                })
                .collect();
            natural::sort_entries(&mut v);
            tree.append_sorted(id, v);
        })
        .map_err(|e| e.kind)
    }

    fn load(fs: &FakeFs, tree: &mut Tree, id: NodeId) -> Option<Vec<u32>> {
        tree.begin_load(id);
        let r = feed(fs, tree, id);
        tree.finish_load(id, r)
    }

    fn reload(fs: &FakeFs, tree: &mut Tree, id: NodeId) -> Option<Vec<u32>> {
        assert!(tree.reload_begin(id));
        let r = feed(fs, tree, id);
        tree.finish_load(id, r)
    }

    fn names(tree: &Tree, id: NodeId) -> Vec<&str> {
        tree.children(id).iter().map(|&c| tree.name(c)).collect()
    }

    fn child(tree: &Tree, id: NodeId, name: &str) -> NodeId {
        *tree
            .children(id)
            .iter()
            .find(|&&c| tree.name(c) == name)
            .unwrap_or_else(|| panic!("no child {name}"))
    }

    fn new_tree() -> Tree {
        Tree::new(PathBuf::from(WS))
    }

    fn is_sorted(tree: &Tree, id: NodeId) -> bool {
        tree.children(id).windows(2).all(|w| {
            let (a, b) = (w[0], w[1]);
            let (fa, fb) = (
                tree.kind(a) == NodeKind::File,
                tree.kind(b) == NodeKind::File,
            );
            !fa & fb || (fa == fb && natural::cmp(tree.name(a), tree.name(b)) == Ordering::Less)
        })
    }

    #[test]
    fn node_is_20_bytes() {
        assert_eq!(std::mem::size_of::<Node>(), 20);
    }

    #[test]
    fn new_root_name() {
        let t = new_tree();
        assert_eq!(t.name(ROOT), "ws");
        assert_eq!(t.state(ROOT), DirState::Loading);
        assert!(t.is_expanded(ROOT));
        assert_eq!(t.kind(ROOT), NodeKind::Dir);
        assert_eq!(t.len(), 1);
        assert_eq!(Tree::new(PathBuf::from(r"C:\")).name(ROOT), r"C:\");
        assert_eq!(t.parent(ROOT), None);
    }

    #[test]
    fn w01_root_listing_excludes_git() {
        let fs = FakeFs::new();
        fs.put(r"C:\ws\.git\HEAD", "x");
        fs.put(r"C:\ws\src\main.rs", "x");
        fs.put(r"C:\ws\b.txt", "x");
        let mut t = new_tree();
        assert!(load(&fs, &mut t, ROOT).is_none());
        assert_eq!(names(&t, ROOT), ["src", "b.txt"]);
        assert_eq!(t.state(ROOT), DirState::Loaded);
        assert!(t.is_expanded(ROOT));
        let src = child(&t, ROOT, "src");
        assert_eq!(t.kind(src), NodeKind::Dir);
        assert_eq!(t.state(src), DirState::NotLoaded);
        assert!(!t.is_expanded(src));
        assert_eq!(t.kind(child(&t, ROOT, "b.txt")), NodeKind::File);
        assert_eq!(t.parent(src), Some(ROOT));
    }

    #[test]
    fn w02_begin_load_once() {
        let fs = FakeFs::new();
        fs.put(r"C:\ws\src\main.rs", "x");
        fs.put(r"C:\ws\a.txt", "x");
        let mut t = new_tree();
        load(&fs, &mut t, ROOT);
        let src = child(&t, ROOT, "src");
        assert!(t.begin_load(src));
        assert_eq!(t.state(src), DirState::Loading);
        assert!(!t.begin_load(src));
        // 読み込み済み・ファイルは false
        assert!(!t.begin_load(ROOT));
        let a = child(&t, ROOT, "a.txt");
        assert!(!t.begin_load(a));
        assert_eq!(t.state(a), DirState::NotLoaded);
    }

    #[test]
    fn w03_large_dir_in_chunks_stays_sorted() {
        let fs = FakeFs::new();
        for i in 0..12_000 {
            // 数字の桁数が混ざる名前（バイト順と自然順が食い違う）
            fs.put(format!(r"C:\ws\src\f{i}.txt"), "");
        }
        let mut t = new_tree();
        fs.put(r"C:\ws\src\a.txt", "");
        load(&fs, &mut t, ROOT);
        let src = child(&t, ROOT, "src");
        t.begin_load(src);
        let path = t.path_of(src);
        let mut sizes = Vec::new();
        fs.list_dir(&path, &mut |chunk| {
            sizes.push(chunk.len());
            let mut v: Vec<(DirEntry, String)> = chunk
                .into_iter()
                .map(|e| {
                    let s = e.name.to_string_lossy().into_owned();
                    (e, s)
                })
                .collect();
            natural::sort_entries(&mut v);
            t.append_sorted(src, v);
            assert!(is_sorted(&t, src), "after chunk {}", sizes.len());
        })
        .unwrap();
        t.finish_load(src, Ok(()));
        assert_eq!(sizes, [5000, 5000, 2001]);
        assert_eq!(t.children(src).len(), 12_001);
        assert_eq!(t.name(t.children(src)[0]), "a.txt");
        assert_eq!(t.name(t.children(src)[1]), "f0.txt");
        assert_eq!(t.name(t.children(src)[11_999]), "f11998.txt");
        assert_eq!(t.state(src), DirState::Loaded);
    }

    fn denied(kind: Option<ErrorKind>) -> (FakeFs, Tree, NodeId, Result<(), ErrorKind>) {
        let fs = FakeFs::new();
        fs.put(r"C:\ws\b.txt", "x");
        match kind {
            None => fs.deny_dir(r"C:\ws\src"),
            Some(k) => {
                fs.put(r"C:\ws\src\m.rs", "x");
                fs.fail_dir(r"C:\ws\src", Some(k));
            }
        }
        let mut t = new_tree();
        load(&fs, &mut t, ROOT);
        let src = child(&t, ROOT, "src");
        t.begin_load(src);
        let r = feed(&fs, &mut t, src);
        (fs, t, src, r)
    }

    #[test]
    fn w04_permission_denied_is_unreadable() {
        let (_fs, mut t, src, r) = denied(None);
        assert_eq!(r, Err(ErrorKind::PermissionDenied));
        t.finish_load(src, r);
        assert_eq!(t.state(src), DirState::Unreadable);
        assert!(t.children(src).is_empty());
        assert!(!t.toggle(src));
        assert!(!t.is_expanded(src));
        t.set_expanded(src, true);
        assert!(!t.is_expanded(src));
        // 読み直しの対象にもならない
        assert!(!t.begin_load(src));
        assert!(!t.reload_begin(src));
    }

    #[test]
    fn w05_not_found_and_io_are_unreadable() {
        for k in [ErrorKind::NotFound, ErrorKind::Io] {
            let (_fs, mut t, src, r) = denied(Some(k));
            assert_eq!(r, Err(k));
            t.finish_load(src, r);
            assert_eq!(t.state(src), DirState::Unreadable, "{k:?}");
            assert!(!t.is_expanded(src));
            assert!(t.children(src).is_empty());
        }
    }

    #[test]
    fn w05_error_after_partial_chunks_drops_children() {
        let fs = FakeFs::new();
        fs.put(r"C:\ws\src\m.rs", "x");
        let mut t = new_tree();
        load(&fs, &mut t, ROOT);
        let src = child(&t, ROOT, "src");
        t.begin_load(src);
        feed(&fs, &mut t, src).unwrap();
        assert_eq!(t.children(src).len(), 1);
        t.finish_load(src, Err(ErrorKind::Io));
        assert_eq!(t.state(src), DirState::Unreadable);
        assert!(t.children(src).is_empty());
        assert_eq!(t.garbage(), 1);
    }

    #[test]
    fn w06_toggle_keeps_children_and_lists_once() {
        let fs = FakeFs::new();
        fs.put(r"C:\ws\src\main.rs", "x");
        let mut t = new_tree();
        load(&fs, &mut t, ROOT);
        let src = child(&t, ROOT, "src");
        load(&fs, &mut t, src);
        assert!(t.is_expanded(src));
        assert!(!t.toggle(src));
        assert_eq!(t.children(src).len(), 1);
        assert!(t.toggle(src));
        assert!(t.is_expanded(src));
        assert_eq!(fs.list_calls(), 2);
        // 読み込み済みなので begin_load は何も出さない
        assert!(!t.begin_load(src));
        assert_eq!(fs.list_calls(), 2);
    }

    #[test]
    fn w07_empty_folder() {
        let fs = FakeFs::new();
        fs.put_dir(r"C:\ws\empty");
        let mut t = new_tree();
        load(&fs, &mut t, ROOT);
        let e = child(&t, ROOT, "empty");
        load(&fs, &mut t, e);
        assert_eq!(t.state(e), DirState::Loaded);
        assert!(t.children(e).is_empty());
        assert!(t.is_expanded(e));
        assert!(!t.toggle(e));
        assert!(t.toggle(e));
    }

    #[test]
    fn w08_junction_is_followed() {
        let fs = FakeFs::new();
        fs.put(r"C:\ws\a.txt", "x");
        fs.put_link_dir(r"C:\ws\loop", r"C:\ws");
        let mut t = new_tree();
        load(&fs, &mut t, ROOT);
        let l = child(&t, ROOT, "loop");
        assert_eq!(t.kind(l), NodeKind::DirLink);
        assert_eq!(names(&t, ROOT), ["loop", "a.txt"]);
        load(&fs, &mut t, l);
        assert_eq!(t.state(l), DirState::Loaded);
        assert!(t.is_expanded(l));
        assert_eq!(names(&t, l), ["loop", "a.txt"]);
        assert_eq!(t.kind(child(&t, l, "loop")), NodeKind::DirLink);
        assert_eq!(t.depth(child(&t, l, "a.txt")), 2);
    }

    #[test]
    fn w09_bidi_name_is_escaped_for_display() {
        let fs = FakeFs::new();
        let n = "a\u{202E}b.txt";
        fs.put(format!(r"C:\ws\{n}"), "x");
        let mut t = new_tree();
        load(&fs, &mut t, ROOT);
        let id = t.children(ROOT)[0];
        assert_eq!(t.name(id), n);
        assert_eq!(t.display_name(id), "a\\u{202E}b.txt");
    }

    #[test]
    fn escape_display_cases() {
        assert!(matches!(escape_display("plain 日本.txt"), Cow::Borrowed(_)));
        assert_eq!(escape_display("a\u{0}b"), "a\\u{0000}b");
        assert_eq!(
            escape_display("\u{1F}\u{7F}\u{80}\u{9F}"),
            "\\u{001F}\\u{007F}\\u{0080}\\u{009F}"
        );
        assert_eq!(
            escape_display("\u{202A}\u{202E}\u{2066}\u{2069}"),
            "\\u{202A}\\u{202E}\\u{2066}\\u{2069}"
        );
        // 隣の文字（境界の外）はそのまま
        assert!(matches!(
            escape_display("\u{A0}\u{2029}\u{202F}\u{2065}\u{206A}"),
            Cow::Borrowed(_)
        ));
        assert_eq!(escape_display("a\tb\nc"), "a\\u{0009}b\\u{000A}c");
    }

    #[test]
    fn w10_non_utf8_name_keeps_original_in_path() {
        let odd = OsString::from_wide(&[0x61, 0xD800, 0x62]);
        let mut t = new_tree();
        t.append_sorted(
            ROOT,
            vec![
                (
                    DirEntry {
                        name: OsString::from("ok.txt"),
                        is_dir: false,
                        is_reparse: false,
                    },
                    "ok.txt".to_string(),
                ),
                (
                    DirEntry {
                        name: odd.clone(),
                        is_dir: false,
                        is_reparse: false,
                    },
                    odd.to_string_lossy().into_owned(),
                ),
            ],
        );
        t.finish_load(ROOT, Ok(()));
        let id = child(&t, ROOT, "a\u{FFFD}b");
        assert_eq!(t.path_of(id), PathBuf::from(WS).join(&odd));
        assert_ne!(t.path_of(id), PathBuf::from(WS).join("a\u{FFFD}b"));
        assert_eq!(t.display_name(id), "a\u{FFFD}b");
        let ok = child(&t, ROOT, "ok.txt");
        assert_eq!(t.path_of(ok), PathBuf::from(r"C:\ws\ok.txt"));
    }

    #[test]
    fn w11_paths_three_levels() {
        // `\\?\` 付きのルートでも、要素ごとに連結される
        for root in [WS, r"\\?\C:\ws"] {
            let fs = FakeFs::new();
            fs.put(PathBuf::from(root).join("a").join("b").join("c.txt"), "x");
            let mut t = Tree::new(PathBuf::from(root));
            load(&fs, &mut t, ROOT);
            let a = child(&t, ROOT, "a");
            load(&fs, &mut t, a);
            let b = child(&t, a, "b");
            load(&fs, &mut t, b);
            let c = child(&t, b, "c.txt");
            assert_eq!(
                t.path_of(c),
                PathBuf::from(root).join("a").join("b").join("c.txt")
            );
            assert_eq!(t.rel_dir_of(ROOT), "");
            assert_eq!(t.rel_dir_of(a), "a");
            assert_eq!(t.rel_dir_of(b), "a/b");
            assert_eq!(t.rel_dir_of(c), "a/b/c.txt");
            assert_eq!(t.depth(c), 3);
            assert_eq!(t.path_of(ROOT), PathBuf::from(root));
        }
    }

    #[test]
    fn w12_reload_keeps_expanded_state_and_counts_garbage() {
        let fs = FakeFs::new();
        fs.put(r"C:\ws\src\a.rs", "x");
        fs.put(r"C:\ws\src\sub\deep.rs", "x");
        fs.put(r"C:\ws\src\old.rs", "x");
        let mut t = new_tree();
        load(&fs, &mut t, ROOT);
        let src = child(&t, ROOT, "src");
        load(&fs, &mut t, src);
        let sub = child(&t, src, "sub");
        load(&fs, &mut t, sub);
        let a = child(&t, src, "a.rs");
        let deep = child(&t, sub, "deep.rs");
        t.set_expanded(sub, false);
        assert_eq!(t.garbage(), 0);

        fs.put(r"C:\ws\src\new.rs", "x");
        fs.remove(Path::new(r"C:\ws\src\old.rs"));
        assert!(reload(&fs, &mut t, src).is_none());
        assert_eq!(names(&t, src), ["sub", "a.rs", "new.rs"]);
        assert_eq!(t.state(src), DirState::Loaded);
        assert!(t.is_expanded(src));
        // 古い番号の引き継ぎ（折りたたんだ `sub` と、その中身）
        assert_eq!(child(&t, src, "sub"), sub);
        assert_eq!(child(&t, src, "a.rs"), a);
        assert!(!t.is_expanded(sub));
        assert_eq!(t.state(sub), DirState::Loaded);
        assert_eq!(t.children(sub), [deep]);
        // 重複 3（sub・a.rs・（old.rs は無い））＋古い old.rs
        assert_eq!(t.garbage(), 2 + 1);
        assert_eq!(t.path_of(deep), PathBuf::from(r"C:\ws\src\sub\deep.rs"));
    }

    #[test]
    fn reload_view_is_old_until_finish() {
        let fs = FakeFs::new();
        fs.put(r"C:\ws\a.rs", "x");
        let mut t = new_tree();
        load(&fs, &mut t, ROOT);
        assert!(!t.reload_begin(child(&t, ROOT, "a.rs")));
        fs.put(r"C:\ws\b.rs", "x");
        assert!(t.reload_begin(ROOT));
        assert!(!t.reload_begin(ROOT));
        assert_eq!(t.state(ROOT), DirState::Loading);
        assert!(t.is_expanded(ROOT));
        feed(&fs, &mut t, ROOT).unwrap();
        assert_eq!(names(&t, ROOT), ["a.rs"]);
        t.finish_load(ROOT, Ok(()));
        assert_eq!(names(&t, ROOT), ["a.rs", "b.rs"]);
        // 読み込み直しの失敗は古い子を残す
        assert!(t.reload_begin(ROOT));
        fs.fail_dir(WS, Some(ErrorKind::Io));
        let r = feed(&fs, &mut t, ROOT);
        t.finish_load(ROOT, r);
        assert_eq!(t.state(ROOT), DirState::Loaded);
        assert_eq!(names(&t, ROOT), ["a.rs", "b.rs"]);
    }

    #[test]
    fn reload_kind_change_does_not_reuse() {
        let fs = FakeFs::new();
        fs.put(r"C:\ws\x", "x");
        let mut t = new_tree();
        load(&fs, &mut t, ROOT);
        let old = child(&t, ROOT, "x");
        fs.remove(Path::new(r"C:\ws\x"));
        fs.put(r"C:\ws\x\f.txt", "x");
        reload(&fs, &mut t, ROOT);
        let new = child(&t, ROOT, "x");
        assert_ne!(new, old);
        assert_eq!(t.kind(new), NodeKind::Dir);
    }

    #[test]
    fn w13_compaction_after_garbage_exceeds_half() {
        let fs = FakeFs::new();
        fs.put(r"C:\ws\src\sub\deep.rs", "x");
        for i in 0..10 {
            fs.put(format!(r"C:\ws\src\old{i}.rs"), "x");
        }
        let mut t = new_tree();
        load(&fs, &mut t, ROOT);
        let src = child(&t, ROOT, "src");
        load(&fs, &mut t, src);
        let sub = child(&t, src, "sub");
        load(&fs, &mut t, sub);
        t.set_expanded(sub, false);
        let nodes_before = t.len();
        // 1 回目：古い 10 件を全部入れ替える（garbage 10 ＋ sub の重複 1 ＝ 11 ≦ 半分）
        for i in 0..10 {
            fs.remove(Path::new(&format!(r"C:\ws\src\old{i}.rs")));
            fs.put(format!(r"C:\ws\src\mid{i}.rs"), "x");
        }
        assert!(reload(&fs, &mut t, src).is_none());
        assert_eq!(t.garbage(), 11);
        assert!(t.len() > nodes_before);
        // 2 回目：また入れ替える → garbage が半分を超えて作り直される
        for i in 0..10 {
            fs.remove(Path::new(&format!(r"C:\ws\src\mid{i}.rs")));
            fs.put(format!(r"C:\ws\src\new{i}.rs"), "x");
        }
        let src_name = t.name(src).to_string();
        let remap = reload(&fs, &mut t, src).expect("compacted");
        assert_eq!(t.garbage(), 0);
        let (nsrc, nsub) = (remap[src as usize], remap[sub as usize]);
        assert_ne!(nsrc, u32::MAX);
        assert_eq!(t.name(nsrc), src_name);
        assert_eq!(t.name(nsub), "sub");
        assert!(!t.is_expanded(nsub), "folded state survives");
        assert!(t.is_expanded(nsrc));
        assert_eq!(t.state(nsub), DirState::Loaded);
        assert_eq!(t.name(t.children(nsub)[0]), "deep.rs");
        assert_eq!(t.children(nsrc).len(), 11);
        assert_eq!(t.name(t.children(nsrc)[1]), "new0.rs");
        assert_eq!(t.len(), 1 + 1 + 11 + 1); // root・src・子 11・deep.rs
        assert_eq!(
            t.path_of(t.children(nsub)[0]),
            PathBuf::from(r"C:\ws\src\sub\deep.rs")
        );
        assert_eq!(t.parent(nsrc), Some(ROOT));
        // 作り直しの後も読み込み直しできる
        assert!(reload(&fs, &mut t, nsrc).is_none());
        assert_eq!(t.children(nsrc).len(), 11);
    }

    #[test]
    fn w13_compaction_keeps_odd_names() {
        let odd = OsString::from_wide(&[0x7A, 0xD800]);
        let mk = |n: &OsString| {
            (
                DirEntry {
                    name: n.clone(),
                    is_dir: false,
                    is_reparse: false,
                },
                n.to_string_lossy().into_owned(),
            )
        };
        let mut t = new_tree();
        t.append_sorted(ROOT, vec![mk(&odd)]);
        t.finish_load(ROOT, Ok(()));
        let mut compacted = false;
        for round in 0..3 {
            assert!(t.reload_begin(ROOT));
            let other = OsString::from(format!("n{round}"));
            let mut v = vec![mk(&odd), mk(&other)];
            v.sort_by(|a, b| natural::cmp(&a.1, &b.1));
            t.append_sorted(ROOT, v);
            compacted |= t.finish_load(ROOT, Ok(())).is_some();
        }
        assert!(compacted);
        assert_eq!(t.odd.len(), 1);
        let found = child(&t, ROOT, "z\u{FFFD}");
        assert_eq!(t.path_of(found), PathBuf::from(WS).join(&odd));
    }

    #[test]
    fn w14_node_by_path_ignores_case() {
        let fs = FakeFs::new();
        fs.put(r"C:\WS\src\main.rs", "x");
        let mut t = Tree::new(PathBuf::from(r"C:\WS"));
        load(&fs, &mut t, ROOT);
        let src = child(&t, ROOT, "src");
        load(&fs, &mut t, src);
        let m = child(&t, src, "main.rs");
        assert_eq!(t.node_by_path(Path::new(r"C:\WS\SRC\MAIN.RS")), Some(m));
        assert_eq!(t.node_by_path(Path::new(r"c:\ws\src\main.rs")), Some(m));
        assert_eq!(t.node_by_path(Path::new(r"C:\WS")), Some(ROOT));
        assert_eq!(t.node_by_path(Path::new(r"C:\WS\SRC")), Some(src));
        assert_eq!(t.node_by_path(Path::new(r"C:\WS\SRC\NOPE.RS")), None);
        assert_eq!(t.node_by_path(Path::new(r"C:\OTHER\src\main.rs")), None);
        assert_eq!(t.node_by_path(Path::new(r"C:\")), None);
        assert_eq!(t.node_by_path(Path::new(r"D:\WS\src\main.rs")), None);
        // 作っていない範囲は None
        assert_eq!(t.node_by_path(Path::new(r"C:\WS\src\main.rs\x")), None);
        // `\\?\` の接頭辞の有無を問わない
        let mut t = Tree::new(PathBuf::from(r"\\?\C:\WS"));
        t.append_sorted(
            ROOT,
            vec![(
                DirEntry {
                    name: OsString::from("a.txt"),
                    is_dir: false,
                    is_reparse: false,
                },
                "a.txt".to_string(),
            )],
        );
        let a = t.children(ROOT)[0];
        assert_eq!(t.node_by_path(Path::new(r"C:\ws\A.TXT")), Some(a));
        assert_eq!(t.node_by_path(Path::new(r"\\?\c:\ws\a.txt")), Some(a));
    }

    // ---- 単位 #9：contracts/core-fileops.md §4（W17〜W20）・T045 ----

    /// `src`（展開済み）の子 3（`model`（展開済み・子 1）・`a.rs`・`b.rs`）、兄弟 `docs`・`spec`・`README.md`。
    fn w17_fs(src: &str) -> FakeFs {
        let fs = FakeFs::new();
        for p in [
            format!(r"C:\ws\{src}\model\domain.rs"),
            format!(r"C:\ws\{src}\a.rs"),
            format!(r"C:\ws\{src}\b.rs"),
            r"C:\ws\docs\x.md".to_string(),
            r"C:\ws\spec\y.md".to_string(),
            r"C:\ws\README.md".to_string(),
        ] {
            fs.put(p, "x");
        }
        fs
    }

    fn w17_tree(fs: &FakeFs) -> (Tree, NodeId, NodeId) {
        let mut t = new_tree();
        load(fs, &mut t, ROOT);
        let src = child(&t, ROOT, "src");
        load(fs, &mut t, src);
        let model = child(&t, src, "model");
        load(fs, &mut t, model);
        (t, src, model)
    }

    #[test]
    fn w17_reload_with_same_listing_keeps_items() {
        let fs = w17_fs("src");
        let (mut t, src, model) = w17_tree(&fs);
        let src_children = t.children(src).to_vec();
        let model_children = t.children(model).to_vec();
        assert!(reload(&fs, &mut t, ROOT).is_none());
        assert_eq!(child(&t, ROOT, "src"), src);
        assert!(t.is_expanded(src) && t.is_expanded(model));
        assert_eq!(t.state(src), DirState::Loaded);
        assert_eq!(t.state(model), DirState::Loaded);
        assert_eq!(t.children(src), src_children);
        assert_eq!(t.children(model), model_children);
        assert_eq!(names(&t, src), ["model", "a.rs", "b.rs"]);
    }

    #[test]
    fn w18_rename_node_then_parent_reload() {
        let fs = w17_fs("src");
        let (mut t, src, model) = w17_tree(&fs);
        assert_eq!(names(&t, ROOT), ["docs", "spec", "src", "README.md"]);
        let garbage = t.garbage();
        t.rename_node(src, "source");
        assert_eq!(t.garbage(), garbage + 1);
        assert_eq!(t.name(src), "source");
        // 親の子は自然順に並べ直す
        assert_eq!(names(&t, ROOT), ["docs", "source", "spec", "README.md"]);
        assert!(is_sorted(&t, ROOT));
        // ディスクは `source`
        let fs2 = w17_fs("source");
        reload(&fs2, &mut t, ROOT);
        let (s, m) = match t.node_by_path(Path::new(r"C:\ws\source")) {
            Some(s) => (s, t.node_by_path(Path::new(r"C:\ws\source\model")).unwrap()),
            None => panic!("no source"),
        };
        assert_eq!((s, m), (src, model));
        assert_eq!(names(&t, ROOT), ["docs", "source", "spec", "README.md"]);
        assert!(t.is_expanded(s));
        assert_eq!(t.state(s), DirState::Loaded);
        assert_eq!(names(&t, s), ["model", "a.rs", "b.rs"]);
        assert!(t.is_expanded(m));
        let domain = child(&t, m, "domain.rs");
        assert_eq!(
            t.path_of(domain),
            PathBuf::from(r"C:\ws\source\model\domain.rs")
        );
        assert_eq!(t.rel_dir_of(domain), "source/model/domain.rs");
        assert!(t.node_by_path(Path::new(r"C:\ws\src")).is_none());
    }

    #[test]
    fn rename_node_case_only_and_odd_name() {
        let odd = OsString::from_wide(&[0x61, 0xD800]);
        let mut t = new_tree();
        t.append_sorted(
            ROOT,
            vec![(
                DirEntry {
                    name: odd.clone(),
                    is_dir: false,
                    is_reparse: false,
                },
                odd.to_string_lossy().into_owned(),
            )],
        );
        t.finish_load(ROOT, Ok(()));
        let id = t.children(ROOT)[0];
        t.rename_node(id, "ok.txt");
        assert!(t.odd.is_empty());
        assert_eq!(t.path_of(id), PathBuf::from(r"C:\ws\ok.txt"));
        t.rename_node(id, "OK.txt");
        assert_eq!(t.name(id), "OK.txt");
        // ルートは名前を変えない
        t.rename_node(ROOT, "x");
        assert_eq!(t.name(ROOT), "ws");
    }

    #[test]
    fn w19_sibling_after_removal() {
        let fs = FakeFs::new();
        for n in ["a", "b", "c"] {
            fs.put(format!(r"C:\ws\d\{n}.txt"), "x");
        }
        fs.put(r"C:\ws\one\only.txt", "x");
        let mut t = new_tree();
        load(&fs, &mut t, ROOT);
        let d = child(&t, ROOT, "d");
        load(&fs, &mut t, d);
        let (a, b, c) = (
            child(&t, d, "a.txt"),
            child(&t, d, "b.txt"),
            child(&t, d, "c.txt"),
        );
        assert_eq!(t.sibling_after_removal(b), Some(c));
        assert_eq!(t.sibling_after_removal(c), Some(b));
        assert_eq!(t.sibling_after_removal(a), Some(b));
        let one = child(&t, ROOT, "one");
        load(&fs, &mut t, one);
        let only = child(&t, one, "only.txt");
        assert_eq!(t.sibling_after_removal(only), Some(one));
        assert_eq!(t.sibling_after_removal(ROOT), None);
    }

    #[test]
    fn w20_deleting_mark() {
        let fs = w17_fs("src");
        let (mut t, src, model) = w17_tree(&fs);
        assert!(!t.is_deleting(src));
        t.set_deleting(src, true);
        assert!(t.is_deleting(src));
        assert!(!t.is_deleting(model) && !t.is_deleting(ROOT));
        // 印は展開状態と別
        assert!(t.is_expanded(src));
        t.set_deleting(src, false);
        assert!(!t.is_deleting(src));
        assert!(t.is_expanded(src));
    }

    #[test]
    fn t045_create_and_rename_100_times_memory_stays_bounded() {
        // 30 項目のフォルダで作成・名前変更を 100 回（毎回親の読み込み直し）。偶数回は `tmp.rs` を作り、
        // 奇数回はそれを `tmp_{i}.rs` に名前変更する（前の `tmp_*` は消して 31〜32 項目に保つ）
        let fs = FakeFs::new();
        for i in 0..30 {
            fs.put(format!(r"C:\ws\src\f{i:02}.rs"), "x");
        }
        let mut t = new_tree();
        load(&fs, &mut t, ROOT);
        let src = child(&t, ROOT, "src");
        load(&fs, &mut t, src);
        let mut first = 0;
        let mut max = 0;
        let mut prev: Option<String> = None;
        for i in 0..100 {
            let src = t.node_by_path(Path::new(r"C:\ws\src")).unwrap();
            if i % 2 == 0 {
                fs.put(r"C:\ws\src\tmp.rs", "x");
            } else {
                let new = format!("tmp_{i}.rs");
                let id = t.node_by_path(Path::new(r"C:\ws\src\tmp.rs")).unwrap();
                t.rename_node(id, &new);
                fs.remove(Path::new(r"C:\ws\src\tmp.rs"));
                if let Some(p) = prev.replace(new.clone()) {
                    fs.remove(&PathBuf::from(r"C:\ws\src").join(p));
                }
                fs.put(PathBuf::from(r"C:\ws\src").join(&new), "x");
            }
            reload(&fs, &mut t, src);
            let src = t.node_by_path(Path::new(r"C:\ws\src")).unwrap();
            assert!(t.children(src).len() <= 32);
            assert!(t.is_expanded(src));
            let h = t.heap_bytes();
            if i == 0 {
                first = h;
            }
            max = max.max(h);
        }
        let last = t.heap_bytes();
        eprintln!("T045 heap_bytes first={first} max={max} last={last}");
        assert!(last <= first * 2, "first={first} last={last}");
        assert!(max <= first * 2, "first={first} max={max}");
    }

    #[test]
    fn w15_memory_per_entry() {
        let fs = FakeFs::new();
        for i in 0..20_000 {
            fs.put(format!(r"C:\ws\src\file_{i:07}"), "");
        }
        let mut t = new_tree();
        load(&fs, &mut t, ROOT);
        let src = child(&t, ROOT, "src");
        load(&fs, &mut t, src);
        assert_eq!(t.children(src).len(), 20_000);
        let per = t.heap_bytes() as f64 / 20_000.0;
        eprintln!("W15 heap_bytes/20000 = {per:.2}");
        assert!(t.heap_bytes() / 20_000 <= 64);
    }

    #[test]
    fn w15_many_small_dirs_stay_compact() {
        // 小さいフォルダが多数（塊が小さい）でも 1 項目あたりの確保が膨らまない
        let mut t = new_tree();
        let mk = |i: usize| {
            let n = format!("d{i}");
            (
                DirEntry {
                    name: OsString::from(&n),
                    is_dir: true,
                    is_reparse: false,
                },
                n,
            )
        };
        t.append_sorted(
            ROOT,
            (0..1000).map(mk).collect::<Vec<_>>().into_iter().collect(),
        );
        let dirs: Vec<NodeId> = t.children(ROOT).to_vec();
        for &d in &dirs {
            t.begin_load(d);
            let files: Vec<(DirEntry, String)> = (0..9)
                .map(|i| {
                    let n = format!("file{i}.rs");
                    (
                        DirEntry {
                            name: OsString::from(&n),
                            is_dir: false,
                            is_reparse: false,
                        },
                        n,
                    )
                })
                .collect();
            t.append_sorted(d, files);
            t.finish_load(d, Ok(()));
        }
        let per = t.heap_bytes() as f64 / t.len() as f64;
        eprintln!("small dirs heap_bytes/node = {per:.2}");
        assert!(t.heap_bytes() / t.len() <= 64);
    }
}
