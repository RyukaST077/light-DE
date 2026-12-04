//! `audit`：依存監査（M-039 §4.4、NFR-016、ADR-014）。
//!
//! 1. `cargo deny check licenses bans sources`（許可ライセンス・禁止 crate・取得元）
//! 2. `cargo deny check advisories`（脆弱性の助言）：CVSS の基本値が 7.0 以上（高・重大）があれば失敗。
//!    CVSS が無い・v3.x 以外で計算できない助言は安全側に倒して 7.0 以上として扱う。

use std::path::Path;

use crate::{Outcome, cvss, json, util};

/// 高（7.0 以上）とみなす基準
const HIGH: f64 = 7.0;

const MANIFEST: &str = "crates/app/Cargo.toml";

/// 助言の走査結果
#[derive(Debug, Default, PartialEq)]
pub struct Scan {
    /// 7.0 以上（または計算できない）助言：(ID, スコア)
    pub high: Vec<(String, Option<f64>)>,
    /// 7.0 未満の助言の数
    pub low: usize,
}

/// `cargo deny --format json` の出力（1 行 1 JSON）から助言だけを拾って分類する（純粋関数）。
/// `fields.advisory` の無い診断（ライセンス未使用の警告等）や JSON でない行は無視する。同じ ID は 1 件に数える。
pub fn scan_advisories(text: &str) -> Scan {
    let mut scan = Scan::default();
    let mut seen: Vec<String> = Vec::new();
    for line in text.lines() {
        let Ok(j) = json::parse(line.trim()) else {
            continue;
        };
        if j.get("type").and_then(|t| t.as_str()) != Some("diagnostic") {
            continue;
        }
        let Some(adv) = j.path("fields.advisory") else {
            continue;
        };
        let Some(id) = adv.get("id").and_then(|v| v.as_str()) else {
            continue;
        };
        if seen.iter().any(|s| s == id) {
            continue;
        }
        seen.push(id.to_string());
        let score = adv
            .get("cvss")
            .and_then(|v| v.as_str())
            .and_then(cvss::base_score);
        match score {
            Some(s) if s < HIGH => scan.low += 1,
            _ => scan.high.push((id.to_string(), score)),
        }
    }
    scan
}

pub fn run(root: &Path) -> Outcome {
    if !util::has_cargo_sub("deny") {
        eprintln!("cargo-deny がありません。`cargo install --locked cargo-deny` で入れてください");
        return Outcome::Error;
    }

    // 1) ライセンス・禁止 crate・取得元
    match util::status(
        root,
        "cargo",
        &[
            "deny",
            "--manifest-path",
            MANIFEST,
            "check",
            "licenses",
            "bans",
            "sources",
        ],
    ) {
        Ok(0) => {}
        Ok(_) => {
            eprintln!("[FAIL] ライセンス・禁止 crate・取得元の検査に失敗しました");
            return Outcome::Fail;
        }
        Err(e) => {
            eprintln!("{e}");
            return Outcome::Error;
        }
    }

    // 2) 助言（JSON は標準エラーに出るので両方を見る）
    let out = match util::capture(
        root,
        "cargo",
        &[
            "deny",
            "--manifest-path",
            MANIFEST,
            "--format",
            "json",
            "check",
            "advisories",
        ],
    ) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("{e}");
            return Outcome::Error;
        }
    };
    let scan = scan_advisories(&format!("{}\n{}", out.stdout, out.stderr));
    if !out.ok() && scan.high.is_empty() && scan.low == 0 {
        // 助言が 1 件も読めずに失敗＝助言 DB を取得できない等
        let tail: Vec<&str> = out.stderr.lines().rev().take(5).collect();
        eprintln!("助言 DB を確認できませんでした（ネットワーク等）。cargo-deny の出力:");
        for l in tail.iter().rev() {
            eprintln!("  {l}");
        }
        return Outcome::Error;
    }
    if !scan.high.is_empty() {
        eprintln!("[FAIL] 重大度が高い助言（CVSS 7.0 以上、または計算不能）があります:");
        let mut md = String::from("### audit: 高い助言\n");
        for (id, s) in &scan.high {
            let sc = s.map_or("不明（高として扱う）".to_string(), |v| {
                format!("{v:.1}")
            });
            eprintln!("  {id} {sc}");
            md.push_str(&format!("- {id} {sc}\n"));
        }
        util::step_summary(&md);
        return Outcome::Fail;
    }
    eprintln!(
        "[ok] audit：ライセンス・禁止 crate・取得元は合格。助言 {} 件は 7.0 未満（許容）",
        scan.low
    );
    Outcome::Ok
}

#[cfg(test)]
mod tests {
    use super::*;

    fn diag(id: &str, cvss: Option<&str>) -> String {
        let c = cvss.map_or("null".to_string(), |v| format!("\"{v}\""));
        format!(
            "{{\"type\":\"diagnostic\",\"fields\":{{\"severity\":\"error\",\"advisory\":{{\"id\":\"{id}\",\"cvss\":{c}}}}}}}"
        )
    }

    #[test]
    fn 高と低と計算不能を分ける() {
        let text = [
            diag(
                "RUSTSEC-1",
                Some("CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H"),
            ),
            diag(
                "RUSTSEC-2",
                Some("CVSS:3.1/AV:L/AC:L/PR:L/UI:N/S:U/C:L/I:N/A:N"),
            ),
            diag("RUSTSEC-3", None),
            diag("RUSTSEC-4", Some("CVSS:4.0/AV:N")),
        ]
        .join("\n");
        let s = scan_advisories(&text);
        assert_eq!(s.low, 1);
        assert_eq!(
            s.high,
            vec![
                ("RUSTSEC-1".to_string(), Some(9.8)),
                ("RUSTSEC-3".to_string(), None),
                ("RUSTSEC-4".to_string(), None),
            ]
        );
    }

    #[test]
    fn 助言以外の診断と雑音は無視し_重複は1件() {
        let text = format!(
            "{}\n{}\nnot json\n{}\n{{\"type\":\"summary\",\"fields\":{{}}}}\n",
            "{\"type\":\"diagnostic\",\"fields\":{\"severity\":\"warning\",\"code\":\"license-not-encountered\"}}",
            diag(
                "RUSTSEC-9",
                Some("CVSS:3.1/AV:L/AC:L/PR:L/UI:N/S:U/C:L/I:N/A:N")
            ),
            diag(
                "RUSTSEC-9",
                Some("CVSS:3.1/AV:L/AC:L/PR:L/UI:N/S:U/C:L/I:N/A:N")
            ),
        );
        let s = scan_advisories(&text);
        assert_eq!(s.low, 1);
        assert!(s.high.is_empty());
        assert_eq!(scan_advisories(""), Scan::default());
    }
}
