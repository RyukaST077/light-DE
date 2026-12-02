//! 製品コードに他のプログラムを起動する呼び出しが無いことの検査（FR-068、BRL-017）。
//!
//! ファイルを開いても、中身・拡張子・パスで何かを実行しない（`.bat`・`.exe` も本文として読むだけ）。
//! `ulide-app`・`ulide-ui`・`ulide-platform-win32` のソースを文字列として読み、禁止の語が無いことを確かめる。
//! 各ファイルは最初の `#[cfg(test)] mod …` の手前まで（テストの中の `icacls` などは対象外）。

use std::fs;
use std::path::{Path, PathBuf};

/// 製品コードに現れてはならない語。
const FORBIDDEN: [&str; 5] = [
    "ShellExecute",
    "CreateProcess",
    "WinExec",
    "std::process::Command",
    "process::Command",
];

/// 検査するファイル（`crates/` からの相対パス、中身）。新しいファイルを足したら、ここにも足す
/// （`list_covers_every_source_file` が漏れを見つける）。
macro_rules! sources {
    ($($p:literal),* $(,)?) => {
        &[$(($p, include_str!(concat!("../../", $p))),)*]
    };
}

const SOURCES: &[(&str, &str)] = sources![
    "app/src/controller.rs",
    "app/src/diag.rs",
    "app/src/external_flow.rs",
    "app/src/file_flow.rs",
    "app/src/find_flow.rs",
    "app/src/main.rs",
    "app/src/recovery_flow.rs",
    "app/src/tree_ops.rs",
    "app/src/watch_flow.rs",
    "app/src/workers.rs",
    "app/src/workspace_flow.rs",
    "ui/src/command.rs",
    "ui/src/editor_view.rs",
    "ui/src/editor_view/line_cache.rs",
    "ui/src/editor_view/syntax_runs.rs",
    "ui/src/keymap.rs",
    "ui/src/lib.rs",
    "ui/src/messages.rs",
    "ui/src/overlays.rs",
    "ui/src/overlays/conflict_bar.rs",
    "ui/src/overlays/find_bar.rs",
    "ui/src/overlays/quick_open.rs",
    "ui/src/overlays/text_input.rs",
    "ui/src/shell.rs",
    "ui/src/shell/menu.rs",
    "ui/src/shell/tabbar.rs",
    "ui/src/theme.rs",
    "ui/src/tree_view.rs",
    "platform-win32/src/clipboard.rs",
    "platform-win32/src/diag.rs",
    "platform-win32/src/dialogs.rs",
    "platform-win32/src/error.rs",
    "platform-win32/src/fs.rs",
    "platform-win32/src/fswatch.rs",
    "platform-win32/src/fs/atomic.rs",
    "platform-win32/src/fs/list.rs",
    "platform-win32/src/fs/lock.rs",
    "platform-win32/src/fs/ops.rs",
    "platform-win32/src/recycle.rs",
    "platform-win32/src/fs/win32_steps.rs",
    "platform-win32/src/ime.rs",
    "platform-win32/src/input.rs",
    "platform-win32/src/lib.rs",
    "platform-win32/src/menu.rs",
    "platform-win32/src/paths.rs",
    "platform-win32/src/perf.rs",
    "platform-win32/src/render.rs",
    "platform-win32/src/text.rs",
    "platform-win32/src/theme.rs",
    "platform-win32/src/window.rs",
];

/// テストだけのファイル（`#[cfg(test)] mod tests;` で読まれる）。製品コードではない。
const TEST_ONLY: &[&str] = &[
    "app/src/tree_ops/tests.rs",
    "app/src/workspace_flow/tests.rs",
    "platform-win32/src/pw_tests.rs",
    "ui/src/editor_view/tests.rs",
];

/// 製品コードの部分：最初の `#[cfg(test)]` + `mod` の手前まで。
fn product_part(src: &str) -> String {
    let s = src.replace("\r\n", "\n");
    match s.find("\n#[cfg(test)]\nmod ") {
        Some(i) => s[..i].to_string(),
        None => s,
    }
}

#[test]
fn product_code_never_starts_other_programs() {
    for (path, src) in SOURCES {
        let code = product_part(src);
        for word in FORBIDDEN {
            assert!(
                !code.contains(word),
                "{path} に「{word}」がある（ファイルを開いて何かを実行してはならない：FR-068）"
            );
        }
    }
}

#[test]
fn the_check_itself_finds_what_it_forbids() {
    let tests_only = "fn a() {}\n#[cfg(test)]\nmod tests {\n use std::process::Command;\n}\n";
    assert!(!product_part(tests_only).contains("process::Command"));
    let bad = "fn a() { std::process::Command::new(\"x\"); }\n#[cfg(test)]\nmod tests {}\n";
    assert!(product_part(bad).contains("process::Command"));
}

fn collect(dir: &Path, root: &Path, out: &mut Vec<String>) {
    let Ok(rd) = fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p: PathBuf = e.path();
        if p.is_dir() {
            collect(&p, root, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            let rel = p.strip_prefix(root).unwrap_or(&p);
            out.push(rel.to_string_lossy().replace('\\', "/"));
        }
    }
}

/// 3 つの crate の `src/` の `.rs` がすべて `SOURCES` か `TEST_ONLY` に入っている（新しいファイルの検査漏れを防ぐ）。
#[test]
fn list_covers_every_source_file() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut found = Vec::new();
    for krate in ["app", "ui", "platform-win32"] {
        collect(&root.join(krate).join("src"), &root, &mut found);
    }
    found.sort();
    for f in &found {
        let listed = SOURCES.iter().any(|(p, _)| p == f) || TEST_ONLY.contains(&f.as_str());
        assert!(listed, "{f} が no_exec.rs の一覧に無い");
    }
    for (p, _) in SOURCES {
        assert!(found.iter().any(|f| f == p), "{p} が存在しない");
    }
}
