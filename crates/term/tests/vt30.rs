//! VT30：記録した出力のバイト列（`tests/data/*.bin`）を流し込み、期待のテキスト（`*.txt`）と
//! 色の位置（`*.attrs`）に一致することを確かめる（M-017 §6）。
//!
//! `*.attrs` の 1 行：`行 開始の文字の位置 fg=… bg=… [b][u][i]`（既定でない属性の区間だけ）。
//! 位置は `RowView::attrs` と同じ「text の文字の添字」。`ULIDE_BLESS=1` で `*.attrs` を書き直す（差分は目で確かめること）。
mod common;

use std::path::PathBuf;

use common::*;
use ulide_term::attr::Attr;

fn data_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("data")
}

/// 画面とスクロールバックの全行のテキストと、既定でない属性の区間。
fn dump(m: &ulide_term::model::Model) -> (String, String) {
    let g = m.grid();
    let mut rows = all_rows(g);
    while rows.last().is_some_and(|r| r.text.is_empty()) {
        rows.pop();
    }
    let mut text = String::new();
    let mut attrs = String::new();
    for (i, r) in rows.iter().enumerate() {
        text.push_str(&r.text);
        text.push('\n');
        for &(pos, a) in &r.attrs {
            if a != Attr::default() {
                let flags = format!(
                    "{}{}{}",
                    if a.bold { " b" } else { "" },
                    if a.underline { " u" } else { "" },
                    if a.inverse { " i" } else { "" }
                );
                attrs.push_str(&format!("{i} {pos} fg={:?} bg={:?}{flags}\n", a.fg, a.bg));
            }
        }
    }
    (text, attrs)
}

fn run(bin: &[u8], chunk: usize) -> (String, String) {
    let mut m = model(80, 8); // 画面より長い出力にして、スクロールバックを通す
    for c in bin.chunks(chunk) {
        feed(&mut m, c);
    }
    dump(&m)
}

#[test]
fn vt30_recorded_outputs() {
    let bless = std::env::var_os("ULIDE_BLESS").is_some();
    let mut n = 0;
    let mut names: Vec<_> = std::fs::read_dir(data_dir())
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "bin"))
        .collect();
    names.sort();
    for bin_path in names {
        let bin = std::fs::read(&bin_path).unwrap();
        let want_text = std::fs::read_to_string(bin_path.with_extension("txt"))
            .unwrap()
            .replace("\r\n", "\n");
        let (text, attrs) = run(&bin, usize::MAX);
        let name = bin_path.file_name().unwrap().to_string_lossy().to_string();
        assert_eq!(text, want_text, "{name}：テキスト");
        let attrs_path = bin_path.with_extension("attrs");
        if bless {
            std::fs::write(&attrs_path, &attrs).unwrap();
        }
        let want_attrs = std::fs::read_to_string(&attrs_path)
            .unwrap_or_default()
            .replace("\r\n", "\n");
        assert_eq!(attrs, want_attrs, "{name}：色の位置");
        // どこで分けて渡しても同じ（途中で切れた UTF-8・エスケープ列）
        for chunk in [1usize, 2, 3, 7, 64] {
            assert_eq!(
                run(&bin, chunk),
                (text.clone(), attrs.clone()),
                "{name}：{chunk} バイトずつ"
            );
        }
        n += 1;
    }
    assert!(n >= 3, "記録したバイト列が 3 つ以上ある");
}
