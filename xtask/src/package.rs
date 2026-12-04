//! `package`：配布 zip の作成と検査（FNC-040、M-039 §4.5、TBL-007、NFR-003/006、A-005）。
//!
//! `target/package/` に ulide.exe・LICENSE・THIRD_PARTY_LICENSES.txt・README.txt を並べ、
//! サイズを検査して `target/ulide-<版>-x86_64-windows.zip` を作る（`--check` では zip を作らない）。

use std::path::Path;

use crate::{Outcome, licenses, util};

/// 実行ファイルの上限（NFR-003、10 MB＝十進）
const EXE_LIMIT: u64 = 10_000_000;
/// 配布物の展開後の合計の上限（NFR-006、20 MB＝十進）
const TOTAL_LIMIT: u64 = 20_000_000;
/// zip に入れるファイル（この順・zip のルート直下）
const ENTRIES: [&str; 4] = [
    "ulide.exe",
    "LICENSE",
    "THIRD_PARTY_LICENSES.txt",
    "README.txt",
];

const NO_LICENSE: &str =
    "LICENSE がありません（ルートに製品のライセンス文書（MIT：DEP-005）を置いてください）";
const README_SRC: &str = include_str!("../package/README.txt");

/// サイズの上限検査。超えた項目のメッセージを返す（空なら合格）
pub fn check_sizes(exe: u64, total: u64) -> Vec<String> {
    let mut v = Vec::new();
    if exe > EXE_LIMIT {
        v.push(format!(
            "ulide.exe が {exe} バイト（上限 {EXE_LIMIT}：NFR-003）"
        ));
    }
    if total > TOTAL_LIMIT {
        v.push(format!(
            "配布物の合計が {total} バイト（上限 {TOTAL_LIMIT}：NFR-006）"
        ));
    }
    v
}

/// JSON 文字列の中身のエスケープ
fn esc(s: &str) -> String {
    let mut o = String::new();
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o
}

/// `zip -t` の一覧（1 行 1 名）が期待どおり（ルート直下の指定ファイルだけ）か
pub fn listing_ok(listing: &str, expected: &[&str]) -> bool {
    let mut names: Vec<&str> = listing
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    names.sort_unstable();
    let mut want = expected.to_vec();
    want.sort_unstable();
    names == want && names.iter().all(|n| !n.contains('/') && !n.contains('\\'))
}

