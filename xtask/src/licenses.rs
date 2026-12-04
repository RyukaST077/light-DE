//! `licenses`：第三者ライセンス一覧 `THIRD_PARTY_LICENSES.txt` の生成（FNC-040、TBL-007、ADR-014）。
//!
//! cargo-about が `about.hbs` から素材（一覧部の行と本文部）を出し、体裁（1 始まりの連番・桁揃え・
//! Generated 行・BOM と CRLF）はここで整える。

use std::path::Path;

use crate::{Outcome, sha256, util};

/// 出力先（`target/package/` 以下）
pub const OUT_NAME: &str = "THIRD_PARTY_LICENSES.txt";

pub fn run(root: &Path) -> Outcome {
    match generate(root) {
        Ok(text) => {
            let dir = root.join("target").join("package");
            if let Err(e) = std::fs::create_dir_all(&dir)
                .and_then(|()| std::fs::write(dir.join(OUT_NAME), text.as_bytes()))
            {
                eprintln!("write {OUT_NAME}: {e}");
                return Outcome::Error;
            }
            eprintln!(
                "[ok] target/package/{OUT_NAME} を生成しました（{} バイト）",
                text.len()
            );
            Outcome::Ok
        }
        Err((o, msg)) => {
            eprintln!("{msg}");
            o
        }
    }
}

/// 最終のテキスト（BOM・CRLF 済み）を作る。失敗は (終了種別, メッセージ)
pub fn generate(root: &Path) -> Result<String, (Outcome, String)> {
    if !util::has_cargo_sub("about") {
        return Err((
            Outcome::Error,
            "cargo-about がありません。`cargo install --locked cargo-about --features cli` で入れてください".into(),
        ));
    }
    let dir = root.join("target").join("package");
    std::fs::create_dir_all(&dir).map_err(|e| (Outcome::Error, format!("mkdir: {e}")))?;
    // PowerShell の文字コード問題を避けるため標準出力でなくファイルへ出させる
    let tmp = dir.join("about.tmp");
    let tmp_s = tmp.to_string_lossy().into_owned();
    let out = util::capture(
        root,
        "cargo",
        &[
            "about",
            "generate",
            "-c",
            "about.toml",
            "--manifest-path",
            "crates/app/Cargo.toml",
            "--fail",
            "about.hbs",
            "-o",
            &tmp_s,
        ],
    )
    .map_err(|e| (Outcome::Error, e))?;
    if !out.ok() {
        let _ = std::fs::remove_file(&tmp);
        // 許可外ライセンス・不明ライセンスは検査の失敗、それ以外（取得不能等）は実行不能と区別しづらいので失敗扱い
        return Err((
            Outcome::Fail,
            format!("cargo about が失敗しました:\n{}", out.stderr),
        ));
    }
    let raw = std::fs::read_to_string(&tmp)
        .map_err(|e| (Outcome::Error, format!("read about output: {e}")));
    let _ = std::fs::remove_file(&tmp);
    let raw = raw?;
    let lock = std::fs::read(root.join("Cargo.lock"))
        .map_err(|e| (Outcome::Error, format!("read Cargo.lock: {e}")))?;
    let body = format_listing(&raw).map_err(|m| (Outcome::Fail, m))?;
    let date = utc_date(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs()),
    );
    let text = insert_generated(&body, &date, &sha256::hex(&sha256::digest(&lock)));
    Ok(to_bom_crlf(&text))
}

