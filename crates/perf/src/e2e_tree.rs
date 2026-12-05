//! `ulide-perf e2e --only tree`：E134〜E158（specs/008-workspace-file-tree/contracts/perf-cli.md §2）。
//!
//! 準備フォルダは `fixtures::ensure_tree_files`（`ws_a`・`ws_b`・`ws_deny`・`ws_noaccess`・`ws_link`・`ws_100k`・`s2`）。
//! 判定は probe の `tree`・`quick_open`・`marks`（と `tabs`・`doc`・`dialog`・`notice`・`hash`）と画素。
//!
//! 各ステップは単独で成り立つ：ステップごとに IDE を起動し直す（`ULIDE_PERF_WORKSPACE`・`ULIDE_PERF_OPEN` で前提の状態にする。
//! 手順に「ダイアログ」とあるものだけ Ctrl+K → Ctrl+O と `dialog::pick_folder` で開く）。パス・検索語・ファイルの内容は出力しない
//! （原則 V）。名前（ツリーの行・候補）と件数・添字だけを detail に書く。
//!
//! 期待する行の並び・候補は「準備フォルダの内容 → モデル（`MNode`）→ `visible`」と `expected_quick_open` から求める
//! （ツリーは フォルダが先・自然順・大文字小文字を区別しない、候補は 前方一致が先 → 名前が短い → 相対パス）。契約の文面との違い：
//! - E142：`do-main` も `main` に当たるので `["main.rs","MAIN_notes.txt","domain.rs"]`・3 件（指示された訂正）。
//! - E137：`End` で選ばれるのは最後の表示行（ファイルはフォルダの後に並ぶので `readme2.txt`。`f299.txt` ではない）。
//! - E154：`new_file.rs` は自然順で `main.rs` の後ろ（`lib.rs`・`main.rs`・`new_file.rs`）。

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::{Duration, Instant};

use windows::Win32::UI::Input::KeyboardAndMouse::*;

use crate::capture::{LIGHT, Shot, TOL, Theme};
use crate::dialog::{self, Answer};
use crate::e2e::Step;
use crate::e2e_ctx::{Ed, R, WAIT_MS, h};
use crate::e2e_edit::DIGIT_W_100;
use crate::e2e_find::{Polls, Rect, core_mean, l1, pct, share};
use crate::fixtures::{self, DenyGuard};
use crate::input::{self, Button, Mods};
use crate::layout;
use crate::open::OPEN_ENV;
use crate::probe::{Full, QuickOpenInfo, TreeInfo, TreeRow};
use crate::proc;

/// 起動時のテーマの上書き（`ULIDE_PERF_READY` があるときだけ IDE が読む：単位 #6 の A-014）
pub const THEME_ENV: &str = "ULIDE_PERF_THEME";
/// 起動時に開くワークスペース（`ULIDE_PERF_READY` があるときだけ IDE が読む：単位 #8 の M-54）
pub const WORKSPACE_ENV: &str = "ULIDE_PERF_WORKSPACE";
/// ツリーの行の高さ（DIP）
pub const ROW_H: f64 = 22.0;
/// ツリーの縦スクロールバーの幅（DIP）
const SCROLLBAR_W: f64 = 10.0;
/// 本文の 1 桁の幅（DIP。等幅）
const CHAR_W: f64 = DIGIT_W_100;
/// ワークスペースを開く・フォルダを列挙する待ちの上限
const OPEN_MS: u64 = 10_000;
/// ツリー・名前一覧の作成（10 万ファイル）を待つ上限
const BIG_MS: u64 = 60_000;
/// 画面の取り直し：最初の待ちと、取り直しの間隔・回数
const FIRST_WAIT: Duration = Duration::from_millis(250);
const RETRY_GAP: Duration = Duration::from_millis(150);
const ATTEMPTS: usize = 12;
/// 文字（ClearType のにじみ）を含む矩形の判定の許容
const TEXT_TOL: u32 = 16;
/// 文字の画素（矩形の背景から各成分の差の合計がこれ以上離れたもの）
const INK_MIN: i32 = 96;
/// E158：放置の秒数と CPU 時間の増加の上限（ms）
const IDLE_SECS: u64 = 5;
const IDLE_CPU_MAX_MS: f64 = 5.0;
/// E155：`WM_NULL` を送る間隔
const NULL_EVERY: Duration = Duration::from_millis(50);
/// `bidi\` の中のファイルの表示名（U+202E を `\u{202E}` の文字列に置き換えたもの：S-13）
pub const BIDI_DISPLAY: &str = "a\\u{202E}b.txt";

#[cfg(test)]
const IDS: [&str; 25] = [
    "E134", "E135", "E136", "E137", "E138", "E139", "E140", "E141", "E142", "E143", "E144", "E145",
    "E146", "E147", "E148", "E149", "E150", "E151", "E152", "E153", "E154", "E155", "E156", "E157",
    "E158",
];

// ---------------------------------------------------------------------------------------------
// 期待値（純粋関数）：自然順・モデル・表示行・候補

/// 自然順（大文字小文字を区別しない。連続する数字は数として比べる）。`b2.txt` < `b10.txt`、`README.md` < `readme2.txt`
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    fn digits(it: &mut std::iter::Peekable<std::str::Chars<'_>>) -> String {
        let mut s = String::new();
        while let Some(&c) = it.peek() {
            if !c.is_ascii_digit() {
                break;
            }
            s.push(c);
            it.next();
        }
        s
    }
    let (mut x, mut y) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (x.peek().copied(), y.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(c), Some(d)) if c.is_ascii_digit() && d.is_ascii_digit() => {
                let (p, q) = (digits(&mut x), digits(&mut y));
                let (p, q) = (p.trim_start_matches('0'), q.trim_start_matches('0'));
                let o = p.len().cmp(&q.len()).then_with(|| p.cmp(q));
                if o != Ordering::Equal {
                    return o;
                }
            }
            (Some(c), Some(d)) => {
                let (lc, ld) = (
                    c.to_lowercase().next().unwrap_or(c),
                    d.to_lowercase().next().unwrap_or(d),
                );
                if lc != ld {
                    return lc.cmp(&ld);
                }
                x.next();
                y.next();
            }
        }
    }
}

/// フォルダ・ファイルの木（準備フォルダの内容から作る期待のモデル）
#[derive(Debug, Clone, PartialEq)]
pub struct MNode {
    pub name: String,
    pub dir: bool,
    pub children: Vec<MNode>,
}

impl MNode {
    fn new(name: &str, dir: bool) -> MNode {
        MNode {
            name: name.to_string(),
            dir,
            children: Vec::new(),
        }
    }
}

fn insert(node: &mut MNode, parts: &[&str]) {
    let Some((first, rest)) = parts.split_first() else {
        return;
    };
    if rest.is_empty() {
        node.children.push(MNode::new(first, false));
        return;
    }
    let at = match node.children.iter().position(|c| c.dir && c.name == *first) {
        Some(i) => i,
        None => {
            node.children.push(MNode::new(first, true));
            node.children.len() - 1
        }
    };
    insert(&mut node.children[at], rest);
}

fn sort_children(node: &mut MNode) {
    node.children.sort_by(|a, b| {
        b.dir
            .cmp(&a.dir)
            .then_with(|| natural_cmp(&a.name, &b.name))
    });
    for c in &mut node.children {
        sort_children(c);
    }
}

/// `.git`（とその配下）はツリーにも名前一覧にも出ない（FR-010）
fn hidden_by_default(rel: &str) -> bool {
    rel.split('/').any(|p| p == ".git")
}

/// 準備フォルダの（相対パス、内容）から、ルート名 `root` のモデルを作る（`.git` を除く）
pub fn build_model(root: &str, files: &[(String, String)]) -> MNode {
    let mut r = MNode::new(root, true);
    for (p, _) in files.iter().filter(|(p, _)| !hidden_by_default(p)) {
        let parts: Vec<&str> = p.split('/').collect();
        insert(&mut r, &parts);
    }
    sort_children(&mut r);
    r
}

/// 表示行（展開済みの項目を深さ優先で平らにしたもの）
#[derive(Debug, Clone, PartialEq)]
pub struct VRow {
    pub name: String,
    pub depth: u64,
    pub dir: bool,
    /// ルートからの相対パス（`/` 区切り。ルートは空）
    pub path: String,
}

/// 展開済みのフォルダの相対パス（ルートは `""`）の集合
pub fn exp(paths: &[&str]) -> HashSet<String> {
    paths.iter().map(|p| (*p).to_string()).collect()
}

