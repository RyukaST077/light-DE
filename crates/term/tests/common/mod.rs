//! 試験の共通部品（統合テストの各ファイルから `mod common;` で使う）。
#![allow(dead_code)]

use ulide_term::attr::{Attr, Color};
use ulide_term::grid::Grid;
use ulide_term::model::Model;
use ulide_term::width::cells;

pub fn model(cols: u16, rows: u16) -> Model {
    Model::new(cols, rows)
}

/// 一度に流し込んで、応答（reply）を返す。
pub fn feed(m: &mut Model, bytes: &[u8]) -> Vec<u8> {
    let mut reply = Vec::new();
    m.feed(bytes, &mut reply);
    reply
}

pub fn feed_str(m: &mut Model, s: &str) -> Vec<u8> {
    feed(m, s.as_bytes())
}

/// 表示中の全行のテキスト。
pub fn rows(m: &Model) -> Vec<String> {
    m.grid()
        .visible_rows(0)
        .into_iter()
        .map(|r| r.text)
        .collect()
}

pub fn row(m: &Model, i: usize) -> String {
    rows(m).swap_remove(i)
}

/// 画面の（行, 桁）のセルの属性。
pub fn attr_at(g: &Grid, row: u16, col: u16) -> Attr {
    g.attr_of(g.cell(row, col).expect("cell").attr)
}

pub fn fg(n: u8) -> Attr {
    Attr {
        fg: Color::Indexed(n),
        ..Attr::default()
    }
}

/// Grid に直接文字を書く（幅は `cells()`）。
pub fn put_str(g: &mut Grid, s: &str) {
    for c in s.chars() {
        g.put_char(c, cells(c));
    }
}

pub fn crlf(g: &mut Grid) {
    g.carriage_return();
    g.newline();
}

/// 色付きの行（100 文字・属性 5 区間・末尾でリセット）を `n` 行。`termchild flood` と同じ形の代表。
pub fn flood_lines(n: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(n * 140);
    for i in 0..n {
        for seg in 0..5usize {
            let code = 31 + ((i + seg) % 7);
            out.extend_from_slice(format!("\x1b[{code}m").as_bytes());
            for k in 0..20usize {
                out.push(b'a' + ((i + seg * 20 + k) % 26) as u8);
            }
        }
        out.extend_from_slice(b"\x1b[0m\r\n");
    }
    out
}

/// 指定のバイト数以上の `flood_lines`。
pub fn flood(bytes: usize) -> Vec<u8> {
    let per_line = flood_lines(1).len();
    flood_lines(bytes / per_line + 1)
}

/// スクロールバックと画面の全行（古い順）。
pub fn all_rows(g: &Grid) -> Vec<ulide_term::grid::RowView> {
    let (sb, rows) = (g.scrollback_len(), usize::from(g.rows));
    let mut out = Vec::new();
    let mut s = 0;
    while s < sb {
        let take = rows.min(sb - s);
        out.extend(g.visible_rows(sb - s).into_iter().take(take));
        s += rows;
    }
    out.extend(g.visible_rows(0));
    out
}
