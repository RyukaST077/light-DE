//! 共通：リポジトリのルート、外部コマンドの実行、ジョブサマリーへの追記。

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::Outcome;

/// リポジトリのルート（`xtask/` の親）
pub fn repo_root() -> PathBuf {
    let here = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    here.parent().map(Path::to_path_buf).unwrap_or(here)
}

/// コマンドの結果
pub struct Output {
    pub status: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

impl Output {
    pub fn ok(&self) -> bool {
        self.status == Some(0)
    }
}

/// コマンドを実行して標準出力・標準エラーを取る。起動できなければ Err（ツールが無い等）
pub fn capture(dir: &Path, prog: &str, args: &[&str]) -> Result<Output, String> {
    let o = Command::new(prog)
        .args(args)
        .current_dir(dir)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("cannot run {prog}: {e}"))?;
    Ok(Output {
        status: o.status.code(),
        stdout: String::from_utf8_lossy(&o.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&o.stderr).into_owned(),
    })
}

/// コマンドを実行し、出力はそのまま端末に流す。終了コード（起動できなければ Err）
pub fn status(dir: &Path, prog: &str, args: &[&str]) -> Result<i32, String> {
    let s = Command::new(prog)
        .args(args)
        .current_dir(dir)
        .stdin(Stdio::null())
        .status()
        .map_err(|e| format!("cannot run {prog}: {e}"))?;
    Ok(s.code().unwrap_or(-1))
}

/// `cargo <sub>` が使えるか（`cargo-deny`・`cargo-about` の有無）
pub fn has_cargo_sub(sub: &str) -> bool {
    Command::new("cargo")
        .args([sub, "--version"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// `GITHUB_STEP_SUMMARY` があればそのファイルへ追記する（無ければ何もしない）
pub fn step_summary(markdown: &str) {
    let Some(path) = std::env::var_os("GITHUB_STEP_SUMMARY") else {
        return;
    };
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = f.write_all(markdown.as_bytes());
    }
}

/// ワークスペースの版（ルートの `Cargo.toml` の `[workspace.package] version`）
pub fn workspace_version(root: &Path) -> Option<String> {
    let src = std::fs::read_to_string(root.join("Cargo.toml")).ok()?;
    let kv = ulide_core::settings::toml::parse(&src).ok()?;
    kv.into_iter().find_map(|(k, v)| match v {
        ulide_core::settings::toml::Value::Str(s) if k == "workspace.package.version" => Some(s),
        _ => None,
    })
}

/// `cargo xtask perf …`：`ulide-perf` を Release でビルドして同じ引数で呼ぶ（M-039 §4.7）
pub fn perf(root: &Path, args: &[String]) -> Outcome {
    match status(root, "cargo", &["build", "--release", "-p", "ulide-perf"]) {
        Ok(0) => {}
        Ok(_) => return Outcome::Fail,
        Err(e) => {
            eprintln!("{e}");
            return Outcome::Error;
        }
    }
    let exe = root.join("target").join("release").join("ulide-perf.exe");
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    match status(root, &exe.to_string_lossy(), &a) {
        Ok(0) => Outcome::Ok,
        Ok(1) => Outcome::Fail,
        Ok(_) => Outcome::Error,
        Err(e) => {
            eprintln!("{e}");
            Outcome::Error
        }
    }
}