/// `expanded` のフォルダだけを開いた表示行（ルートを先頭に）
pub fn visible(root: &MNode, expanded: &HashSet<String>) -> Vec<VRow> {
    fn walk(n: &MNode, path: &str, depth: u64, ex: &HashSet<String>, out: &mut Vec<VRow>) {
        out.push(VRow {
            name: n.name.clone(),
            depth,
            dir: n.dir,
            path: path.to_string(),
        });
        if n.dir && ex.contains(path) {
            for c in &n.children {
                let p = if path.is_empty() {
                    c.name.clone()
                } else {
                    format!("{path}/{}", c.name)
                };
                walk(c, &p, depth + 1, ex, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(root, "", 0, expanded, &mut out);
    out
}

fn names_of(rows: &[VRow]) -> Vec<String> {
    rows.iter().map(|r| r.name.clone()).collect()
}

/// ファイル名検索の期待の候補（名前）。ファイルの名前（フォルダは含まない）に `query` が（大文字小文字を区別せず）含まれるもの。
/// 並びは 前方一致が先 → 名前が短い → 相対パス（FR-025）。`.git` の中は出ない
pub fn expected_quick_open(query: &str, files: &[(String, String)]) -> Vec<String> {
    let q = query.to_lowercase();
    let mut hits: Vec<(bool, usize, &str, &str)> = files
        .iter()
        .filter(|(p, _)| !hidden_by_default(p))
        .filter_map(|(p, _)| {
            let name = p.rsplit('/').next().unwrap_or(p);
            let low = name.to_lowercase();
            low.contains(&q)
                .then(|| (!low.starts_with(&q), name.chars().count(), p.as_str(), name))
        })
        .collect();
    hits.sort();
    hits.into_iter().map(|(_, _, _, n)| n.to_string()).collect()
}

fn ws_a_files() -> Vec<(String, String)> {
    fixtures::ws_a_files()
}

fn ws_a_model() -> MNode {
    build_model("ws_a", &ws_a_files())
}

/// 表示中の行の名前が、期待の表示行 `want`（`scroll` 行目から）の続きと一致するか
fn names_match(t: &TreeInfo, want: &[String]) -> bool {
    let names = t.names();
    let start = t.scroll as usize;
    !names.is_empty()
        && want
            .get(start..start + names.len())
            .is_some_and(|w| w.iter().map(String::as_str).eq(names.iter().copied()))
}

// ---------------------------------------------------------------------------------------------
// 幾何（純粋関数）。ツリー領域 `rect` と行の `y` はクライアントの DIP

/// 展開記号 ▸／▾ の箱（幅 16）：x = rect.x + 4 + depth × 16
pub fn expander_box(rect: [f64; 4], depth: u64, row_y: f64) -> [f64; 4] {
    [rect[0] + 4.0 + depth as f64 * 16.0, row_y, 16.0, ROW_H]
}

/// 展開記号の中央（クリックする点）
pub fn expander_center(rect: [f64; 4], depth: u64, row_y: f64) -> (f64, f64) {
    let b = expander_box(rect, depth, row_y);
    (b[0] + b[2] / 2.0, b[1] + b[3] / 2.0)
}

/// 名前の左端：展開記号の箱の右
pub fn name_left(rect: [f64; 4], depth: u64) -> f64 {
    rect[0] + 4.0 + depth as f64 * 16.0 + 16.0
}

/// 縦スクロールバーのつまみ（右端の 10 DIP）。行が表示域に収まるなら None。長さ = clamp(h × 見える行数 / 全行数, 24, h)、
/// 位置 = rect.y + (h − 長さ) × scroll / 最大のスクロール
pub fn thumb_rect(
    rect: [f64; 4],
    scroll: u64,
    total_rows: usize,
    visible_rows: usize,
) -> Option<[f64; 4]> {
    if total_rows <= visible_rows || visible_rows == 0 {
        return None;
    }
    let hh = rect[3];
    let len = (hh * visible_rows as f64 / total_rows as f64).clamp(24.0, hh);
    let max_scroll = (total_rows - visible_rows) as f64;
    let y = rect[1] + (hh - len) * (scroll as f64 / max_scroll).clamp(0.0, 1.0);
    Some([rect[0] + rect[2] - SCROLLBAR_W, y, SCROLLBAR_W, len])
}

/// 行がツリーの表示域の中にあるか（上端が域の中で、半分以上見えている）
pub fn row_in_view(t: &TreeInfo, r: &TreeRow) -> bool {
    r.y >= t.rect[1] - 0.5 && r.y + ROW_H / 2.0 <= t.rect[1] + t.rect[3]
}

/// E158 の判定：CPU 時間の増加（100 ns 単位）が上限以下か。増加（ms）を返す
pub fn idle_cpu_verdict(delta_100ns: u64, what: &str) -> Result<f64, String> {
    let ms = delta_100ns as f64 / 10_000.0;
    if ms > IDLE_CPU_MAX_MS {
        Err(format!(
            "{what}: CPU time grew by {ms:.2} ms in {IDLE_SECS} s (limit {IDLE_CPU_MAX_MS} ms)"
        ))
    } else {
        Ok(ms)
    }
}

// ---------------------------------------------------------------------------------------------
// 画素の判定（純粋関数）

fn rect_px(sc: f64, r: [f64; 4]) -> Rect {
    (
        (r[0] * sc).round() as i32,
        (r[1] * sc).round() as i32,
        ((r[0] + r[2]) * sc).round() as i32,
        ((r[1] + r[3]) * sc).round() as i32,
    )
}

fn clip(shot: &Shot, r: Rect) -> Rect {
    (r.0.max(0), r.1.max(0), r.2.min(shot.w), r.3.min(shot.h))
}

/// 矩形の中で最も多い色（背景とみなす）
fn mode_color(shot: &Shot, r: Rect) -> Option<u32> {
    let r = clip(shot, r);
    let mut count: HashMap<u32, u32> = HashMap::new();
    for y in r.1..r.3 {
        for x in r.0..r.2 {
            *count.entry(shot.pixel(x, y)).or_insert(0) += 1;
        }
    }
    count
        .into_iter()
        .max_by_key(|&(c, n)| (n, c))
        .map(|(c, _)| c)
}

/// 矩形の中の文字の画素の数（その矩形の背景の色から [`INK_MIN`] 以上離れた画素）
fn ink_count(shot: &Shot, r: Rect) -> usize {
    let Some(bg) = mode_color(shot, r) else {
        return 0;
    };
    let r = clip(shot, r);
    let mut n = 0;
    for y in r.1..r.3 {
        for x in r.0..r.2 {
            if l1(shot.pixel(x, y), bg) >= INK_MIN {
                n += 1;
            }
        }
    }
    n
}

/// 2 つの取り込みの同じ矩形の中で、色が大きく違う画素の数
fn diff_in(a: &Shot, b: &Shot, r: Rect) -> usize {
    let r = clip(a, clip(b, r));
    let mut n = 0;
    for y in r.1..r.3 {
        for x in r.0..r.2 {
            if l1(a.pixel(x, y), b.pixel(x, y)) >= 48 {
                n += 1;
            }
        }
    }
    n
}

/// 行の名前の位置の矩形（名前の左端から 24 DIP、行の高さ）
fn row_text_rect(t: &TreeInfo, r: &TreeRow, width: f64) -> [f64; 4] {
    [name_left(t.rect, r.depth), r.y, width, ROW_H]
}

/// 候補の矩形の枠が `focus_border`、背景が `chrome_bg`（E142）。矩形は `quick_open.rect`
fn check_overlay(shot: &Shot, sc: f64, q: &QuickOpenInfo, th: &Theme) -> Result<String, String> {
    let r = rect_px(sc, q.rect);
    if r.2 - r.0 < 20 || r.3 - r.1 < 10 {
        return Err(format!("the overlay rect {:?} is empty", q.rect));
    }
    let width = (r.2 - r.0 - 8).max(1) as usize;
    // 枠：上端の帯（枠の太さの余裕を見て上下に 1〜2 画素）に `focus_border` が横幅の半分以上
    let edge = shot.count_near(r.0 + 4, r.1 - 1, r.2 - 4, r.1 + 3, th.focus_border, TOL);
    let edge_b = shot.count_near(r.0 + 4, r.3 - 3, r.2 - 4, r.3 + 1, th.focus_border, TOL);
    if edge < width / 2 && edge_b < width / 2 {
        return Err(format!(
            "no focus_border frame on the overlay rect (top {edge} px, bottom {edge_b} px, need >= {})",
            width / 2
        ));
    }
    let inner = (r.0 + 6, r.1 + 6, r.2 - 6, r.3 - 6);
    let bg = share(shot, inner, &[th.chrome_bg], TOL);
    if bg < 400 {
        return Err(format!(
            "the overlay background is chrome_bg on only {} of its area (need >= 40.0%)",
            pct(bg)
        ));
    }
    Ok(format!("frame {edge}/{edge_b} px, chrome_bg {}", pct(bg)))
}

// ---------------------------------------------------------------------------------------------
// 実行コンテキストの道具

fn tree_of(f: &Full) -> Result<&TreeInfo, String> {
    f.tree
        .as_ref()
        .ok_or_else(|| format!("the probe's tree is null (no workspace): {}", f.brief()))
}

fn qo_of(f: &Full) -> Result<&QuickOpenInfo, String> {
    f.quick_open
        .as_ref()
        .ok_or_else(|| format!("the probe's quick_open is null: {}", f.brief()))
}

fn qo_closed(f: &Full) -> bool {
    f.quick_open.as_ref().is_none_or(|q| !q.open)
}

/// ツリーの要約（失敗の detail 用。名前と添字だけ）
fn tb(f: &Full) -> String {
    let t = match &f.tree {
        None => "tree null".to_string(),
        Some(t) => {
            let names = t.names();
            let shown: Vec<&str> = names.iter().copied().take(24).collect();
            format!(
                "tree root {:?} focus {} selected {:?} scroll {} listings {} index {}/{} rows {} {:?}{}",
                t.root,
                t.focus,
                t.selected,
                t.scroll,
                t.listings,
                t.index,
                t.index_len,
                names.len(),
                shown,
                if names.len() > shown.len() {
                    " ..."
                } else {
                    ""
                }
            )
        }
    };
    let q = match &f.quick_open {
        None => "quick_open null".to_string(),
        Some(q) => format!(
            "quick_open open {} q {} total {} sel {} status {} items {:?}",
            q.open, q.query_chars, q.total, q.selected, q.status, q.items
        ),
    };
    format!("{t}; {q}; {}", f.brief())
}

/// probe の `tree` が条件を満たすまで待つ。失敗の detail にはツリーの要約を付ける
fn wait_tree(
    ed: &Ed,
    what: &str,
    ms: u64,
    pred: impl Fn(&TreeInfo, &Full) -> bool,
) -> Result<Full, String> {
    ed.wait(what, ms, |f| f.tree.as_ref().is_some_and(|t| pred(t, f)))
        .map_err(|e| format!("{e}; {}", ed.full().map_or(String::new(), |f| tb(&f))))
}

/// probe の `quick_open` が条件を満たすまで待つ
fn wait_qo(
    ed: &Ed,
    what: &str,
    ms: u64,
    pred: impl Fn(&QuickOpenInfo, &Full) -> bool,
) -> Result<Full, String> {
    ed.wait(what, ms, |f| {
        f.quick_open.as_ref().is_some_and(|q| pred(q, f))
    })
    .map_err(|e| format!("{e}; {}", ed.full().map_or(String::new(), |f| tb(&f))))
}

fn tap(ed: &Ed, vk: VIRTUAL_KEY) -> Result<(), String> {
    ed.fg()?;
    input::tap(vk);
    Ok(())
}

fn chord(ed: &Ed, mods: Mods, vk: VIRTUAL_KEY) -> Result<(), String> {
    ed.fg()?;
    input::chord(mods, vk);
    Ok(())
}

/// キーを 1 回押し、選択の添字が変わるまで待つ
fn press_sel(ed: &Ed, vk: VIRTUAL_KEY) -> Result<Full, String> {
    let before = tree_of(&ed.full()?)?.selected;
    tap(ed, vk)?;
    wait_tree(ed, "the selection moves", WAIT_MS, |t, _| {
        t.selected != before
    })
}

/// ↓ で `name` の行を選ぶ。選択が先頭でも `name` でもなければ、先に Home で先頭へ戻る（選択の初期位置に頼らない）
fn select_name(ed: &Ed, name: &str) -> Result<Full, String> {
    let mut f = ed.full()?;
    {
        let t = tree_of(&f)?;
        if t.selected != Some(0) && t.selected_name() != Some(name) {
            tap(ed, VK_HOME)?;
            f = wait_tree(ed, "Home selects the root", WAIT_MS, |t, _| {
                t.selected == Some(0)
            })?;
        }
    }
    for _ in 0..600 {
        if tree_of(&f)?.selected_name() == Some(name) {
            return Ok(f);
        }
        f = press_sel(ed, VK_DOWN)?;
    }
    Err(format!(
        "could not select {name} with the Down key: {}",
        tb(&f)
    ))
}

/// 選択中の行（`name`）を → で展開し、読み込みが済むまで待つ
fn expand_selected(ed: &Ed, name: &str) -> Result<Full, String> {
    tap(ed, VK_RIGHT)?;
    wait_tree(
        ed,
        &format!("{name} expanded and loaded"),
        OPEN_MS,
        |t, _| {
            t.selected_row()
                .is_some_and(|r| r.name == name && r.expanded && r.state == "loaded")
        },
    )
}

/// `name` を選んで展開する
fn expand(ed: &Ed, name: &str) -> Result<Full, String> {
    select_name(ed, name)?;
    expand_selected(ed, name)
}

/// ツリーにフォーカスがあるようにする（F6 で巡回。最大 4 回）
fn focus_tree(ed: &Ed) -> Result<(), String> {
    for _ in 0..4 {
        if ed.full()?.tree.as_ref().is_some_and(|t| t.focus) {
            return Ok(());
        }
        tap(ed, VK_F6)?;
        sleep(Duration::from_millis(250));
    }
    Err("F6 did not move the focus to the tree".into())
}

/// エディタにフォーカスがあるようにする（ツリーにフォーカスが無く、名前検索が閉じている。F6 で巡回。最大 4 回）
fn focus_editor(ed: &Ed) -> Result<(), String> {
    for _ in 0..4 {
        let f = ed.full()?;
        if f.tree.as_ref().is_none_or(|t| !t.focus) && qo_closed(&f) {
            return Ok(());
        }
        tap(ed, VK_F6)?;
        sleep(Duration::from_millis(250));
    }
    Err("F6 did not move the focus to the editor".into())
}

/// Ctrl+K → Ctrl+O → フォルダ選択ダイアログ（OS の IFileOpenDialog）で `path` を選ぶ
fn open_folder_dialog(ed: &Ed, path: &Path) -> Result<(), String> {
    ed.fg()?;
    input::open_folder_keys();
    dialog::pick_folder(&ed.ide, path)
}

/// Ctrl+P → 名前検索が開くまで待つ
fn open_qo(ed: &Ed) -> Result<Full, String> {
    chord(ed, Mods::CTRL, VK_P)?;
    wait_qo(ed, "Ctrl+P opens the quick-open", WAIT_MS, |q, _| q.open)
}

/// 検索語を入れ替える（`replace` なら Ctrl+A で全選択してから）
fn type_query(ed: &Ed, text: &str, replace: bool) -> Result<(), String> {
    ed.fg()?;
    if replace {
        input::chord(Mods::CTRL, VK_A);
    }
    input::type_text(text);
    Ok(())
}

/// 検索語 `query`（`n` 文字）の結果が出るまで待つ（`status` が `status` の 1 つ。`items`・`total` は期待と同じ）
fn wait_candidates(ed: &Ed, query: &str, status: &[&str], want: &[String]) -> Result<Full, String> {
    let n = query.chars().count() as u64;
    wait_qo(
        ed,
        &format!("candidates for a {n}-char query: {want:?}"),
        WAIT_MS,
        |q, _| {
            q.open
                && q.query_chars == n
                && status.contains(&q.status.as_str())
                && q.items == want
                && q.total == want.len() as u64
        },
    )
}

/// 名前検索を Esc で閉じる
fn close_qo(ed: &Ed) -> Result<Full, String> {
    tap(ed, VK_ESCAPE)?;
    ed.wait("the quick-open closes", WAIT_MS, qo_closed)
}

/// 画面を取り込んで判定する：待ち → 取り込み → 判定。失敗なら間隔を置いて取り直す。最後の画像は `--shots` に保存する
fn settle(ed: &Ed, id: &str, mut f: impl FnMut(&Shot, &Full, f64) -> R) -> R {
    sleep(FIRST_WAIT);
    let mut last = String::from("no capture");
    for attempt in 0..ATTEMPTS {
        if attempt > 0 {
            sleep(RETRY_GAP);
        }
        let (Ok((shot, sc)), Ok(full)) = (ed.capture(), ed.full()) else {
            last = "screen capture or probe failed".into();
            continue;
        };
        let r = f(&shot, &full, f64::from(sc));
        if r.is_ok() || attempt == ATTEMPTS - 1 {
            ed.save_shot(id, &shot);
        }
        match r {
            Ok(d) => return Ok(d),
            Err(e) => last = e,
        }
    }
    Err(last)
}

/// 画面を 1 回取り込む（再描画の遅れのため少し待つ）
fn grab(ed: &Ed) -> Result<(Shot, f64), String> {
    sleep(FIRST_WAIT);
    let (s, sc) = ed.capture()?;
    Ok((s, f64::from(sc)))
}

/// クライアントの DIP の点をクリックする
fn click_dip(ed: &Ed, x: f64, y: f64, b: Button) -> Result<(), String> {
    let (sx, sy) = dip_screen(ed, x, y)?;
    ed.fg()?;
    input::click(sx, sy, b);
    Ok(())
}

fn dip_screen(ed: &Ed, x: f64, y: f64) -> Result<(i32, i32), String> {
    let (ox, oy, _, _, sc) = ed.info()?;
    Ok(input::dip_to_screen((ox, oy), sc, x, y))
}

/// ダブルクリック（同じ点を続けて 2 回。前の操作との間を OS のダブルクリックの時間だけ空ける）
fn double_click_dip(ed: &Ed, x: f64, y: f64) -> Result<(), String> {
    let wait = u64::from(unsafe { GetDoubleClickTime() });
    sleep(Duration::from_millis(wait + 100));
    let (sx, sy) = dip_screen(ed, x, y)?;
    ed.fg()?;
    input::mouse_move(sx, sy);
    input::click(sx, sy, Button::Left);
    sleep(Duration::from_millis(40));
    input::click(sx, sy, Button::Left);
    Ok(())
}

/// 表示中の行の中心（クリックする点：名前の少し右）
fn row_point(t: &TreeInfo, r: &TreeRow) -> (f64, f64) {
    (name_left(t.rect, r.depth) + 12.0, r.y + ROW_H / 2.0)
}

fn row_of<'a>(f: &'a Full, name: &str) -> Result<(&'a TreeInfo, &'a TreeRow), String> {
    let t = tree_of(f)?;
    let r = t
        .row(name)
        .ok_or_else(|| format!("row {name} is not on screen: {}", tb(f)))?;
    Ok((t, r))
}

/// `src\main.rs` を選んで Enter で開く（ツリーのキー操作だけで）。アクティブなタブ `main.rs` の probe を返す
fn open_main_by_keys(ed: &Ed) -> Result<Full, String> {
    expand(ed, "src")?;
    select_name(ed, "main.rs")?;
    tap(ed, VK_RETURN)?;
    ed.wait("main.rs opened by Enter", WAIT_MS, |f| {
        f.is_active("main.rs") && !f.busy() && f.dialog.is_none()
    })
}

fn expected_main_hash() -> u64 {
    h(fixtures::BUILD_RS)
}

// ---------------------------------------------------------------------------------------------
// E134〜E141：ワークスペースを開く・ツリーの操作

fn e134(ed: &mut Ed) -> R {
    let model = ws_a_model();
    let want = names_of(&visible(&model, &exp(&[""])));
    open_folder_dialog(ed, &fixtures::tree_dir("ws_a"))?;
    let f = wait_tree(ed, "ws_a opened", OPEN_MS, |t, _| {
        t.root.as_deref() == Some("ws_a") && names_match(t, &want) && t.rows.len() == want.len()
    })?;
    let t = tree_of(&f)?;
    if t.names().contains(&".git") {
        return Err(format!(".git is listed: {}", tb(&f)));
    }
    if !t.focus || t.selected != Some(0) {
        return Err(format!("want focus and the root selected: {}", tb(&f)));
    }
    let notes = settle(ed, "E134", |shot, f, sc| {
        let t = tree_of(f)?;
        let mut inks = Vec::new();
        for r in t.rows.iter().take(3) {
            let n = ink_count(shot, rect_px(sc, row_text_rect(t, r, 24.0)));
            if n < 20 {
                return Err(format!("row {} has no text pixels ({n} px)", r.name));
            }
            inks.push(n.to_string());
        }
        Ok(format!(
            "text pixels in the first 3 rows: {}",
            inks.join("/")
        ))
    })?;
    Ok(format!(
        "root ws_a, {} rows in the order {:?}, no .git, focus, root selected; {notes}",
        want.len(),
        want
    ))
}

fn e135(ed: &mut Ed) -> R {
    let m = ws_a_model();
    select_name(ed, "src")?;
    let (before, sc) = grab(ed)?;
    let f = ed.full()?;
    let (t0, src0) = row_of(&f, "src")?;
    let box0 = rect_px(sc, expander_box(t0.rect, src0.depth, src0.y));
    let ink0 = ink_count(&before, box0);
    let f = expand_selected(ed, "src")?;
    let want = names_of(&visible(&m, &exp(&["", "src"])));
    let t = tree_of(&f)?;
    if !names_match(t, &want) {
        return Err(format!("want rows {want:?}: {}", tb(&f)));
    }
    let at = t.rows.iter().position(|r| r.name == "src").unwrap_or(0);
    let kids: Vec<(&str, u64)> = t.rows[at + 1..]
        .iter()
        .take(3)
        .map(|r| (r.name.as_str(), r.depth))
        .collect();
    if kids != [("model", 2), ("lib.rs", 2), ("main.rs", 2)] {
        return Err(format!(
            "src children (name, depth) are {kids:?}: {}",
            tb(&f)
        ));
    }
    let px = settle(ed, "E135", |after, f, sc| {
        let (t, src) = row_of(f, "src")?;
        let b = rect_px(sc, expander_box(t.rect, src.depth, src.y));
        let ink = ink_count(after, b);
        let d = diff_in(&before, after, b);
        if ink < 6 || d < 6 {
            return Err(format!(
                "the expander box of src: {ink} text pixels (before {ink0}), {d} px changed (need >= 6 each)"
            ));
        }
        Ok(format!(
            "expander box {ink} text px, {d} px changed from the collapsed ▸"
        ))
    })?;
    // もう一度 → ：展開済みなので最初の子 `model` が選ばれる
    tap(ed, VK_RIGHT)?;
    let f = wait_tree(ed, "model selected", WAIT_MS, |t, _| {
        t.selected_name() == Some("model")
    })?;
    Ok(format!(
        "src expanded, children model/lib.rs/main.rs at depth 2; {px}; Right again selects model (listings {})",
        tree_of(&f)?.listings
    ))
}

fn e136(ed: &mut Ed) -> R {
    expand(ed, "src")?;
    let l0 = tree_of(&ed.full()?)?.listings;
    tap(ed, VK_RIGHT)?;
    wait_tree(ed, "model selected", WAIT_MS, |t, _| {
        t.selected_name() == Some("model")
    })?;
    tap(ed, VK_LEFT)?;
    wait_tree(ed, "Left selects the parent src", WAIT_MS, |t, _| {
        t.selected_name() == Some("src")
    })?;
    tap(ed, VK_LEFT)?;
    wait_tree(ed, "Left collapses src", WAIT_MS, |t, _| {
        t.row("src").is_some_and(|r| !r.expanded) && t.row("model").is_none()
    })?;
    tap(ed, VK_RETURN)?;
    wait_tree(ed, "Enter expands src", WAIT_MS, |t, _| {
        t.row("src").is_some_and(|r| r.expanded) && t.row("model").is_some()
    })?;
    tap(ed, VK_RETURN)?;
    let f = wait_tree(ed, "Enter collapses src", WAIT_MS, |t, _| {
        t.row("src").is_some_and(|r| !r.expanded) && t.row("model").is_none()
    })?;
    let l1 = tree_of(&f)?.listings;
    if l1 != l0 {
        return Err(format!(
            "listings grew from {l0} to {l1} (re-expanding must not list again)"
        ));
    }
    Ok(format!(
        "model -> Left: parent src -> Left: collapsed -> Enter: expanded -> Enter: collapsed; listings stayed {l1}"
    ))
}

fn e137(ed: &mut Ed) -> R {
    let m = ws_a_model();
    expand(ed, "many")?;
    let vis = visible(&m, &exp(&["", "many"]));
    let last = vis.last().map(|r| r.name.clone()).unwrap_or_default();
    let n = vis.len() as u64;
    let in_view = |f: &Full| -> Result<(), String> {
        let t = tree_of(f)?;
        match t.selected_row() {
            Some(r) if row_in_view(t, r) => Ok(()),
            _ => Err(format!("the selected row is not in the view: {}", tb(f))),
        }
    };
    tap(ed, VK_END)?;
    let f = wait_tree(ed, "End selects the last row", WAIT_MS, |t, _| {
        t.selected == Some(n - 1)
    })?;
    in_view(&f)?;
    let got = tree_of(&f)?.selected_name().unwrap_or("").to_string();
    if got != last {
        return Err(format!("End selected {got:?}, want the last row {last:?}"));
    }
    tap(ed, VK_HOME)?;
    let f = wait_tree(ed, "Home selects the root", WAIT_MS, |t, _| {
        t.selected == Some(0)
    })?;
    in_view(&f)?;
    let f = press_sel(ed, VK_NEXT)?;
    in_view(&f)?;
    let p1 = tree_of(&f)?.selected.unwrap_or(0);
    let f = press_sel(ed, VK_NEXT)?;
    in_view(&f)?;
    let p2 = tree_of(&f)?.selected.unwrap_or(0);
    if p1 < 5 || p2 <= p1 || (p2 < n - 1 && p2 - p1 != p1) {
        return Err(format!(
            "PageDown x2 moved the selection 0 -> {p1} -> {p2} (want equal steps of one page, rows {n})"
        ));
    }
    let f = press_sel(ed, VK_UP)?;
    in_view(&f)?;
    let up = tree_of(&f)?.selected.unwrap_or(0);
    if up != p2 - 1 {
        return Err(format!(
            "Up after PageDown x2 selected {up}, want {}",
            p2 - 1
        ));
    }
    Ok(format!(
        "many expanded ({n} rows): End -> row {} ({last}), Home -> 0, PageDown x2 -> {p1} -> {p2}, Up -> {up}; the selected row stayed in view",
        n - 1
    ))
}

fn e138(ed: &mut Ed) -> R {
    let f = open_main_by_keys(ed)?;
    let want = expected_main_hash();
    if f.p.hash != want {
        return Err(format!(
            "main.rs hash {:016x}, want {want:016x} (FNV-1a of the content): {}",
            f.p.hash,
            f.brief()
        ));
    }
    if tree_of(&f)?.focus {
        return Err(format!(
            "the tree still has the focus after Enter: {}",
            tb(&f)
        ));
    }
    let len0 = f.p.len;
    let f = ed.type_in("x", |f| f.p.len == len0 + 1 && f.dirty())?;
    Ok(format!(
        "main.rs opened and active, hash {:016x} = FNV-1a of the content, the editor has the focus (typed text landed: len {} -> {})",
        want, len0, f.p.len
    ))
}

fn e139(ed: &mut Ed) -> R {
    open_main_by_keys(ed)?;
    let n0 = ed.full()?.tabs.len();
    // main.rs の行をダブルクリック：タブは増えず main.rs がアクティブのまま
    let f = ed.full()?;
    let (t, r) = row_of(&f, "main.rs")?;
    let (x, y) = row_point(t, r);
    double_click_dip(ed, x, y)?;
    sleep(Duration::from_millis(400));
    let f = ed.full()?;
    if f.tabs.len() != n0 || !f.is_active("main.rs") {
        return Err(format!(
            "double-click on main.rs: tabs {} -> {}, {}",
            n0,
            f.tabs.len(),
            f.tabs_brief()
        ));
    }
    // docs の行をダブルクリック ×2：展開 → 折りたたみ
    let f = ed.full()?;
    let (t, r) = row_of(&f, "docs")?;
    let (x, y) = row_point(t, r);
    double_click_dip(ed, x, y)?;
    wait_tree(ed, "double-click expands docs", OPEN_MS, |t, _| {
        t.row("docs")
            .is_some_and(|r| r.expanded && r.state == "loaded")
            && t.row("MAIN_notes.txt").is_some()
    })?;
    let f = ed.full()?;
    let (t, r) = row_of(&f, "docs")?;
    let (x, y) = row_point(t, r);
    double_click_dip(ed, x, y)?;
    let f = wait_tree(ed, "double-click collapses docs", WAIT_MS, |t, _| {
        t.row("docs").is_some_and(|r| !r.expanded) && t.row("MAIN_notes.txt").is_none()
    })?;
    if f.tabs.len() != n0 {
        return Err(format!(
            "tabs changed while double-clicking folders: {}",
            f.tabs_brief()
        ));
    }
    // Zeta の ▸ をクリック：展開
    let (t, r) = row_of(&f, "Zeta")?;
    let (x, y) = expander_center(t.rect, r.depth, r.y);
    click_dip(ed, x, y, Button::Left)?;
    wait_tree(ed, "clicking the expander expands Zeta", OPEN_MS, |t, _| {
        t.row("Zeta")
            .is_some_and(|r| r.expanded && r.state == "loaded")
            && t.row("alpha.txt").is_some()
    })?;
    Ok(format!(
        "double-click on main.rs: tabs stayed {n0} and main.rs active; docs expanded then collapsed; clicking the Zeta expander expanded it"
    ))
}

fn e140(ed: &mut Ed) -> R {
    select_name(ed, "Cargo.toml")?;
    let mut seq = Vec::new();
    for (i, want) in ["README.md", "readme2.txt", "README.md"].iter().enumerate() {
        ed.fg()?;
        input::type_text("r");
        let f = wait_tree(
            ed,
            &format!("letter r #{} selects {want}", i + 1),
            WAIT_MS,
            |t, _| t.selected_name() == Some(want),
        )?;
        seq.push(tree_of(&f)?.selected_name().unwrap_or("").to_string());
    }
    Ok(format!("Cargo.toml, r x3: {}", seq.join(" -> ")))
}

fn e141(ed: &mut Ed) -> R {
    let m = ws_a_model();
    expand(ed, "many")?;
    let vis = visible(&m, &exp(&["", "many"]));
    let total = vis.len();
    let f = ed.full()?;
    let t = tree_of(&f)?;
    let rect = t.rect;
    let sel0 = t.selected;
    let rows_visible = (rect[3] / ROW_H).floor() as usize;
    if total <= rows_visible {
        return Err(format!(
            "the view ({rows_visible} rows) shows all {total} rows; nothing to scroll"
        ));
    }
    // ホイール −120 × 3 → `wheel_scroll_lines` × 3 行（既定 9 行）
    let lines = u64::from(input::wheel_scroll_lines());
    if lines == 0 || lines > 20 {
        return Err(format!(
            "the system wheel setting is {lines} lines per notch (want 1..=20)"
        ));
    }
    let want = 3 * lines;
    let (cx, cy) = dip_screen(ed, rect[0] + rect[2] / 2.0, rect[1] + rect[3] / 2.0)?;
    ed.fg()?;
    for _ in 0..3 {
        input::wheel(cx, cy, -1);
        sleep(Duration::from_millis(60));
    }
    let f = wait_tree(
        ed,
        &format!("wheel x3 scrolls {want} rows"),
        WAIT_MS,
        |t, _| t.scroll == want,
    )?;
    if tree_of(&f)?.selected != sel0 {
        return Err(format!(
            "the wheel changed the selection: {} -> {:?}",
            sel0.map_or("none".into(), |s| s.to_string()),
            tree_of(&f)?.selected
        ));
    }
    // つまみを下端へドラッグ
    let Some(th) = thumb_rect(rect, want, total, rows_visible) else {
        return Err("no scrollbar thumb although the rows exceed the view".into());
    };
    let (x0, y0) = dip_screen(ed, th[0] + th[2] / 2.0, th[1] + th[3] / 2.0)?;
    let (x1, y1) = dip_screen(ed, th[0] + th[2] / 2.0, rect[1] + rect[3] - 1.0)?;
    ed.fg()?;
    input::drag(x0, y0, x1, y1, 12);
    let f = wait_tree(
        ed,
        "dragging the thumb to the bottom scrolls to the maximum",
        WAIT_MS,
        |t, _| t.scroll > want,
    )?;
    // 最大：さらに下へホイールしても動かない
    let max = tree_of(&f)?.scroll;
    sleep(Duration::from_millis(200));
    ed.fg()?;
    input::wheel(cx, cy, -1);
    sleep(Duration::from_millis(300));
    let f = ed.full()?;
    let t = tree_of(&f)?;
    if t.scroll != max {
        return Err(format!(
            "after the drag the scroll is {max}, one more notch moved it to {}",
            t.scroll
        ));
    }
    if t.selected != sel0 {
        return Err(format!(
            "the scrollbar drag changed the selection: {}",
            tb(&f)
        ));
    }
    let want_rows = names_of(&vis);
    if !names_match(t, &want_rows)
        || t.rows.last().map(|r| r.name.as_str()) != vis.last().map(|r| r.name.as_str())
    {
        return Err(format!(
            "the rows do not follow the scroll {max}: {}",
            tb(&f)
        ));
    }
    let ink = settle(ed, "E141", |shot, f, sc| {
        let t = tree_of(f)?;
        let first = t.rows.first().ok_or("no rows")?;
        let last = t.rows.last().ok_or("no rows")?;
        let (a, b) = (
            ink_count(shot, rect_px(sc, row_text_rect(t, first, 24.0))),
            ink_count(shot, rect_px(sc, row_text_rect(t, last, 24.0))),
        );
        if a < 15 || b < 15 {
            return Err(format!(
                "text pixels in the first/last visible row: {a}/{b}"
            ));
        }
        Ok(format!("text pixels first/last row {a}/{b}"))
    })?;
    Ok(format!(
        "wheel x3 -> scroll {want} (selection unchanged), thumb dragged to the bottom -> scroll {max} (max, {total} rows); {ink}"
    ))
}

// ---------------------------------------------------------------------------------------------
// E142〜E147：ファイル名検索（Ctrl+P）

fn e142(ed: &mut Ed) -> R {
    let files = ws_a_files();
    let want = expected_quick_open("main", &files);
    if want != ["main.rs", "MAIN_notes.txt", "domain.rs"] {
        return Err(format!("the expected candidates changed: {want:?}"));
    }
    open_qo(ed)?;
    type_query(ed, "main", false)?;
    wait_candidates(ed, "main", &["count"], &want)?;
    let th = ed.theme;
    let px = settle(ed, "E142", |shot, f, sc| {
        let q = qo_of(f)?;
        let o = check_overlay(shot, sc, q, th)?;
        let first = q.item_rects.first().ok_or("no item rect")?;
        let r = rect_px(sc, *first);
        let hl = shot.count_near(r.0, r.1, r.2, r.3, th.focus_border, TEXT_TOL);
        if hl < 6 {
            return Err(format!(
                "the matched part of the first candidate has {hl} focus_border pixels (need >= 6)"
            ));
        }
        Ok(format!("{o}; match highlight {hl} px"))
    })?;
    Ok(format!(
        "quick_open open, items {want:?}, total {}, status count; {px}",
        want.len()
    ))
}

fn e143(ed: &mut Ed) -> R {
    let files = ws_a_files();
    open_qo(ed)?;
    type_query(ed, "src", false)?;
    // `src` は名前に含まれるファイルが無い（候補にも `main.rs` は出ない）
    let none: Vec<String> = Vec::new();
    wait_candidates(ed, "src", &["no_match"], &none)?;
    if !expected_quick_open("src", &files).is_empty() {
        return Err("the model says src matches a file name".into());
    }
    type_query(ed, "zzz", true)?;
    wait_candidates(ed, "zzz", &["no_match"], &none)?;
    let px = settle(ed, "E143", |shot, f, sc| {
        let q = qo_of(f)?;
        let r = [
            q.rect[0] + 8.0,
            q.rect[1] + q.rect[3] * 0.5,
            (q.rect[2] - 16.0).max(1.0),
            q.rect[3] * 0.5,
        ];
        let n = ink_count(shot, rect_px(sc, r));
        if n < 15 {
            return Err(format!(
                "no text pixels where the candidates are (I-003): {n} px"
            ));
        }
        Ok(format!("{n} text px in the candidate area"))
    })?;
    Ok(format!("src: no_match, no candidates; zzz: no_match; {px}"))
}

fn e144(ed: &mut Ed) -> R {
    let want = expected_quick_open("main", &ws_a_files());
    open_qo(ed)?;
    type_query(ed, "main", false)?;
    wait_candidates(ed, "main", &["count"], &want)?;
    // ↓ で 2 番目（`MAIN_notes.txt`）→ Enter
    tap(ed, VK_DOWN)?;
    wait_qo(ed, "Down selects the second candidate", WAIT_MS, |q, _| {
        q.selected == 1
    })?;
    tap(ed, VK_RETURN)?;
    let f = ed.wait("MAIN_notes.txt opened", WAIT_MS, |f| {
        qo_closed(f) && f.is_active("MAIN_notes.txt") && !f.busy()
    })?;
    if f.tree.as_ref().is_some_and(|t| t.focus) {
        return Err(format!("the tree has the focus after opening: {}", tb(&f)));
    }
    let len0 = f.p.len;
    ed.type_in("x", |f| f.p.len == len0 + 1)?;
    Ok("Down + Enter: the overlay closed, MAIN_notes.txt is the active tab, the editor has the focus".into())
}

fn e145(ed: &mut Ed) -> R {
    let f = ed.full()?;
    let (n0, active0) = (f.tabs.len(), f.active);
    let unchanged = |f: &Full| f.tabs.len() == n0 && f.active == active0;
    let mut notes = Vec::new();
    // 1) ツリーにフォーカス → Ctrl+P → Esc
    focus_tree(ed)?;
    open_qo(ed)?;
    let f = close_qo(ed)?;
    if !unchanged(&f) || !f.tree.as_ref().is_some_and(|t| t.focus) {
        return Err(format!(
            "Esc: want nothing opened and the focus back on the tree: {}",
            tb(&f)
        ));
    }
    notes.push("Esc");
    // 2) Ctrl+P → Ctrl+P
    open_qo(ed)?;
    chord(ed, Mods::CTRL, VK_P)?;
    let f = ed.wait("Ctrl+P again closes the quick-open", WAIT_MS, qo_closed)?;
    if !unchanged(&f) || !f.tree.as_ref().is_some_and(|t| t.focus) {
        return Err(format!(
            "Ctrl+P x2: want nothing opened and the focus back on the tree: {}",
            tb(&f)
        ));
    }
    notes.push("Ctrl+P");
    // 3) Ctrl+P → エディタの本文をクリック：閉じて、同じクリックでキャレットが動く
    open_qo(ed)?;
    let col0 = ed.full()?.p.col;
    ed.click_text(0, 7.0 * CHAR_W, Button::Left)?;
    let f = ed.wait(
        "the click closes the quick-open and moves the caret",
        WAIT_MS,
        |f| qo_closed(f) && f.p.col >= 6,
    )?;
    if !unchanged(&f) {
        return Err(format!("the click changed the tabs: {}", f.tabs_brief()));
    }
    notes.push("click");
    Ok(format!(
        "closed with nothing opened by {}; the click passed through (caret col {col0} -> {})",
        notes.join(", "),
        f.p.col
    ))
}

fn e146(ed: &mut Ed) -> R {
    let files = ws_a_files();
    let debug = expected_quick_open("debug", &files);
    if debug != ["debug.txt"] {
        return Err(format!("the expected candidates changed: {debug:?}"));
    }
    open_qo(ed)?;
    type_query(ed, "debug", false)?;
    wait_candidates(ed, "debug", &["count"], &debug)?;
    // `.git` の中（HEAD）は出ない
    let none: Vec<String> = Vec::new();
    type_query(ed, "HEAD", true)?;
    wait_candidates(ed, "HEAD", &["no_match"], &none)?;
    close_qo(ed)?;
    focus_tree(ed)?;
    let f = expand(ed, "target")?;
    let t = tree_of(&f)?;
    let at = t.rows.iter().position(|r| r.name == "target").unwrap_or(0);
    if !t.rows[at + 1..]
        .iter()
        .take(1)
        .any(|r| r.name == "debug.txt" && r.depth == 2)
    {
        return Err(format!("target has no child debug.txt: {}", tb(&f)));
    }
    Ok("debug: [debug.txt]; HEAD: no_match (.git is not indexed); target expanded with child debug.txt".into())
}

fn e147(ed: &mut Ed) -> R {
    chord(ed, Mods::CTRL, VK_P)?;
    let f = ed.wait("Ctrl+P without a workspace shows I-007", WAIT_MS, |f| {
        f.notice.as_deref() == Some("I-007")
    })?;
    if !qo_closed(&f) {
        return Err(format!(
            "the quick-open opened without a workspace: {}",
            tb(&f)
        ));
    }
    // ツリーの案内文（ツリー領域の中央）をクリック → フォルダ選択ダイアログ
    let (_, _, w, hh, sc) = ed.info()?;
    let sc = f64::from(sc);
    let lay = layout::layout(
        (f64::from(w) / sc) as f32,
        (f64::from(hh) / sc) as f32,
        &ed.panels,
    );
    let tr = lay.tree.ok_or("the layout has no tree area")?;
    click_dip(ed, f64::from(tr.cx()), f64::from(tr.y) + 24.0, Button::Left)?;
    let dlg = dialog::wait_file_dialog(&ed.ide, dialog::DIALOG_WAIT)
        .ok_or("the folder dialog did not open after clicking the tree hint")?;
    let _ = dlg;
    if !dialog::cancel_file_dialog(&ed.ide) {
        return Err("could not cancel the folder dialog".into());
    }
    sleep(Duration::from_millis(300));
    let f = ed.full()?;
    if f.tree.as_ref().is_some_and(|t| t.root.is_some()) {
        return Err(format!("a workspace opened after Esc: {}", tb(&f)));
    }
    Ok("Ctrl+P: I-007 and no overlay; clicking the tree hint opened the folder dialog; Esc left tree.root null".into())
}

// ---------------------------------------------------------------------------------------------
// E148〜E150・E157：ワークスペースの置き換え

fn e148(ed: &mut Ed) -> R {
    focus_editor(ed)?;
    let len0 = ed.full()?.p.len;
    let f = ed.type_in("x", |f| f.p.len == len0 + 1 && f.dirty())?;
    let hash = f.p.hash;
    open_folder_dialog(ed, &fixtures::tree_dir("ws_b"))?;
    let f = wait_tree(ed, "ws_b opened", OPEN_MS, |t, _| {
        t.root.as_deref() == Some("ws_b") && t.row("other.txt").is_some()
    })?;
    let tab = f
        .tab("main.rs")
        .ok_or_else(|| format!("main.rs tab is gone: {}", f.tabs_brief()))?;
    if !tab.dirty || f.p.hash != hash {
        return Err(format!(
            "main.rs must stay dirty with the edited content (hash {:016x} -> {:016x}): {}",
            hash,
            f.p.hash,
            f.tabs_brief()
        ));
    }
    open_qo(ed)?;
    type_query(ed, "main", false)?;
    let none: Vec<String> = Vec::new();
    wait_candidates(ed, "main", &["no_match"], &none)?;
    Ok("ws_b replaced ws_a without a prompt: main.rs stayed dirty with the same hash; the new index has no main (no_match)".into())
}

fn e149(ed: &mut Ed) -> R {
    // ACL は `Drop` で必ず戻す（この関数のどの出口でも）
    let guard = DenyGuard::new(&fixtures::tree_dir("ws_noaccess"), "(R)")?;
    let r = (|| {
        let before = names_of_rows(&ed.full()?)?;
        open_folder_dialog(ed, &fixtures::tree_dir("ws_noaccess"))?;
        let f = ed.wait("E-201 appears", WAIT_MS, |f| f.dialog_is("E-201"))?;
        if f.dialog_kind.as_deref() != Some("PermissionDenied") {
            return Err(format!(
                "E-201 with kind {:?}, want PermissionDenied",
                f.dialog_kind
            ));
        }
        Answer::Enter.send(&ed.ide);
        let f = ed.wait("E-201 closes", WAIT_MS, |f| f.dialog.is_none())?;
        let t = tree_of(&f)?;
        if t.root.as_deref() != Some("ws_b") || names_of_rows(&f)? != before {
            return Err(format!("the workspace changed after E-201: {}", tb(&f)));
        }
        Ok("E-201 (PermissionDenied) after choosing ws_noaccess; Enter closed it; the tree is still ws_b".to_string())
    })();
    drop(guard);
    r
}

fn names_of_rows(f: &Full) -> Result<Vec<String>, String> {
    Ok(tree_of(f)?
        .names()
        .iter()
        .map(|s| (*s).to_string())
        .collect())
}

fn e150(ed: &mut Ed) -> R {
    expand(ed, "sub")?;
    let l = tree_of(&ed.full()?)?.listings;
    if l != 2 {
        return Err(format!("listings is {l} after expanding sub, want 2"));
    }
    open_folder_dialog(ed, &fixtures::tree_dir("ws_b"))?;
    let f = wait_tree(ed, "the same folder rebuilds the tree", OPEN_MS, |t, _| {
        t.root.as_deref() == Some("ws_b")
            && t.listings == 1
            && t.row("sub").is_some_and(|r| !r.expanded)
    })?;
    let names = names_of_rows(&f)?;
    // もう一度 Ctrl+K → Ctrl+O → Esc：変化なし
    ed.fg()?;
    input::open_folder_keys();
    dialog::wait_file_dialog(&ed.ide, dialog::DIALOG_WAIT)
        .ok_or("the folder dialog did not open")?;
    if !dialog::cancel_file_dialog(&ed.ide) {
        return Err("could not cancel the folder dialog".into());
    }
    sleep(Duration::from_millis(300));
    let f = ed.full()?;
    let t = tree_of(&f)?;
    if t.listings != 1 || names_of_rows(&f)? != names {
        return Err(format!("the tree changed after cancelling: {}", tb(&f)));
    }
    Ok("same folder again: the tree was rebuilt (sub collapsed, listings 1); cancelling changed nothing".into())
}

fn e157(ed: &mut Ed) -> R {
    chord(ed, Mods::CTRL, VK_B)?;
    sleep(Duration::from_millis(400));
    let hidden = ed.full()?;
    let was = hidden.tree.as_ref().map(|t| (t.rect[2], t.focus));
    open_folder_dialog(ed, &fixtures::tree_dir("ws_b"))?;
    let f = wait_tree(
        ed,
        "ws_b opened and the tree is shown with the focus",
        OPEN_MS,
        |t, _| t.root.as_deref() == Some("ws_b") && t.rect[2] > 0.0 && t.focus,
    )?;
    tap(ed, VK_F6)?;
    let f2 = wait_tree(ed, "F6 moves the focus to the editor", WAIT_MS, |t, _| {
        !t.focus
    })?;
    Ok(format!(
        "Ctrl+B hid the tree (before: {was:?}); the dialog opened ws_b, the tree is shown with focus (width {:.0}); F6 moved the focus to the editor ({} rows)",
        tree_of(&f)?.rect[2],
        tree_of(&f2)?.rows.len()
    ))
}

// ---------------------------------------------------------------------------------------------
// E151・E152：読めないフォルダ・表示用に置き換えた名前

fn e151(ed: &mut Ed) -> R {
    // `locked` を読めなくするのは展開の前（`Drop` で必ず戻す）
    let _guard = DenyGuard::new(&fixtures::tree_dir("ws_deny").join("locked"), "(R)")?;
    select_name(ed, "locked")?;
    tap(ed, VK_RIGHT)?;
    wait_tree(ed, "locked is unreadable", OPEN_MS, |t, _| {
        t.row("locked")
            .is_some_and(|r| r.state == "unreadable" && !r.expanded)
    })?;
    // 選択を外してから文字の色を見る（選択行は色が変わりうる）
    select_name(ed, "open")?;
    let th = ed.theme;
    let px = settle(ed, "E151", |shot, f, sc| {
        let (t, r) = row_of(f, "locked")?;
        let rr = rect_px(sc, row_text_rect(t, r, 40.0));
        let bg = mode_color(shot, rr).ok_or("no pixels")?;
        let core = core_mean(shot, rr, &[bg]).ok_or("no text pixels in the locked row")?;
        let (dl, df) = (
            l1(core, th.line_number),
            l1(core, th.fg).min(l1(core, th.chrome_fg)),
        );
        if dl >= df {
            return Err(format!(
                "the locked row text colour {core:06X} is not closer to line_number ({dl}) than to the normal text ({df})"
            ));
        }
        Ok(format!(
            "text colour {core:06X}, distance to line_number {dl} < normal {df}"
        ))
    })?;
    open_qo(ed)?;
    type_query(ed, "x", false)?;
    let files: Vec<(String, String)> = fixtures::ws_deny_files()
        .into_iter()
        .filter(|(p, _)| !p.starts_with("locked/"))
        .collect();
    let x = expected_quick_open("x", &files);
    wait_candidates(ed, "x", &["count"], &x)?;
    type_query(ed, "secret", true)?;
    let none: Vec<String> = Vec::new();
    let f = wait_candidates(ed, "secret", &["no_match"], &none)?;
    let t = tree_of(&f)?;
    if t.index != "complete" {
        return Err(format!(
            "index is {} after the walk, want complete: {}",
            t.index,
            tb(&f)
        ));
    }
    Ok(format!(
        "locked: unreadable, not expanded; {px}; x: {x:?}; secret: no_match; index complete ({} names)",
        t.index_len
    ))
}

fn e152(ed: &mut Ed) -> R {
    let f = expand(ed, "bidi")?;
    let t = tree_of(&f)?;
    if let Some(r) = t.rows.iter().find(|r| r.name.contains('\u{202E}')) {
        return Err(format!("a row name still contains U+202E: {:?}", r.name));
    }
    let at = t.rows.iter().position(|r| r.name == "bidi").unwrap_or(0);
    let child = t
        .rows
        .get(at + 1)
        .ok_or_else(|| format!("bidi has no child row: {}", tb(&f)))?;
    if child.name != BIDI_DISPLAY || child.depth != 2 {
        return Err(format!(
            "the child row is {:?} at depth {}, want {BIDI_DISPLAY:?} at depth 2",
            child.name, child.depth
        ));
    }
    Ok(format!(
        "bidi\\ child is displayed as {BIDI_DISPLAY:?} (no U+202E in any row name)"
    ))
}

// ---------------------------------------------------------------------------------------------
// E153・E154：ジャンクション・保存したファイルの反映

fn e153(ed: &mut Ed) -> R {
    let link: Vec<(String, String)> = fixtures::ws_link_files();
    expand(ed, "loop")?;
    let f = ed.full()?;
    let kids = |f: &Full, depth: u64| -> Result<Vec<String>, String> {
        let t = tree_of(f)?;
        let mut v: Vec<String> = t
            .rows
            .iter()
            .filter(|r| r.depth == depth)
            .map(|r| r.name.clone())
            .collect();
        v.sort();
        Ok(v)
    };
    let l1 = kids(&f, 2)?;
    if l1 != ["a.txt", "loop", "sub"] {
        return Err(format!(
            "loop shows {l1:?} at depth 2, want [a.txt, loop, sub]: {}",
            tb(&f)
        ));
    }
    // loop\loop を選んで展開（ジャンクションの中のジャンクション）
    press_sel(ed, VK_DOWN)?;
    let f = wait_tree(ed, "the inner loop is selected", WAIT_MS, |t, _| {
        t.selected_row()
            .is_some_and(|r| r.name == "loop" && r.depth == 2)
    })?;
    let _ = f;
    tap(ed, VK_RIGHT)?;
    let f = wait_tree(ed, "loop\\loop expanded", OPEN_MS, |t, _| {
        t.selected_row()
            .is_some_and(|r| r.name == "loop" && r.depth == 2 && r.expanded && r.state == "loaded")
    })?;
    let l2 = kids(&f, 3)?;
    if l2 != ["a.txt", "loop", "sub"] {
        return Err(format!("loop\\loop shows {l2:?} at depth 3: {}", tb(&f)));
    }
    open_qo(ed)?;
    type_query(ed, ".txt", false)?;
    let want = expected_quick_open(".txt", &link);
    if want != ["a.txt", "b.txt"] {
        return Err(format!("the expected candidates changed: {want:?}"));
    }
    wait_candidates(ed, ".txt", &["count"], &want)?;
    let f = wait_tree(ed, "the index completes", BIG_MS, |t, _| {
        t.index == "complete"
    })?;
    let t = tree_of(&f)?;
    Ok(format!(
        "loop and loop\\loop expand lazily (a.txt, loop, sub each); index complete with {} names; .txt: {want:?} (the junction is not followed)",
        t.index_len
    ))
}

fn e154(ed: &mut Ed) -> R {
    expand(ed, "src")?;
    open_qo(ed)?;
    wait_tree(ed, "the index completes", BIG_MS, |t, _| {
        t.index == "complete"
    })?;
    close_qo(ed)?;
    ed.new_tab()?;
    // Ctrl+N はフォーカスを動かさない（エディタへ移すのはツリー・ファイル名検索から開いたときだけ：A-004、
    // `open_from_user_never_focuses_the_editor`）。この起動ではツリーにフォーカスがあるので F6 でエディタへ
    focus_editor(ed)?;
    ed.type_in("y", |f| f.dirty())?;
    let path = fixtures::tree_dir("ws_a").join("src").join("new_file.rs");
    chord(ed, Mods::CTRL, VK_S)?;
    dialog::pick(&ed.ide, &path)?;
    ed.wait("new_file.rs saved", WAIT_MS, |f| {
        f.is_active("new_file.rs") && !f.busy() && !f.dirty() && f.dialog.is_none()
    })?;
    let mut files = ws_a_files();
    files.push(("src/new_file.rs".to_string(), "y".to_string()));
    let m = build_model("ws_a", &files);
    let want = names_of(&visible(&m, &exp(&["", "src"])));
    let f = wait_tree(ed, "the saved file appears under src", OPEN_MS, |t, _| {
        t.row("new_file.rs").is_some() && names_match(t, &want)
    })?;
    let t = tree_of(&f)?;
    let order: Vec<&str> = t
        .rows
        .iter()
        .skip_while(|r| r.name != "src")
        .skip(1)
        .take(4)
        .map(|r| r.name.as_str())
        .collect();
    open_qo(ed)?;
    type_query(ed, "new_file", false)?;
    let cand = expected_quick_open("new_file", &files);
    wait_candidates(ed, "new_file", &["count"], &cand)?;
    Ok(format!(
        "new_file.rs appears under src ({order:?}); Ctrl+P new_file: {cand:?}"
    ))
}

// ---------------------------------------------------------------------------------------------
// E155・E156・E158：大きなフォルダ・応答・放置

/// E155：一気に届いた場合の最初の表示までの上限（ms。TP2 の `tree_first_chunk_ms` の予算と同じ）
const FIRST_CHUNK_MS: f64 = 100.0;

/// 10 万ファイルのワークスペースの先頭の行：ルート、`d00`〜`d79`、`flat`（`flat` はルートの 82 行目＝添字 81）
const FLAT_INDEX: u64 = 1 + fixtures::WS_100K_DIRS as u64;

fn e155(ed: &mut Ed) -> R {
    let mut polls = Polls::default();
    let hwnd = ed.ide.hwnd;
    // `flat` はルートの最後のフォルダ（ルートの直下はフォルダだけ）なので End で選べる
    tap(ed, VK_END)?;
    wait_tree(ed, "End selects flat", WAIT_MS, |t, _| {
        t.selected == Some(FLAT_INDEX)
    })?;
    let f = ed.full()?;
    let (m0, _) = (f.marks.map_or(0, |m| m.tree), ());
    ed.fg()?;
    let q0 = proc::qpc();
    input::tap_now(VK_RIGHT);
    let t_start = Instant::now();
    let (mut first, mut done, mut last_null) = (
        None::<(String, i64)>,
        None::<Full>,
        Instant::now() - NULL_EVERY,
    );
    let mut end_sent = false;
    let mut seen_loading_children = None::<u64>;
    while t_start.elapsed() < Duration::from_millis(BIG_MS) {
        if last_null.elapsed() >= NULL_EVERY {
            polls.poll(hwnd);
            last_null = Instant::now();
        }
        match ed.full() {
            Ok(f) => {
                let mark = f.marks.map_or(0, |m| m.tree);
                let flat = f.tree.as_ref().and_then(|t| t.row("flat")).cloned();
                if first.is_none() && mark != m0 {
                    first = Some((flat.as_ref().map_or("?".into(), |r| r.state.clone()), mark));
                }
                if let Some((state, _)) = &first
                    && state == "loading"
                    && !end_sent
                {
                    // 読み込み中：最後の行へ（添字から、そのときまでの子の数が分かる）
                    ed.fg()?;
                    input::tap_now(VK_END);
                    end_sent = true;
                }
                if end_sent
                    && seen_loading_children.is_none()
                    && let Some(sel) = f.tree.as_ref().and_then(|t| t.selected)
                    && sel > FLAT_INDEX
                {
                    seen_loading_children = Some(sel - FLAT_INDEX);
                    // probe の `rows` は見えている行だけなので、End で `flat` が画面の外へ出ると状態が読めない。
                    // ← で親の `flat` を選び直して見える位置へ戻す
                    ed.fg()?;
                    input::tap_now(VK_LEFT);
                }
                if flat.as_ref().is_some_and(|r| r.state == "loaded") {
                    done = Some(f);
                    break;
                }
            }
            Err(_) => polls.misses += 1,
        }
        sleep(Duration::from_millis(10));
    }
    let Some(done) = done else {
        let last = ed.full().ok().and_then(|f| {
            f.tree.map(|t| {
                (
                    t.row("flat").map(|r| r.state.clone()),
                    t.selected,
                    t.rows.len(),
                )
            })
        });
        return Err(format!(
            "flat did not finish loading within {} s (first {first:?}, end sent {end_sent}, last (flat state, selected, rows) {last:?}) ({})",
            BIG_MS / 1000,
            polls.brief()
        ));
    };
    let Some((state, first_mark)) = first else {
        return Err(format!(
            "marks.tree never changed after expanding flat ({})",
            polls.brief()
        ));
    };
    // キャッシュが温かいと 20,000 件（5,000 件ずつ 4 回）がワーカーから一気に届き、UI は 1 回の `notified` で全部を
    // 取り込んでから描く（TP2 の実測で最初の表示＝全件 ≈ 13 ms）。その場合は読み込み中を観測できないので、最初の表示
    // までが TP2 の予算（100 ms）以内であることを確かめ、塊での受け取りは単体テスト（AW・T045）に任せる
    let first_ms = proc::qpc_ms(q0, first_mark);
    let at_once = state == "loaded";
    if at_once && !(first_ms > 0.0 && first_ms <= FIRST_CHUNK_MS) {
        return Err(format!(
            "at the first marks.tree flat was already loaded but {first_ms:.1} ms after the key (want <= {FIRST_CHUNK_MS} ms) ({})",
            polls.brief()
        ));
    }
    if !at_once && state != "loading" {
        return Err(format!(
            "at the first marks.tree flat was {state:?}, want loading (the 20,000 entries must arrive in chunks) ({})",
            polls.brief()
        ));
    }
    // 全件：End の添字から子の数を数える
    tap(ed, VK_END)?;
    let f = wait_tree(ed, "End selects the last child", WAIT_MS, |t, _| {
        t.selected.is_some_and(|s| s > FLAT_INDEX)
    })?;
    let children = tree_of(&f)?.selected.unwrap_or(0) - FLAT_INDEX;
    let _ = done;
    if children != fixtures::WS_100K_FLAT as u64 {
        return Err(format!(
            "flat has {children} children, want {}",
            fixtures::WS_100K_FLAT
        ));
    }
    let early = seen_loading_children.unwrap_or(0);
    if at_once {
        if polls.hangs > 0 {
            return Err(format!(
                "the IDE did not respond during the expansion: {}",
                polls.brief()
            ));
        }
        return Ok(format!(
            "flat: all {children} children arrived before the first paint ({first_ms:.1} ms <= {FIRST_CHUNK_MS} ms after the key), so the loading state is not observable here (covered by unit tests); {}",
            polls.brief()
        ));
    }
    if early < 5000 {
        return Err(format!(
            "while loading the last row was child #{early}, want >= 5000 ({})",
            polls.brief()
        ));
    }
    if polls.hangs > 0 {
        return Err(format!(
            "the IDE did not respond during the expansion: {}",
            polls.brief()
        ));
    }
    Ok(format!(
        "flat: first marks.tree while loading (child #{early} >= 5000), then loaded with {children} children; {}",
        polls.brief()
    ))
}

fn e156(ed: &mut Ed) -> R {
    let mut polls = Polls::default();
    let hwnd = ed.ide.hwnd;
    ed.fg()?;
    input::chord_now(Mods::CTRL, VK_P);
    input::type_text("n1");
    let t_start = Instant::now();
    let mut last_null = Instant::now();
    let (mut building, mut with_items) = (0usize, 0usize);
    let mut totals: Vec<u64> = Vec::new();
    // 作成中に一覧が伸びたのを見たか（`index_len` > 0 の作成中）
    let mut grew_while_building = false;
    // 一覧が 1 区切り（`SLICE_BUDGET` 100 ms）で全部できた：作成中の候補は観測できない（キャッシュが温かい場合）
    let mut single_slice = None::<(u128, u64, usize)>;
    let mut finished_early = false;
    while t_start.elapsed() < Duration::from_secs(5) && with_items == 0 {
        if last_null.elapsed() >= NULL_EVERY {
            polls.poll(hwnd);
            last_null = Instant::now();
        }
        match ed.full() {
            Ok(f) => {
                let complete = f.tree.as_ref().is_some_and(|t| t.index == "complete");
                if let Some(q) = f
                    .quick_open
                    .as_ref()
                    .filter(|q| q.open && q.query_chars == 2)
                {
                    if q.status == "building" {
                        building += 1;
                        totals.push(q.total);
                        grew_while_building |= f.tree.as_ref().is_some_and(|t| t.index_len > 0);
                        if !q.items.is_empty() {
                            with_items += 1;
                        }
                    } else if building == 0 && complete {
                        finished_early = true;
                        break;
                    } else if complete && !grew_while_building && !q.items.is_empty() {
                        single_slice =
                            Some((t_start.elapsed().as_millis(), q.total, q.items.len()));
                        break;
                    }
                }
            }
            Err(_) => polls.misses += 1,
        }
        sleep(Duration::from_millis(10));
    }
    if finished_early || building == 0 {
        return Err(format!(
            "never saw status building with candidates (the index was already complete, or the overlay did not open) ({})",
            polls.brief()
        ));
    }
    if let Some((ms, total, items)) = single_slice {
        // 作成中の候補・Esc 後の継続は、この PC では観測できない（単体テストの QO・AW で確かめる）。完了後の候補と件数だけ確かめる
        tap(ed, VK_ESCAPE)?;
        let f = ed.full()?;
        let t = tree_of(&f)?;
        if t.index_len != fixtures::WS_100K_TOTAL as u64 {
            return Err(format!(
                "index_len {}, want {}",
                t.index_len,
                fixtures::WS_100K_TOTAL
            ));
        }
        if polls.hangs > 0 {
            return Err(format!(
                "the IDE did not respond while building: {}",
                polls.brief()
            ));
        }
        return Ok(format!(
            "n1 typed while building ({building} building probes, 0 names yet); the whole index arrived in one slice within {ms} ms, so candidates during building are not observable here (covered by unit tests); then {items} items, total {total}, index complete with {} names; {}",
            t.index_len,
            polls.brief()
        ));
    }
    if with_items == 0 {
        return Err(format!(
            "status was building but items stayed empty ({building} probes, totals {totals:?}) ({})",
            polls.brief()
        ));
    }
    if totals.windows(2).any(|w| w[1] < w[0]) {
        return Err(format!(
            "the match count went down while building: {totals:?}"
        ));
    }
    // Esc の後も一覧は完了まで作られる
    tap(ed, VK_ESCAPE)?;
    let t_wait = Instant::now();
    let mut last_null = Instant::now();
    let done = loop {
        if last_null.elapsed() >= NULL_EVERY {
            polls.poll(hwnd);
            last_null = Instant::now();
        }
        match ed.full() {
            Ok(f) => {
                if f.tree.as_ref().is_some_and(|t| t.index == "complete") {
                    break f;
                }
            }
            Err(_) => polls.misses += 1,
        }
        if t_wait.elapsed() > Duration::from_millis(BIG_MS) {
            return Err(format!(
                "the index did not complete after Esc within {} s ({})",
                BIG_MS / 1000,
                polls.brief()
            ));
        }
        sleep(Duration::from_millis(10));
    };
    let t = tree_of(&done)?;
    if t.index_len != fixtures::WS_100K_TOTAL as u64 {
        return Err(format!(
            "index_len {}, want {}",
            t.index_len,
            fixtures::WS_100K_TOTAL
        ));
    }
    if polls.hangs > 0 {
        return Err(format!(
            "the IDE did not respond while building: {}",
            polls.brief()
        ));
    }
    Ok(format!(
        "n1 typed while building: {building} building probes (items non-empty in {with_items}, total {} -> {}); Esc, then index complete with {} names; {}",
        totals.first().copied().unwrap_or(0),
        totals.last().copied().unwrap_or(0),
        t.index_len,
        polls.brief()
    ))
}

/// 5 秒放置した間の CPU 時間の増加（100 ns 単位）を返し、測定後に IDE の応答を確認する。
fn idle_cpu(ed: &Ed, polls: &mut Polls) -> Result<u64, String> {
    sleep(Duration::from_millis(500));
    let cpu0 = ed.ide.cpu_100ns().ok_or("cannot read the IDE CPU time")?;
    sleep(Duration::from_secs(IDLE_SECS));
    let cpu1 = ed.ide.cpu_100ns().ok_or("cannot read the IDE CPU time")?;
    polls.poll(ed.ide.hwnd);
    Ok(cpu1.saturating_sub(cpu0))
}

/// probe を最大 5 秒まで取り直す（放置の間このスレッドは待つだけなので、1 回目の probe が失敗することがある）
fn full_retry(ed: &Ed, what: &str) -> Result<Full, String> {
    let t = Instant::now();
    loop {
        match ed.full() {
            Ok(f) => return Ok(f),
            Err(e) if t.elapsed() > Duration::from_secs(5) => {
                return Err(format!("{what}: {e} (IDE exited: {})", ed.ide.wait_exit(0)));
            }
            Err(_) => sleep(Duration::from_millis(100)),
        }
    }
}

fn e158(ed: &mut Ed) -> R {
    let mut polls = Polls::default();
    // 1 回目：開いた直後。一覧は作らない
    let d1 = idle_cpu(ed, &mut polls)?;
    let f = full_retry(ed, "E158 first idle")?;
    let t = tree_of(&f)?;
    if t.index != "none" {
        return Err(format!(
            "index is {:?} right after opening (want none: no index until Ctrl+P): {}",
            t.index,
            tb(&f)
        ));
    }
    let ms1 = idle_cpu_verdict(d1, "idle after opening s2")?;
    // Ctrl+P → big → Esc → src を展開
    open_qo(ed)?;
    type_query(ed, "big", false)?;
    wait_qo(ed, "big.rs is a candidate", WAIT_MS, |q, _| {
        q.open && q.query_chars == 3 && q.items.iter().any(|n| n == "big.rs")
    })?;
    wait_tree(ed, "the index completes", BIG_MS, |t, _| {
        t.index == "complete"
    })?;
    close_qo(ed)?;
    focus_tree(ed)?;
    // `s2` の直下：lib・src・tests（フォルダ）
    expand(ed, "src")?;
    // 2 回目：ツリー・一覧の完了後は何もしない
    let d2 = idle_cpu(ed, &mut polls)?;
    let f = full_retry(ed, "E158 second idle")?;
    let t = tree_of(&f)?;
    if t.index != "complete" || !qo_closed(&f) {
        return Err(format!("after the idle: {}", tb(&f)));
    }
    let ms2 = idle_cpu_verdict(d2, "idle after the tree and the index are done")?;
    if polls.hangs > 0 {
        return Err(format!("the IDE did not respond: {}", polls.brief()));
    }
    Ok(format!(
        "s2 opened, idle {IDLE_SECS} s: index none, CPU +{ms1:.2} ms; Ctrl+P big, Esc, src expanded, idle {IDLE_SECS} s: CPU +{ms2:.2} ms (<= {IDLE_CPU_MAX_MS} ms each); {}",
        polls.brief()
    ))
}

// ---------------------------------------------------------------------------------------------
// 実行

type StepFn = fn(&mut Ed) -> R;

/// ステップと、その前提（起動時に開くワークスペースと文書）。`ws` は準備フォルダの名前、`open` はその中の相対パス
struct Spec {
    id: &'static str,
    ws: Option<&'static str>,
    open: Option<&'static str>,
    f: StepFn,
}

const fn spec(
    id: &'static str,
    ws: Option<&'static str>,
    open: Option<&'static str>,
    f: StepFn,
) -> Spec {
    Spec { id, ws, open, f }
}

fn table() -> [Spec; 25] {
    [
        spec("E134", None, None, e134),
        spec("E135", Some("ws_a"), None, e135),
        spec("E136", Some("ws_a"), None, e136),
        spec("E137", Some("ws_a"), None, e137),
        spec("E138", Some("ws_a"), None, e138),
        spec("E139", Some("ws_a"), None, e139),
        spec("E140", Some("ws_a"), None, e140),
        spec("E141", Some("ws_a"), None, e141),
        spec("E142", Some("ws_a"), None, e142),
        spec("E143", Some("ws_a"), None, e143),
        spec("E144", Some("ws_a"), None, e144),
        spec("E145", Some("ws_a"), Some("src/main.rs"), e145),
        spec("E146", Some("ws_a"), None, e146),
        spec("E147", None, None, e147),
        spec("E148", Some("ws_a"), Some("src/main.rs"), e148),
        spec("E149", Some("ws_b"), None, e149),
        spec("E150", Some("ws_b"), None, e150),
        spec("E151", Some("ws_deny"), None, e151),
        spec("E152", Some("ws_a"), None, e152),
        spec("E153", Some("ws_link"), None, e153),
        spec("E154", Some("ws_a"), None, e154),
        spec("E155", Some("ws_100k"), None, e155),
        spec("E156", Some("ws_100k"), None, e156),
        spec("E157", Some("ws_a"), None, e157),
        spec("E158", Some("s2"), Some("src/big.rs"), e158),
    ]
}

/// 開発用：`ULIDE_PERF_TREE_STEPS=E134,E135` で一部のステップだけ実行する
fn wanted(only: &Option<String>, id: &str) -> bool {
    only.as_deref()
        .is_none_or(|o| o.split(',').any(|x| x.trim() == id))
}

/// ワークスペース（と文書）が開いて、ルートの一覧が出るまで待つ
fn wait_ready(ed: &Ed, ws: &str, open: Option<&str>) -> Result<(), String> {
    ed.wait("the workspace root is listed", OPEN_MS, |f| {
        f.tree.as_ref().is_some_and(|t| {
            t.root.as_deref() == Some(ws)
                && t.rows.iter().any(|r| r.depth == 0 && r.state == "loaded")
        })
    })
    .map_err(|e| format!("{e}; {}", ed.full().map_or(String::new(), |f| tb(&f))))?;
    if let Some(o) = open {
        let name = o.rsplit('/').next().unwrap_or(o);
        ed.wait(&format!("{name} opened"), OPEN_MS, |f| {
            f.is_active(name) && !f.busy()
        })?;
    }
    ed.dock()
}

/// ステップごとに IDE（ライト）を起動して E134〜E158 を順に実行する。起動できない・最前面にできない場合は Err（終了コード 2）。
/// 結果は ID 順
pub fn run(exe: &Path, shots: Option<&Path>) -> Result<Vec<Step>, String> {
    fixtures::ensure_tree_files()?;
    let only = std::env::var("ULIDE_PERF_TREE_STEPS").ok();
    let mut steps = Vec::new();
    for sp in table() {
        if !wanted(&only, sp.id) {
            continue;
        }
        let ws_path: Option<PathBuf> = sp.ws.map(fixtures::tree_dir);
        let ws_s = ws_path.as_ref().map(|p| p.to_string_lossy().into_owned());
        let open_s = ws_path
            .as_ref()
            .zip(sp.open)
            .map(|(p, o)| p.join(o.replace('/', "\\")).to_string_lossy().into_owned());
        let mut env: Vec<(&str, &str)> = vec![(THEME_ENV, "light")];
        if let Some(w) = &ws_s {
            env.push((WORKSPACE_ENV, w));
        }
        if let Some(o) = &open_s {
            env.push((OPEN_ENV, o));
        }
        let mut ed = Ed::launch_bare(exe, shots, &env)?;
        ed.theme = &LIGHT;
        let ready = match sp.ws {
            Some(ws) => wait_ready(&ed, ws, sp.open),
            None => ed.dock(),
        };
        // ワークスペースを開いただけの起動（文書なし）では、ツリーにフォーカスがある（なければ F6 で移す）
        let ready = ready.and_then(|()| {
            if sp.ws.is_some() && sp.open.is_none() {
                focus_tree(&ed)
            } else {
                Ok(())
            }
        });
        let step = match ready {
            Ok(()) => ed.step(sp.id, sp.f),
            Err(e) => Step {
                id: sp.id,
                pass: false,
                detail: format!("the workspace did not open: {e}"),
            },
        };
        ed.finish();
        steps.push(step);
    }
    steps.sort_by_key(|s| s.id);
    Ok(steps)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::DARK;
    use crate::probe::fnv1a;

    fn files() -> Vec<(String, String)> {
        ws_a_files()
    }

    fn shot(w: i32, h: i32, f: impl Fn(i32, i32) -> u32) -> Shot {
        let mut px = Vec::new();
        for y in 0..h {
            for x in 0..w {
                px.push(f(x, y));
            }
        }
        Shot::from_pixels((0, 0), w, h, px)
    }

    fn rows_t(names: &[(&str, u64)], scroll: u64) -> TreeInfo {
        TreeInfo {
            scroll,
            row_h: 22.0,
            rect: [0.0, 26.0, 240.0, 400.0],
            rows: names
                .iter()
                .enumerate()
                .map(|(i, (n, d))| TreeRow {
                    name: (*n).to_string(),
                    depth: *d,
                    y: 26.0 + 22.0 * i as f64,
                    ..TreeRow::default()
                })
                .collect(),
            ..TreeInfo::default()
        }
    }

    #[test]
    fn steps_are_e134_to_e158_in_order() {
        let ids: Vec<&str> = table().iter().map(|s| s.id).collect();
        assert_eq!(ids, IDS);
        for (i, id) in IDS.iter().enumerate() {
            assert_eq!(*id, format!("E{}", 134 + i));
        }
        assert!(wanted(&None, "E140"));
        assert!(wanted(&Some("E134, E140".into()), "E140"));
        assert!(!wanted(&Some("E134".into()), "E140"));
    }

    #[test]
    fn launch_specs_match_the_contract() {
        let t = table();
        let by = |id: &str| t.iter().find(|s| s.id == id).unwrap();
        // ワークスペースなしで起動：E134・E147
        assert!(by("E134").ws.is_none() && by("E147").ws.is_none());
        assert_eq!(by("E149").ws, Some("ws_b"));
        assert_eq!(by("E151").ws, Some("ws_deny"));
        assert_eq!(by("E153").ws, Some("ws_link"));
        assert_eq!(
            (by("E155").ws, by("E156").ws),
            (Some("ws_100k"), Some("ws_100k"))
        );
        // E158 は s2 を開いて `src\big.rs` を開いた直後
        assert_eq!(
            (by("E158").ws, by("E158").open),
            (Some("s2"), Some("src/big.rs"))
        );
        // 用意した準備フォルダの名前だけを使う
        for s in &t {
            if let Some(w) = s.ws {
                assert!(
                    ["ws_a", "ws_b", "ws_deny", "ws_link", "ws_100k", "s2"].contains(&w),
                    "{w}"
                );
            }
        }
    }

    #[test]
    fn natural_order_matches_the_contract() {
        use Ordering::*;
        assert_eq!(natural_cmp("b2.txt", "b10.txt"), Less);
        assert_eq!(natural_cmp("b10.txt", "b2.txt"), Greater);
        assert_eq!(natural_cmp("README.md", "readme2.txt"), Less);
        assert_eq!(natural_cmp(".hidden.txt", "b2.txt"), Less);
        assert_eq!(natural_cmp("Zeta", "target"), Greater);
        assert_eq!(natural_cmp("src", "SRC"), Equal);
        assert_eq!(natural_cmp("f002", "f2"), Equal);
        assert_eq!(natural_cmp("a", "ab"), Less);
        assert_eq!(natural_cmp("", "a"), Less);
    }

    #[test]
    fn e134_rows_are_the_contract_order() {
        let m = ws_a_model();
        let rows = names_of(&visible(&m, &exp(&[""])));
        assert_eq!(
            rows,
            [
                "ws_a",
                "bidi",
                "docs",
                "many",
                "src",
                "target",
                "Zeta",
                ".hidden.txt",
                "b2.txt",
                "b10.txt",
                "Cargo.toml",
                "README.md",
                "readme2.txt"
            ]
        );
        assert!(!rows.iter().any(|n| n == ".git"));
        // フォルダはすべて depth 1、ルートは depth 0
        let v = visible(&m, &exp(&[""]));
        assert_eq!(v[0].depth, 0);
        assert!(v[1..].iter().all(|r| r.depth == 1));
        assert!(v[1..=6].iter().all(|r| r.dir) && v[7..].iter().all(|r| !r.dir));
    }

    #[test]
    fn e135_e137_e154_rows() {
        let m = ws_a_model();
        let v = visible(&m, &exp(&["", "src"]));
        let at = v.iter().position(|r| r.name == "src").unwrap();
        assert_eq!(at, 4);
        let kids: Vec<(&str, u64)> = v[at + 1..at + 4]
            .iter()
            .map(|r| (r.name.as_str(), r.depth))
            .collect();
        assert_eq!(kids, [("model", 2), ("lib.rs", 2), ("main.rs", 2)]);
        // もう一段：model の中
        let v = visible(&m, &exp(&["", "src", "src/model"]));
        assert_eq!(v[at + 2].name, "domain.rs");
        assert_eq!(v[at + 2].depth, 3);
        // E137：many を展開（313 行）。End は最後の行（ファイルはフォルダの後ろ）
        let v = visible(&m, &exp(&["", "many"]));
        assert_eq!(v.len(), 13 + 300);
        assert_eq!(v.last().unwrap().name, "readme2.txt");
        assert_eq!(v[4].name, "f000.txt");
        assert_eq!(v[303].name, "f299.txt");
        // E154：新しいファイルは自然順で main.rs の後ろ
        let mut f = files();
        f.push(("src/new_file.rs".into(), "y".into()));
        let m2 = build_model("ws_a", &f);
        let v = visible(&m2, &exp(&["", "src"]));
        let kids: Vec<&str> = v[at + 1..at + 5].iter().map(|r| r.name.as_str()).collect();
        assert_eq!(kids, ["model", "lib.rs", "main.rs", "new_file.rs"]);
    }

    #[test]
    fn quick_open_expectations() {
        let f = files();
        // E142・E144（`do-main` も当たる：指示された訂正）
        assert_eq!(
            expected_quick_open("main", &f),
            ["main.rs", "MAIN_notes.txt", "domain.rs"]
        );
        assert_eq!(
            expected_quick_open("MAIN", &f),
            expected_quick_open("main", &f)
        );
        // E143：`src`・`zzz` はどのファイル名にも無い
        assert!(expected_quick_open("src", &f).is_empty());
        assert!(expected_quick_open("zzz", &f).is_empty());
        // E146：`.git` の中は出ない
        assert_eq!(expected_quick_open("debug", &f), ["debug.txt"]);
        assert!(expected_quick_open("HEAD", &f).is_empty());
        // E151・E153
        let deny: Vec<_> = fixtures::ws_deny_files()
            .into_iter()
            .filter(|(p, _)| !p.starts_with("locked/"))
            .collect();
        assert_eq!(expected_quick_open("x", &deny), ["x.txt"]);
        assert!(expected_quick_open("secret", &deny).is_empty());
        let all_deny = fixtures::ws_deny_files();
        assert_eq!(expected_quick_open("secret", &all_deny), ["secret_main.rs"]);
        assert_eq!(
            expected_quick_open(".txt", &fixtures::ws_link_files()),
            ["a.txt", "b.txt"]
        );
        // E148：ws_b に main は無い
        assert!(expected_quick_open("main", &fixtures::ws_b_files()).is_empty());
        // 前方一致が先、次に短い名前、最後に相対パス
        let g: Vec<(String, String)> = [
            ("z/abc.rs", ""),
            ("a/xabc.rs", ""),
            ("b/abc.rs", ""),
            ("c/abcdef.rs", ""),
        ]
        .iter()
        .map(|&(p, c)| (p.to_string(), c.to_string()))
        .collect();
        assert_eq!(
            expected_quick_open("abc", &g),
            ["abc.rs", "abc.rs", "abcdef.rs", "xabc.rs"]
        );
    }

    #[test]
    fn model_excludes_dot_git_and_keeps_hidden_files() {
        let m = ws_a_model();
        assert!(m.children.iter().all(|c| c.name != ".git"));
        assert!(m.children.iter().any(|c| c.name == ".hidden.txt"));
        let bidi = m.children.iter().find(|c| c.name == "bidi").unwrap();
        assert_eq!(bidi.children.len(), 1);
        assert!(bidi.children[0].name.contains('\u{202E}'));
        // ツリーの表示名は U+202E を `\u{202E}` の文字列にしたもの
        assert_eq!(
            bidi.children[0].name.replace('\u{202E}', "\\u{202E}"),
            BIDI_DISPLAY
        );
        assert!(!BIDI_DISPLAY.contains('\u{202E}'));
    }

    #[test]
    fn names_match_follows_the_scroll() {
        let want: Vec<String> = ["a", "b", "c", "d", "e"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert!(names_match(
            &rows_t(&[("a", 0), ("b", 0), ("c", 0)], 0),
            &want
        ));
        assert!(names_match(
            &rows_t(&[("c", 0), ("d", 0), ("e", 0)], 2),
            &want
        ));
        assert!(!names_match(&rows_t(&[("c", 0), ("d", 0)], 0), &want));
        assert!(!names_match(
            &rows_t(&[("d", 0), ("e", 0), ("f", 0)], 3),
            &want
        ));
        assert!(!names_match(&rows_t(&[], 0), &want));
    }

    #[test]
    fn tree_geometry() {
        let rect = [0.0, 26.0, 240.0, 600.0];
        assert_eq!(expander_box(rect, 0, 26.0), [4.0, 26.0, 16.0, 22.0]);
        assert_eq!(expander_box(rect, 2, 70.0), [36.0, 70.0, 16.0, 22.0]);
        assert_eq!(expander_center(rect, 1, 48.0), (28.0, 59.0));
        assert_eq!(name_left(rect, 0), 20.0);
        assert_eq!(name_left(rect, 2), 52.0);
        assert_eq!(
            name_left([10.0, 0.0, 1.0, 1.0], 1),
            10.0 + 4.0 + 16.0 + 16.0
        );
        // 行が表示域に収まるならつまみは無い
        assert_eq!(thumb_rect(rect, 0, 27, 27), None);
        assert_eq!(thumb_rect(rect, 0, 10, 27), None);
        // 313 行・見える行 27：長さ = 600 × 27 / 313、位置は scroll に比例し、最大で下端
        let t0 = thumb_rect(rect, 0, 313, 27).unwrap();
        assert_eq!((t0[0], t0[1], t0[2]), (230.0, 26.0, 10.0));
        let len = 600.0 * 27.0 / 313.0;
        assert!((t0[3] - len).abs() < 1e-9);
        let t9 = thumb_rect(rect, 9, 313, 27).unwrap();
        assert!((t9[1] - (26.0 + (600.0 - len) * 9.0 / 286.0)).abs() < 1e-9);
        let tm = thumb_rect(rect, 286, 313, 27).unwrap();
        assert!((tm[1] + tm[3] - 626.0).abs() < 1e-9);
        // 長さは 24 以上（行が非常に多い）
        let tiny = thumb_rect(rect, 0, 100_000, 27).unwrap();
        assert_eq!(tiny[3], 24.0);
        // スクロールが最大を越えても域の中
        let over = thumb_rect(rect, 9_999, 313, 27).unwrap();
        assert!(over[1] + over[3] <= 626.0 + 1e-9);
    }

    #[test]
    fn row_in_view_and_selected_rows() {
        let t = rows_t(&[("a", 0), ("b", 0)], 0);
        assert!(row_in_view(&t, &t.rows[0]));
        let mut below = t.rows[0].clone();
        below.y = 26.0 + 400.0 - 5.0; // 半分も見えていない
        assert!(!row_in_view(&t, &below));
        below.y = 26.0 + 400.0 - 12.0; // 半分は見えている
        assert!(row_in_view(&t, &below));
        let mut above = t.rows[0].clone();
        above.y = 26.0 - 10.0;
        assert!(!row_in_view(&t, &above));
    }

    #[test]
    fn idle_cpu_limit_is_5_ms() {
        assert_eq!(idle_cpu_verdict(30_000, "x"), Ok(3.0));
        assert_eq!(idle_cpu_verdict(50_000, "x"), Ok(5.0));
        let e = idle_cpu_verdict(60_001, "after the tree").unwrap_err();
        assert!(e.contains("after the tree") && e.contains("6.00"), "{e}");
        assert_eq!(idle_cpu_verdict(0, "x"), Ok(0.0));
    }

    #[test]
    fn flat_is_the_82nd_row_of_ws_100k() {
        // ルート ＋ d00〜d79（80）＋ flat：flat の添字は 81（ルートの直下はフォルダだけ）
        assert_eq!(FLAT_INDEX, 81);
        let dirs = fixtures::ws_100k_dirs();
        assert_eq!(dirs.last().unwrap().0, "flat");
        assert_eq!(dirs.len() as u64, FLAT_INDEX);
        let mut names: Vec<String> = dirs.iter().map(|d| d.0.clone()).collect();
        names.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(names.last().unwrap(), "flat");
        assert_eq!(names, dirs.iter().map(|d| d.0.clone()).collect::<Vec<_>>());
    }

    #[test]
    fn pixel_helpers_on_a_synthetic_screen() {
        // 背景 0xF3F3F3 の矩形の中に 4×4 の文字の画素
        let s = shot(60, 30, |x, y| {
            if (10..14).contains(&x) && (10..14).contains(&y) {
                0x1F1F1F
            } else {
                0xF3F3F3
            }
        });
        assert_eq!(mode_color(&s, (0, 0, 60, 30)), Some(0xF3F3F3));
        assert_eq!(ink_count(&s, (0, 0, 60, 30)), 16);
        assert_eq!(ink_count(&s, (20, 0, 60, 30)), 0);
        // 範囲外の矩形は黙って切り詰める
        assert_eq!(ink_count(&s, (-5, -5, 200, 200)), 16);
        let t = shot(60, 30, |_, _| 0xF3F3F3);
        assert_eq!(diff_in(&s, &t, (0, 0, 60, 30)), 16);
        assert_eq!(diff_in(&s, &s, (0, 0, 60, 30)), 0);
        assert_eq!(rect_px(1.25, [10.0, 20.0, 8.0, 4.0]), (13, 25, 23, 30));
        // 選択行の背景（行全体が別の色）でも文字の画素だけを数える
        let sel = shot(60, 30, |x, _| if x == 30 { 0x000000 } else { 0xCCE4F7 });
        assert_eq!(ink_count(&sel, (0, 0, 60, 30)), 30);
    }

    #[test]
    fn overlay_frame_and_background_are_checked() {
        let th = &LIGHT;
        let q = QuickOpenInfo {
            open: true,
            rect: [10.0, 10.0, 100.0, 60.0],
            ..QuickOpenInfo::default()
        };
        let draw = |frame: u32, bg: u32| {
            shot(140, 90, move |x, y| {
                let (in_x, in_y) = ((10..110).contains(&x), (10..70).contains(&y));
                let edge = (x == 10 || x == 109 || y == 10 || y == 69) && in_x && in_y;
                if edge {
                    frame
                } else if in_x && in_y {
                    bg
                } else {
                    0xFFFFFF
                }
            })
        };
        assert!(check_overlay(&draw(th.focus_border, th.chrome_bg), 1.0, &q, th).is_ok());
        let e = check_overlay(&draw(0x888888, th.chrome_bg), 1.0, &q, th).unwrap_err();
        assert!(e.contains("focus_border"), "{e}");
        let e = check_overlay(&draw(th.focus_border, 0xFFFFFF), 1.0, &q, th).unwrap_err();
        assert!(e.contains("chrome_bg"), "{e}");
        // ダークテーマの色でも同じ判定
        assert!(check_overlay(&draw(DARK.focus_border, DARK.chrome_bg), 1.0, &q, &DARK).is_ok());
        let empty = QuickOpenInfo::default();
        assert!(check_overlay(&draw(th.focus_border, th.chrome_bg), 1.0, &empty, th).is_err());
    }

    #[test]
    fn expected_main_hash_is_fnv1a_of_the_content() {
        assert_eq!(expected_main_hash(), fnv1a(b"fn main() {}\n"));
    }

    #[test]
    fn briefs_have_names_but_no_content() {
        let f = Full {
            tree: Some(rows_t(&[("a", 0), ("b", 1)], 0)),
            ..Full::default()
        };
        let s = tb(&f);
        assert!(s.contains("rows 2") && s.contains("quick_open null"), "{s}");
        assert!(tree_of(&Full::default()).is_err());
        assert!(qo_of(&Full::default()).is_err());
        assert!(qo_closed(&Full::default()));
        let open = Full {
            quick_open: Some(QuickOpenInfo {
                open: true,
                ..QuickOpenInfo::default()
            }),
            ..Full::default()
        };
        assert!(!qo_closed(&open));
    }
}
