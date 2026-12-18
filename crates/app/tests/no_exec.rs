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
    "app/src/exit_flow.rs",
    "app/src/external_flow.rs",
    "app/src/file_flow.rs",
    "app/src/find_flow.rs",
    "app/src/git_flow.rs",
    "app/src/goto_flow.rs",
    "app/src/main.rs",
    "app/src/recovery_flow.rs",
    "app/src/settings_flow.rs",
    "app/src/startup.rs",
    "app/src/terminal_flow.rs",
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
    "ui/src/overlays/branch_picker.rs",
    "ui/src/overlays/conflict_bar.rs",
    "ui/src/overlays/find_bar.rs",
    "ui/src/overlays/goto_line.rs",
    "ui/src/overlays/quick_open.rs",
    "ui/src/overlays/stash_picker.rs",
    "ui/src/overlays/text_input.rs",
    "ui/src/shell.rs",
    "ui/src/shell/menu.rs",
    "ui/src/shell/tabbar.rs",
    "ui/src/shell/termbar.rs",
    "ui/src/source_control_view.rs",
    "ui/src/terminal_view.rs",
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
    "platform-win32/src/git.rs",
    "platform-win32/src/ime.rs",
    "platform-win32/src/input.rs",
    "platform-win32/src/job.rs",
    "platform-win32/src/launcher.rs",
    "platform-win32/src/lib.rs",
    "platform-win32/src/menu.rs",
    "platform-win32/src/paths.rs",
    "platform-win32/src/perf.rs",
    "platform-win32/src/pty.rs",
    "platform-win32/src/render.rs",
    "platform-win32/src/settings_dialog.rs",
    "platform-win32/src/text.rs",
    "platform-win32/src/theme.rs",
    "platform-win32/src/window.rs",
];

/// テストだけのファイル（`#[cfg(test)] mod tests;` で読まれる）。製品コードではない。
const TEST_ONLY: &[&str] = &[
    "app/src/controller/tests/git_tests.rs",
    "app/src/exit_flow/tests.rs",
    "app/src/terminal_flow/tests.rs",
    "app/src/tree_ops/tests.rs",
    "app/src/workspace_flow/tests.rs",
    "platform-win32/src/pw_tests.rs",
    "ui/src/editor_view/tests.rs",
    "ui/src/terminal_view/tests.rs",
];

/// 例外：内蔵ターミナルのシェルの起動（単位 #12、FR-052・IF-001 §3.1）。利用者が開いたときに設定のシェル
/// （既定 `cmd.exe`）を疑似コンソールで起動する 1 か所だけ。ファイルを開いたことでは起動しない（FR-068 のまま）。
/// （ファイル、語、製品コードの中で許す回数：`use` の 1 回と呼び出しの 1 回と SAFETY の注記の 1 回）
///
/// 例外 2：新しいターミナルウィンドウ（単位 #20、BRL-017 の改訂：PO 承認 2026-12-08）。利用者が「新しい
/// ターミナルウィンドウ」を操作したときに、動いている製品自身（`GetModuleFileNameW` の絶対パス）だけを
/// `--terminal-window` つきで起動する。実行ファイルを引数で受け取る口は作らない。
/// （launcher.rs：`use` の 1 回と呼び出しの 1 回と SAFETY の注記の 1 回）
///
/// 例外 3：Git 状態表示（単位 #21、ASM-031・BRL-017・contracts/git-platform.md §2）。
/// ワークスペースを開いたときに `PATH` の絶対パス要素だけから見つけた `git.exe` を、読み取り専用の
/// 固定サブコマンド（`GitOp`）と安全フラグつきで非表示起動する。任意コマンド実行の口は作らない。
/// （git.rs：`use` の 1 回と呼び出しの 1 回と SAFETY の注記の 1 回）
const ALLOWED: &[(&str, &str, usize)] = &[
    ("platform-win32/src/pty.rs", "CreateProcess", 3),
    ("platform-win32/src/launcher.rs", "CreateProcess", 3),
    ("platform-win32/src/git.rs", "CreateProcess", 3),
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
            let allowed = ALLOWED
                .iter()
                .find(|(p, w, _)| p == path && *w == word)
                .map_or(0, |(_, _, n)| *n);
            let found = code.matches(word).count();
            if allowed > 0 {
                assert_eq!(
                    found, allowed,
                    "{path} の「{word}」の数が変わった（シェルの起動以外で使っていないか確かめて ALLOWED を直す）"
                );
                continue;
            }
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