/// cargo-about の素材（`@@LIST` 行＝`name|version|license|<0 始まりの番号>`、`@@BODY` 以降＝本文部）を
/// TBL-007 の体裁にする（一覧部は名前・版の昇順、桁揃え、`[Ln]` は 1 始まり）
pub fn format_listing(raw: &str) -> Result<String, String> {
    let raw = raw.replace("\r\n", "\n");
    let (head, rest) = raw
        .split_once("@@LIST\n")
        .ok_or("about の出力に @@LIST がありません")?;
    let (list, body) = rest
        .split_once("@@BODY\n")
        .ok_or("about の出力に @@BODY がありません")?;

    // (name, version, license, 参照番号の集合)
    let mut rows: Vec<(String, String, String, Vec<usize>)> = Vec::new();
    for line in list.lines().filter(|l| !l.trim().is_empty()) {
        let f: Vec<&str> = line.splitn(4, '|').collect();
        let [name, ver, lic, n] = f[..] else {
            return Err(format!("一覧部の行を読めません: {line}"));
        };
        let n: usize = n
            .trim()
            .parse()
            .map_err(|_| format!("一覧部の番号を読めません: {line}"))?;
        match rows.iter_mut().find(|r| r.0 == name && r.1 == ver) {
            Some(r) => {
                if !r.3.contains(&n) {
                    r.3.push(n);
                }
            }
            None => rows.push((name.into(), ver.into(), lic.into(), vec![n])),
        }
    }
    rows.sort_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));
    let w_nv = rows
        .iter()
        .map(|r| r.0.len() + 1 + r.1.len())
        .max()
        .unwrap_or(0);
    let w_lic = rows.iter().map(|r| r.2.len()).max().unwrap_or(0);

    let mut out = String::new();
    out.push_str(head.trim_end());
    out.push_str("\n\n");
    for (name, ver, lic, mut refs) in rows {
        refs.sort_unstable();
        let nv = format!("{name} {ver}");
        let refs: String = refs.iter().map(|n| format!("[L{}]", n + 1)).collect();
        out.push_str(&format!("{nv:<w_nv$}  {lic:<w_lic$}  {refs}\n"));
    }
    out.push('\n');
    // 本文部の見出し番号も 1 始まりにする
    for line in body.lines() {
        match line
            .strip_prefix("==== [L")
            .and_then(|r| r.split_once(']'))
            .and_then(|(n, rest)| Some((n.parse::<usize>().ok()?, rest)))
        {
            Some((n, rest)) => out.push_str(&format!("==== [L{}]{rest}\n", n + 1)),
            None => {
                out.push_str(line);
                out.push('\n');
            }
        }
    }
    while out.ends_with("\n\n") {
        out.pop();
    }
    Ok(out)
}

/// タイトル行（先頭行）の次に `Generated: <日付> (Cargo.lock sha256: <hex>)` を挿入する
pub fn insert_generated(text: &str, date: &str, lock_sha: &str) -> String {
    let gline = format!("Generated: {date} (Cargo.lock sha256: {lock_sha})");
    match text.split_once('\n') {
        Some((title, rest)) => format!("{title}\n{gline}\n{rest}"),
        None => format!("{text}\n{gline}\n"),
    }
}

/// 改行を CRLF にそろえ（既存の CRLF は二重にしない）、UTF-8 の BOM を前置する
pub fn to_bom_crlf(text: &str) -> String {
    let mut s = String::with_capacity(text.len() + text.len() / 40 + 3);
    s.push('\u{feff}');
    s.push_str(&text.replace("\r\n", "\n").replace('\n', "\r\n"));
    s
}

/// UNIX 秒から UTC の日付 `YYYY-MM-DD`（Howard Hinnant の civil_from_days）
pub fn utc_date(secs: u64) -> String {
    let z = (secs / 86_400) as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bom_と_crlf() {
        assert_eq!(to_bom_crlf("a\nb\n"), "\u{feff}a\r\nb\r\n");
        // 既存の CRLF は二重にならない
        assert_eq!(to_bom_crlf("a\r\nb\n"), "\u{feff}a\r\nb\r\n");
    }

    #[test]
    fn generated行はタイトルの次() {
        let t = insert_generated("Title\n\nropey 1.0\n", "2026-12-04", "abc");
        assert_eq!(
            t,
            "Title\nGenerated: 2026-12-04 (Cargo.lock sha256: abc)\n\nropey 1.0\n"
        );
    }

    #[test]
    fn 日付計算() {
        assert_eq!(utc_date(0), "1970-01-01");
        assert_eq!(utc_date(951_782_400), "2000-02-29");
        assert_eq!(utc_date(1_796_342_400), "2026-12-04");
    }

    #[test]
    fn 一覧は昇順で桁揃えし参照は1始まり() {
        let raw = "Title\n@@LIST\nvte|0.15.0|Apache-2.0 OR MIT|1\nropey|1.6.1|MIT|0\nropey|1.6.1|MIT|0\nvte|0.15.0|Apache-2.0 OR MIT|0\n@@BODY\n==== [L0] MIT ====\ntext\n\n==== [L1] Apache-2.0 ====\nbody\n\n";
        let t = format_listing(raw).unwrap();
        let want = "Title\n\nropey 1.6.1  MIT                [L1]\nvte 0.15.0   Apache-2.0 OR MIT  [L1][L2]\n\n==== [L1] MIT ====\ntext\n\n==== [L2] Apache-2.0 ====\nbody\n";
        assert_eq!(t, want);
    }

    #[test]
    fn 素材が壊れていればエラー() {
        assert!(format_listing("x").is_err());
        assert!(format_listing("t\n@@LIST\nbad\n@@BODY\n").is_err());
    }
}