pub fn run(root: &Path, check: bool, version: Option<&str>) -> Outcome {
    let exe = root.join("target").join("release").join("ulide.exe");
    if !exe.is_file() {
        eprintln!(
            "target/release/ulide.exe がありません。`cargo build --release -p ulide-app` を先に実行してください"
        );
        return Outcome::Error;
    }
    let dir = root.join("target").join("package");
    let io = |what: &str, e: std::io::Error| {
        eprintln!("{what}: {e}");
        Outcome::Error
    };
    if dir.exists()
        && let Err(e) = std::fs::remove_dir_all(&dir)
    {
        return io("remove target/package", e);
    }
    if let Err(e) = std::fs::create_dir_all(&dir) {
        return io("create target/package", e);
    }
    if let Err(e) = std::fs::copy(&exe, dir.join("ulide.exe")) {
        return io("copy ulide.exe", e);
    }
    match licenses::generate(root) {
        Ok(text) => {
            if let Err(e) = std::fs::write(dir.join(licenses::OUT_NAME), text) {
                return io("write THIRD_PARTY_LICENSES.txt", e);
            }
        }
        Err((o, msg)) => {
            eprintln!("{msg}");
            return o;
        }
    }
    if let Err(e) = std::fs::write(dir.join("README.txt"), licenses::to_bom_crlf(README_SRC)) {
        return io("write README.txt", e);
    }
    let mut failures: Vec<String> = Vec::new();
    match std::fs::copy(root.join("LICENSE"), dir.join("LICENSE")) {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if check {
                eprintln!("[warn] {NO_LICENSE}");
            } else {
                failures.push(NO_LICENSE.to_string());
            }
        }
        Err(e) => return io("copy LICENSE", e),
    }

    // サイズ（NFR-003、NFR-006）
    let size = |n: &str| std::fs::metadata(dir.join(n)).map_or(0, |m| m.len());
    let files: Vec<&str> = ENTRIES
        .iter()
        .copied()
        .filter(|n| dir.join(n).is_file())
        .collect();
    let exe_bytes = size("ulide.exe");
    let install_bytes: u64 = files.iter().map(|n| size(n)).sum();
    failures.extend(check_sizes(exe_bytes, install_bytes));

    // zip の作成と内容の確認（Windows 標準の tar は bsdtar で zip を作れる。Git Bash の GNU tar は不可）
    let mut zip_path: Option<String> = None;
    if !check && failures.is_empty() {
        let version = version
            .map(str::to_string)
            .or_else(|| util::workspace_version(root));
        match version {
            None => {
                failures.push("版を決められません（--version か Cargo.toml の version）".into())
            }
            Some(v) => match make_zip(root, &dir, &v, &files) {
                Ok(p) => zip_path = Some(p),
                Err(m) => failures.push(m),
            },
        }
    }

    let pass = failures.is_empty();
    let list: Vec<String> = files.iter().map(|f| format!("\"{}\"", esc(f))).collect();
    let zip_json = zip_path
        .as_ref()
        .map_or("null".to_string(), |p| format!("\"{}\"", esc(p)));
    println!(
        "{{\"kind\":\"package\",\"exe_bytes\":{exe_bytes},\"install_bytes\":{install_bytes},\"files\":[{}],\"zip\":{zip_json},\"pass\":{pass}}}",
        list.join(",")
    );
    eprintln!(
        "package: ulide.exe {exe_bytes} バイト（上限 {EXE_LIMIT}）、合計 {install_bytes} バイト（上限 {TOTAL_LIMIT}）、zip {}",
        zip_path.as_deref().unwrap_or("なし")
    );
    for f in &failures {
        eprintln!("[FAIL] {f}");
    }
    if pass { Outcome::Ok } else { Outcome::Fail }
}

fn make_zip(root: &Path, dir: &Path, version: &str, files: &[&str]) -> Result<String, String> {
    let zip = root
        .join("target")
        .join(format!("ulide-{version}-x86_64-windows.zip"));
    let _ = std::fs::remove_file(&zip);
    let sysroot = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
    let tar = format!("{sysroot}\\System32\\tar.exe");
    let (z, d) = (
        zip.to_string_lossy().into_owned(),
        dir.to_string_lossy().into_owned(),
    );
    let mut args = vec!["-a", "-c", "-f", &z, "-C", &d];
    args.extend_from_slice(files);
    let o = util::capture(root, &tar, &args)?;
    if !o.ok() {
        return Err(format!("zip の作成に失敗しました: {}", o.stderr.trim()));
    }
    let l = util::capture(root, &tar, &["-t", "-f", &z])?;
    if !l.ok() || !listing_ok(&l.stdout, files) {
        let _ = std::fs::remove_file(&zip);
        return Err(format!(
            "zip の中身が期待と違います（ルート直下の {} だけのはず）: {}",
            files.join("・"),
            l.stdout.trim().replace('\n', ", ")
        ));
    }
    Ok(z)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn p_サイズは上限ちょうどで合格_1超過で失敗() {
        assert!(check_sizes(EXE_LIMIT, TOTAL_LIMIT).is_empty());
        assert_eq!(check_sizes(EXE_LIMIT + 1, 0).len(), 1);
        assert_eq!(check_sizes(0, TOTAL_LIMIT + 1).len(), 1);
        assert_eq!(check_sizes(EXE_LIMIT + 1, TOTAL_LIMIT + 1).len(), 2);
    }

    #[test]
    fn zipの一覧検査() {
        let e = ["ulide.exe", "LICENSE"];
        assert!(listing_ok("LICENSE\r\nulide.exe\r\n", &e));
        assert!(!listing_ok("ulide.exe\n", &e));
        assert!(!listing_ok("ulide.exe\nLICENSE\nextra\n", &e));
        assert!(!listing_ok(
            "pkg/ulide.exe\npkg/LICENSE\n",
            &["pkg/ulide.exe", "pkg/LICENSE"]
        ));
    }

    #[test]
    fn jsonエスケープ() {
        assert_eq!(esc("a\\b\"c"), "a\\\\b\\\"c");
    }
}
