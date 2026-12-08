//! 起動の種類（単位 #20、data-model §1）。引数だけで決まる純関数。

use std::ffi::OsString;
use std::path::PathBuf;

use ulide_platform::launch::TERMINAL_WINDOW_ARG;

/// 起動の種類。
#[derive(Debug, PartialEq, Eq)]
pub enum StartMode {
    Ide,
    /// ターミナル専用のウィンドウ。`cwd` が空ならホーム（シェルの起動側が決める）。
    TerminalWindow {
        cwd: PathBuf,
    },
}

/// 引数（先頭の exe 名は除く）から起動の種類を決める。2 つ目より後は見ない。
pub fn parse(mut args: impl Iterator<Item = OsString>) -> StartMode {
    match args.next() {
        Some(a) if a == TERMINAL_WINDOW_ARG => {
            let cwd = args
                .next()
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .unwrap_or_default();
            StartMode::TerminalWindow { cwd }
        }
        _ => StartMode::Ide,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(args: &[&str]) -> StartMode {
        parse(args.iter().map(OsString::from))
    }

    fn tw(cwd: &str) -> StartMode {
        StartMode::TerminalWindow {
            cwd: PathBuf::from(cwd),
        }
    }

    /// ST01：data-model §1 の全行。
    #[test]
    fn st01_table() {
        assert_eq!(p(&[]), StartMode::Ide);
        assert_eq!(p(&["a.txt"]), StartMode::Ide);
        assert_eq!(p(&["a", "--terminal-window", r"C:\x"]), StartMode::Ide);
        assert_eq!(
            p(&["--terminal-window", r"C:\work dir"]),
            tw(r"C:\work dir")
        );
        assert_eq!(p(&["--terminal-window"]), tw(""));
        assert_eq!(p(&["--terminal-window", r"rel\dir"]), tw(""));
        assert_eq!(p(&["--terminal-window", ""]), tw(""));
        // 2 つ目より後は見ない。
        assert_eq!(p(&["--terminal-window", r"C:\x", "y"]), tw(r"C:\x"));
        assert_eq!(
            p(&["--terminal-window", r"\\server\share"]),
            tw(r"\\server\share")
        );
    }

    /// ST03：フォルダ名が引数名や `/c` に見えても、フォルダとして扱う。
    #[test]
    fn st03_lookalike_folder_names() {
        assert_eq!(
            p(&["--terminal-window", r"C:\--terminal-window"]),
            tw(r"C:\--terminal-window")
        );
        assert_eq!(p(&["--terminal-window", r"C:\/c"]), tw(r"C:\/c"));
        // 引数名そのものや `/c` は絶対パスではないので空（フォルダを探しに行かない）。
        assert_eq!(p(&["--terminal-window", "--terminal-window"]), tw(""));
        assert_eq!(p(&["--terminal-window", "/c"]), tw(""));
        assert_eq!(p(&["/c", "--terminal-window"]), StartMode::Ide);
    }
}
