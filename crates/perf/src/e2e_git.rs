//! `ulide-perf e2e --only git`：E359〜E410（単位 #21 E359〜E374・単位 #22 E375〜E386・単位 #23 E387〜E398・単位 #24 E399〜E410、contracts/perf-cli.md §2）。
//!
//! 実 Release の IDE を `ULIDE_PERF_WORKSPACE` で開き、probe の `git`（`GitInfo`）・`notice`・`tree`・画面の色で判定する。
//! 準備のリポジトリは本物の `git` CLI で一時フォルダに作り（`std::env::temp_dir()` の下：`target\` は本リポジトリの中なので
//! 「非 Git フォルダ」の試験に使えない）、実行の終わりに消す。`git` はシステム・ユーザーの設定を読まず（`GIT_CONFIG_NOSYSTEM`・
//! 空の `GIT_CONFIG_GLOBAL`）、利用者名・既定ブランチ・署名・改行変換を明示し、ネットワークには出ない（リモートはローカルの bare）。
//! 子の IDE にも同じ `GIT_CONFIG_*` を渡す（INC-20261203-001：子プロセスへ渡す環境は呼び出し側で明示する）。
//! パス・ファイルの内容は detail に書かない（原則 V：番号・状態・件数・時間だけ）。`git` が PATH に無ければ SKIP（合格扱い）。

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

use windows::Win32::UI::Input::KeyboardAndMouse::*;

use crate::capture::{DARK, LIGHT, TOL, Theme};
use crate::dialog;
use crate::e2e::Step;
use crate::e2e_ctx::{Ed, R, WAIT_MS};
use crate::e2e_ops::{focus_tree, launch_ws_env, select_row, tree_of};
use crate::e2e_term::THEME_ENV;
use crate::e2e_tree::WORKSPACE_ENV;
use crate::fixtures::{DataArea, Fixtures};
use crate::input::{self, Mods};
use crate::layout::Panels;
use crate::probe::{Full, GitInfo, ProbeWindow, fnv1a};
use crate::proc::{self, Ide};
use crate::settings_guard::{APP_DIR, SettingsFile};

/// この群のステップ（52 個：単位 #21 E359〜E374 ＋ 単位 #22 E375〜E386 ＋ 単位 #23 E387〜E398 ＋ 単位 #24 E399〜E410）
#[allow(dead_code)] // 単体テストが番号を確かめる
pub const STEP_IDS: [&str; 52] = [
    "E359", "E360", "E361", "E362", "E363", "E364", "E365", "E366", "E367", "E368", "E369", "E370",
    "E371", "E372", "E373", "E374", "E375", "E376", "E377", "E378", "E379", "E380", "E381", "E382",
    "E383", "E384", "E385", "E386", "E387", "E388", "E389", "E390", "E391", "E392", "E393", "E394",
    "E395", "E396", "E397", "E398", "E399", "E400", "E401", "E402", "E403", "E404", "E405", "E406",
    "E407", "E408", "E409", "E410",
];

/// 自動更新の上限（spec SC：保存・外部操作から 2 秒）
const UPD_MS: u64 = 2_000;
/// 起きないことを見張る時間
const QUIET_MS: u64 = 1_000;
/// IDE 終了の後に子プロセスが残らないことを確かめるまでの時間（SC-006）
const ORPHAN_MS: u64 = 4_000;
/// 通知（I-40x）が出るまでの上限
const NOTICE_MS: u64 = 3_000;
/// 通知（5 秒）が自動で消えるのを待つ上限
const NOTICE_CLEAR_MS: u64 = 6_500;
/// 色の比較の許容（文字のにじみ）
const INK_TOL: u32 = 24;
/// 装飾の判定：その色に近い画素がこれ以上あれば「その色の文字／バッジがある」
const INK_MIN: usize = 4;
/// エディタ行背景色の判定：1 行まるごと塗られるため最低画素数を高めに取る
const BG_MIN: usize = 50;
/// 一時フォルダの名前の前置き（前回の異常終了の残りを消す目印）
const TMP_PREFIX: &str = "ulide-git-e2e-";

// ---------------------------------------------------------------------------------------------
// 準備：一時フォルダと git CLI

struct GEnv {
    root: PathBuf,
    /// 空の `GIT_CONFIG_GLOBAL`
    cfg: PathBuf,
}

impl GEnv {
    fn new() -> Result<GEnv, String> {
        stale_cleanup();
        let root = std::env::temp_dir().join(format!(
            "{TMP_PREFIX}{}-{}",
            std::process::id(),
            proc::qpc() % 1_000_000
        ));
        fs::create_dir_all(&root).map_err(|e| format!("create {}: {e}", root.display()))?;
        let cfg = root.join("empty.gitconfig");
        fs::write(&cfg, b"").map_err(|e| format!("write gitconfig: {e}"))?;
        Ok(GEnv { root, cfg })
    }

    fn dir(&self, name: &str) -> PathBuf {
        self.root.join(name)
    }

    /// 子の IDE に渡す環境変数（git の設定を試験用に固定する）
    fn ide_env(&self) -> Vec<(String, String)> {
        vec![
            ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
            (
                "GIT_CONFIG_GLOBAL".into(),
                self.cfg.to_string_lossy().into_owned(),
            ),
        ]
    }

    /// `git <args>` を `dir` で実行する。（終了コード, 標準出力）。起動できなければ Err
    fn git_raw(&self, dir: &Path, args: &[&str]) -> Result<(i32, String), String> {
        let out = Command::new("git")
            .args([
                "-c",
                "user.name=ulide-e2e",
                "-c",
                "user.email=e2e@example.invalid",
                "-c",
                "init.defaultBranch=main",
                "-c",
                "commit.gpgsign=false",
                "-c",
                "core.autocrlf=false",
                "-c",
                "protocol.file.allow=always",
            ])
            .args(args)
            .current_dir(dir)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", &self.cfg)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .stdin(Stdio::null())
            .stderr(Stdio::piped())
            .stdout(Stdio::piped())
            .output()
            .map_err(|e| format!("git {}: {e}", args.first().unwrap_or(&"")))?;
        Ok((
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stdout).trim().to_string(),
        ))
    }

    fn git(&self, dir: &Path, args: &[&str]) -> Result<String, String> {
        let (code, out) = self.git_raw(dir, args)?;
        if code == 0 {
            Ok(out)
        } else {
            Err(format!(
                "git {} failed (exit {code})",
                args.first().unwrap_or(&"")
            ))
        }
    }

    /// 標準のリポジトリ（コミット済み・クリーン）：`a.txt`（10 行）・`b.txt`（8 行）・`hunks.txt`（30 行）・`.gitignore`・
    /// `src\lib.rs`・`src\sub\deep.txt`・`docs\readme.md`
    fn std_repo(&self, name: &str) -> Result<PathBuf, String> {
        let d = self.dir(name);
        fs::create_dir_all(&d).map_err(|e| format!("create repo: {e}"))?;
        self.git(&d, &["init", "-q", "-b", "main"])?;
        self.git(&d, &["config", "core.autocrlf", "false"])?;
        put(&d, ".gitignore", "*.log\nbuild/\n")?;
        put(&d, "a.txt", &lines("a", 10))?;
        put(&d, "b.txt", &lines("b", 8))?;
        put(&d, "hunks.txt", &lines("h", 30))?;
        put(&d, "src/lib.rs", "pub fn lib() {}\n")?;
        put(&d, "src/sub/deep.txt", &lines("d", 5))?;
        put(&d, "docs/readme.md", "# readme\n")?;
        self.git(&d, &["add", "-A"])?;
        self.git(&d, &["commit", "-q", "-m", "init"])?;
        Ok(d)
    }

    /// リポジトリのローカル設定に試験用コミット者・署名無効を設定する（IDE からの commit / stash push 用）。
    fn set_identity(&self, dir: &Path) -> Result<(), String> {
        self.git(dir, &["config", "user.name", "ulide-e2e"])?;
        self.git(dir, &["config", "user.email", "e2e@example.invalid"])?;
        self.git(dir, &["config", "commit.gpgsign", "false"])?;
        Ok(())
    }

    /// ローカル bare リモート・追跡設定済みワークスペース・別クローン（`other`）を作成する。
    fn bare_pair(&self, prefix: &str) -> Result<(PathBuf, PathBuf, PathBuf), String> {
        let work = self.std_repo(prefix)?;
        let remote = self.dir(&format!("{prefix}-remote.git"));
        fs::create_dir_all(&remote).map_err(|x| format!("create remote: {x}"))?;
        self.git(&remote, &["init", "-q", "--bare", "-b", "main"])?;
        let rs = remote.to_string_lossy().into_owned();
        self.git(&work, &["remote", "add", "origin", &rs])?;
        self.git(&work, &["push", "-q", "-u", "origin", "main"])?;
        let other = self.dir(&format!("{prefix}-other"));
        let os = other.to_string_lossy().into_owned();
        self.git(&self.root, &["clone", "-q", &rs, &os])?;
        self.git(&other, &["config", "core.autocrlf", "false"])?;
        Ok((work, remote, other))
    }
}

impl Drop for GEnv {
    fn drop(&mut self) {
        for i in 0..5 {
            if !self.root.exists() || fs::remove_dir_all(&self.root).is_ok() {
                return;
            }
            if i < 4 {
                sleep(Duration::from_millis(200));
            }
        }
    }
}

/// 前回の異常終了で残った一時フォルダ（1 時間より古いもの）を消す
fn stale_cleanup() {
    let Ok(rd) = fs::read_dir(std::env::temp_dir()) else {
        return;
    };
    for e in rd.flatten() {
        if !e.file_name().to_string_lossy().starts_with(TMP_PREFIX) {
            continue;
        }
        let old = e
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|d| d > Duration::from_secs(3600));
        if old {
            let _ = fs::remove_dir_all(e.path());
        }
    }
}

fn put(root: &Path, rel: &str, text: &str) -> Result<(), String> {
    let p = root.join(rel);
    if let Some(d) = p.parent() {
        fs::create_dir_all(d).map_err(|e| format!("create dir: {e}"))?;
    }
    fs::write(&p, text.as_bytes()).map_err(|e| format!("write {rel}: {e}"))
}

/// `"<prefix> 01\n"`〜`"<prefix> <n>\n"`
fn lines(prefix: &str, n: usize) -> String {
    (1..=n).map(|i| format!("{prefix} {i:02}\n")).collect()
}

/// `hunks.txt`（30 行）に、変更（3 行目）・追加（元の 12 行目の後）・削除（元の 25 行目）を 1 つずつ入れる
/// → ハンクは 3 つ。ジャンプ先の行（1 始まり）は 3・13・25
fn edit_hunks(root: &Path) -> Result<(), String> {
    let mut v: Vec<String> = (1..=30).map(|i| format!("h {i:02}")).collect();
    v[2] = "h 03 changed".into();
    v.remove(24);
    v.insert(12, "h inserted".into());
    let mut s = v.join("\n");
    s.push('\n');
    put(root, "hunks.txt", &s)
}

// ---------------------------------------------------------------------------------------------
// 共通の道具

struct G<'a> {
    exe: &'a Path,
    shots: Option<&'a Path>,
    env: &'a GEnv,
}

impl G<'_> {
    /// ワークスペース `ws` を開いて IDE（ライト）を起動する。`extra` は追加の環境変数
    fn launch<'s>(&'s self, ws: &Path, extra: &[(&str, &str)]) -> Result<Ed<'s>, String> {
        let base = self.env.ide_env();
        let mut env: Vec<(&str, &str)> =
            base.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        env.extend_from_slice(extra);
        launch_ws_env(self.exe, self.shots, ws, None, &env)
    }

    /// ワークスペース `ws` を開いて IDE（ダーク：`THEME_ENV=dark`）を起動する。
    /// `launch_ws_env` は先頭に `(THEME_ENV, "light")` を積むため、`env_block_multi` の重複を避けて直接起動する。
    fn launch_dark<'s>(&'s self, ws: &Path, extra: &[(&str, &str)]) -> Result<Ed<'s>, String> {
        let ws_s = ws.to_string_lossy().into_owned();
        let base = self.env.ide_env();
        let mut env: Vec<(&str, &str)> = vec![(THEME_ENV, "dark"), (WORKSPACE_ENV, &ws_s)];
        env.extend(base.iter().map(|(k, v)| (k.as_str(), v.as_str())));
        env.extend_from_slice(extra);
        let mut ed = Ed::launch_bare(self.exe, self.shots, &env)?;
        ed.theme = &DARK;
        ed.wait("the workspace root is listed", WAIT_MS, |f| {
            f.tree
                .as_ref()
                .is_some_and(|t| t.rows.iter().any(|r| r.depth == 0 && r.state == "loaded"))
        })?;
        ed.dock()?;
        focus_tree(&ed)?;
        Ok(ed)
    }
}

fn gi(f: &Full) -> Result<&GitInfo, String> {
    f.git
        .as_ref()
        .ok_or_else(|| "the probe has no `git` object".to_string())
}

fn gb(ed: &Ed) -> Result<GitInfo, String> {
    Ok(gi(&ed.full()?)?.clone())
}

/// `git` が `pred` を満たすまで最大 `ms` 待つ。（成り立った時の probe、待った時間 ms）
fn wait_git(
    ed: &Ed,
    what: &str,
    ms: u64,
    pred: impl Fn(&GitInfo) -> bool,
) -> Result<(Full, f64), String> {
    let t0 = Instant::now();
    let (ok, last) =
        dialog::wait_probe(&ed.win, &ed.ide, ms, |f| f.git.as_ref().is_some_and(&pred));
    let el = t0.elapsed().as_secs_f64() * 1000.0;
    match (ok, last) {
        (true, Some(f)) => Ok((f, el)),
        (_, last) => Err(format!(
            "{what}: not reached within {ms} ms ({})",
            last.and_then(|f| f.git.map(|g| g.brief()))
                .unwrap_or_else(|| "probe/git missing".into())
        )),
    }
}

/// `ms` の間 `bad` が一度も成り立たないこと
fn quiet_git(ed: &Ed, what: &str, ms: u64, bad: impl Fn(&GitInfo) -> bool) -> Result<(), String> {
    let (hit, last) =
        dialog::wait_probe(&ed.win, &ed.ide, ms, |f| f.git.as_ref().is_some_and(&bad));
    if hit {
        Err(format!(
            "{what}: it happened ({})",
            last.and_then(|f| f.git.map(|g| g.brief()))
                .unwrap_or_default()
        ))
    } else {
        Ok(())
    }
}

/// Alt+`vk` を他のアプリがグローバルホットキーとして登録していないか（登録済みだと OS がキーを横取りして IDE に届かない）。
/// 登録を試みて、すぐ解除する（`e2e_watch::alt_r_is_free` と同じ方式）
fn alt_key_is_free(vk: VIRTUAL_KEY) -> bool {
    // SAFETY: ウィンドウなし（None）のホットキーを 1 つ登録して直ちに解除するだけ
    unsafe {
        let ok = RegisterHotKey(None, 0x2E2F, MOD_ALT | MOD_NOREPEAT, u32::from(vk.0)).is_ok();
        if ok {
            let _ = UnregisterHotKey(None, 0x2E2F);
        }
        ok
    }
}

fn alt_g_is_free() -> bool {
    alt_key_is_free(VK_G)
}

/// Alt+G（他アプリが横取りしている環境では Alt → G）→ `key`（メニュー［Git(G)］の項目）
fn git_menu(ed: &Ed, key: VIRTUAL_KEY) -> Result<(), String> {
    ed.fg()?;
    let via = if alt_g_is_free() {
        input::chord(Mods::ALT, VK_G);
        "Alt+G"
    } else {
        input::tap(VK_MENU);
        sleep(Duration::from_millis(80));
        input::tap(VK_G);
        "Alt, G (Alt+G is held by another app)"
    };
    if !ed.wait_popup(true, 2000) {
        if let Ok((shot, _)) = ed.capture() {
            ed.save_shot("git-menu-fail", &shot);
        }
        let w: Vec<String> = ed
            .ide
            .windows()
            .iter()
            .map(|w| format!("{}:{}", w.class, w.visible))
            .collect();
        return Err(format!("the Git menu did not open ({via}); windows {w:?}"));
    }
    input::tap(key);
    Ok(())
}

fn wait_notice(ed: &Ed, id: &str) -> Result<(), String> {
    ed.wait(&format!("notice {id}"), NOTICE_MS, |f| {
        f.notice.as_deref() == Some(id)
    })
    .map(|_| ())
}

fn wait_notice_clear(ed: &Ed) -> Result<(), String> {
    ed.wait("notice cleared", NOTICE_CLEAR_MS, |f| f.notice.is_none())
        .map(|_| ())
}

/// 画面に何のダイアログも出ていない（probe の `dialog` と TaskDialog）
fn no_dialog(ed: &Ed) -> Result<(), String> {
    let f = ed.full()?;
    if f.dialog.is_some() || dialog::task_dialog(&ed.ide).is_some() {
        return Err(format!("a dialog is open: {}", f.brief()));
    }
    Ok(())
}

/// Ctrl+O → ファイルを選んで開き、そのタブが前面になるまで待つ
fn open_file(ed: &Ed, path: &Path) -> Result<Full, String> {
    ed.fg()?;
    input::chord(Mods::CTRL, VK_O);
    dialog::pick(&ed.ide, path)?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    ed.wait(&format!("{name} opened"), WAIT_MS, |f| {
        f.is_active(&name) && !f.busy() && f.dialog.is_none()
    })
}

/// カーソル位置（行）が `line`（1 始まり）になるまで待つ
fn wait_line(ed: &Ed, line: u64) -> Result<Full, String> {
    ed.wait(&format!("cursor on line {line}"), UPD_MS, |f| {
        f.p.line == line
    })
}

/// エディタ本文の 1 行目をクリックしてフォーカスを移す（ファイルを開いた直後はツリーにフォーカスが残る）
fn focus_editor(ed: &Ed) -> Result<(), String> {
    ed.fg()?;
    ed.click_text(0, 4.0, input::Button::Left)?;
    sleep(Duration::from_millis(150));
    Ok(())
}

fn ctrl_home(ed: &Ed) -> Result<(), String> {
    focus_editor(ed)?;
    input::chord(Mods::CTRL, VK_HOME);
    wait_line(ed, 1)?;
    Ok(())
}

fn alt_f5(ed: &Ed, back: bool) -> Result<(), String> {
    ed.fg()?;
    input::chord(
        Mods {
            ctrl: false,
            shift: back,
            alt: true,
        },
        VK_F5,
    );
    Ok(())
}

fn ctrl_shift_d(ed: &Ed) -> Result<(), String> {
    ed.fg()?;
    input::chord(Mods::CTRL_SHIFT, VK_D);
    Ok(())
}

fn ctrl_shift_g(ed: &Ed) -> Result<(), String> {
    ed.fg()?;
    input::chord(Mods::CTRL_SHIFT, VK_G);
    Ok(())
}

fn ctrl_shift_e(ed: &Ed) -> Result<(), String> {
    ed.fg()?;
    input::chord(Mods::CTRL_SHIFT, VK_E);
    Ok(())
}

const CTRL_ALT: Mods = Mods {
    ctrl: true,
    shift: false,
    alt: true,
};

fn ctrl_shift_b(ed: &Ed) -> Result<(), String> {
    ed.fg()?;
    input::chord(Mods::CTRL_SHIFT, VK_B);
    Ok(())
}

fn ctrl_alt_h(ed: &Ed) -> Result<(), String> {
    ed.fg()?;
    input::chord(CTRL_ALT, VK_H);
    Ok(())
}

fn ctrl_alt_b(ed: &Ed) -> Result<(), String> {
    ed.fg()?;
    input::chord(CTRL_ALT, VK_B);
    Ok(())
}

fn shift_enter(ed: &Ed) -> Result<(), String> {
    ed.fg()?;
    input::chord(Mods::SHIFT, VK_RETURN);
    Ok(())
}

fn alt_f7(ed: &Ed, back: bool) -> Result<(), String> {
    ed.fg()?;
    input::chord(
        Mods {
            ctrl: false,
            shift: back,
            alt: true,
        },
        VK_F7,
    );
    Ok(())
}

/// C-011（変更破棄の確認）を待ち、［変更を破棄(D)］で承認して閉じるまで待つ。
/// 他のアプリが Alt+D を横取りしている環境では既定のキャンセルから Tab → Enter へフォールバックする
fn confirm_c011(ed: &Ed) -> Result<(), String> {
    ed.wait("dialog C-011", WAIT_MS, |f| f.dialog_is("C-011"))?;
    sleep(Duration::from_millis(150));
    if alt_key_is_free(VK_D) {
        dialog::Answer::Alt(VK_D).send(&ed.ide);
    } else {
        if let Some(td) = dialog::task_dialog(&ed.ide) {
            input::ensure_foreground(td);
        }
        input::tap(VK_TAB);
        sleep(Duration::from_millis(100));
        dialog::Answer::Enter.send(&ed.ide);
    }
    ed.wait("dialog C-011 closed", WAIT_MS, |f| f.dialog.is_none())
        .map(|_| ())
}

/// C-012（Stash 削除確認）を待ち、［削除する(D)］で承認して閉じるまで待つ。
fn confirm_c012(ed: &Ed) -> Result<(), String> {
    ed.wait("dialog C-012", WAIT_MS, |f| f.dialog_is("C-012"))?;
    sleep(Duration::from_millis(150));
    if alt_key_is_free(VK_D) {
        dialog::Answer::Alt(VK_D).send(&ed.ide);
    } else {
        if let Some(td) = dialog::task_dialog(&ed.ide) {
            input::ensure_foreground(td);
        }
        input::tap(VK_TAB);
        sleep(Duration::from_millis(100));
        dialog::Answer::Enter.send(&ed.ide);
    }
    ed.wait("dialog C-012 closed", WAIT_MS, |f| f.dialog.is_none())
        .map(|_| ())
}

/// エディタ本文領域内（スクロールバー・ガターを除く）で `color` に近い画素の数
fn editor_bg_pixels(ed: &Ed, color: u32) -> Result<usize, String> {
    let f = ed.full()?;
    let g = ed.geo(&f)?;
    let (shot, _) = ed.capture()?;
    let x0 = g.px(g.p.text_left);
    let y0 = g.px(g.p.text_top);
    let x1 = g.px(g.text_right());
    let y1 = g.px(g.b - 10.0);
    Ok(shot.count_near(x0, y0, x1, y1, color, TOL))
}

/// エディタ本文領域に `color` の行背景が描画される（`BG_MIN` 画素以上）まで最大 `ms` 待つ
fn wait_editor_bg(ed: &Ed, label: &str, color: u32, ms: u64) -> Result<usize, String> {
    let end = Instant::now() + Duration::from_millis(ms);
    loop {
        let c = editor_bg_pixels(ed, color)?;
        if c >= BG_MIN {
            return Ok(c);
        }
        if Instant::now() >= end {
            return Err(format!(
                "editor bg {label}: only {c} pixels near #{color:06X} (want >= {BG_MIN})"
            ));
        }
        sleep(Duration::from_millis(100));
    }
}

/// ツリーの `name` の行（表示中）の、`color` に近い画素の数と、文字色 `th.fg` に近い画素の数
fn row_ink(ed: &Ed, name: &str, th: &Theme, color: u32) -> Result<(usize, usize), String> {
    let f = ed.full()?;
    let t = tree_of(&f)?;
    let r = t
        .row(name)
        .ok_or_else(|| format!("tree row {name} is not shown ({:?})", t.names()))?;
    let (shot, sc) = ed.capture()?;
    let sc = f64::from(sc);
    let x0 = (t.rect[0] * sc).round() as i32;
    let x1 = ((t.rect[0] + t.rect[2]) * sc).round() as i32;
    let y0 = (r.y * sc).round() as i32;
    let y1 = ((r.y + t.row_h) * sc).round() as i32;
    Ok((
        shot.count_near(x0, y0, x1, y1, color, INK_TOL),
        shot.count_near(x0, y0, x1, y1, th.fg, INK_TOL),
    ))
}

/// 行 `name` が `color` で装飾されている（`color` の画素が `INK_MIN` 以上）まで最大 `ms` 待つ。（画素数）
fn wait_ink(ed: &Ed, name: &str, th: &Theme, color: u32, ms: u64) -> Result<usize, String> {
    let end = Instant::now() + Duration::from_millis(ms);
    loop {
        let (c, _) = row_ink(ed, name, th, color)?;
        if c >= INK_MIN {
            return Ok(c);
        }
        if Instant::now() >= end {
            return Err(format!(
                "row {name}: only {c} pixels near #{color:06X} (want >= {INK_MIN})"
            ));
        }
        sleep(Duration::from_millis(100));
    }
}

/// 行 `name` に `color`（装飾の色）が出ていない（`INK_MIN` 未満）まで最大 `ms` 待つ。（画素数）
fn wait_no_ink(ed: &Ed, name: &str, th: &Theme, color: u32, ms: u64) -> Result<usize, String> {
    let end = Instant::now() + Duration::from_millis(ms);
    loop {
        let (c, _) = row_ink(ed, name, th, color)?;
        if c < INK_MIN {
            return Ok(c);
        }
        if Instant::now() >= end {
            return Err(format!(
                "row {name}: {c} pixels near #{color:06X} remain (want < {INK_MIN})"
            ));
        }
        sleep(Duration::from_millis(100));
    }
}

/// 無視の行：文字色（`th.fg`）の画素が無く、無視の灰色の画素がある
fn ignored_row(ed: &Ed, name: &str, th: &Theme) -> Result<(), String> {
    let (gray, fg) = row_ink(ed, name, th, th_ignored(th))?;
    if gray >= INK_MIN && fg == 0 {
        Ok(())
    } else {
        Err(format!(
            "row {name} is not drawn as ignored (gray {gray}, normal ink {fg})"
        ))
    }
}

fn th_ignored(th: &Theme) -> u32 {
    if std::ptr::eq(th, &DARK) {
        0x85_8585
    } else {
        0x8A_8A8A
    }
}

const fn modified(th: &Theme) -> u32 {
    if th.bg == DARK.bg {
        0xE2_C08D
    } else {
        0x89_5503
    }
}
const fn added(th: &Theme) -> u32 {
    if th.bg == DARK.bg {
        0x73_C991
    } else {
        0x1E_7E34
    }
}
const fn conflict(th: &Theme) -> u32 {
    if th.bg == DARK.bg {
        0xF1_4C4C
    } else {
        0xC4_2B1C
    }
}
const fn diff_add_bg(th: &Theme) -> u32 {
    if th.bg == DARK.bg {
        0x1E_3A2A
    } else {
        0xE6_FFEC
    }
}
const fn diff_del_bg(th: &Theme) -> u32 {
    if th.bg == DARK.bg {
        0x3F_1F22
    } else {
        0xFF_EBE9
    }
}
const fn diff_hunk_bg(th: &Theme) -> u32 {
    if th.bg == DARK.bg {
        0x1C_3144
    } else {
        0xDD_F4FF
    }
}
const fn conflict_current_bg(th: &Theme) -> u32 {
    if th.bg == DARK.bg {
        0x1F_3B2D
    } else {
        0xDF_F6DD
    }
}
const fn conflict_incoming_bg(th: &Theme) -> u32 {
    if th.bg == DARK.bg {
        0x1D_324A
    } else {
        0xDE_ECF9
    }
}
const fn conflict_base_bg(th: &Theme) -> u32 {
    if th.bg == DARK.bg {
        0x2D_2D30
    } else {
        0xF3_F2F1
    }
}
const fn conflict_marker_bg(th: &Theme) -> u32 {
    if th.bg == DARK.bg {
        0x43_3519
    } else {
        0xFF_F4CE
    }
}

fn mk(id: &'static str, r: R) -> Step {
    Step {
        id,
        pass: r.is_ok(),
        detail: match r {
            Ok(d) | Err(d) => d,
        },
    }
}

fn ensure(cond: bool, msg: impl FnOnce() -> String) -> Result<(), String> {
    if cond { Ok(()) } else { Err(msg()) }
}

// ---------------------------------------------------------------------------------------------
// T025：E359・E360・E361・E368・E371・E372

/// E359：起動時（ワークスペースなし）は Git を一切呼ばない
fn e359(g: &G) -> R {
    let base = g.env.ide_env();
    let mut env: Vec<(&str, &str)> = vec![(THEME_ENV, "light")];
    env.extend(base.iter().map(|(k, v)| (k.as_str(), v.as_str())));
    let mut ed = Ed::launch_bare(g.exe, g.shots, &env)?;
    ed.theme = &LIGHT;
    sleep(Duration::from_millis(1_500));
    let b = gb(&ed)?;
    let d = b.brief();
    ensure(
        b.runner_calls == 0 && !b.active && b.status_text.is_empty() && b.refreshes == 0,
        || d.clone(),
    )?;
    ed.finish();
    Ok(format!("no workspace: {d}"))
}

/// E360：非 Git フォルダ（エラーなし・手動更新で I-404）
fn e360(g: &G) -> R {
    let d = g.env.dir("plain");
    put(&d, "x.txt", &lines("x", 5))?;
    let ed = g.launch(&d, &[])?;
    sleep(Duration::from_millis(1_200));
    no_dialog(&ed)?;
    let b = gb(&ed)?;
    ensure(!b.active && b.status_text.is_empty(), || b.brief())?;
    git_menu(&ed, VK_R)?;
    wait_notice(&ed, "I-404")?;
    no_dialog(&ed)?;
    let after = gb(&ed)?;
    ensure(!after.active && after.status_text.is_empty(), || {
        after.brief()
    })?;
    ed.finish();
    Ok(format!(
        "no dialog, inactive, empty text; Alt+G R shows I-404 (runner_calls {} -> {})",
        b.runner_calls, after.runner_calls
    ))
}

/// E361：通常のリポジトリを開く（2 秒以内に main・クリーン）
fn e361(g: &G) -> R {
    let d = g.env.std_repo("e361")?;
    let ed = g.launch(&d, &[])?;
    let (f, ms) = wait_git(&ed, "the repository is recognized", UPD_MS, |b| {
        b.active && b.branch == "main" && b.dirty_count == 0 && b.status_text == "main"
    })?;
    let b = gi(&f)?;
    ensure(
        !b.detached && !b.initial && b.operation == "none" && b.ahead == 0 && b.behind == 0,
        || b.brief(),
    )?;
    let d = format!(
        "recognized {ms:.0} ms after the tree root is listed (limit {UPD_MS}); {}",
        b.brief()
    );
    ed.finish();
    Ok(d)
}

/// E368：ローカルの bare リモートとの ahead/behind、Detached HEAD
fn e368(g: &G) -> R {
    let e = g.env;
    let work = e.std_repo("e368")?;
    let remote = e.dir("e368-remote.git");
    fs::create_dir_all(&remote).map_err(|x| format!("create remote: {x}"))?;
    e.git(&remote, &["init", "-q", "--bare", "-b", "main"])?;
    let rs = remote.to_string_lossy().into_owned();
    e.git(&work, &["remote", "add", "origin", &rs])?;
    e.git(&work, &["push", "-q", "-u", "origin", "main"])?;
    // behind 1：別の複製から 1 コミットを送る
    let other = e.dir("e368-other");
    let os = other.to_string_lossy().into_owned();
    e.git(&e.root, &["clone", "-q", &rs, &os])?;
    put(&other, "o.txt", "other\n")?;
    e.git(&other, &["add", "o.txt"])?;
    e.git(&other, &["commit", "-q", "-m", "other"])?;
    e.git(&other, &["push", "-q", "origin", "main"])?;
    // ahead 2：こちらに 2 コミット。追跡ブランチは fetch で更新する
    for n in 1..=2 {
        put(&work, "a.txt", &format!("{}local {n}\n", lines("a", 10)))?;
        e.git(&work, &["commit", "-q", "-a", "-m", &format!("local {n}")])?;
    }
    e.git(&work, &["fetch", "-q", "origin"])?;
    let ed = g.launch(&work, &[])?;
    let (f, ms1) = wait_git(&ed, "ahead 2 behind 1", UPD_MS, |b| {
        b.active && b.ahead == 2 && b.behind == 1 && b.status_text == "main \u{2191}2 \u{2193}1"
    })?;
    let t1 = gi(&f)?.brief();
    // コミットを直接チェックアウト：detached
    let head1 = e.git(&work, &["rev-parse", "--short", "HEAD~1"])?;
    e.git(&work, &["checkout", "-q", "--detach", "HEAD~1"])?;
    let (f, ms2) = wait_git(&ed, "detached HEAD", UPD_MS, |b| b.detached)?;
    let b = gi(&f)?;
    let oid_ok = b.branch.len() >= 7
        && b.branch.chars().all(|c| c.is_ascii_hexdigit())
        && head1.starts_with(&b.branch);
    ensure(
        oid_ok && b.status_text.starts_with(&b.branch) && b.status_text.contains("(detached)"),
        || format!("detached state is wrong: {}", b.brief()),
    )?;
    let d = format!(
        "ahead/behind shown {ms1:.0} ms ({t1}); detached with a {}-char OID {ms2:.0} ms (text has `(detached)`)",
        b.branch.len()
    );
    ed.finish();
    Ok(d)
}

/// E371：最初のコミット前のリポジトリ
fn e371(g: &G) -> R {
    let e = g.env;
    let d = e.dir("e371");
    fs::create_dir_all(&d).map_err(|x| format!("create: {x}"))?;
    e.git(&d, &["init", "-q", "-b", "main"])?;
    e.git(&d, &["config", "core.autocrlf", "false"])?;
    put(&d, "a.txt", &lines("a", 6))?;
    put(&d, "u.txt", &lines("u", 3))?;
    e.git(&d, &["add", "a.txt"])?;
    let ed = g.launch(&d, &[])?;
    let (f, ms) = wait_git(&ed, "initial repository recognized", UPD_MS, |b| {
        b.active && b.initial && b.branch == "main"
    })?;
    no_dialog(&ed)?;
    let b = gi(&f)?;
    ensure(b.dirty_count == 2 && b.tree_marked == 2, || b.brief())?;
    let before = b.brief();
    // 追加済みのファイルを開いても差分は無い
    open_file(&ed, &d.join("a.txt"))?;
    sleep(Duration::from_millis(500));
    let after = gb(&ed)?;
    ensure(after.hunks == 0 && after.initial && after.active, || {
        after.brief()
    })?;
    no_dialog(&ed)?;
    ed.finish();
    Ok(format!(
        "no error; shown {ms:.0} ms; branch main, initial, A+U marked; opened staged file: hunks 0 ({before})"
    ))
}

/// E372：`git.status = false`
fn e372(g: &G) -> R {
    let d = g.env.std_repo("e372")?;
    put(&d, "a.txt", &format!("{}more\n", lines("a", 10)))?;
    let area = DataArea::new()?;
    SettingsFile::in_dir(&area.path().join(APP_DIR)).write(b"[git]\nstatus = false\n")?;
    let ed = g.launch(&d, &[area.env()])?;
    sleep(Duration::from_millis(1_500));
    let b = gb(&ed)?;
    ensure(
        b.runner_calls == 0 && !b.active && !b.enabled && b.tree_marked == 0,
        || b.brief(),
    )?;
    git_menu(&ed, VK_R)?;
    wait_notice(&ed, "I-403")?;
    let after = gb(&ed)?;
    ensure(after.runner_calls == 0 && !after.active, || after.brief())?;
    ed.finish();
    Ok(format!(
        "git.status=false: runner_calls 0, inactive, nothing marked; Alt+G R shows I-403 ({})",
        b.brief()
    ))
}

// ---------------------------------------------------------------------------------------------
// T026：E362・E369・E373

/// E362：ツリーの装飾（M／A／U／無視・親フォルダへの伝播）と件数
fn e362(g: &G) -> R {
    let e = g.env;
    let d = e.std_repo("e362")?;
    put(&d, "a.txt", &format!("{}changed\n", lines("a", 10)))?; // M
    put(
        &d,
        "src/sub/deep.txt",
        &format!("{}changed\n", lines("d", 5)),
    )?; // M（src に伝播）
    put(&d, "new.txt", "new\n")?;
    e.git(&d, &["add", "new.txt"])?; // A
    put(&d, "u.txt", "untracked\n")?; // U
    put(&d, "x.log", "ignored\n")?; // 無視（ファイル）
    put(&d, "build/out.o", "ignored\n")?; // 無視（フォルダ）
    let ign = e.git(&d, &["status", "--porcelain", "--ignored"])?;
    let ignored_lines = ign.lines().filter(|l| l.starts_with("!!")).count();
    ensure(ignored_lines >= 2, || {
        format!("fixture: git reports {ignored_lines} ignored entries")
    })?;
    let ed = g.launch(&d, &[])?;
    let (f, ms) = wait_git(&ed, "status with changes", UPD_MS, |b| {
        b.active && b.dirty_count > 0
    })?;
    let b = gi(&f)?;
    ensure(b.dirty_count == 4 && b.tree_marked == 4, || {
        format!(
            "want dirty 4 / marked 4 (M, M, A, U; ignored excluded): {}",
            b.brief()
        )
    })?;
    ensure(b.status_text == "main *4", || b.brief())?;
    let th = &LIGHT;
    let m = wait_ink(&ed, "a.txt", th, modified(th), 1_500)?;
    let a = wait_ink(&ed, "new.txt", th, added(th), 1_500)?;
    let u = wait_ink(&ed, "u.txt", th, added(th), 1_500)?;
    let p = wait_ink(&ed, "src", th, modified(th), 1_500)?;
    ignored_row(&ed, "x.log", th)?;
    ignored_row(&ed, "build", th)?;
    let clean = row_ink(&ed, "docs", th, modified(th))?;
    ensure(clean.0 < INK_MIN && clean.1 >= INK_MIN, || {
        format!(
            "the untouched folder docs is decorated (git ink {}, normal ink {})",
            clean.0, clean.1
        )
    })?;
    if let Some(dir) = g.shots {
        let _ = std::fs::create_dir_all(dir);
        if let Ok((shot, _)) = ed.capture() {
            ed.save_shot("E362", &shot);
        }
    }
    let msg = format!(
        "dirty {} = marked {} (ignored {ignored_lines} excluded), {ms:.0} ms; pixels: M {m}, A {a}, U {u}, parent folder src (propagated) {p}, ignored x.log and build dim, clean docs undecorated",
        b.dirty_count, b.tree_marked
    );
    ed.finish();
    Ok(msg)
}

/// E369：マージ中（`operation == "merge"`）と競合（ファイルと親フォルダが Conflict）
fn e369(g: &G) -> R {
    let e = g.env;
    let d = e.std_repo("e369")?;
    put(&d, "src/c.txt", &lines("c", 6))?;
    e.git(&d, &["add", "-A"])?;
    e.git(&d, &["commit", "-q", "-m", "c"])?;
    e.git(&d, &["checkout", "-q", "-b", "other"])?;
    put(
        &d,
        "src/c.txt",
        &lines("c", 6).replace("c 03", "c 03 other"),
    )?;
    e.git(&d, &["commit", "-q", "-a", "-m", "other"])?;
    e.git(&d, &["checkout", "-q", "main"])?;
    put(&d, "src/c.txt", &lines("c", 6).replace("c 03", "c 03 main"))?;
    e.git(&d, &["commit", "-q", "-a", "-m", "main"])?;
    let (code, _) = e.git_raw(&d, &["merge", "other"])?;
    ensure(code == 1, || {
        format!("fixture: merge exit {code}, want 1 (conflict)")
    })?;
    let ed = g.launch(&d, &[])?;
    let (f, ms) = wait_git(&ed, "merge in progress", UPD_MS, |b| {
        b.active && b.operation == "merge" && b.dirty_count >= 1
    })?;
    let b = gi(&f)?.clone();
    ensure(b.status_text.contains("(マージ中)"), || b.brief())?;
    let th = &LIGHT;
    let dir_px = wait_ink(&ed, "src", th, conflict(th), 1_500)?;
    // src を展開して、競合したファイルの行を見る
    select_row(&ed, "src")?;
    ed.fg()?;
    input::tap(VK_RIGHT);
    ed.wait("src expanded", WAIT_MS, |f| {
        f.tree.as_ref().is_some_and(|t| t.row("c.txt").is_some())
    })?;
    let file_px = wait_ink(&ed, "c.txt", th, conflict(th), 1_500)?;
    // 中止すると競合の表示は消える
    e.git(&d, &["merge", "--abort"])?;
    let (_, ms2) = wait_git(&ed, "merge aborted", UPD_MS, |b| {
        b.operation == "none" && b.dirty_count == 0
    })?;
    let gone = wait_no_ink(&ed, "c.txt", th, conflict(th), 1_500)?;
    ed.finish();
    Ok(format!(
        "operation merge after {ms:.0} ms, text has (マージ中); conflict red pixels: folder src {dir_px}, file c.txt {file_px}; after `merge --abort` ({ms2:.0} ms) state cleared (red pixels {gone})"
    ))
}

/// 設定画面でテーマを `label`（［ライト］／［ダーク］）にして［OK］
fn set_theme(ed: &Ed, label: &str) -> Result<(), String> {
    ed.fg()?;
    input::chord(Mods::ALT, VK_F);
    if !ed.wait_popup(true, 2000) {
        return Err("the File menu did not open (Alt+F)".into());
    }
    input::tap_now(VK_T);
    let dlg = dialog::wait_settings_dialog(&ed.ide, Duration::from_millis(3000))
        .ok_or("the settings dialog did not appear (Alt+F, T)")?;
    ensure(dialog::set_combo(dlg, dialog::ID_THEME, label), || {
        format!("the theme combo has no {label} item")
    })?;
    ensure(dialog::click(dlg, dialog::ID_OK), || {
        "OK could not be clicked".to_string()
    })?;
    ensure(
        dialog::wait_dialog_gone(dlg, Duration::from_secs(5)),
        || "the settings dialog did not close".to_string(),
    )
}

/// 専用ウィンドウ（`--terminal-window`）の対象：probe だけを使う `Ed`
fn term_ed<'a>(ide: Ide, shots: Option<&'a Path>) -> Result<Ed<'a>, String> {
    if !ProbeWindow::available(ide.hwnd) {
        return Err("the terminal window has no ULIDE.EditorProbe property".into());
    }
    let fx = Fixtures::bare(&format!("{}-{}", std::process::id(), proc::qpc()))?;
    let win = ProbeWindow::new().ok_or("cannot create the probe window")?;
    Ok(Ed {
        ide,
        win,
        fx,
        theme: &LIGHT,
        panels: Panels::default(),
        shots,
    })
}

/// `root` の子孫のプロセス（PID と名前）
fn descendants_of(root: u32) -> Vec<(u32, String)> {
    let all = proc::list_processes();
    let mut out: Vec<(u32, String)> = Vec::new();
    let mut frontier = vec![root];
    while let Some(p) = frontier.pop() {
        for (pid, ppid, name) in &all {
            if *ppid == p && *pid != root && !out.iter().any(|(q, _)| q == pid) {
                out.push((*pid, name.clone()));
                frontier.push(*pid);
            }
        }
    }
    out
}

/// E373：ワークスペース切替・テーマ切替・専用ウィンドウ
fn e373(g: &G) -> R {
    let e = g.env;
    let d = e.std_repo("e373")?;
    put(&d, "a.txt", &format!("{}changed\n", lines("a", 10)))?;
    let plain = e.dir("e373-plain");
    put(&plain, "p.txt", "plain\n")?;
    let ed = g.launch(&d, &[])?;
    wait_git(&ed, "repository with a change", UPD_MS, |b| {
        b.active && b.dirty_count == 1
    })?;
    wait_ink(&ed, "a.txt", &LIGHT, modified(&LIGHT), 1_500)?;
    // テーマ：ダーク → ライト。どちらでも装飾が新しい配色で描かれる
    set_theme(&ed, "ダーク")?;
    ed.wait("dark theme", WAIT_MS, |f| {
        f.settings.as_ref().is_some_and(|s| s.dark)
    })?;
    sleep(Duration::from_millis(400));
    let dark_px = wait_ink(&ed, "a.txt", &DARK, modified(&DARK), 2_000)?;
    let (shot, _) = ed.capture()?;
    ed.save_shot("E373-dark", &shot);
    set_theme(&ed, "ライト")?;
    ed.wait("light theme", WAIT_MS, |f| {
        f.settings.as_ref().is_some_and(|s| !s.dark)
    })?;
    sleep(Duration::from_millis(400));
    let light_px = wait_ink(&ed, "a.txt", &LIGHT, modified(&LIGHT), 2_000)?;
    let b = gb(&ed)?;
    ensure(b.active && b.dirty_count == 1, || b.brief())?;
    // ワークスペースを非 Git のフォルダへ切り替える：状態が消える
    focus_tree(&ed)?;
    input::open_folder_keys();
    dialog::pick_folder(&ed.ide, &plain)?;
    let (f, ms) = wait_git(
        &ed,
        "state cleared after switching to a non-git folder",
        WAIT_MS,
        |b| !b.active && b.status_text.is_empty() && b.tree_marked == 0 && b.hunks == 0,
    )?;
    ensure(
        f.tree.as_ref().is_some_and(|t| t.row("p.txt").is_some()),
        || "the new workspace is not listed".to_string(),
    )?;
    no_dialog(&ed)?;
    ed.finish();
    // 専用ウィンドウ（Git を呼ばない）
    let ds = d.to_string_lossy().into_owned();
    let base = e.ide_env();
    let mut env: Vec<(&str, &str)> = vec![(THEME_ENV, "light")];
    env.extend(base.iter().map(|(k, v)| (k.as_str(), v.as_str())));
    let ide = proc::launch_term_window(g.exe, &ds, &env)?;
    let tw = term_ed(ide, g.shots)?;
    tw.wait("terminal window answers", WAIT_MS, |f| f.git.is_some())?;
    sleep(Duration::from_millis(1_500));
    let tb = gb(&tw)?;
    let kids: Vec<u32> = descendants_of(tw.ide.pid).iter().map(|x| x.0).collect();
    let mut tw = tw;
    let closed = dialog::close_ide(&mut tw.ide, &tw.win);
    for pid in kids {
        let _ = crate::e2e_term::kill_pid(pid);
    }
    ensure(
        tb.runner_calls == 0 && !tb.active && tb.status_text.is_empty(),
        || format!("terminal window: {}", tb.brief()),
    )?;
    Ok(format!(
        "theme dark then light repaint the M decoration (pixels {dark_px} / {light_px}); switching to a non-git folder cleared the state in {ms:.0} ms; terminal-only window in the repository: runner_calls 0, inactive (closed {closed})"
    ))
}

// ---------------------------------------------------------------------------------------------
// T027：E363・E364・E365

/// 変更を入れた標準リポジトリ（`hunks.txt` に 3 つのハンク）で開く
fn hunk_repo(g: &G, name: &str) -> Result<PathBuf, String> {
    let d = g.env.std_repo(name)?;
    edit_hunks(&d)?;
    put(&d, "u.txt", "untracked\n")?;
    Ok(d)
}

/// E363：ガターの差分（追加・変更・削除）。クリーン・未追跡のファイルは 0
fn e363(g: &G) -> R {
    let d = hunk_repo(g, "e363")?;
    let ed = g.launch(&d, &[])?;
    wait_git(&ed, "repository with a change", UPD_MS, |b| {
        b.active && b.dirty_count >= 1
    })?;
    open_file(&ed, &d.join("hunks.txt"))?;
    let (f, ms) = wait_git(&ed, "3 hunks", UPD_MS, |b| b.hunks == 3)?;
    let b = gi(&f)?;
    ensure(
        (b.hunk_added, b.hunk_modified, b.hunk_deleted) == (1, 1, 1),
        || format!("want 1 added / 1 modified / 1 deleted: {}", b.brief()),
    )?;
    let first = b.brief();
    // クリーンなファイル・未追跡のファイル
    let mut zero = Vec::new();
    for n in ["b.txt", "u.txt"] {
        open_file(&ed, &d.join(n))?;
        sleep(Duration::from_millis(600));
        let b = gb(&ed)?;
        ensure(b.hunks == 0, || format!("{n}: hunks {} (want 0)", b.hunks))?;
        zero.push(n);
    }
    // 変更ファイルへ戻ると 3 つに戻る
    open_file(&ed, &d.join("hunks.txt"))?;
    wait_git(&ed, "3 hunks again", UPD_MS, |b| b.hunks == 3)?;
    ed.finish();
    Ok(format!(
        "hunks.txt: +1 ~1 -1 after {ms:.0} ms ({first}); {zero:?}: hunks 0"
    ))
}

/// E364：Alt+F5 / Shift+Alt+F5 でハンクの先頭へ（前後・循環）
fn e364(g: &G) -> R {
    let d = hunk_repo(g, "e364")?;
    let ed = g.launch(&d, &[])?;
    wait_git(&ed, "repository with a change", UPD_MS, |b| {
        b.active && b.dirty_count >= 1
    })?;
    open_file(&ed, &d.join("hunks.txt"))?;
    wait_git(&ed, "3 hunks", UPD_MS, |b| b.hunks == 3)?;
    ctrl_home(&ed)?;
    // ジャンプ先（1 始まり）：変更 3・追加 13・削除（直前の行）25
    let fwd = [3u64, 13, 25, 3];
    for want in fwd {
        alt_f5(&ed, false)?;
        wait_line(&ed, want)?;
    }
    let back = [25u64, 13, 3, 25];
    for want in back {
        alt_f5(&ed, true)?;
        wait_line(&ed, want)?;
    }
    ed.finish();
    Ok(format!(
        "Alt+F5 visits lines {fwd:?} (wraps to the first), Shift+Alt+F5 visits {back:?} (wraps to the last)"
    ))
}

/// E365：変更のないファイルでは動かず、I-402
fn e365(g: &G) -> R {
    let d = hunk_repo(g, "e365")?;
    let ed = g.launch(&d, &[])?;
    wait_git(&ed, "repository with a change", UPD_MS, |b| {
        b.active && b.dirty_count >= 1
    })?;
    open_file(&ed, &d.join("b.txt"))?;
    sleep(Duration::from_millis(500));
    ctrl_home(&ed)?;
    input::repeat(VK_DOWN, 2);
    wait_line(&ed, 3)?;
    let b = gb(&ed)?;
    ensure(b.hunks == 0, || b.brief())?;
    let mut shown = Vec::new();
    for back in [false, true] {
        alt_f5(&ed, back)?;
        wait_notice(&ed, "I-402")?;
        let f = ed.full()?;
        ensure(f.p.line == 3, || {
            format!("the cursor moved to line {} (back {back})", f.p.line)
        })?;
        shown.push(if back { "Shift+Alt+F5" } else { "Alt+F5" });
        sleep(Duration::from_millis(300));
    }
    ed.finish();
    Ok(format!(
        "{shown:?} on a file without changes: cursor stays on line 3, notice I-402"
    ))
}

// ---------------------------------------------------------------------------------------------
// T028：E366・E367・E370・E374

/// E366：IDE での編集・保存による自動更新
fn e366(g: &G) -> R {
    let d = hunk_repo(g, "e366")?;
    let ed = g.launch(&d, &[])?;
    wait_git(&ed, "repository with a change", UPD_MS, |b| {
        b.active && b.dirty_count >= 1
    })?;
    open_file(&ed, &d.join("hunks.txt"))?;
    wait_git(&ed, "3 hunks", UPD_MS, |b| b.hunks == 3)?;
    sleep(Duration::from_millis(400));
    ctrl_home(&ed)?;
    let r0 = gb(&ed)?;
    // 先頭に 1 行を入れる（未保存）：Git は呼ばれず、既存のハンクの位置だけが追従する
    ed.fg()?;
    input::type_text("zz");
    input::tap(VK_RETURN);
    ed.wait("the edit is unsaved", WAIT_MS, |f| f.dirty())?;
    wait_line(&ed, 2)?;
    quiet_git(&ed, "Git ran for an unsaved edit", QUIET_MS, |b| {
        b.runner_calls != r0.runner_calls || b.diff_runs != r0.diff_runs
    })?;
    let mid = gb(&ed)?;
    ensure(mid.hunks == 3, || format!("unsaved: {}", mid.brief()))?;
    alt_f5(&ed, false)?;
    wait_line(&ed, 4)?; // 変更のハンク（3 行目）が 1 行ぶん下へ
    // 保存すると、2 秒以内に差分が最新になる
    ed.fg()?;
    let t0 = Instant::now();
    input::chord(Mods::CTRL, VK_S);
    let (f, ms_gutter) = wait_git(&ed, "gutter after save", UPD_MS, |b| {
        b.hunks == 4 && b.hunk_added == 2 && b.hunk_modified == 1 && b.hunk_deleted == 1
    })?;
    let _ = t0;
    let after = gi(&f)?.brief();
    // クリーンなファイルを保存すると、状態・ツリー・ガターが変わる
    let before = gb(&ed)?;
    open_file(&ed, &d.join("b.txt"))?;
    wait_git(&ed, "b.txt is clean", UPD_MS, |b| b.hunks == 0)?;
    ctrl_home(&ed)?;
    ed.fg()?;
    input::type_text("q");
    ed.wait("b.txt is unsaved", WAIT_MS, |f| f.dirty())?;
    input::chord(Mods::CTRL, VK_S);
    let (_, ms_all) = wait_git(&ed, "status, tree and gutter after save", UPD_MS, |b| {
        b.dirty_count == before.dirty_count + 1
            && b.tree_marked == before.tree_marked + 1
            && b.hunks == 1
            && b.hunk_modified == 1
            && b.status_text == format!("main *{}", before.dirty_count + 1)
    })?;
    wait_ink(&ed, "b.txt", &LIGHT, modified(&LIGHT), 1_000)?;
    ed.finish();
    Ok(format!(
        "unsaved edit: runner_calls unchanged for {QUIET_MS} ms, hunks shifted (Alt+F5 -> line 4); Ctrl+S: gutter {ms_gutter:.0} ms ({after}); clean file saved: dirty {} -> {}, marked +1, hunks 1, tree row decorated in {ms_all:.0} ms (limit {UPD_MS})",
        before.dirty_count,
        before.dirty_count + 1
    ))
}

/// E367：外部の `git checkout -b`・`git commit` への追従
fn e367(g: &G) -> R {
    let e = g.env;
    let d = e.std_repo("e367")?;
    let ed = g.launch(&d, &[])?;
    let (f0, _) = wait_git(&ed, "main", UPD_MS, |b| b.active && b.branch == "main")?;
    let r0 = gi(&f0)?.refreshes;
    e.git(&d, &["checkout", "-q", "-b", "feat"])?;
    let (_, ms1) = wait_git(&ed, "branch feat", UPD_MS, |b| {
        b.branch == "feat" && b.status_text == "feat"
    })?;
    put(&d, "a.txt", &format!("{}ext\n", lines("a", 10)))?;
    wait_git(&ed, "external edit shown", UPD_MS, |b| b.dirty_count == 1)?;
    e.git(&d, &["commit", "-q", "-a", "-m", "ext"])?;
    let (f, ms2) = wait_git(&ed, "commit shown", UPD_MS, |b| {
        b.dirty_count == 0 && b.branch == "feat" && b.status_text == "feat"
    })?;
    let r1 = gi(&f)?.refreshes;
    ed.finish();
    Ok(format!(
        "`git checkout -b feat` followed in {ms1:.0} ms, `git commit` in {ms2:.0} ms (limit {UPD_MS}); refreshes {r0} -> {r1}"
    ))
}

/// E370：サブフォルダをワークスペースとして開く
fn e370(g: &G) -> R {
    let e = g.env;
    let top = e.std_repo("e370")?;
    put(&top, "sub/s.txt", &lines("s", 30))?;
    put(&top, "sub/inner/n.txt", &lines("n", 4))?;
    e.git(&top, &["add", "-A"])?;
    e.git(&top, &["commit", "-q", "-m", "sub"])?;
    // 変更：サブフォルダの中（M と U）と、外（M）
    let mut v: Vec<String> = (1..=30).map(|i| format!("s {i:02}")).collect();
    v[4] = "s 05 changed".into();
    put(&top, "sub/s.txt", &format!("{}\n", v.join("\n")))?;
    put(&top, "sub/new.txt", "new\n")?;
    put(&top, "sub/inner/n.txt", &format!("{}more\n", lines("n", 4)))?;
    put(&top, "a.txt", &format!("{}outside\n", lines("a", 10)))?;
    let ws = top.join("sub");
    let ed = g.launch(&ws, &[])?;
    let (f, ms) = wait_git(&ed, "the upper repository is recognized", UPD_MS, |b| {
        b.active && b.branch == "main" && b.dirty_count >= 3
    })?;
    let b = gi(&f)?.clone();
    let th = &LIGHT;
    let m = wait_ink(&ed, "s.txt", th, modified(th), 1_500)?;
    let u = wait_ink(&ed, "new.txt", th, added(th), 1_500)?;
    let p = wait_ink(&ed, "inner", th, modified(th), 1_500)?;
    open_file(&ed, &ws.join("s.txt"))?;
    let (_, ms_h) = wait_git(&ed, "gutter in the subfolder", UPD_MS, |b| {
        b.hunks == 1 && b.hunk_modified == 1
    })?;
    // 外部の操作に追従する
    e.git(&top, &["checkout", "-q", "-b", "feat"])?;
    let (_, ms_b) = wait_git(&ed, "branch feat", UPD_MS, |b| b.branch == "feat")?;
    ed.finish();
    Ok(format!(
        "subfolder workspace: repo recognized {ms:.0} ms ({}); pixels M {m}, U {u}, folder {p}; gutter hunk {ms_h:.0} ms; external `checkout -b` followed in {ms_b:.0} ms",
        b.brief()
    ))
}

/// E374：IDE の終了後に `ulide`・`git` の子が残らない
fn e374(g: &G) -> R {
    let d = g.env.std_repo("e374")?;
    put(&d, "a.txt", &format!("{}changed\n", lines("a", 10)))?;
    let mut ed = g.launch(&d, &[])?;
    wait_git(&ed, "repository with a change", UPD_MS, |b| {
        b.active && b.dirty_count == 1
    })?;
    open_file(&ed, &d.join("a.txt"))?;
    git_menu(&ed, VK_R)?;
    let b = gb(&ed)?;
    let pid = ed.ide.pid;
    // 更新の直後に終了する
    let closed = dialog::close_ide(&mut ed.ide, &ed.win);
    sleep(Duration::from_millis(ORPHAN_MS));
    let alive = proc::list_processes().iter().any(|(p, _, _)| *p == pid);
    let left: Vec<String> = descendants_of(pid)
        .into_iter()
        .map(|(p, n)| format!("{n}({p})"))
        .collect();
    ensure(closed && !alive && left.is_empty(), || {
        format!("closed {closed}, ide alive {alive}, leftover children {left:?}")
    })?;
    Ok(format!(
        "exited right after a manual refresh (refreshes {}, runner_calls {}); after {ORPHAN_MS} ms no ulide/git child remains",
        b.refreshes, b.runner_calls
    ))
}

// ---------------------------------------------------------------------------------------------
// 単位 #22（T020〜T023）：E375〜E386（差分ビュー・コンフリクト補助・変更破棄）

/// 2-way（2 行目開始）と diff3（8 行目開始）の 2 つのマージコンフリクトを含む 15 行のファイル
fn conflict_sample(eol: &str) -> String {
    let rows = [
        "header",
        "<<<<<<< HEAD",
        "current one",
        "=======",
        "incoming one",
        ">>>>>>> feature",
        "middle",
        "<<<<<<< HEAD",
        "current two",
        "||||||| base",
        "base two",
        "=======",
        "incoming two",
        ">>>>>>> feature",
        "footer",
    ];
    let mut s = rows.join(eol);
    s.push_str(eol);
    s
}

/// `conflict_sample` の 1 つ目のコンフリクトを「現在の変更を採用」で解決した結果
fn conflict_after_first_current(eol: &str) -> String {
    let rows = [
        "header",
        "current one",
        "middle",
        "<<<<<<< HEAD",
        "current two",
        "||||||| base",
        "base two",
        "=======",
        "incoming two",
        ">>>>>>> feature",
        "footer",
    ];
    let mut s = rows.join(eol);
    s.push_str(eol);
    s
}

/// `conflict_sample` の 1 つ目のコンフリクトを「取り込む変更を採用」で解決した結果
fn conflict_after_first_incoming(eol: &str) -> String {
    let rows = [
        "header",
        "incoming one",
        "middle",
        "<<<<<<< HEAD",
        "current two",
        "||||||| base",
        "base two",
        "=======",
        "incoming two",
        ">>>>>>> feature",
        "footer",
    ];
    let mut s = rows.join(eol);
    s.push_str(eol);
    s
}

/// `conflict_sample` の 2 つ目（diff3）を「両方の変更を採用」で解決した結果（共通祖先 `base two` は除外）
fn conflict_after_second_both(eol: &str) -> String {
    let rows = [
        "header",
        "<<<<<<< HEAD",
        "current one",
        "=======",
        "incoming one",
        ">>>>>>> feature",
        "middle",
        "current two",
        "incoming two",
        "footer",
    ];
    let mut s = rows.join(eol);
    s.push_str(eol);
    s
}

/// `conflict_sample` の 1 つ目を取り込み・2 つ目を両方で解決した結果
fn conflict_after_both_resolved(eol: &str) -> String {
    let rows = [
        "header",
        "incoming one",
        "middle",
        "current two",
        "incoming two",
        "footer",
    ];
    let mut s = rows.join(eol);
    s.push_str(eol);
    s
}

/// E375：追跡済み変更ファイルで Ctrl+Shift+D → 仮想差分タブが開き、表示名・読み取り専用・ハンク数・追加/削除行背景色を確認
fn e375(g: &G) -> R {
    let d = hunk_repo(g, "e375")?;
    let ed = g.launch(&d, &[])?;
    wait_git(&ed, "repository with changes", UPD_MS, |b| {
        b.active && b.dirty_count >= 1
    })?;
    open_file(&ed, &d.join("hunks.txt"))?;
    focus_editor(&ed)?;
    ctrl_shift_d(&ed)?;
    let (f, ms) = wait_git(&ed, "diff tab opened", WAIT_MS, |b| {
        b.active_is_diff && b.diff_hunk_count >= 1
    })?;
    let b = gi(&f)?.clone();
    ensure(
        b.active_is_diff && b.diff_hunk_count == 3 && !b.diff_truncated,
        || format!("unexpected diff probe: {}", b.brief()),
    )?;
    ensure(
        f.doc_name().contains("（差分）")
            && f.active_tab().is_some_and(|t| t.name.contains("（差分）"))
            && f.ro()
            && !f.dirty(),
        || format!("diff tab metadata wrong: {}", f.brief()),
    )?;
    let th = &LIGHT;
    let add_px = wait_editor_bg(&ed, "diff_add_bg", diff_add_bg(th), 1_500)?;
    let del_px = wait_editor_bg(&ed, "diff_del_bg", diff_del_bg(th), 1_500)?;
    let hunk_px = wait_editor_bg(&ed, "diff_hunk_bg", diff_hunk_bg(th), 1_500)?;
    if let Ok((shot, _)) = ed.capture() {
        ed.save_shot("E375", &shot);
    }
    ed.finish();
    Ok(format!(
        "diff tab opened in {ms:.0} ms (hunks {}, ro true, dirty false, name has （差分）); bg pixels: add {add_px}, del {del_px}, hunk {hunk_px}",
        b.diff_hunk_count
    ))
}

/// E376：同一ファイルの差分タブ重複防止・最新化、差分タブ内のハンク循環移動（Alt+F5 / Shift+Alt+F5）、Ctrl+S 無害、Ctrl+W 確認なしクローズ
fn e376(g: &G) -> R {
    let d = hunk_repo(g, "e376")?;
    let ed = g.launch(&d, &[])?;
    wait_git(&ed, "repository with changes", UPD_MS, |b| {
        b.active && b.dirty_count >= 1
    })?;
    open_file(&ed, &d.join("hunks.txt"))?;
    focus_editor(&ed)?;
    ctrl_shift_d(&ed)?;
    let (f1, _) = wait_git(&ed, "first diff tab opened", WAIT_MS, |b| {
        b.active_is_diff && b.diff_hunk_count >= 2
    })?;
    let tabs_after_first = f1.tabs.len();
    let diff_id = f1.active;
    let hash1 = f1.p.hash;
    // 元ファイルに戻って 1 行目を編集・保存し、再度 Ctrl+Shift+D → 重複タブを作らず既存差分タブを最新化
    ed.click_tab_named("hunks.txt", input::Button::Left)?;
    ed.wait("switched back to source tab", WAIT_MS, |f| {
        f.is_active("hunks.txt")
    })?;
    ctrl_home(&ed)?;
    ed.fg()?;
    input::type_text("mod ");
    ed.wait("source dirty", WAIT_MS, |f| f.dirty())?;
    input::chord(Mods::CTRL, VK_S);
    ed.wait("source saved", WAIT_MS, |f| !f.dirty() && !f.busy())?;
    ctrl_shift_d(&ed)?;
    let f2 = ed.wait("diff tab reused and refreshed", WAIT_MS, |f| {
        f.git
            .as_ref()
            .is_some_and(|b| b.active_is_diff && b.diff_hunk_count >= 2)
            && f.p.hash != hash1
    })?;
    let hunk_n = gi(&f2)?.diff_hunk_count as usize;
    ensure(
        f2.tabs.len() == tabs_after_first && f2.active == diff_id,
        || {
            format!(
                "diff tab duplicated or id changed: tabs {} -> {}, active {:?} -> {:?}",
                tabs_after_first,
                f2.tabs.len(),
                diff_id,
                f2.active
            )
        },
    )?;
    // 差分タブ内で Alt+F5 / Shift+Alt+F5 によるハンク循環移動
    ctrl_home(&ed)?;
    let mut visited = Vec::with_capacity(hunk_n);
    let mut prev = 1u64;
    for _ in 0..hunk_n {
        alt_f5(&ed, false)?;
        let f = ed.wait("next diff hunk", UPD_MS, |f| f.p.line != prev)?;
        visited.push(f.p.line);
        prev = f.p.line;
    }
    ensure(
        visited.len() == hunk_n && visited.windows(2).all(|w| w[0] < w[1]),
        || format!("hunk lines not strictly increasing: {visited:?}"),
    )?;
    // 末尾ハンクから Alt+F5 で先頭ハンクへ循環
    alt_f5(&ed, false)?;
    wait_line(&ed, visited[0])?;
    // 先頭ハンクから Shift+Alt+F5 で末尾ハンクへ逆循環、さらにもう 1 つ前へ
    alt_f5(&ed, true)?;
    wait_line(&ed, visited[hunk_n - 1])?;
    alt_f5(&ed, true)?;
    wait_line(&ed, visited[hunk_n - 2])?;
    // Ctrl+S で保存ダイアログが出ない
    ed.fg()?;
    input::chord(Mods::CTRL, VK_S);
    sleep(Duration::from_millis(400));
    no_dialog(&ed)?;
    ensure(dialog::file_dialog(&ed.ide).is_none(), || {
        "Ctrl+S on a diff tab opened a file dialog".to_string()
    })?;
    // Ctrl+W で確認ダイアログなしに即座に閉じる
    ed.fg()?;
    input::chord(Mods::CTRL, VK_W);
    let f3 = ed.wait("diff tab closed without confirmation", WAIT_MS, |f| {
        f.tabs.len() == tabs_after_first - 1
            && f.dialog.is_none()
            && f.git.as_ref().is_some_and(|b| !b.active_is_diff)
    })?;
    no_dialog(&ed)?;
    ed.finish();
    Ok(format!(
        "reused diff tab (tabs stayed {tabs_after_first}, hash refreshed); hunk cycle {visited:?} wrapped fwd/back; Ctrl+S no dialog; Ctrl+W closed cleanly (tabs -> {})",
        f3.tabs.len()
    ))
}

/// E377：未保存編集ありで I-406 付き差分表示、変更なし I-405・未追跡 I-413・非 Git I-404・git.status=false I-403
fn e377(g: &G) -> R {
    let e = g.env;
    let d = e.std_repo("e377")?;
    put(&d, "a.txt", &format!("{}changed\n", lines("a", 10)))?;
    put(&d, "u.txt", "untracked\n")?;
    let plain = e.dir("e377-plain");
    put(&plain, "p.txt", "plain\n")?;
    // (1) Git リポジトリ内：未保存編集あり（I-406）、変更なし（I-405）、未追跡（I-413）
    {
        let ed = g.launch(&d, &[])?;
        wait_git(&ed, "repo active", UPD_MS, |b| {
            b.active && b.dirty_count == 2
        })?;
        // 未保存編集ありの追跡済み変更ファイル → 差分タブが開きつつ I-406
        open_file(&ed, &d.join("a.txt"))?;
        ctrl_home(&ed)?;
        ed.fg()?;
        input::type_text("unsaved ");
        ed.wait("a.txt dirty", WAIT_MS, |f| f.dirty())?;
        ctrl_shift_d(&ed)?;
        ed.wait("diff tab opened with I-406", WAIT_MS, |f| {
            f.git
                .as_ref()
                .is_some_and(|b| b.active_is_diff && b.diff_hunk_count >= 1)
                && f.notice.as_deref() == Some("I-406")
        })?;
        // 差分タブを閉じて次へ
        ed.fg()?;
        input::chord(Mods::CTRL, VK_W);
        wait_git(&ed, "diff tab closed", WAIT_MS, |b| !b.active_is_diff)?;
        // 変更なし追跡済みファイル → I-405、差分タブ開かず
        let f_clean = open_file(&ed, &d.join("b.txt"))?;
        let n_clean = f_clean.tabs.len();
        ctrl_shift_d(&ed)?;
        wait_notice(&ed, "I-405")?;
        let after_clean = ed.full()?;
        ensure(
            after_clean.tabs.len() == n_clean && !gi(&after_clean)?.active_is_diff,
            || format!("I-405 opened a tab: {}", after_clean.brief()),
        )?;
        // 未追跡ファイル → I-413、差分タブ開かず
        let f_untr = open_file(&ed, &d.join("u.txt"))?;
        let n_untr = f_untr.tabs.len();
        ctrl_shift_d(&ed)?;
        wait_notice(&ed, "I-413")?;
        let after_untr = ed.full()?;
        ensure(
            after_untr.tabs.len() == n_untr && !gi(&after_untr)?.active_is_diff,
            || format!("I-413 opened a tab: {}", after_untr.brief()),
        )?;
        ed.finish();
    }
    // (2) 非 Git フォルダ → I-404、差分タブ開かず
    {
        let ed = g.launch(&plain, &[])?;
        sleep(Duration::from_millis(800));
        let f0 = open_file(&ed, &plain.join("p.txt"))?;
        let n0 = f0.tabs.len();
        ctrl_shift_d(&ed)?;
        wait_notice(&ed, "I-404")?;
        let after = ed.full()?;
        ensure(
            after.tabs.len() == n0 && !gi(&after)?.active_is_diff,
            || format!("I-404 opened a tab: {}", after.brief()),
        )?;
        ed.finish();
    }
    // (3) git.status = false → I-403、差分タブ開かず・runner_calls 0
    {
        let area = DataArea::new()?;
        SettingsFile::in_dir(&area.path().join(APP_DIR)).write(b"[git]\nstatus = false\n")?;
        let ed = g.launch(&d, &[area.env()])?;
        sleep(Duration::from_millis(800));
        let f0 = open_file(&ed, &d.join("a.txt"))?;
        let n0 = f0.tabs.len();
        ctrl_shift_d(&ed)?;
        wait_notice(&ed, "I-403")?;
        let after = ed.full()?;
        let b = gi(&after)?;
        ensure(
            after.tabs.len() == n0 && !b.active_is_diff && b.runner_calls == 0,
            || format!("I-403 unexpected state: {}", b.brief()),
        )?;
        ed.finish();
    }
    Ok("unsaved modified -> diff tab + I-406; clean -> I-405; untracked -> I-413; non-git -> I-404; git.status=false -> I-403 (all without extra diff tab)".into())
}

/// E378：バイナリ変更ファイルで I-407（差分タブ開かず）、ワークスペース切替で開いていた差分タブ自動クローズ
fn e378(g: &G) -> R {
    let e = g.env;
    let d = e.std_repo("e378")?;
    // `.gitattributes` で `*.binfake binary` を指定した UTF-8 テキストファイルならエディタで開けつつ
    // 実 git diff は `Binary files ... differ` を返す → parse_unified_diff が Binary → I-407
    put(&d, ".gitattributes", "*.binfake binary\n")?;
    put(&d, "data.binfake", "version 1\n")?;
    e.git(&d, &["add", ".gitattributes", "data.binfake"])?;
    e.git(&d, &["commit", "-q", "-m", "add binfake"])?;
    put(&d, "data.binfake", "version 2\n")?;
    put(&d, "a.txt", &format!("{}changed\n", lines("a", 10)))?;
    let other = e.dir("e378-other");
    put(&other, "other.txt", "other\n")?;

    let ed = g.launch(&d, &[])?;
    wait_git(&ed, "repo active with 2 changes", UPD_MS, |b| {
        b.active && b.dirty_count == 2
    })?;
    let f_bin = open_file(&ed, &d.join("data.binfake"))?;
    let n_bin = f_bin.tabs.len();
    ctrl_shift_d(&ed)?;
    wait_notice(&ed, "I-407")?;
    let after_bin = ed.full()?;
    ensure(
        after_bin.tabs.len() == n_bin && !gi(&after_bin)?.active_is_diff,
        || format!("I-407 opened a diff tab: {}", after_bin.brief()),
    )?;
    // 通常ファイルの差分タブを開いた状態で別フォルダへワークスペース切替 → 差分タブが自動で閉じる
    open_file(&ed, &d.join("a.txt"))?;
    ctrl_shift_d(&ed)?;
    let (f_diff, _) = wait_git(&ed, "a.txt diff tab opened", WAIT_MS, |b| {
        b.active_is_diff && b.diff_hunk_count >= 1
    })?;
    ensure(
        f_diff.tabs.iter().any(|t| t.name.contains("（差分）")),
        || f_diff.tabs_brief(),
    )?;
    focus_tree(&ed)?;
    input::open_folder_keys();
    dialog::pick_folder(&ed.ide, &other)?;
    let f_sw = ed.wait("workspace switched and diff tabs closed", WAIT_MS, |f| {
        f.tree
            .as_ref()
            .is_some_and(|t| t.row("other.txt").is_some())
            && f.git
                .as_ref()
                .is_some_and(|b| !b.active_is_diff && !b.active)
            && !f.tabs.iter().any(|t| t.name.contains("（差分）"))
    })?;
    no_dialog(&ed)?;
    let diff_tabs_left = f_sw
        .tabs
        .iter()
        .filter(|t| t.name.contains("（差分）"))
        .count();
    ed.finish();
    Ok(format!(
        "binary modified file -> I-407 (no diff tab); workspace switch auto-closed diff tabs (remaining {diff_tabs_left})"
    ))
}

/// E379：標準 2-way と diff3 の 2 コンフリクトを検出し、マーカー・現在側・取り込み側・共通祖先側の背景色を描画
fn e379(g: &G) -> R {
    let d = g.env.std_repo("e379")?;
    put(&d, "conflict.txt", &conflict_sample("\n"))?;
    let ed = g.launch(&d, &[])?;
    wait_git(&ed, "repo active", UPD_MS, |b| b.active)?;
    open_file(&ed, &d.join("conflict.txt"))?;
    let (_, ms) = wait_git(&ed, "2 conflicts detected", UPD_MS, |b| {
        b.active_conflict_count == 2
    })?;
    let th = &LIGHT;
    let marker_px = wait_editor_bg(&ed, "conflict_marker_bg", conflict_marker_bg(th), 1_500)?;
    let cur_px = wait_editor_bg(&ed, "conflict_current_bg", conflict_current_bg(th), 1_500)?;
    let inc_px = wait_editor_bg(&ed, "conflict_incoming_bg", conflict_incoming_bg(th), 1_500)?;
    let base_px = wait_editor_bg(&ed, "conflict_base_bg", conflict_base_bg(th), 1_500)?;
    if let Ok((shot, _)) = ed.capture() {
        ed.save_shot("E379", &shot);
    }
    ed.finish();
    Ok(format!(
        "2 conflicts (2-way + diff3) detected in {ms:.0} ms; bg pixels: marker {marker_px}, current {cur_px}, incoming {inc_px}, base {base_px}"
    ))
}

/// E380：Alt+F7 / Shift+Alt+F7 によるコンフリクト先頭行への循環移動、0 件ファイルでの I-408
fn e380(g: &G) -> R {
    let d = g.env.std_repo("e380")?;
    put(&d, "conflict.txt", &conflict_sample("\n"))?;
    let ed = g.launch(&d, &[])?;
    wait_git(&ed, "repo active", UPD_MS, |b| b.active)?;
    open_file(&ed, &d.join("conflict.txt"))?;
    wait_git(&ed, "2 conflicts", UPD_MS, |b| b.active_conflict_count == 2)?;
    ctrl_home(&ed)?;
    let fwd = [2u64, 8, 2];
    for want in fwd {
        alt_f7(&ed, false)?;
        wait_line(&ed, want)?;
    }
    let back = [8u64, 2, 8];
    for want in back {
        alt_f7(&ed, true)?;
        wait_line(&ed, want)?;
    }
    // コンフリクト 0 件ファイル：カーソル不変・I-408
    open_file(&ed, &d.join("b.txt"))?;
    wait_git(&ed, "0 conflicts", UPD_MS, |b| b.active_conflict_count == 0)?;
    ctrl_home(&ed)?;
    input::repeat(VK_DOWN, 2);
    wait_line(&ed, 3)?;
    for (i, dir_back) in [false, true].into_iter().enumerate() {
        if i > 0 {
            wait_notice_clear(&ed)?;
        }
        alt_f7(&ed, dir_back)?;
        wait_notice(&ed, "I-408")?;
        let f = ed.full()?;
        ensure(f.p.line == 3, || {
            format!(
                "cursor moved to line {} on 0-conflict file (back {dir_back})",
                f.p.line
            )
        })?;
    }
    ed.finish();
    Ok(format!(
        "Alt+F7 visited {fwd:?}, Shift+Alt+F7 visited {back:?}; 0-conflict file kept cursor on line 3 with I-408 (fwd & back)"
    ))
}

/// E381：コンフリクト内で［現在の変更を採用(1)］→ 現在側のみ残り件数 1 減・未保存化、Ctrl+Z 1 回で完全復元
fn e381(g: &G) -> R {
    let d = g.env.std_repo("e381")?;
    let orig = conflict_sample("\n");
    let expected = conflict_after_first_current("\n");
    put(&d, "conflict.txt", &orig)?;
    let ed = g.launch(&d, &[])?;
    wait_git(&ed, "repo active", UPD_MS, |b| b.active)?;
    let f0 = open_file(&ed, &d.join("conflict.txt"))?;
    wait_git(&ed, "2 conflicts", UPD_MS, |b| b.active_conflict_count == 2)?;
    let orig_hash = f0.p.hash;
    let orig_lines = f0.p.lines;
    ctrl_home(&ed)?;
    alt_f7(&ed, false)?;
    wait_line(&ed, 2)?;
    git_menu(&ed, VK_1)?;
    let f1 = ed.wait("conflict 1 resolved (current)", WAIT_MS, |f| {
        f.git.as_ref().is_some_and(|b| b.active_conflict_count == 1) && f.dirty()
    })?;
    ensure(
        f1.p.hash == fnv1a(expected.as_bytes()) && f1.p.lines == orig_lines - 4,
        || {
            format!(
                "resolved content mismatch: lines {} (want {}), hash {:016x} (want {:016x})",
                f1.p.lines,
                orig_lines - 4,
                f1.p.hash,
                fnv1a(expected.as_bytes())
            )
        },
    )?;
    // Ctrl+Z 1 回でコンフリクトとマーカーが完全復元
    ed.fg()?;
    input::chord(Mods::CTRL, VK_Z);
    let f2 = ed.wait("Ctrl+Z restored conflict", WAIT_MS, |f| {
        f.git.as_ref().is_some_and(|b| b.active_conflict_count == 2) && f.p.hash == orig_hash
    })?;
    ensure(!f2.dirty() && f2.p.lines == orig_lines, || f2.brief())?;
    ed.finish();
    Ok(format!(
        "Accept Current reduced conflicts 2 -> 1 (lines {orig_lines} -> {}, dirty true); single Ctrl+Z restored 2 conflicts and original hash",
        f1.p.lines
    ))
}

/// E382：CRLF の diff3 含むコンフリクトで［取り込む変更を採用(2)］・［両方の変更を採用(3)］、CRLF 維持、Ctrl+Z 1 回復元、保存内容確認
fn e382(g: &G) -> R {
    let d = g.env.std_repo("e382")?;
    let orig = conflict_sample("\r\n");
    let after_inc = conflict_after_first_incoming("\r\n");
    let after_both = conflict_after_second_both("\r\n");
    let final_want = conflict_after_both_resolved("\r\n");
    put(&d, "conflict_crlf.txt", &orig)?;
    let ed = g.launch(&d, &[])?;
    wait_git(&ed, "repo active", UPD_MS, |b| b.active)?;
    let f0 = open_file(&ed, &d.join("conflict_crlf.txt"))?;
    wait_git(&ed, "2 conflicts", UPD_MS, |b| b.active_conflict_count == 2)?;
    ensure(f0.eol() == "CRLF", || {
        format!("expected CRLF, got {:?}", f0.eol())
    })?;
    let orig_hash = f0.p.hash;
    // (1) Block 1 で［取り込む変更を採用(2)］→ CRLF 維持 → Ctrl+Z 1 回復元
    ctrl_home(&ed)?;
    alt_f7(&ed, false)?;
    wait_line(&ed, 2)?;
    git_menu(&ed, VK_2)?;
    let f_inc = ed.wait("block 1 accept incoming", WAIT_MS, |f| {
        f.git.as_ref().is_some_and(|b| b.active_conflict_count == 1) && f.dirty()
    })?;
    ensure(
        f_inc.eol() == "CRLF" && f_inc.p.hash == fnv1a(after_inc.as_bytes()),
        || {
            format!(
                "accept incoming mismatch: eol {:?}, hash {:016x} (want {:016x})",
                f_inc.eol(),
                f_inc.p.hash,
                fnv1a(after_inc.as_bytes())
            )
        },
    )?;
    ed.fg()?;
    input::chord(Mods::CTRL, VK_Z);
    ed.wait("undo incoming", WAIT_MS, |f| {
        f.git.as_ref().is_some_and(|b| b.active_conflict_count == 2)
            && f.p.hash == orig_hash
            && !f.dirty()
    })?;
    // (2) Block 2（diff3）で［両方の変更を採用(3)］→ base 除外＋CRLF 維持 → Ctrl+Z 1 回復元
    ctrl_home(&ed)?;
    alt_f7(&ed, false)?;
    wait_line(&ed, 2)?;
    alt_f7(&ed, false)?;
    wait_line(&ed, 8)?;
    git_menu(&ed, VK_3)?;
    let f_both = ed.wait("block 2 diff3 accept both", WAIT_MS, |f| {
        f.git.as_ref().is_some_and(|b| b.active_conflict_count == 1) && f.dirty()
    })?;
    ensure(
        f_both.eol() == "CRLF" && f_both.p.hash == fnv1a(after_both.as_bytes()),
        || {
            format!(
                "accept both (diff3) mismatch: eol {:?}, hash {:016x} (want {:016x})",
                f_both.eol(),
                f_both.p.hash,
                fnv1a(after_both.as_bytes())
            )
        },
    )?;
    ed.fg()?;
    input::chord(Mods::CTRL, VK_Z);
    ed.wait("undo both", WAIT_MS, |f| {
        f.git.as_ref().is_some_and(|b| b.active_conflict_count == 2)
            && f.p.hash == orig_hash
            && !f.dirty()
    })?;
    // (3) 2 つとも解決して保存し、ディスクの CRLF 内容が完全に一致することを検証
    ctrl_home(&ed)?;
    alt_f7(&ed, false)?;
    wait_line(&ed, 2)?;
    git_menu(&ed, VK_2)?;
    ed.wait("block 1 resolved", WAIT_MS, |f| {
        f.git.as_ref().is_some_and(|b| b.active_conflict_count == 1)
    })?;
    alt_f7(&ed, false)?;
    wait_line(&ed, 4)?;
    git_menu(&ed, VK_3)?;
    ed.wait("block 2 resolved", WAIT_MS, |f| {
        f.git.as_ref().is_some_and(|b| b.active_conflict_count == 0) && f.dirty()
    })?;
    ed.fg()?;
    input::chord(Mods::CTRL, VK_S);
    let f_saved = ed.wait("resolved file saved", WAIT_MS, |f| !f.dirty() && !f.busy())?;
    ensure(f_saved.eol() == "CRLF", || {
        format!("saved eol {:?}", f_saved.eol())
    })?;
    let on_disk =
        fs::read(d.join("conflict_crlf.txt")).map_err(|e| format!("read saved file: {e}"))?;
    ensure(on_disk == final_want.as_bytes(), || {
        format!(
            "saved disk bytes mismatch ({} bytes vs expected {} bytes)",
            on_disk.len(),
            final_want.len()
        )
    })?;
    ed.finish();
    Ok("Accept Incoming (2-way) & Accept Both (diff3, base dropped) preserved CRLF, each undone in 1 Ctrl+Z; saved disk bytes match exact CRLF output".into())
}

/// E383：コンフリクト外での解決は I-409、読み取り専用タブ（仮想差分タブ）での解決は I-006（ともに本文不変）
fn e383(g: &G) -> R {
    let d = g.env.std_repo("e383")?;
    put(&d, "a.txt", &format!("{}changed\n", lines("a", 10)))?;
    put(&d, "conflict.txt", &conflict_sample("\n"))?;
    let ed = g.launch(&d, &[])?;
    wait_git(&ed, "repo active", UPD_MS, |b| {
        b.active && b.dirty_count >= 1
    })?;
    // コンフリクト外の 1 行目で［現在の変更を採用(1)］→ I-409、本文不変
    open_file(&ed, &d.join("conflict.txt"))?;
    wait_git(&ed, "2 conflicts", UPD_MS, |b| b.active_conflict_count == 2)?;
    ctrl_home(&ed)?;
    let hash_before = ed.full()?.p.hash;
    git_menu(&ed, VK_1)?;
    wait_notice(&ed, "I-409")?;
    let after1 = ed.full()?;
    ensure(
        after1.p.hash == hash_before && !after1.dirty() && gi(&after1)?.active_conflict_count == 2,
        || format!("outside conflict changed content: {}", after1.brief()),
    )?;
    // 読み取り専用の仮想差分タブ上で［現在の変更を採用(1)］→ I-006、本文不変
    open_file(&ed, &d.join("a.txt"))?;
    ctrl_shift_d(&ed)?;
    let (f_diff, _) = wait_git(&ed, "diff tab opened", WAIT_MS, |b| {
        b.active_is_diff && b.diff_hunk_count >= 1
    })?;
    ensure(f_diff.ro(), || f_diff.brief())?;
    let diff_hash = f_diff.p.hash;
    git_menu(&ed, VK_1)?;
    wait_notice(&ed, "I-006")?;
    let after2 = ed.full()?;
    ensure(
        after2.p.hash == diff_hash && !after2.dirty() && gi(&after2)?.active_is_diff,
        || format!("read-only diff tab changed: {}", after2.brief()),
    )?;
    ed.finish();
    Ok("outside conflict -> I-409 (unchanged, 2 conflicts remain); read-only diff tab -> I-006 (unchanged)".into())
}

/// E384：追跡済み変更ファイルで［このファイルの変更を破棄(X)...］→ C-011 が出て Esc でキャンセル（ディスク・タブ不変）
fn e384(g: &G) -> R {
    let d = g.env.std_repo("e384")?;
    let modified_text = format!("{}modified\n", lines("a", 10));
    put(&d, "a.txt", &modified_text)?;
    let ed = g.launch(&d, &[])?;
    wait_git(&ed, "repo active with 1 change", UPD_MS, |b| {
        b.active && b.dirty_count == 1
    })?;
    open_file(&ed, &d.join("a.txt"))?;
    wait_git(&ed, "hunk ready", UPD_MS, |b| b.hunks >= 1)?;
    let tab_hash = ed.full()?.p.hash;
    let d0 = gb(&ed)?.discard_completed_count;
    git_menu(&ed, VK_X)?;
    dialog::answer(&ed.win, &ed.ide, "C-011", dialog::Answer::Esc)?;
    sleep(Duration::from_millis(400));
    no_dialog(&ed)?;
    let after = ed.full()?;
    let b = gi(&after)?;
    let on_disk = fs::read_to_string(d.join("a.txt")).map_err(|e| format!("read a.txt: {e}"))?;
    ensure(
        on_disk == modified_text
            && after.p.hash == tab_hash
            && !after.dirty()
            && b.discard_completed_count == d0
            && b.dirty_count == 1,
        || format!("cancel changed state: {} / {}", after.brief(), b.brief()),
    )?;
    ed.finish();
    Ok("C-011 appeared and Esc cancelled cleanly; disk file, tab hash, dirty_count=1 and discard_completed_count=0 unchanged".into())
}

/// E385：追跡済み変更ファイル（未保存編集あり＋差分タブ開いた状態）で C-011 承認（Alt+D）→ HEAD 復元・C-010 不出・差分タブ自動クローズ・I-411・終了後残存子プロセス 0
fn e385(g: &G) -> R {
    let d = g.env.std_repo("e385")?;
    let head_text = lines("a", 10);
    let disk_mod = format!("{head_text}disk change\n");
    put(&d, "a.txt", &disk_mod)?;
    let mut ed = g.launch(&d, &[])?;
    wait_git(&ed, "repo active with 1 change", UPD_MS, |b| {
        b.active && b.dirty_count == 1
    })?;
    open_file(&ed, &d.join("a.txt"))?;
    wait_git(&ed, "hunk ready", UPD_MS, |b| b.hunks >= 1)?;
    // 該当ファイルの差分タブも開いた状態にする
    ctrl_shift_d(&ed)?;
    wait_git(&ed, "diff tab opened", WAIT_MS, |b| {
        b.active_is_diff && b.diff_hunk_count >= 1
    })?;
    ed.click_tab_named("a.txt", input::Button::Left)?;
    ed.wait("a.txt active", WAIT_MS, |f| f.is_active("a.txt"))?;
    // 未保存編集を追加
    ctrl_home(&ed)?;
    ed.fg()?;
    input::type_text("unsaved ");
    let f_dirty = ed.wait("a.txt dirty", WAIT_MS, |f| f.dirty())?;
    ensure(
        f_dirty.tabs.iter().any(|t| t.name.contains("（差分）")),
        || f_dirty.tabs_brief(),
    )?;
    // 変更破棄 → C-011 で Alt+D 承認
    git_menu(&ed, VK_X)?;
    confirm_c011(&ed)?;
    let f1 = ed.wait("discard completed with I-411", WAIT_MS, |f| {
        f.notice.as_deref() == Some("I-411")
            && f.git
                .as_ref()
                .is_some_and(|b| b.discard_completed_count == 1)
            && !f.dirty()
            && !f.tabs.iter().any(|t| t.name.contains("（差分）"))
    })?;
    let head_hash = fnv1a(head_text.as_bytes());
    ensure(f1.p.hash == head_hash, || {
        format!(
            "tab content did not revert to HEAD (hash {:016x}, want {:016x})",
            f1.p.hash, head_hash
        )
    })?;
    let on_disk = fs::read_to_string(d.join("a.txt")).map_err(|e| format!("read a.txt: {e}"))?;
    ensure(on_disk == head_text, || {
        format!("disk file did not revert to HEAD ({} bytes)", on_disk.len())
    })?;
    let (_, ms_clear) = wait_git(&ed, "status and gutter cleared", UPD_MS, |b| {
        b.active
            && b.dirty_count == 0
            && b.status_text == "main"
            && b.hunks == 0
            && b.discard_completed_count == 1
    })?;
    // 外部変更競合バー（C-010）が出ない
    ed.never("external conflict bar C-010 appeared", QUIET_MS, |f| {
        f.conflict_bar.is_some_and(|c| c.visible)
    })?;
    no_dialog(&ed)?;
    // IDE 終了後に残存子プロセス 0
    let pid = ed.ide.pid;
    let closed = dialog::close_ide(&mut ed.ide, &ed.win);
    sleep(Duration::from_millis(ORPHAN_MS));
    let alive = proc::list_processes().iter().any(|(p, _, _)| *p == pid);
    let left: Vec<String> = descendants_of(pid)
        .into_iter()
        .map(|(p, n)| format!("{n}({p})"))
        .collect();
    ensure(closed && !alive && left.is_empty(), || {
        format!("closed {closed}, ide alive {alive}, leftover children {left:?}")
    })?;
    Ok(format!(
        "discard_completed_count 1, disk & tab reverted to HEAD (dirty cleared), diff tab auto-closed, I-411 shown, no C-010, status/gutter cleared in {ms_clear:.0} ms; 0 leftover children after exit"
    ))
}

/// E386：未追跡・変更なし・実マージ競合ファイルでの破棄はダイアログなし I-410、ダークテーマ追従、ターミナル専用ウィンドウ非波及
fn e386(g: &G) -> R {
    let e = g.env;
    let d = e.std_repo("e386")?;
    // 実マージ競合（c.txt）を用意
    put(&d, "c.txt", &lines("c", 6))?;
    e.git(&d, &["add", "c.txt"])?;
    e.git(&d, &["commit", "-q", "-m", "add c"])?;
    e.git(&d, &["checkout", "-q", "-b", "other"])?;
    put(&d, "c.txt", &lines("c", 6).replace("c 03", "c 03 other"))?;
    e.git(&d, &["commit", "-q", "-a", "-m", "other"])?;
    e.git(&d, &["checkout", "-q", "main"])?;
    put(&d, "c.txt", &lines("c", 6).replace("c 03", "c 03 main"))?;
    e.git(&d, &["commit", "-q", "-a", "-m", "main"])?;
    let (code, _) = e.git_raw(&d, &["merge", "other"])?;
    ensure(code == 1, || {
        format!("fixture: merge exit {code}, want 1 (conflict)")
    })?;
    // 未追跡（u.txt）と追加・削除両方が出る変更済み（a.txt）を追加（b.txt は変更なし）
    put(&d, "u.txt", "untracked\n")?;
    put(&d, "a.txt", &lines("a", 10).replace("a 03", "a 03 changed"))?;

    // (1) 未追跡・変更なし・競合ファイルで破棄 → ダイアログなし I-410 ＋ (2) ダークテーマ追従
    let area = DataArea::new()?;
    let ed = g.launch(&d, &[area.env()])?;
    wait_git(&ed, "merge repo active", UPD_MS, |b| {
        b.active && b.operation == "merge" && b.dirty_count >= 2
    })?;
    for (idx, name) in ["u.txt", "b.txt", "c.txt"].into_iter().enumerate() {
        if idx > 0 {
            wait_notice_clear(&ed)?;
        }
        open_file(&ed, &d.join(name))?;
        git_menu(&ed, VK_X)?;
        wait_notice(&ed, "I-410")?;
        no_dialog(&ed)?;
        let b = gb(&ed)?;
        ensure(b.discard_completed_count == 0, || {
            format!("{name} should not be discarded: {}", b.brief())
        })?;
    }
    // c.txt（実マージ競合ファイル）が開いている状態でダークテーマへ切替 → ダークのコンフリクト強調色
    wait_git(&ed, "c.txt conflict detected", UPD_MS, |b| {
        b.active_conflict_count == 1
    })?;
    set_theme(&ed, "ダーク")?;
    ed.wait("dark theme applied", WAIT_MS, |f| {
        f.settings.as_ref().is_some_and(|s| s.dark)
    })?;
    sleep(Duration::from_millis(300));
    let dk_marker = wait_editor_bg(
        &ed,
        "dark conflict_marker_bg",
        conflict_marker_bg(&DARK),
        2_000,
    )?;
    let dk_cur = wait_editor_bg(
        &ed,
        "dark conflict_current_bg",
        conflict_current_bg(&DARK),
        2_000,
    )?;
    let dk_inc = wait_editor_bg(
        &ed,
        "dark conflict_incoming_bg",
        conflict_incoming_bg(&DARK),
        2_000,
    )?;
    // ダークテーマのまま a.txt の差分タブを開く → ダークの差分背景色
    open_file(&ed, &d.join("a.txt"))?;
    ctrl_shift_d(&ed)?;
    wait_git(&ed, "dark diff tab opened", WAIT_MS, |b| {
        b.active_is_diff && b.diff_hunk_count >= 1
    })?;
    let dk_add = wait_editor_bg(&ed, "dark diff_add_bg", diff_add_bg(&DARK), 2_000)?;
    let dk_del = wait_editor_bg(&ed, "dark diff_del_bg", diff_del_bg(&DARK), 2_000)?;
    if let Ok((shot, _)) = ed.capture() {
        ed.save_shot("E386-dark", &shot);
    }
    ed.finish();

    // (3) ターミナル専用ウィンドウに［Git(G)］メニューおよび Git ショートカットが波及しない
    let ds = d.to_string_lossy().into_owned();
    let base = e.ide_env();
    let mut env: Vec<(&str, &str)> = vec![(THEME_ENV, "light")];
    env.extend(base.iter().map(|(k, v)| (k.as_str(), v.as_str())));
    let ide = proc::launch_term_window(g.exe, &ds, &env)?;
    let tw = term_ed(ide, g.shots)?;
    tw.wait("terminal window answers", WAIT_MS, |f| f.git.is_some())?;
    tw.fg()?;
    if alt_g_is_free() {
        input::chord(Mods::ALT, VK_G);
    } else {
        input::tap(VK_MENU);
        sleep(Duration::from_millis(80));
        input::tap(VK_G);
    }
    let git_popup_opened = tw.wait_popup(true, 400);
    input::tap(VK_ESCAPE);
    sleep(Duration::from_millis(100));
    input::chord(Mods::CTRL_SHIFT, VK_D);
    input::chord(Mods::ALT, VK_F7);
    sleep(Duration::from_millis(500));
    let tb = gb(&tw)?;
    let kids: Vec<u32> = descendants_of(tw.ide.pid).iter().map(|x| x.0).collect();
    let mut tw = tw;
    let closed = dialog::close_ide(&mut tw.ide, &tw.win);
    for pid in kids {
        let _ = crate::e2e_term::kill_pid(pid);
    }
    ensure(
        !git_popup_opened
            && tb.runner_calls == 0
            && !tb.active
            && !tb.active_is_diff
            && tb.active_conflict_count == 0
            && tb.status_text.is_empty(),
        || {
            format!(
                "terminal window leaked Git (popup {git_popup_opened}): {}",
                tb.brief()
            )
        },
    )?;
    Ok(format!(
        "untracked/clean/conflict discard -> I-410 (no dialog); dark theme pixels: conflict ({dk_marker}/{dk_cur}/{dk_inc}), diff ({dk_add}/{dk_del}); terminal-only window has no Git menu (closed {closed})"
    ))
}

// ---------------------------------------------------------------------------------------------
// 単位 #23（T028〜T031）：E387〜E398（ソース管理パネル・ステージング・コミット・ブランチ切替）

/// E387（US1）：パネル表示・切替（Ctrl+Shift+G / Ctrl+Shift+E / Ctrl+B）とグループ別件数
fn e387(g: &G) -> R {
    let e = g.env;
    let d = e.std_repo("e387")?;
    put(&d, "staged.txt", "staged\n")?;
    e.git(&d, &["add", "staged.txt"])?;
    put(&d, "a.txt", &format!("{}changed\n", lines("a", 10)))?;
    put(&d, "u.txt", "untracked\n")?;
    let ed = g.launch(&d, &[])?;
    let (f0, _) = wait_git(&ed, "repo active with 3 changes", UPD_MS, |b| {
        b.active && b.dirty_count == 3
    })?;
    let b0 = gi(&f0)?;
    ensure(!b0.sidebar_sc, || {
        format!("startup sidebar_sc should be false: {}", b0.brief())
    })?;
    // Ctrl+Shift+G → ソース管理パネルへ切替・フォーカス・件数確認
    ctrl_shift_g(&ed)?;
    let (f1, ms_open) = wait_git(&ed, "source control opened and focused", WAIT_MS, |b| {
        b.sidebar_sc && b.sc_focused
    })?;
    let b1 = gi(&f1)?;
    ensure(
        b1.staged_count == 1 && b1.unstaged_count == 2 && b1.conflict_count == 0,
        || format!("unexpected section counts: {}", b1.brief()),
    )?;
    // Ctrl+B 2 回でサイドバーを非表示 → ソース管理パネルのまま再表示
    ed.fg()?;
    input::chord(Mods::CTRL, VK_B);
    wait_git(&ed, "sidebar hidden via Ctrl+B", WAIT_MS, |b| !b.sidebar_sc)?;
    ed.fg()?;
    input::chord(Mods::CTRL, VK_B);
    wait_git(&ed, "sidebar restored via Ctrl+B", WAIT_MS, |b| {
        b.sidebar_sc && b.staged_count == 1 && b.unstaged_count == 2
    })?;
    // Ctrl+Shift+E → ファイルツリー（エクスプローラー）へ戻す
    ctrl_shift_e(&ed)?;
    let (f2, _) = wait_git(&ed, "switched back to explorer", WAIT_MS, |b| {
        !b.sidebar_sc && !b.sc_focused
    })?;
    ensure(f2.tree.as_ref().is_some_and(|t| t.rect[2] > 0.0), || {
        "explorer tree is not visible after Ctrl+Shift+E".to_string()
    })?;
    ed.finish();
    Ok(format!(
        "startup sidebar_sc=false; Ctrl+Shift+G opened in {ms_open:.0} ms (staged 1, unstaged 2, conflict 0); Ctrl+B hid & restored cleanly; Ctrl+Shift+E returned to explorer"
    ))
}

/// E388（US1）：非 Git フォルダ・`git.status = false` 時のソース管理パネル案内表示（エラーダイアログなし）
fn e388(g: &G) -> R {
    let e = g.env;
    // (1) 非 Git フォルダ
    let plain = e.dir("e388-plain");
    put(&plain, "p.txt", "plain\n")?;
    {
        let ed = g.launch(&plain, &[])?;
        sleep(Duration::from_millis(800));
        ctrl_shift_g(&ed)?;
        let (f, _) = wait_git(&ed, "non-git SC opened", WAIT_MS, |b| {
            b.sidebar_sc && b.sc_focused
        })?;
        let b = gi(&f)?;
        ensure(
            !b.active && b.staged_count == 0 && b.unstaged_count == 0 && b.conflict_count == 0,
            || format!("non-git SC state wrong: {}", b.brief()),
        )?;
        no_dialog(&ed)?;
        ed.finish();
    }
    // (2) git.status = false
    let d = e.std_repo("e388-disabled")?;
    put(&d, "a.txt", &format!("{}changed\n", lines("a", 10)))?;
    {
        let area = DataArea::new()?;
        SettingsFile::in_dir(&area.path().join(APP_DIR)).write(b"[git]\nstatus = false\n")?;
        let ed = g.launch(&d, &[area.env()])?;
        sleep(Duration::from_millis(800));
        ctrl_shift_g(&ed)?;
        let (f, _) = wait_git(&ed, "disabled SC opened", WAIT_MS, |b| {
            b.sidebar_sc && b.sc_focused
        })?;
        sleep(Duration::from_millis(400));
        let b = gi(&f)?;
        let b_after = gb(&ed)?;
        ensure(
            !b.enabled && !b.active && b_after.runner_calls == 0 && !b_after.active,
            || format!("git.status=false SC state wrong: {}", b_after.brief()),
        )?;
        no_dialog(&ed)?;
        ed.finish();
    }
    Ok("non-git folder -> sidebar_sc=true, active=false, no dialog; git.status=false -> sidebar_sc=true, enabled=false, runner_calls=0, no dialog".into())
}

/// E389（US1）：同一ファイル（MM）のステージ差分・作業差分タブ併存と O キーによる元ファイル表示
fn e389(g: &G) -> R {
    let e = g.env;
    let d = e.std_repo("e389")?;
    put(&d, "both.txt", &lines("both", 8))?;
    e.git(&d, &["add", "both.txt"])?;
    e.git(&d, &["commit", "-q", "-m", "add both"])?;
    // ステージ変更＋作業ツリー変更（MM）
    let staged_text = lines("both", 8).replace("both 02", "both 02 staged");
    put(&d, "both.txt", &staged_text)?;
    e.git(&d, &["add", "both.txt"])?;
    let work_text = staged_text.replace("both 06", "both 06 work");
    put(&d, "both.txt", &work_text)?;
    let ed = g.launch(&d, &[])?;
    wait_git(&ed, "MM state recognized", UPD_MS, |b| {
        b.active && b.staged_count == 1 && b.unstaged_count == 1
    })?;
    // 1 つ目（Staged の both.txt）で Enter → ステージ差分タブ
    ctrl_shift_g(&ed)?;
    wait_git(&ed, "SC focused (staged)", WAIT_MS, |b| {
        b.sidebar_sc && b.sc_focused
    })?;
    ed.fg()?;
    input::tap(VK_RETURN);
    let f1 = ed.wait("staged diff tab opened", WAIT_MS, |f| {
        f.git
            .as_ref()
            .is_some_and(|b| b.active_is_diff && b.diff_hunk_count >= 1)
            && f.active_tab()
                .is_some_and(|t| t.name.contains("ステージ差分"))
    })?;
    let tabs_after_staged = f1.tabs.len();
    // ソース管理へ戻り ↓ で Unstaged の both.txt を選んで Enter → 作業差分タブが別タブで併存
    ctrl_shift_g(&ed)?;
    wait_git(&ed, "SC focused (for unstaged)", WAIT_MS, |b| {
        b.sidebar_sc && b.sc_focused
    })?;
    ed.fg()?;
    input::tap(VK_DOWN);
    sleep(Duration::from_millis(80));
    input::tap(VK_RETURN);
    let f2 = ed.wait("unstaged diff tab coexists", WAIT_MS, |f| {
        f.tabs.len() == tabs_after_staged + 1
            && f.git
                .as_ref()
                .is_some_and(|b| b.active_is_diff && b.diff_hunk_count >= 1)
            && f.active_tab().is_some_and(|t| t.name.contains("作業差分"))
    })?;
    ensure(
        f2.tabs.iter().any(|t| t.name.contains("ステージ差分"))
            && f2.tabs.iter().any(|t| t.name.contains("作業差分")),
        || format!("both diff tabs should coexist: {}", f2.tabs_brief()),
    )?;
    // ソース管理へ戻り O キー → 実ファイル both.txt を開く
    ctrl_shift_g(&ed)?;
    wait_git(&ed, "SC focused (for open file)", WAIT_MS, |b| {
        b.sidebar_sc && b.sc_focused
    })?;
    ed.fg()?;
    input::tap(VK_O);
    let f3 = ed.wait("source file opened via O", WAIT_MS, |f| {
        f.is_active("both.txt") && !f.busy() && f.git.as_ref().is_some_and(|b| !b.active_is_diff)
    })?;
    ed.finish();
    Ok(format!(
        "MM file: staged & unstaged diff tabs coexisted (tabs {} -> {}); O key opened real file (active_is_diff=false, tabs {})",
        tabs_after_staged,
        f2.tabs.len(),
        f3.tabs.len()
    ))
}

/// E390（US2）：パネルからのファイル単位ステージ／アンステージ（Space）と実 git 状態の照合
fn e390(g: &G) -> R {
    let e = g.env;
    let d = e.dir("e390");
    fs::create_dir_all(&d).map_err(|x| format!("create: {x}"))?;
    e.git(&d, &["init", "-q", "-b", "main"])?;
    e.git(&d, &["config", "core.autocrlf", "false"])?;
    put(&d, "a.txt", &lines("a", 8))?;
    e.git(&d, &["add", "a.txt"])?;
    e.git(&d, &["commit", "-q", "-m", "init"])?;
    put(&d, "a.txt", &format!("{}mod\n", lines("a", 8)))?;
    put(&d, "b.txt", "untracked\n")?;

    let ed = g.launch(&d, &[])?;
    wait_git(&ed, "2 unstaged changes", UPD_MS, |b| {
        b.active && b.staged_count == 0 && b.unstaged_count == 2
    })?;
    ctrl_shift_g(&ed)?;
    wait_git(&ed, "SC focused", WAIT_MS, |b| b.sidebar_sc && b.sc_focused)?;
    // Space で先頭エントリ（a.txt）をステージ
    ed.fg()?;
    input::tap(VK_SPACE);
    let (f1, ms_stage) = wait_git(&ed, "staged 1 file", WAIT_MS, |b| {
        b.stage_ops_completed >= 1 && b.staged_count == 1 && b.unstaged_count == 1
    })?;
    let cached_after_stage = e.git(&d, &["diff", "--cached", "--name-only"])?;
    ensure(cached_after_stage == "a.txt", || {
        format!(
            "git index mismatch after stage (lines {})",
            cached_after_stage.lines().count()
        )
    })?;
    // 先頭（Staged の a.txt）を選んで Space でアンステージ
    ed.fg()?;
    input::tap(VK_HOME);
    sleep(Duration::from_millis(80));
    input::tap(VK_SPACE);
    let (f2, ms_unstage) = wait_git(&ed, "unstaged 1 file", WAIT_MS, |b| {
        b.stage_ops_completed >= 2 && b.staged_count == 0 && b.unstaged_count == 2
    })?;
    let cached_after_unstage = e.git(&d, &["diff", "--cached", "--name-only"])?;
    let work_after_unstage = e.git(&d, &["diff", "--name-only"])?;
    let untracked_after_unstage = e.git(&d, &["ls-files", "--others", "--exclude-standard"])?;
    ensure(
        cached_after_unstage.is_empty()
            && work_after_unstage == "a.txt"
            && untracked_after_unstage == "b.txt",
        || {
            format!(
                "git status mismatch after unstage (cached {}, work {}, untracked {})",
                cached_after_unstage.lines().count(),
                work_after_unstage.lines().count(),
                untracked_after_unstage.lines().count()
            )
        },
    )?;
    let (ops1, ops2) = (gi(&f1)?.stage_ops_completed, gi(&f2)?.stage_ops_completed);
    ed.finish();
    Ok(format!(
        "Space stage ({ms_stage:.0} ms, ops={ops1}, 1/1) & unstage ({ms_unstage:.0} ms, ops={ops2}, 0/2) verified against git index/worktree"
    ))
}

/// E391（US2）：一括ステージ／アンステージ（初期コミット前の unborn HEAD 対応）およびメニュー単体操作
fn e391(g: &G) -> R {
    let e = g.env;
    // (a) 初期コミット前（unborn HEAD）で一括ステージ(E) → 一括アンステージ(L)
    let d1 = e.dir("e391-init");
    fs::create_dir_all(&d1).map_err(|x| format!("create: {x}"))?;
    e.git(&d1, &["init", "-q", "-b", "main"])?;
    e.git(&d1, &["config", "core.autocrlf", "false"])?;
    put(&d1, "f1.txt", "one\n")?;
    put(&d1, "f2.txt", "two\n")?;
    {
        let ed = g.launch(&d1, &[])?;
        wait_git(&ed, "unborn HEAD with 2 untracked", UPD_MS, |b| {
            b.active && b.initial && b.staged_count == 0 && b.unstaged_count == 2
        })?;
        git_menu(&ed, VK_E)?;
        wait_git(&ed, "stage all on unborn HEAD", WAIT_MS, |b| {
            b.stage_ops_completed >= 1 && b.staged_count == 2 && b.unstaged_count == 0
        })?;
        git_menu(&ed, VK_L)?;
        wait_git(&ed, "unstage all on unborn HEAD", WAIT_MS, |b| {
            b.stage_ops_completed >= 2 && b.staged_count == 0 && b.unstaged_count == 2
        })?;
        let cached = e.git(&d1, &["diff", "--cached", "--name-only"])?;
        let untracked = e.git(&d1, &["ls-files", "--others", "--exclude-standard"])?;
        ensure(cached.is_empty() && untracked.lines().count() == 2, || {
            format!(
                "unborn HEAD unstage-all mismatch (cached {}, untracked {})",
                cached.lines().count(),
                untracked.lines().count()
            )
        })?;
        ed.finish();
    }
    // (b) 通常リポジトリでアクティブタブの単体ステージ(A) → アンステージ(U)
    let d2 = e.std_repo("e391-norm")?;
    put(&d2, "a.txt", &format!("{}mod\n", lines("a", 10)))?;
    {
        let ed = g.launch(&d2, &[])?;
        wait_git(&ed, "normal repo 1 unstaged", UPD_MS, |b| {
            b.active && !b.initial && b.staged_count == 0 && b.unstaged_count == 1
        })?;
        open_file(&ed, &d2.join("a.txt"))?;
        git_menu(&ed, VK_A)?;
        wait_git(&ed, "menu stage active file", WAIT_MS, |b| {
            b.stage_ops_completed >= 1 && b.staged_count == 1 && b.unstaged_count == 0
        })?;
        git_menu(&ed, VK_U)?;
        wait_git(&ed, "menu unstage active file", WAIT_MS, |b| {
            b.stage_ops_completed >= 2 && b.staged_count == 0 && b.unstaged_count == 1
        })?;
        let cached = e.git(&d2, &["diff", "--cached", "--name-only"])?;
        let work = e.git(&d2, &["diff", "--name-only"])?;
        ensure(cached.is_empty() && work == "a.txt", || {
            format!(
                "menu single unstage mismatch (cached {}, work {})",
                cached.lines().count(),
                work.lines().count()
            )
        })?;
        ed.finish();
    }
    Ok("unborn HEAD Alt+G E/L staged 2/0 then unstaged 0/2; normal repo Alt+G A/U staged 1/0 then unstaged 0/1".into())
}

/// E392（US2）：パネルからの変更破棄確認（未追跡 I-410 ガード・C-011 キャンセル・C-011 承認で作業ツリーのみ破棄しステージ済み保持：A-001）
fn e392(g: &G) -> R {
    let e = g.env;
    let d = e.dir("e392");
    fs::create_dir_all(&d).map_err(|x| format!("create: {x}"))?;
    e.git(&d, &["init", "-q", "-b", "main"])?;
    e.git(&d, &["config", "core.autocrlf", "false"])?;
    let head_text = lines("t", 6);
    put(&d, "tracked.txt", &head_text)?;
    e.git(&d, &["add", "tracked.txt"])?;
    e.git(&d, &["commit", "-q", "-m", "init"])?;
    // tracked.txt を MM（ステージ済み + 作業ツリー編集）にして VS Code 同等のインデックス基準破棄も検証する
    let staged_text = format!("{head_text}staged\n");
    let mod_text = format!("{staged_text}worktree\n");
    let untracked_text = "untracked\n";
    put(&d, "tracked.txt", &staged_text)?;
    e.git(&d, &["add", "tracked.txt"])?;
    put(&d, "tracked.txt", &mod_text)?;
    put(&d, "new.txt", untracked_text)?;

    let ed = g.launch(&d, &[])?;
    wait_git(&ed, "1 staged + 2 unstaged entries", UPD_MS, |b| {
        b.active && b.staged_count == 1 && b.unstaged_count == 2
    })?;
    ctrl_shift_g(&ed)?;
    wait_git(&ed, "SC focused", WAIT_MS, |b| b.sidebar_sc && b.sc_focused)?;
    // 先頭行は Staged の tracked.txt → Delete でダイアログなし I-410
    ed.fg()?;
    input::tap(VK_DELETE);
    wait_notice(&ed, "I-410")?;
    no_dialog(&ed)?;
    // ↓ で Unstaged 先頭の new.txt（未追跡）→ Delete でダイアログなし I-410
    ed.fg()?;
    input::tap(VK_DOWN);
    sleep(Duration::from_millis(80));
    input::tap(VK_DELETE);
    wait_notice(&ed, "I-410")?;
    no_dialog(&ed)?;
    ensure(gb(&ed)?.discard_completed_count == 0, || {
        "staged/untracked Delete incremented discard_completed_count".into()
    })?;
    // ↓ で Unstaged の tracked.txt（MM）を選択 → Delete → C-011 を Esc キャンセル（ハッシュ不変）
    ed.fg()?;
    input::tap(VK_DOWN);
    sleep(Duration::from_millis(80));
    input::tap(VK_DELETE);
    dialog::answer(&ed.win, &ed.ide, "C-011", dialog::Answer::Esc)?;
    sleep(Duration::from_millis(300));
    no_dialog(&ed)?;
    let disk_after_cancel =
        fs::read(d.join("tracked.txt")).map_err(|e| format!("read tracked: {e}"))?;
    ensure(
        fnv1a(&disk_after_cancel) == fnv1a(mod_text.as_bytes())
            && gb(&ed)?.discard_completed_count == 0,
        || "cancel changed tracked file or discard count".into(),
    )?;
    // 再度 Delete → C-011 を Alt+D 承認 → インデックス（staged_text）へ復元・staged_count == 1 保持・unstaged_count == 1・new.txt 無傷
    ed.fg()?;
    input::tap(VK_DELETE);
    confirm_c011(&ed)?;
    wait_git(&ed, "panel worktree discard completed", WAIT_MS, |b| {
        b.discard_completed_count == 1 && b.staged_count == 1 && b.unstaged_count == 1
    })?;
    let disk_after_ok =
        fs::read(d.join("tracked.txt")).map_err(|e| format!("read tracked: {e}"))?;
    let disk_untracked = fs::read(d.join("new.txt")).map_err(|e| format!("read untracked: {e}"))?;
    ensure(
        fnv1a(&disk_after_ok) == fnv1a(staged_text.as_bytes())
            && fnv1a(&disk_untracked) == fnv1a(untracked_text.as_bytes()),
        || {
            "after panel discard: tracked did not match staged index content or untracked was altered".into()
        },
    )?;
    ed.finish();
    Ok("staged/untracked Delete -> I-410 (no dialog); MM C-011 Esc -> hash unchanged (discards 0); MM C-011 Alt+D -> reverted worktree to index preserving staged (discards 1, staged 1, unstaged 1, untracked intact)".into())
}

/// E393（US3）：コミット作成（日本語含むメッセージ・Ctrl+Enter）と自動同期・実 git log 検証
fn e393(g: &G) -> R {
    let e = g.env;
    let d = e.std_repo("e393")?;
    e.git(&d, &["config", "user.name", "ulide-e2e"])?;
    e.git(&d, &["config", "user.email", "e2e@example.invalid"])?;
    e.git(&d, &["config", "commit.gpgsign", "false"])?;
    put(&d, "a.txt", &format!("{}committed\n", lines("a", 10)))?;
    e.git(&d, &["add", "a.txt"])?;

    let ed = g.launch(&d, &[])?;
    wait_git(&ed, "1 staged change", UPD_MS, |b| {
        b.active && b.staged_count == 1 && b.unstaged_count == 0
    })?;
    git_menu(&ed, VK_M)?;
    wait_git(&ed, "commit input focused", WAIT_MS, |b| {
        b.sidebar_sc && b.sc_focused && b.sc_input_focused
    })?;
    let msg = "feat: 日本語テスト commit";
    let msg_chars = msg.chars().count();
    ed.fg()?;
    input::type_text(msg);
    wait_git(&ed, "commit message typed", WAIT_MS, |b| {
        b.commit_chars == msg_chars
    })?;
    ed.fg()?;
    input::chord(Mods::CTRL, VK_RETURN);
    wait_notice(&ed, "I-417")?;
    let (_, ms_sync) = wait_git(&ed, "commit synced", WAIT_MS, |b| {
        b.commits_completed == 1 && b.commit_chars == 0 && b.staged_count == 0 && b.dirty_count == 0
    })?;
    let head_subj = e.git(
        &d,
        &[
            "-c",
            "i18n.logOutputEncoding=utf-8",
            "log",
            "-1",
            "--format=%s",
        ],
    )?;
    ensure(fnv1a(head_subj.as_bytes()) == fnv1a(msg.as_bytes()), || {
        format!(
            "git log subject hash mismatch (got {} chars h={:016x}, want {} chars h={:016x})",
            head_subj.chars().count(),
            fnv1a(head_subj.as_bytes()),
            msg_chars,
            fnv1a(msg.as_bytes())
        )
    })?;
    ed.finish();
    Ok(format!(
        "Alt+G M -> typed {msg_chars} chars -> Ctrl+Enter: I-417, commits_completed=1, commit_chars=0, staged=0, dirty=0 ({ms_sync:.0} ms); git log subject hash matched ({:016x})",
        fnv1a(msg.as_bytes())
    ))
}

/// E394（US3）：コミット事前検証（空メッセージ I-414・ステージ 0 件 I-415・コンフリクト中 I-416）
fn e394(g: &G) -> R {
    let e = g.env;
    // (a) 空メッセージ → I-414
    {
        let d = e.std_repo("e394-empty")?;
        put(&d, "a.txt", &format!("{}staged\n", lines("a", 10)))?;
        e.git(&d, &["add", "a.txt"])?;
        let ed = g.launch(&d, &[])?;
        wait_git(&ed, "1 staged", UPD_MS, |b| b.active && b.staged_count == 1)?;
        git_menu(&ed, VK_M)?;
        wait_git(&ed, "commit input focused", WAIT_MS, |b| {
            b.sidebar_sc && b.sc_input_focused
        })?;
        ed.fg()?;
        input::chord(Mods::CTRL, VK_RETURN);
        wait_notice(&ed, "I-414")?;
        let b = gb(&ed)?;
        ensure(b.commits_completed == 0 && b.staged_count == 1, || {
            b.brief()
        })?;
        no_dialog(&ed)?;
        ed.finish();
    }
    // (b) ステージ 0 件 → I-415 かつ入力 3 文字保持
    {
        let d = e.std_repo("e394-nostaged")?;
        put(&d, "a.txt", &format!("{}unstaged\n", lines("a", 10)))?;
        let ed = g.launch(&d, &[])?;
        wait_git(&ed, "unstaged only", UPD_MS, |b| {
            b.active && b.staged_count == 0 && b.unstaged_count == 1
        })?;
        git_menu(&ed, VK_M)?;
        wait_git(&ed, "commit input focused", WAIT_MS, |b| {
            b.sidebar_sc && b.sc_input_focused
        })?;
        ed.fg()?;
        input::type_text("msg");
        wait_git(&ed, "3 chars typed", WAIT_MS, |b| b.commit_chars == 3)?;
        ed.fg()?;
        input::chord(Mods::CTRL, VK_RETURN);
        wait_notice(&ed, "I-415")?;
        let b = gb(&ed)?;
        ensure(b.commits_completed == 0 && b.commit_chars == 3, || {
            b.brief()
        })?;
        no_dialog(&ed)?;
        ed.finish();
    }
    // (c) コンフリクト中 → I-416
    {
        let d = e.std_repo("e394-conflict")?;
        put(&d, "c.txt", &lines("c", 6))?;
        e.git(&d, &["add", "c.txt"])?;
        e.git(&d, &["commit", "-q", "-m", "add c"])?;
        e.git(&d, &["checkout", "-q", "-b", "other"])?;
        put(&d, "c.txt", &lines("c", 6).replace("c 03", "c 03 other"))?;
        e.git(&d, &["commit", "-q", "-a", "-m", "other"])?;
        e.git(&d, &["checkout", "-q", "main"])?;
        put(&d, "c.txt", &lines("c", 6).replace("c 03", "c 03 main"))?;
        e.git(&d, &["commit", "-q", "-a", "-m", "main"])?;
        let (code, _) = e.git_raw(&d, &["merge", "other"])?;
        ensure(code == 1, || format!("fixture: merge exit {code}, want 1"))?;
        let ed = g.launch(&d, &[])?;
        wait_git(&ed, "merge conflict active", UPD_MS, |b| {
            b.active && b.conflict_count >= 1
        })?;
        git_menu(&ed, VK_M)?;
        wait_git(&ed, "commit input focused", WAIT_MS, |b| {
            b.sidebar_sc && b.sc_input_focused
        })?;
        ed.fg()?;
        input::type_text("msg");
        wait_git(&ed, "3 chars typed", WAIT_MS, |b| b.commit_chars == 3)?;
        ed.fg()?;
        input::chord(Mods::CTRL, VK_RETURN);
        wait_notice(&ed, "I-416")?;
        let b = gb(&ed)?;
        ensure(b.commits_completed == 0 && b.commit_chars == 3, || {
            b.brief()
        })?;
        no_dialog(&ed)?;
        ed.finish();
    }
    Ok("empty message -> I-414 (commits 0); no staged -> I-415 (commits 0, commit_chars=3 preserved); merge conflict -> I-416 (commits 0, commit_chars=3 preserved)".into())
}

/// E395（US3）：`user.name` 未設定時のコミット失敗（E-404 ダイアログ）と入力・ステージ保持
fn e395(g: &G) -> R {
    let e = g.env;
    // std_repo はローカル .git/config に user.name / user.email を書かない（env.ide_env() はシステム・グローバル設定を遮断）
    let d = e.std_repo("e395")?;
    put(&d, "a.txt", &format!("{}staged\n", lines("a", 10)))?;
    e.git(&d, &["add", "a.txt"])?;

    let ed = g.launch(&d, &[])?;
    wait_git(&ed, "1 staged change", UPD_MS, |b| {
        b.active && b.staged_count == 1
    })?;
    git_menu(&ed, VK_M)?;
    wait_git(&ed, "commit input focused", WAIT_MS, |b| {
        b.sidebar_sc && b.sc_input_focused
    })?;
    ed.fg()?;
    input::type_text("keep-me");
    wait_git(&ed, "7 chars typed", WAIT_MS, |b| b.commit_chars == 7)?;
    ed.fg()?;
    input::chord(Mods::CTRL, VK_RETURN);
    dialog::answer(&ed.win, &ed.ide, "E-404", dialog::Answer::Enter)?;
    sleep(Duration::from_millis(200));
    no_dialog(&ed)?;
    let b = gb(&ed)?;
    ensure(
        b.commits_completed == 0 && b.staged_count == 1 && b.commit_chars == 7,
        || format!("commit failure did not preserve state: {}", b.brief()),
    )?;
    ed.finish();
    Ok("missing user.name/email -> E-404 shown and dismissed; commits_completed=0, staged_count=1, commit_chars=7 preserved".into())
}

/// E396（US4）：ステータスバークリック起動・絞り込み・既存ブランチ切替・I-418・差分タブ自動クローズ
fn e396(g: &G) -> R {
    let e = g.env;
    let d = e.std_repo("e396")?;
    e.git(&d, &["branch", "feature/alpha"])?;
    // main と feature/alpha で同一コミットの a.txt を変更 → 差分タブを開いたまま競合なく切替できる
    put(&d, "a.txt", &format!("{}diff-check\n", lines("a", 10)))?;

    let ed = g.launch(&d, &[])?;
    wait_git(&ed, "main active with 1 change", UPD_MS, |b| {
        b.active && b.branch == "main" && b.dirty_count == 1
    })?;
    open_file(&ed, &d.join("a.txt"))?;
    focus_editor(&ed)?;
    ctrl_shift_d(&ed)?;
    let (f_diff, _) = wait_git(
        &ed,
        "diff tab opened and status_git_rect painted",
        WAIT_MS,
        |b| {
            b.active_is_diff
                && b.diff_hunk_count >= 1
                && b.status_git_rect[2] > 0.0
                && b.status_git_rect[3] > 0.0
        },
    )?;
    let rect = gi(&f_diff)?.status_git_rect;
    let (ox, oy, _, _, sc) = ed.info()?;
    let (sx, sy) = input::dip_to_screen(
        (ox, oy),
        sc,
        rect[0] + rect[2] / 2.0,
        rect[1] + rect[3] / 2.0,
    );
    ed.fg()?;
    input::click(sx, sy, input::Button::Left);
    wait_git(&ed, "branch picker opened with 2 branches", WAIT_MS, |b| {
        b.branch_picker_open && b.branch_picker_count == 2
    })?;
    ed.fg()?;
    input::type_text("alpha");
    wait_git(&ed, "filtered to 1 branch", WAIT_MS, |b| {
        b.branch_picker_open && b.branch_picker_count == 1
    })?;
    ed.fg()?;
    input::tap(VK_RETURN);
    wait_notice(&ed, "I-418")?;
    let (f_after, ms_sw) = wait_git(&ed, "switched to feature/alpha", WAIT_MS, |b| {
        b.branch_switches_completed == 1
            && b.branch == "feature/alpha"
            && !b.branch_picker_open
            && !b.active_is_diff
    })?;
    ensure(
        !f_after.tabs.iter().any(|t| t.name.contains("差分")),
        || format!("virtual diff tab remained: {}", f_after.tabs_brief()),
    )?;
    let cur_branch = e.git(&d, &["branch", "--show-current"])?;
    ensure(cur_branch == "feature/alpha", || {
        format!("git branch --show-current mismatch: {cur_branch:?}")
    })?;
    ed.finish();
    Ok(format!(
        "clicked status_git_rect ({:.0}x{:.0} dip) -> picker 2 -> filtered 1 -> switched to feature/alpha in {ms_sw:.0} ms (I-418, switches=1, diff tabs auto-closed)",
        rect[2], rect[3]
    ))
}

/// E397（US4）：新規ブランチ作成・不正名拒否・競合切替失敗（E-405）の非破壊保護
fn e397(g: &G) -> R {
    let e = g.env;
    let d = e.std_repo("e397")?;
    put(&d, "shared.txt", "line 1\nline 2\n")?;
    e.git(&d, &["add", "shared.txt"])?;
    e.git(&d, &["commit", "-q", "-m", "add shared"])?;
    e.git(&d, &["checkout", "-q", "-b", "other"])?;
    put(&d, "shared.txt", "line 1 other\nline 2 other\n")?;
    e.git(&d, &["commit", "-q", "-a", "-m", "other shared"])?;
    e.git(&d, &["checkout", "-q", "main"])?;

    let ed = g.launch(&d, &[])?;
    wait_git(&ed, "main active", UPD_MS, |b| {
        b.active && b.branch == "main"
    })?;
    ctrl_shift_b(&ed)?;
    wait_git(&ed, "branch picker opened (2)", WAIT_MS, |b| {
        b.branch_picker_open && b.branch_picker_count == 2
    })?;
    // 不正ブランチ名の拒否
    ed.fg()?;
    input::type_text("bad..name");
    wait_git(&ed, "invalid branch name rejected", WAIT_MS, |b| {
        b.branch_picker_invalid && !b.branch_picker_can_create
    })?;
    // 入力をクリアして新規ブランチ作成
    ed.fg()?;
    input::chord(Mods::CTRL, VK_A);
    input::tap(VK_BACK);
    wait_git(&ed, "picker query cleared", WAIT_MS, |b| {
        !b.branch_picker_invalid && b.branch_picker_count == 2
    })?;
    ed.fg()?;
    input::type_text("feature/e2e-new");
    wait_git(&ed, "can create feature/e2e-new", WAIT_MS, |b| {
        b.branch_picker_can_create && !b.branch_picker_invalid
    })?;
    ed.fg()?;
    input::tap(VK_RETURN);
    wait_notice(&ed, "I-419")?;
    wait_git(
        &ed,
        "created and switched to feature/e2e-new",
        WAIT_MS,
        |b| {
            b.branch_switches_completed == 1
                && b.branch == "feature/e2e-new"
                && !b.branch_picker_open
        },
    )?;
    let cur1 = e.git(&d, &["branch", "--show-current"])?;
    ensure(cur1 == "feature/e2e-new", || {
        format!("unexpected branch after create: {cur1:?}")
    })?;
    // 未コミットの競合編集を shared.txt へ書き、other へ切替を試みる → E-405 かつファイル無傷
    let local_edit = "line 1 local-dirty\nline 2 local-dirty\n";
    put(&d, "shared.txt", local_edit)?;
    wait_git(&ed, "local edit reflected", UPD_MS, |b| b.dirty_count == 1)?;
    ctrl_shift_b(&ed)?;
    wait_git(&ed, "branch picker opened (3)", WAIT_MS, |b| {
        b.branch_picker_open && b.branch_picker_count == 3
    })?;
    ed.fg()?;
    input::type_text("other");
    wait_git(&ed, "filtered to other", WAIT_MS, |b| {
        b.branch_picker_open && b.branch_picker_count == 1
    })?;
    ed.fg()?;
    input::tap(VK_RETURN);
    dialog::answer(&ed.win, &ed.ide, "E-405", dialog::Answer::Enter)?;
    sleep(Duration::from_millis(200));
    no_dialog(&ed)?;
    let b = gb(&ed)?;
    let cur2 = e.git(&d, &["branch", "--show-current"])?;
    let on_disk = fs::read(d.join("shared.txt")).map_err(|e| format!("read shared.txt: {e}"))?;
    ensure(
        b.branch == "feature/e2e-new"
            && b.branch_switches_completed == 1
            && cur2 == "feature/e2e-new"
            && fnv1a(&on_disk) == fnv1a(local_edit.as_bytes()),
        || {
            format!(
                "conflict switch failure altered state: branch={:?} git={cur2:?} switches={} disk_hash={:016x}",
                b.branch,
                b.branch_switches_completed,
                fnv1a(&on_disk)
            )
        },
    )?;
    ed.finish();
    Ok("invalid name rejected; created feature/e2e-new (I-419, switches=1); conflicting switch to other -> E-405, stayed on feature/e2e-new, local file hash intact".into())
}

/// E398（共通）：ダークテーマ描画・ワークスペース切替リセット・SCR-019 非波及・残存プロセス 0
fn e398(g: &G) -> R {
    let e = g.env;
    let d = e.std_repo("e398")?;
    put(&d, "staged.txt", "staged\n")?;
    e.git(&d, &["add", "staged.txt"])?;
    put(&d, "a.txt", &format!("{}changed\n", lines("a", 10)))?;
    let plain = e.dir("e398-plain");
    put(&plain, "p.txt", "plain\n")?;

    // (1) ダークテーマ起動 → ソース管理パネル描画・ブランチピッカー開閉
    let mut ed = g.launch_dark(&d, &[])?;
    ed.wait("dark theme active", WAIT_MS, |f| {
        f.settings.as_ref().is_some_and(|s| s.dark)
            && f.git
                .as_ref()
                .is_some_and(|b| b.active && b.staged_count == 1 && b.unstaged_count == 1)
    })?;
    ctrl_shift_g(&ed)?;
    wait_git(&ed, "dark SC opened", WAIT_MS, |b| {
        b.sidebar_sc && b.sc_focused
    })?;
    sleep(Duration::from_millis(300));
    let (shot, sc) = ed.capture()?;
    let px = |dip: f32| (dip * sc).round() as i32;
    let (x0, y0, x1, y1) = (px(6.0), px(32.0), px(200.0), px(260.0));
    let dark_bg_px = shot.count_near(x0, y0, x1, y1, DARK.chrome_bg, TOL);
    let dark_ink_px = shot.count_near(x0, y0, x1, y1, DARK.chrome_fg, INK_TOL)
        + shot.count_near(x0, y0, x1, y1, modified(&DARK), INK_TOL)
        + shot.count_near(x0, y0, x1, y1, added(&DARK), INK_TOL);
    ensure(dark_bg_px >= 200 && dark_ink_px >= 10, || {
        format!("dark SC sidebar blank: bg {dark_bg_px}, ink {dark_ink_px}")
    })?;
    ed.save_shot("E398-dark", &shot);
    ctrl_shift_b(&ed)?;
    wait_git(&ed, "dark branch picker opened", WAIT_MS, |b| {
        b.branch_picker_open && b.branch_picker_count >= 1
    })?;
    ed.fg()?;
    input::tap(VK_ESCAPE);
    wait_git(&ed, "dark branch picker closed", WAIT_MS, |b| {
        !b.branch_picker_open
    })?;

    // (2) ワークスペース切替でソース管理の入力・件数・状態がリセットされる
    git_menu(&ed, VK_M)?;
    wait_git(&ed, "commit input focused for reset test", WAIT_MS, |b| {
        b.sidebar_sc && b.sc_input_focused
    })?;
    ed.fg()?;
    input::type_text("draft");
    wait_git(&ed, "draft typed", WAIT_MS, |b| b.commit_chars == 5)?;
    ed.fg()?;
    input::open_folder_keys();
    dialog::pick_folder(&ed.ide, &plain)?;
    let (_, ms_reset) = wait_git(&ed, "SC reset after workspace switch", WAIT_MS, |b| {
        !b.active
            && b.staged_count == 0
            && b.unstaged_count == 0
            && b.conflict_count == 0
            && b.commit_chars == 0
            && !b.branch_picker_open
    })?;
    no_dialog(&ed)?;
    let main_pid = ed.ide.pid;
    let main_closed = dialog::close_ide(&mut ed.ide, &ed.win);

    // (3) ターミナル専用ウィンドウ（SCR-019）に［Git(G)］・Ctrl+Shift+G・Ctrl+Shift+B が非波及
    let ds = d.to_string_lossy().into_owned();
    let base = e.ide_env();
    let mut env: Vec<(&str, &str)> = vec![(THEME_ENV, "dark")];
    env.extend(base.iter().map(|(k, v)| (k.as_str(), v.as_str())));
    let ide = proc::launch_term_window(g.exe, &ds, &env)?;
    let tw = term_ed(ide, g.shots)?;
    tw.wait("terminal window answers", WAIT_MS, |f| f.git.is_some())?;
    tw.fg()?;
    if alt_g_is_free() {
        input::chord(Mods::ALT, VK_G);
    } else {
        input::tap(VK_MENU);
        sleep(Duration::from_millis(80));
        input::tap(VK_G);
    }
    let git_popup_opened = tw.wait_popup(true, 400);
    input::tap(VK_ESCAPE);
    sleep(Duration::from_millis(100));
    input::chord(Mods::CTRL_SHIFT, VK_G);
    input::chord(Mods::CTRL_SHIFT, VK_B);
    sleep(Duration::from_millis(400));
    let tb = gb(&tw)?;
    let tw_pid = tw.ide.pid;
    let kids: Vec<u32> = descendants_of(tw_pid).iter().map(|x| x.0).collect();
    let mut tw = tw;
    let tw_closed = dialog::close_ide(&mut tw.ide, &tw.win);
    for pid in kids {
        let _ = crate::e2e_term::kill_pid(pid);
    }
    ensure(
        !git_popup_opened
            && !tb.sidebar_sc
            && !tb.sc_focused
            && !tb.branch_picker_open
            && tb.runner_calls == 0
            && !tb.active,
        || {
            format!(
                "SCR-019 leaked Git/SC/BranchPicker (popup {git_popup_opened}): {}",
                tb.brief()
            )
        },
    )?;

    // (4) 全ウィンドウ終了後 ORPHAN_MS 経過で残存プロセス（ulide / git 子孫）が 0
    sleep(Duration::from_millis(ORPHAN_MS));
    let all = proc::list_processes();
    let main_alive = all.iter().any(|(p, _, _)| *p == main_pid);
    let tw_alive = all.iter().any(|(p, _, _)| *p == tw_pid);
    let mut left: Vec<String> = descendants_of(main_pid)
        .into_iter()
        .chain(descendants_of(tw_pid))
        .map(|(p, n)| format!("{n}({p})"))
        .collect();
    left.sort();
    left.dedup();
    ensure(
        main_closed && tw_closed && !main_alive && !tw_alive && left.is_empty(),
        || {
            format!(
                "leftover processes: main_closed {main_closed} alive {main_alive}, tw_closed {tw_closed} alive {tw_alive}, children {left:?}"
            )
        },
    )?;
    Ok(format!(
        "dark SC pixels (bg {dark_bg_px}, ink {dark_ink_px}); BranchPicker open/Esc ok; workspace switch reset SC/commit_chars in {ms_reset:.0} ms; SCR-019 isolated (no Git menu/SC/picker, runner_calls=0); 0 orphan processes after {ORPHAN_MS} ms"
    ))
}

// ---------------------------------------------------------------------------------------------
// 単位 #24（T022〜T025）：E399〜E410（リモート同期・Stash・履歴・Blame）

/// E399（US1）：明示フェッチ（`Alt+G F`）と起動時自動リモート通信 0 の検証
fn e399(g: &G) -> R {
    let e = g.env;
    let (work, _remote, other) = e.bare_pair("e399")?;
    // 別クローンから 1 コミット push し、work が behind=1 となる状態をローカル bare 上に作る
    put(&other, "remote.txt", "from remote\n")?;
    e.git(&other, &["add", "remote.txt"])?;
    e.git(&other, &["commit", "-q", "-m", "remote commit"])?;
    e.git(&other, &["push", "-q", "origin", "main"])?;

    let ed = g.launch(&work, &[])?;
    wait_git(&ed, "active with zero remote ops", UPD_MS, |b| {
        b.active && !b.remote_busy && b.remote_ops_completed == 0 && b.behind == 0
    })?;
    // 起動直後に自動で fetch しないことを QUIET_MS 監視して保証
    quiet_git(&ed, "no unsolicited background fetch", QUIET_MS, |b| {
        b.remote_ops_completed > 0 || b.remote_busy || b.behind > 0
    })?;
    // 明示フェッチ（Alt+G F）
    git_menu(&ed, VK_F)?;
    wait_notice(&ed, "I-424")?;
    let (_, ms_fetch) = wait_git(&ed, "fetch completed with behind=1", WAIT_MS, |b| {
        b.remote_ops_completed == 1 && !b.remote_busy && b.behind == 1
    })?;
    no_dialog(&ed)?;
    ed.finish();
    Ok(format!(
        "idle {QUIET_MS} ms: remote_ops=0, behind=0; Alt+G F -> I-424, remote_ops=1, behind=1 in {ms_fetch:.0} ms"
    ))
}

/// E400（US1）：明示プル（`--ff-only`、`Alt+G I`）・仮想差分タブ自動閉鎖・保存済みタブ自動再読込
fn e400(g: &G) -> R {
    let e = g.env;
    let (work, remote, other) = e.bare_pair("e400")?;
    let orig_a = lines("a", 10);
    let remote_a = format!("{orig_a}pulled from remote\n");
    put(&other, "a.txt", &remote_a)?;
    e.git(&other, &["commit", "-q", "-a", "-m", "remote update a"])?;
    e.git(&other, &["push", "-q", "origin", "main"])?;
    // b.txt だけローカル変更し、仮想差分タブを開いた状態で a.txt 変更を Pull する
    put(&work, "b.txt", &format!("{}local edit\n", lines("b", 8)))?;

    let ed = g.launch(&work, &[])?;
    wait_git(&ed, "active with 1 local change", UPD_MS, |b| {
        b.active && b.dirty_count == 1 && b.remote_ops_completed == 0
    })?;
    let f_a0 = open_file(&ed, &work.join("a.txt"))?;
    ensure(f_a0.p.hash == fnv1a(orig_a.as_bytes()), || {
        format!("initial a.txt hash mismatch: {:016x}", f_a0.p.hash)
    })?;
    open_file(&ed, &work.join("b.txt"))?;
    focus_editor(&ed)?;
    ctrl_shift_d(&ed)?;
    wait_git(&ed, "virtual diff tab opened for b.txt", WAIT_MS, |b| {
        b.active_is_diff && b.active_git_view == "diff" && b.diff_hunk_count >= 1
    })?;
    // 明示プル（Alt+G I）
    git_menu(&ed, VK_I)?;
    let (f_after, ms_pull) = wait_git(
        &ed,
        "pull completed and virtual diff tab closed",
        WAIT_MS,
        |b| {
            b.remote_ops_completed == 1
                && !b.remote_busy
                && b.behind == 0
                && !b.active_is_diff
                && b.active_git_view == "none"
        },
    )?;
    ensure(
        !f_after.tabs.iter().any(|t| t.name.contains("差分")),
        || {
            format!(
                "virtual diff tab remained after pull: {}",
                f_after.tabs_brief()
            )
        },
    )?;
    // a.txt タブへ切替し、リモート内容ハッシュへ自動再読込されたことを検証
    ed.click_tab_named("a.txt", input::Button::Left)?;
    let want_hash = fnv1a(remote_a.as_bytes());
    let f_a1 = ed.wait("a.txt auto-reloaded after pull", WAIT_MS, |f| {
        f.is_active("a.txt") && f.p.hash == want_hash && f.doc.as_ref().is_some_and(|d| !d.dirty)
    })?;
    let work_head = e.git(&work, &["rev-parse", "HEAD"])?;
    let remote_head = e.git(&remote, &["rev-parse", "refs/heads/main"])?;
    ensure(work_head == remote_head, || {
        "work HEAD did not match remote main after pull".into()
    })?;
    no_dialog(&ed)?;
    ed.finish();
    Ok(format!(
        "Alt+G I -> remote_ops=1, behind=0, diff tab auto-closed ({ms_pull:.0} ms); a.txt auto-reloaded hash {:016x} == remote; HEAD matched",
        f_a1.p.hash
    ))
}

/// E401（US1）：明示プッシュ（`Alt+G O`）と実 bare リモート HEAD 一致検証
fn e401(g: &G) -> R {
    let e = g.env;
    let (work, remote, _other) = e.bare_pair("e401")?;
    put(&work, "a.txt", &format!("{}local push\n", lines("a", 10)))?;
    e.git(&work, &["commit", "-q", "-a", "-m", "local ahead"])?;

    let ed = g.launch(&work, &[])?;
    wait_git(&ed, "ahead=1 with zero remote ops", UPD_MS, |b| {
        b.active && b.ahead == 1 && b.behind == 0 && b.remote_ops_completed == 0 && !b.remote_busy
    })?;
    git_menu(&ed, VK_O)?;
    wait_notice(&ed, "I-426")?;
    let (_, ms_push) = wait_git(&ed, "push completed with ahead=0", WAIT_MS, |b| {
        b.remote_ops_completed == 1 && !b.remote_busy && b.ahead == 0
    })?;
    let work_head = e.git(&work, &["rev-parse", "HEAD"])?;
    let remote_head = e.git(&remote, &["rev-parse", "refs/heads/main"])?;
    ensure(work_head == remote_head, || {
        "remote HEAD did not match workspace HEAD after push".into()
    })?;
    no_dialog(&ed)?;
    ed.finish();
    Ok(format!(
        "Alt+G O -> I-426, remote_ops=1, ahead=0 in {ms_push:.0} ms; bare remote HEAD matched"
    ))
}

/// E402（US1）：リモート同期の事前検証・エラー（Detached I-427・初期コミット前 I-428・分岐 Pull E-407・上流未設定 Push E-407）
fn e402(g: &G) -> R {
    let e = g.env;
    // (a) Detached HEAD：Pull -> I-427、Push -> I-427（remote_ops=0）
    {
        let d = e.std_repo("e402-detached")?;
        e.git(&d, &["checkout", "-q", "--detach", "HEAD"])?;
        let ed = g.launch(&d, &[])?;
        wait_git(&ed, "detached active", UPD_MS, |b| {
            b.active && b.detached && b.remote_ops_completed == 0
        })?;
        git_menu(&ed, VK_I)?;
        wait_notice(&ed, "I-427")?;
        no_dialog(&ed)?;
        ensure(gb(&ed)?.remote_ops_completed == 0, || {
            "detached pull incremented remote_ops_completed".into()
        })?;
        wait_notice_clear(&ed)?;
        git_menu(&ed, VK_O)?;
        wait_notice(&ed, "I-427")?;
        no_dialog(&ed)?;
        ensure(gb(&ed)?.remote_ops_completed == 0, || {
            "detached push incremented remote_ops_completed".into()
        })?;
        ed.finish();
    }
    // (b) 初期コミット前（unborn HEAD）：Push -> I-428（remote_ops=0）
    {
        let d = e.dir("e402-unborn");
        fs::create_dir_all(&d).map_err(|x| format!("create: {x}"))?;
        e.git(&d, &["init", "-q", "-b", "main"])?;
        e.git(&d, &["config", "core.autocrlf", "false"])?;
        put(&d, "u.txt", "hello\n")?;
        let ed = g.launch(&d, &[])?;
        wait_git(&ed, "unborn HEAD active", UPD_MS, |b| {
            b.active && b.initial && b.remote_ops_completed == 0
        })?;
        git_menu(&ed, VK_O)?;
        wait_notice(&ed, "I-428")?;
        no_dialog(&ed)?;
        ensure(gb(&ed)?.remote_ops_completed == 0, || {
            "unborn push incremented remote_ops_completed".into()
        })?;
        ed.finish();
    }
    // (c) 分岐リポジトリ（ローカルとリモートが独立コミット）：Pull -> E-407 かつローカル HEAD・内容無傷
    {
        let (work, _remote, other) = e.bare_pair("e402-diverged")?;
        put(
            &other,
            "a.txt",
            &format!("{}remote diverge\n", lines("a", 10)),
        )?;
        e.git(&other, &["commit", "-q", "-a", "-m", "remote diverge"])?;
        e.git(&other, &["push", "-q", "origin", "main"])?;
        let local_a = format!("{}local diverge\n", lines("a", 10));
        put(&work, "a.txt", &local_a)?;
        e.git(&work, &["commit", "-q", "-a", "-m", "local diverge"])?;
        let head_before = e.git(&work, &["rev-parse", "HEAD"])?;

        let ed = g.launch(&work, &[])?;
        wait_git(&ed, "diverged work active", UPD_MS, |b| {
            b.active && b.ahead == 1 && b.remote_ops_completed == 0
        })?;
        git_menu(&ed, VK_I)?;
        dialog::answer(&ed.win, &ed.ide, "E-407", dialog::Answer::Enter)?;
        sleep(Duration::from_millis(200));
        no_dialog(&ed)?;
        let b = gb(&ed)?;
        let head_after = e.git(&work, &["rev-parse", "HEAD"])?;
        let disk_a = fs::read(work.join("a.txt")).map_err(|x| format!("read a.txt: {x}"))?;
        ensure(
            b.remote_ops_completed == 0
                && !b.remote_busy
                && head_after == head_before
                && fnv1a(&disk_a) == fnv1a(local_a.as_bytes()),
            || format!("diverged pull altered local state: {}", b.brief()),
        )?;
        ed.finish();
    }
    // (d) 上流未設定リポジトリ：Push -> E-407
    {
        let d = e.std_repo("e402-noupstream")?;
        let ed = g.launch(&d, &[])?;
        wait_git(&ed, "no-upstream repo active", UPD_MS, |b| {
            b.active && !b.detached && !b.initial && b.remote_ops_completed == 0
        })?;
        git_menu(&ed, VK_O)?;
        dialog::answer(&ed.win, &ed.ide, "E-407", dialog::Answer::Enter)?;
        sleep(Duration::from_millis(200));
        no_dialog(&ed)?;
        let b = gb(&ed)?;
        ensure(b.remote_ops_completed == 0 && !b.remote_busy, || {
            format!("no-upstream push unexpected state: {}", b.brief())
        })?;
        ed.finish();
    }
    Ok("detached Pull/Push -> I-427; unborn Push -> I-428; diverged Pull -> E-407 (HEAD & file hash intact); no-upstream Push -> E-407".into())
}

/// E403（US2）：`StashPicker` オーバーレイからのメッセージ付き Stash 保存（`Alt+G T` → 入力 → `Enter`）
fn e403(g: &G) -> R {
    let e = g.env;
    let d = e.std_repo("e403")?;
    e.set_identity(&d)?;
    put(&d, "a.txt", &format!("{}wip e403 edit\n", lines("a", 10)))?;

    let ed = g.launch(&d, &[])?;
    wait_git(&ed, "1 dirty tracked file", UPD_MS, |b| {
        b.active && b.dirty_count == 1
    })?;
    let calls0 = gb(&ed)?.runner_calls;
    git_menu(&ed, VK_T)?;
    wait_git(
        &ed,
        "stash picker opened and loaded (can_save)",
        WAIT_MS,
        |b| b.stash_picker_open && b.stash_picker_can_save && b.runner_calls > calls0,
    )?;
    ed.fg()?;
    input::type_text("wip e403");
    sleep(Duration::from_millis(80));
    input::tap(VK_RETURN);
    wait_notice(&ed, "I-429")?;
    let (_, ms_save) = wait_git(&ed, "stash save completed", WAIT_MS, |b| {
        b.stash_ops_completed == 1 && !b.stash_picker_open && b.dirty_count == 0
    })?;
    let stash_list = e.git(&d, &["stash", "list"])?;
    ensure(stash_list.contains("wip e403"), || {
        format!(
            "git stash list did not contain saved entry (count={})",
            stash_list.lines().count()
        )
    })?;
    no_dialog(&ed)?;
    ed.finish();
    Ok(format!(
        "Alt+G T -> save message + Enter -> I-429, stash_ops=1, dirty=0 in {ms_save:.0} ms; git stash list count={}",
        stash_list.lines().count()
    ))
}

/// E404（US2）：`StashPicker` 絞り込み・非破壊 Apply（`Enter`）・Pop（`Shift+Enter`）
fn e404(g: &G) -> R {
    let e = g.env;
    let d = e.std_repo("e404")?;
    e.set_identity(&d)?;
    let a_stashed = format!("{}alpha edit\n", lines("a", 10));
    put(&d, "a.txt", &a_stashed)?;
    e.git(&d, &["stash", "push", "-q", "-m", "alpha stash"])?;
    put(&d, "b.txt", &format!("{}beta edit\n", lines("b", 8)))?;
    e.git(&d, &["stash", "push", "-q", "-m", "beta stash"])?;

    let ed = g.launch(&d, &[])?;
    wait_git(&ed, "clean repo with 2 stashes", UPD_MS, |b| {
        b.active && b.dirty_count == 0
    })?;
    // 絞り込み → Enter（Apply：非破壊）
    git_menu(&ed, VK_T)?;
    wait_git(&ed, "stash picker 2 stashes", WAIT_MS, |b| {
        b.stash_picker_open && b.stash_picker_count == 2 && !b.stash_picker_can_save
    })?;
    ed.fg()?;
    input::type_text("alpha");
    wait_git(&ed, "stash picker filtered to 1", WAIT_MS, |b| {
        b.stash_picker_open && b.stash_picker_count == 1
    })?;
    ed.fg()?;
    input::tap(VK_RETURN);
    wait_notice(&ed, "I-430")?;
    let (_, ms_apply) = wait_git(&ed, "stash apply completed", WAIT_MS, |b| {
        b.stash_ops_completed == 1 && !b.stash_picker_open && b.dirty_count == 1
    })?;
    let disk_after_apply = fs::read(d.join("a.txt")).map_err(|x| format!("read a.txt: {x}"))?;
    let count_after_apply = e.git(&d, &["stash", "list"])?.lines().count();
    ensure(
        fnv1a(&disk_after_apply) == fnv1a(a_stashed.as_bytes()) && count_after_apply == 2,
        || {
            format!(
                "after apply: hash match={} stash_count={count_after_apply} (want 2)",
                fnv1a(&disk_after_apply) == fnv1a(a_stashed.as_bytes())
            )
        },
    )?;
    // 外部で作業ツリーを戻し、再度開いて Shift+Enter（Pop：適用＋削除）
    e.git(&d, &["checkout", "--", "a.txt"])?;
    wait_git(&ed, "worktree cleaned externally", UPD_MS, |b| {
        b.dirty_count == 0
    })?;
    git_menu(&ed, VK_T)?;
    wait_git(&ed, "stash picker reopened (2)", WAIT_MS, |b| {
        b.stash_picker_open && b.stash_picker_count == 2 && !b.stash_picker_can_save
    })?;
    ed.fg()?;
    input::type_text("alpha");
    wait_git(&ed, "stash picker filtered to 1 for pop", WAIT_MS, |b| {
        b.stash_picker_open && b.stash_picker_count == 1
    })?;
    shift_enter(&ed)?;
    wait_notice(&ed, "I-431")?;
    let (_, ms_pop) = wait_git(&ed, "stash pop completed", WAIT_MS, |b| {
        b.stash_ops_completed == 2 && !b.stash_picker_open && b.dirty_count == 1
    })?;
    let disk_after_pop = fs::read(d.join("a.txt")).map_err(|x| format!("read a.txt: {x}"))?;
    let count_after_pop = e.git(&d, &["stash", "list"])?.lines().count();
    ensure(
        fnv1a(&disk_after_pop) == fnv1a(a_stashed.as_bytes()) && count_after_pop == 1,
        || {
            format!(
                "after pop: hash match={} stash_count={count_after_pop} (want 1)",
                fnv1a(&disk_after_pop) == fnv1a(a_stashed.as_bytes())
            )
        },
    )?;
    no_dialog(&ed)?;
    ed.finish();
    Ok(format!(
        "filter 2->1; Enter Apply (I-430, {ms_apply:.0} ms, stashes=2 preserved); Shift+Enter Pop (I-431, {ms_pop:.0} ms, stashes=1, hash matched)"
    ))
}

/// E405（US2）：Stash 削除確認（`C-012`：`Esc` キャンセルで保持・`Alt+D` 承認で削除 `I-432`）
fn e405(g: &G) -> R {
    let e = g.env;
    let d = e.std_repo("e405")?;
    e.set_identity(&d)?;
    put(&d, "a.txt", &format!("{}drop me\n", lines("a", 10)))?;
    e.git(&d, &["stash", "push", "-q", "-m", "drop me"])?;

    let ed = g.launch(&d, &[])?;
    wait_git(&ed, "clean repo with 1 stash", UPD_MS, |b| {
        b.active && b.dirty_count == 0
    })?;
    // Delete -> C-012 -> Esc キャンセル
    git_menu(&ed, VK_T)?;
    wait_git(&ed, "stash picker 1 stash", WAIT_MS, |b| {
        b.stash_picker_open && b.stash_picker_count == 1 && !b.stash_picker_can_save
    })?;
    ed.fg()?;
    input::tap(VK_DELETE);
    dialog::answer(&ed.win, &ed.ide, "C-012", dialog::Answer::Esc)?;
    sleep(Duration::from_millis(200));
    no_dialog(&ed)?;
    let count_after_cancel = e.git(&d, &["stash", "list"])?.lines().count();
    ensure(
        gb(&ed)?.stash_ops_completed == 0 && count_after_cancel == 1,
        || format!("C-012 Esc altered stash: count={count_after_cancel}"),
    )?;
    // 再度開いて Delete -> C-012 -> Alt+D 承認
    git_menu(&ed, VK_T)?;
    wait_git(&ed, "stash picker reopened (1)", WAIT_MS, |b| {
        b.stash_picker_open && b.stash_picker_count == 1 && !b.stash_picker_can_save
    })?;
    ed.fg()?;
    input::tap(VK_DELETE);
    confirm_c012(&ed)?;
    wait_notice(&ed, "I-432")?;
    let (_, ms_drop) = wait_git(&ed, "stash drop completed", WAIT_MS, |b| {
        b.stash_ops_completed == 1 && !b.stash_picker_open
    })?;
    let count_after_drop = e.git(&d, &["stash", "list"])?.lines().count();
    ensure(count_after_drop == 0, || {
        format!("stash remained after drop: count={count_after_drop}")
    })?;
    no_dialog(&ed)?;
    ed.finish();
    Ok(format!(
        "Delete -> C-012 Esc (stashes=1, ops=0); Delete -> C-012 Alt+D -> I-432, ops=1, stashes=0 in {ms_drop:.0} ms"
    ))
}

/// E406（US2）：保存対象なし（未追跡のみ）の保存抑止と競合 Stash Apply 失敗（`E-408`・非破壊維持）
fn e406(g: &G) -> R {
    let e = g.env;
    // (1) 未追跡ファイルのみ（追跡変更なし）→ can_save == false、Enter で保存されない
    {
        let d = e.std_repo("e406-clean")?;
        put(&d, "u.txt", "untracked only\n")?;
        let ed = g.launch(&d, &[])?;
        wait_git(&ed, "untracked only active", UPD_MS, |b| {
            b.active && b.dirty_count == 1
        })?;
        let calls0 = gb(&ed)?.runner_calls;
        git_menu(&ed, VK_T)?;
        wait_git(
            &ed,
            "stash picker loaded with can_save=false",
            WAIT_MS,
            |b| b.stash_picker_open && !b.stash_picker_can_save && b.runner_calls > calls0,
        )?;
        ed.fg()?;
        input::tap(VK_RETURN);
        sleep(Duration::from_millis(200));
        let b = gb(&ed)?;
        ensure(
            b.stash_picker_open && !b.stash_picker_can_save && b.stash_ops_completed == 0,
            || format!("untracked-only Enter unexpected state: {}", b.brief()),
        )?;
        ed.fg()?;
        input::tap(VK_ESCAPE);
        wait_git(&ed, "stash picker closed", WAIT_MS, |b| {
            !b.stash_picker_open
        })?;
        no_dialog(&ed)?;
        ed.finish();
    }
    // (2) Stash と競合するローカル未コミット編集あり → ↓ で stash@{0} を選んで Apply → E-408・Stash 保持・ファイル無傷
    {
        let d = e.std_repo("e406-conflict")?;
        e.set_identity(&d)?;
        put(&d, "a.txt", &lines("a", 10).replace("a 03", "a 03 stashed"))?;
        e.git(&d, &["stash", "push", "-q", "-m", "conflict stash"])?;
        let local_a = lines("a", 10).replace("a 03", "a 03 local");
        put(&d, "a.txt", &local_a)?;

        let ed = g.launch(&d, &[])?;
        wait_git(&ed, "conflicting local edit active", UPD_MS, |b| {
            b.active && b.dirty_count == 1
        })?;
        git_menu(&ed, VK_T)?;
        wait_git(
            &ed,
            "stash picker loaded with save row + 1 stash",
            WAIT_MS,
            |b| b.stash_picker_open && b.stash_picker_can_save && b.stash_picker_count == 1,
        )?;
        // 先頭行は保存行のため ↓ で stash@{0} へ移動して Enter（Apply）
        ed.fg()?;
        input::tap(VK_DOWN);
        sleep(Duration::from_millis(80));
        input::tap(VK_RETURN);
        dialog::answer(&ed.win, &ed.ide, "E-408", dialog::Answer::Enter)?;
        sleep(Duration::from_millis(200));
        no_dialog(&ed)?;
        let b = gb(&ed)?;
        let stash_count = e.git(&d, &["stash", "list"])?.lines().count();
        let disk_a = fs::read(d.join("a.txt")).map_err(|x| format!("read a.txt: {x}"))?;
        ensure(
            b.stash_ops_completed == 0
                && stash_count == 1
                && fnv1a(&disk_a) == fnv1a(local_a.as_bytes()),
            || {
                format!(
                    "conflict apply altered state: ops={} stashes={stash_count} hash_ok={}",
                    b.stash_ops_completed,
                    fnv1a(&disk_a) == fnv1a(local_a.as_bytes())
                )
            },
        )?;
        ed.finish();
    }
    Ok("untracked-only: can_save=false, Enter ignored; conflicting Apply -> E-408, ops=0, stash=1 preserved, local file hash intact".into())
}

/// E407（US3）：オンデマンドファイル履歴タブ（`Ctrl+Alt+H`）・重複防止・ヘッダ Enter `I-435`・コミット行 Enter で差分ドリルダウン＋ハンク移動
fn e407(g: &G) -> R {
    let e = g.env;
    let d = e.std_repo("e407")?;
    put(&d, "a.txt", &lines("a", 10).replace("a 03", "a 03 v2"))?;
    e.git(&d, &["commit", "-q", "-a", "-m", "second edit on a"])?;

    let ed = g.launch(&d, &[])?;
    wait_git(&ed, "active repo", UPD_MS, |b| b.active)?;
    open_file(&ed, &d.join("a.txt"))?;
    focus_editor(&ed)?;
    // 1 回目の履歴表示
    ctrl_alt_h(&ed)?;
    let (f1, ms_hist) = wait_git(&ed, "file history tab opened", WAIT_MS, |b| {
        b.active_git_view == "history" && b.history_opens_completed == 1
    })?;
    let doc1 = f1.doc.as_ref().ok_or("history tab missing doc")?;
    ensure(
        doc1.name.contains("（履歴）") && doc1.ro && !doc1.dirty,
        || format!("unexpected history tab doc: {doc1:?}"),
    )?;
    let tabs_n = f1.tabs.len();
    let hist_id = f1.active;
    // 2 回目の履歴表示：既存タブを更新し重複作成しない
    ctrl_alt_h(&ed)?;
    let (f2, _) = wait_git(&ed, "file history refreshed in place", WAIT_MS, |b| {
        b.active_git_view == "history" && b.history_opens_completed == 2
    })?;
    ensure(f2.tabs.len() == tabs_n && f2.active == hist_id, || {
        format!(
            "duplicate history tab created: before {tabs_n} ({hist_id:?}), after {} ({:?})",
            f2.tabs.len(),
            f2.active
        )
    })?;
    // ヘッダ 1 行目で Enter → I-435（タブ増えず）
    ctrl_home(&ed)?;
    ed.fg()?;
    input::tap(VK_RETURN);
    wait_notice(&ed, "I-435")?;
    let f_hdr = ed.full()?;
    ensure(
        f_hdr.tabs.len() == tabs_n
            && gi(&f_hdr)?.active_git_view == "history"
            && gi(&f_hdr)?.history_opens_completed == 2,
        || format!("header Enter opened unexpected view: {}", f_hdr.brief()),
    )?;
    // 4 行目（先頭コミット行：ヘッダ 3 行の次）で Enter → コミット差分タブ
    ed.fg()?;
    for _ in 0..3 {
        input::tap(VK_DOWN);
    }
    wait_line(&ed, 4)?;
    input::tap(VK_RETURN);
    let (f3, ms_cdiff) = wait_git(&ed, "commit diff tab opened", WAIT_MS, |b| {
        b.active_git_view == "commit_diff"
            && b.history_opens_completed == 3
            && b.diff_hunk_count >= 1
    })?;
    let doc3 = f3.doc.as_ref().ok_or("commit diff tab missing doc")?;
    ensure(doc3.ro && !doc3.dirty, || {
        format!("commit diff tab not read-only: {doc3:?}")
    })?;
    // Alt+F5 でハンクへジャンプ可能
    ctrl_home(&ed)?;
    alt_f5(&ed, false)?;
    let f_jump = ed.wait("commit diff Alt+F5 jumped to hunk", UPD_MS, |f| {
        f.p.line > 1
    })?;
    no_dialog(&ed)?;
    ed.finish();
    Ok(format!(
        "Ctrl+Alt+H -> history ro tab ({ms_hist:.0} ms), re-run deduped (tabs={tabs_n}); line 1 Enter -> I-435; line 4 Enter -> commit_diff ({ms_cdiff:.0} ms, hunks={}), Alt+F5 -> line {}",
        gi(&f3)?.diff_hunk_count,
        f_jump.p.line
    ))
}

/// E408（US3）：ファイル履歴の対象外ガード（未追跡・無題タブ `I-433`、非 Git フォルダ `I-404`）
fn e408(g: &G) -> R {
    let e = g.env;
    // (1) Git リポジトリ内の未追跡ファイル・無題タブ → I-433
    {
        let d = e.std_repo("e408-git")?;
        put(&d, "u.txt", "untracked\n")?;
        let ed = g.launch(&d, &[])?;
        wait_git(&ed, "git repo active", UPD_MS, |b| {
            b.active && b.dirty_count == 1
        })?;
        let f_u = open_file(&ed, &d.join("u.txt"))?;
        let n_u = f_u.tabs.len();
        focus_editor(&ed)?;
        ctrl_alt_h(&ed)?;
        wait_notice(&ed, "I-433")?;
        let f_after_u = ed.full()?;
        ensure(
            f_after_u.tabs.len() == n_u
                && gi(&f_after_u)?.active_git_view == "none"
                && gi(&f_after_u)?.history_opens_completed == 0,
            || format!("untracked history opened tab: {}", f_after_u.brief()),
        )?;
        // 無題タブ（Ctrl+N）→ I-433
        wait_notice_clear(&ed)?;
        ed.fg()?;
        input::chord(Mods::CTRL, VK_N);
        ed.wait("untitled tab opened", WAIT_MS, |f| f.tabs.len() == n_u + 1)?;
        ctrl_alt_h(&ed)?;
        wait_notice(&ed, "I-433")?;
        let f_after_new = ed.full()?;
        ensure(
            f_after_new.tabs.len() == n_u + 1
                && gi(&f_after_new)?.active_git_view == "none"
                && gi(&f_after_new)?.history_opens_completed == 0,
            || format!("untitled history opened tab: {}", f_after_new.brief()),
        )?;
        no_dialog(&ed)?;
        ed.finish();
    }
    // (2) 非 Git フォルダ → I-404（履歴要求による追加 runner_calls なし）
    {
        let plain = e.dir("e408-plain");
        put(&plain, "p.txt", "plain\n")?;
        let ed = g.launch(&plain, &[])?;
        let (f_init, _) = wait_git(&ed, "non-git detected", UPD_MS, |b| {
            !b.active && b.runner_calls >= 1
        })?;
        let before_calls = gi(&f_init)?.runner_calls;
        let f_p = open_file(&ed, &plain.join("p.txt"))?;
        let n_p = f_p.tabs.len();
        focus_editor(&ed)?;
        ctrl_alt_h(&ed)?;
        wait_notice(&ed, "I-404")?;
        let f_after = ed.full()?;
        let b = gi(&f_after)?;
        ensure(
            f_after.tabs.len() == n_p
                && b.active_git_view == "none"
                && b.history_opens_completed == 0
                && b.runner_calls == before_calls,
            || format!("non-git history unexpected state: {}", b.brief()),
        )?;
        no_dialog(&ed)?;
        ed.finish();
    }
    Ok("untracked -> I-433 (0 tabs added); untitled -> I-433 (0 tabs added); non-git -> I-404 (0 extra runner_calls)".into())
}

/// E409（US4）：オンデマンド Blame タブ（`Ctrl+Alt+B`）・元カーソル行同期・未コミット行 `I-435`・コミット行ドリルダウン・対象外 `I-434`
fn e409(g: &G) -> R {
    let e = g.env;
    let d = e.std_repo("e409")?;
    // 6 行目だけ未コミット変更し、未追跡ファイル u.txt も用意する
    put(
        &d,
        "a.txt",
        &lines("a", 10).replace("a 06", "a 06 uncommitted"),
    )?;
    put(&d, "u.txt", "untracked\n")?;

    let ed = g.launch(&d, &[])?;
    wait_git(&ed, "active with modified + untracked", UPD_MS, |b| {
        b.active && b.dirty_count == 2
    })?;
    open_file(&ed, &d.join("a.txt"))?;
    ctrl_home(&ed)?;
    for _ in 0..5 {
        input::tap(VK_DOWN);
    }
    wait_line(&ed, 6)?;
    // 6 行目から Ctrl+Alt+B → Blame タブが開き 6 行目に同期される
    ctrl_alt_b(&ed)?;
    let t0 = Instant::now();
    let f_blame = ed.wait("blame tab opened at line 6", WAIT_MS, |f| {
        f.p.line == 6
            && f.git
                .as_ref()
                .is_some_and(|b| b.active_git_view == "blame" && b.history_opens_completed == 1)
    })?;
    let ms_blame = t0.elapsed().as_secs_f64() * 1000.0;
    let doc_b = f_blame.doc.as_ref().ok_or("blame tab missing doc")?;
    ensure(
        doc_b.name.contains("（Blame）") && doc_b.ro && !doc_b.dirty,
        || format!("unexpected blame tab doc: {doc_b:?}"),
    )?;
    let tabs_n = f_blame.tabs.len();
    // 未コミット行（6 行目）で Enter → I-435（タブ増えず）
    ed.fg()?;
    input::tap(VK_RETURN);
    wait_notice(&ed, "I-435")?;
    let f_uncom = ed.full()?;
    ensure(
        f_uncom.tabs.len() == tabs_n
            && gi(&f_uncom)?.active_git_view == "blame"
            && gi(&f_uncom)?.history_opens_completed == 1,
        || format!("uncommitted blame Enter opened tab: {}", f_uncom.brief()),
    )?;
    // コミット済み行（2 行目）で Enter → コミット差分タブ
    ctrl_home(&ed)?;
    ed.fg()?;
    input::tap(VK_DOWN);
    wait_line(&ed, 2)?;
    input::tap(VK_RETURN);
    let (_, ms_cdiff) = wait_git(&ed, "commit diff opened from blame", WAIT_MS, |b| {
        b.active_git_view == "commit_diff"
            && b.history_opens_completed == 2
            && b.diff_hunk_count >= 1
    })?;
    // 未追跡ファイル u.txt で Ctrl+Alt+B → I-434
    open_file(&ed, &d.join("u.txt"))?;
    focus_editor(&ed)?;
    ctrl_alt_b(&ed)?;
    wait_notice(&ed, "I-434")?;
    let b_end = gb(&ed)?;
    ensure(
        b_end.active_git_view == "none" && b_end.history_opens_completed == 2,
        || format!("untracked blame unexpected state: {}", b_end.brief()),
    )?;
    no_dialog(&ed)?;
    ed.finish();
    Ok(format!(
        "Ctrl+Alt+B from line 6 -> blame ro tab synced to line 6 ({ms_blame:.0} ms); uncommitted Enter -> I-435; committed line 2 Enter -> commit_diff ({ms_cdiff:.0} ms); untracked -> I-434"
    ))
}

/// E410（横断）：ダークテーマ `StashPicker` 描画・ワークスペース切替クリーンアップ・SCR-019 非波及・残存プロセス 0
fn e410(g: &G) -> R {
    let e = g.env;
    let d = e.std_repo("e410")?;
    e.set_identity(&d)?;
    put(&d, "b.txt", &format!("{}stashed\n", lines("b", 8)))?;
    e.git(&d, &["stash", "push", "-q", "-m", "dark stash"])?;
    let plain = e.dir("e410-plain");
    put(&plain, "p.txt", "plain\n")?;

    // (1) ダークテーマ起動 → 履歴タブ＋StashPicker を開きスクリーンショットと暗色画素を検証
    let mut ed = g.launch_dark(&d, &[])?;
    ed.wait("dark theme and git active", WAIT_MS, |f| {
        f.settings.as_ref().is_some_and(|s| s.dark) && f.git.as_ref().is_some_and(|b| b.active)
    })?;
    open_file(&ed, &d.join("a.txt"))?;
    focus_editor(&ed)?;
    ctrl_alt_h(&ed)?;
    wait_git(&ed, "dark history tab opened", WAIT_MS, |b| {
        b.active_git_view == "history" && b.history_opens_completed == 1
    })?;
    git_menu(&ed, VK_T)?;
    wait_git(&ed, "dark stash picker opened", WAIT_MS, |b| {
        b.stash_picker_open && b.stash_picker_count == 1
    })?;
    sleep(Duration::from_millis(300));
    let (shot, sc) = ed.capture()?;
    let px = |dip: f32| (dip * sc).round() as i32;
    let x0 = shot.w / 4;
    let x1 = (shot.w * 3) / 4;
    let (y0, y1) = (px(40.0), px(180.0));
    let dark_bg_px = shot.count_near(x0, y0, x1, y1, DARK.chrome_bg, TOL);
    let dark_ink_px = shot.count_near(x0, y0, x1, y1, DARK.chrome_fg, INK_TOL);
    ensure(dark_bg_px >= 200 && dark_ink_px >= 10, || {
        format!("dark StashPicker overlay blank: bg {dark_bg_px}, ink {dark_ink_px}")
    })?;
    ed.save_shot("E410-dark", &shot);
    ed.fg()?;
    input::tap(VK_ESCAPE);
    wait_git(&ed, "dark stash picker closed", WAIT_MS, |b| {
        !b.stash_picker_open
    })?;

    // (2) 非 Git フォルダへワークスペース切替 → 履歴タブ自動閉鎖・StashPicker 閉鎖・状態リセット
    ed.fg()?;
    input::open_folder_keys();
    dialog::pick_folder(&ed.ide, &plain)?;
    let (f_reset, ms_reset) =
        wait_git(&ed, "git views cleaned on workspace switch", WAIT_MS, |b| {
            !b.active && !b.stash_picker_open && b.active_git_view == "none"
        })?;
    ensure(
        !f_reset.tabs.iter().any(|t| t.name.contains("（履歴）")),
        || {
            format!(
                "history tab remained after workspace switch: {}",
                f_reset.tabs_brief()
            )
        },
    )?;
    no_dialog(&ed)?;
    let main_pid = ed.ide.pid;
    let main_closed = dialog::close_ide(&mut ed.ide, &ed.win);

    // (3) ターミナル専用ウィンドウ（SCR-019）に Alt+G・Ctrl+Alt+H・Ctrl+Alt+B が非波及
    let ds = d.to_string_lossy().into_owned();
    let base = e.ide_env();
    let mut env: Vec<(&str, &str)> = vec![(THEME_ENV, "dark")];
    env.extend(base.iter().map(|(k, v)| (k.as_str(), v.as_str())));
    let ide = proc::launch_term_window(g.exe, &ds, &env)?;
    let tw = term_ed(ide, g.shots)?;
    tw.wait("terminal window answers", WAIT_MS, |f| f.git.is_some())?;
    tw.fg()?;
    if alt_g_is_free() {
        input::chord(Mods::ALT, VK_G);
    } else {
        input::tap(VK_MENU);
        sleep(Duration::from_millis(80));
        input::tap(VK_G);
    }
    let git_popup_opened = tw.wait_popup(true, 400);
    input::tap(VK_ESCAPE);
    sleep(Duration::from_millis(100));
    input::chord(CTRL_ALT, VK_H);
    input::chord(CTRL_ALT, VK_B);
    sleep(Duration::from_millis(400));
    let tb = gb(&tw)?;
    let tw_pid = tw.ide.pid;
    let kids: Vec<u32> = descendants_of(tw_pid).iter().map(|x| x.0).collect();
    let mut tw = tw;
    let tw_closed = dialog::close_ide(&mut tw.ide, &tw.win);
    for pid in kids {
        let _ = crate::e2e_term::kill_pid(pid);
    }
    ensure(
        !git_popup_opened
            && !tb.stash_picker_open
            && tb.active_git_view == "none"
            && tb.remote_ops_completed == 0
            && tb.stash_ops_completed == 0
            && tb.history_opens_completed == 0
            && tb.runner_calls == 0
            && !tb.active,
        || {
            format!(
                "SCR-019 leaked Git unit24 UI/ops (popup {git_popup_opened}): {}",
                tb.brief()
            )
        },
    )?;

    // (4) 全ウィンドウ終了後 ORPHAN_MS 経過で残存プロセス 0
    sleep(Duration::from_millis(ORPHAN_MS));
    let all = proc::list_processes();
    let main_alive = all.iter().any(|(p, _, _)| *p == main_pid);
    let tw_alive = all.iter().any(|(p, _, _)| *p == tw_pid);
    let mut left: Vec<String> = descendants_of(main_pid)
        .into_iter()
        .chain(descendants_of(tw_pid))
        .map(|(p, n)| format!("{n}({p})"))
        .collect();
    left.sort();
    left.dedup();
    ensure(
        main_closed && tw_closed && !main_alive && !tw_alive && left.is_empty(),
        || {
            format!(
                "leftover processes: main_closed {main_closed} alive {main_alive}, tw_closed {tw_closed} alive {tw_alive}, children {left:?}"
            )
        },
    )?;
    Ok(format!(
        "dark StashPicker pixels (bg {dark_bg_px}, ink {dark_ink_px}); workspace switch closed history/picker in {ms_reset:.0} ms; SCR-019 isolated (runner_calls=0); 0 orphan processes after {ORPHAN_MS} ms"
    ))
}

// ---------------------------------------------------------------------------------------------
// 実行

fn git_available() -> bool {
    Command::new("git")
        .arg("--version")
        .stdin(Stdio::null())
        .output()
        .is_ok_and(|o| o.status.success())
}

pub fn run(exe: &Path, shots: Option<&Path>) -> Result<Vec<Step>, String> {
    if !git_available() {
        return Ok(STEP_IDS
            .iter()
            .map(|id| Step {
                id,
                pass: true,
                detail: "SKIP: `git` is not on PATH".into(),
            })
            .collect());
    }
    let env = GEnv::new()?;
    let g = G {
        exe,
        shots,
        env: &env,
    };
    type F = fn(&G) -> R;
    let table: [(&'static str, F); 52] = [
        ("E359", e359),
        ("E360", e360),
        ("E361", e361),
        ("E362", e362),
        ("E363", e363),
        ("E364", e364),
        ("E365", e365),
        ("E366", e366),
        ("E367", e367),
        ("E368", e368),
        ("E369", e369),
        ("E370", e370),
        ("E371", e371),
        ("E372", e372),
        ("E373", e373),
        ("E374", e374),
        ("E375", e375),
        ("E376", e376),
        ("E377", e377),
        ("E378", e378),
        ("E379", e379),
        ("E380", e380),
        ("E381", e381),
        ("E382", e382),
        ("E383", e383),
        ("E384", e384),
        ("E385", e385),
        ("E386", e386),
        ("E387", e387),
        ("E388", e388),
        ("E389", e389),
        ("E390", e390),
        ("E391", e391),
        ("E392", e392),
        ("E393", e393),
        ("E394", e394),
        ("E395", e395),
        ("E396", e396),
        ("E397", e397),
        ("E398", e398),
        ("E399", e399),
        ("E400", e400),
        ("E401", e401),
        ("E402", e402),
        ("E403", e403),
        ("E404", e404),
        ("E405", e405),
        ("E406", e406),
        ("E407", e407),
        ("E408", e408),
        ("E409", e409),
        ("E410", e410),
    ];
    let mut out = Vec::new();
    let only = std::env::var("ULIDE_E2E_GIT_ONLY").unwrap_or_default(); // 手元の調整用（カンマ区切りの ID）
    for (id, f) in table {
        if !only.is_empty() && !only.split(',').any(|x| x == id) {
            continue;
        }
        let st = mk(id, f(&g));
        eprintln!(
            "[git] {} {} {}",
            st.id,
            if st.pass { "PASS" } else { "FAIL" },
            st.detail
        );
        out.push(st);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_are_e359_to_e410_in_order() {
        assert_eq!(STEP_IDS.len(), 52);
        for (i, id) in STEP_IDS.iter().enumerate() {
            assert_eq!(*id, format!("E{}", 359 + i));
        }
    }

    #[test]
    fn std_repo_has_no_local_git_identity_for_e395() {
        if !git_available() {
            return;
        }
        let env = GEnv::new().unwrap();
        let d = env.std_repo("unit-no-id").unwrap();
        let out = Command::new("git")
            .args(["config", "--get", "user.name"])
            .current_dir(&d)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", &env.cfg)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(
            !out.status.success(),
            "std_repo should not write user.name to local config"
        );
    }

    #[test]
    fn numbered_lines_have_the_requested_shape() {
        assert_eq!(lines("a", 3), "a 01\na 02\na 03\n");
    }

    #[test]
    fn decoration_colors_follow_the_theme() {
        assert_eq!(modified(&LIGHT), 0x895503);
        assert_eq!(modified(&DARK), 0xE2C08D);
        assert_eq!(added(&LIGHT), 0x1E7E34);
        assert_eq!(conflict(&DARK), 0xF14C4C);
        assert_eq!(th_ignored(&LIGHT), 0x8A8A8A);
        assert_eq!(th_ignored(&DARK), 0x858585);
        // 単位 #22：差分・コンフリクト強調背景色（crates/ui/src/theme.rs と一致）
        assert_eq!(diff_add_bg(&LIGHT), 0xE6FFEC);
        assert_eq!(diff_del_bg(&LIGHT), 0xFFEBE9);
        assert_eq!(diff_hunk_bg(&LIGHT), 0xDDF4FF);
        assert_eq!(conflict_current_bg(&LIGHT), 0xDFF6DD);
        assert_eq!(conflict_incoming_bg(&LIGHT), 0xDEECF9);
        assert_eq!(conflict_base_bg(&LIGHT), 0xF3F2F1);
        assert_eq!(conflict_marker_bg(&LIGHT), 0xFFF4CE);
        assert_eq!(diff_add_bg(&DARK), 0x1E3A2A);
        assert_eq!(diff_del_bg(&DARK), 0x3F1F22);
        assert_eq!(diff_hunk_bg(&DARK), 0x1C3144);
        assert_eq!(conflict_current_bg(&DARK), 0x1F3B2D);
        assert_eq!(conflict_incoming_bg(&DARK), 0x1D324A);
        assert_eq!(conflict_base_bg(&DARK), 0x2D2D30);
        assert_eq!(conflict_marker_bg(&DARK), 0x433519);
    }

    #[test]
    fn conflict_fixtures_preserve_eol_and_expected_resolutions() {
        let lf = conflict_sample("\n");
        let l: Vec<&str> = lf.lines().collect();
        assert_eq!(l.len(), 15);
        assert_eq!(l[1], "<<<<<<< HEAD");
        assert_eq!(l[7], "<<<<<<< HEAD");
        assert_eq!(l[9], "||||||| base");
        let crlf = conflict_sample("\r\n");
        assert!(crlf.ends_with("\r\n"));
        assert!(!crlf.replace("\r\n", "").contains('\n'));
        let inc = conflict_after_first_incoming("\r\n");
        assert!(inc.contains("incoming one\r\nmiddle\r\n"));
        let both = conflict_after_second_both("\r\n");
        assert!(both.contains("current two\r\nincoming two\r\nfooter\r\n"));
        assert!(!both.contains("base two"));
        let done = conflict_after_both_resolved("\r\n");
        assert!(
            !done.contains("<<<<<<<") && !done.contains("=======") && !done.contains(">>>>>>>")
        );
        assert_eq!(done.matches("\r\n").count(), 6);
    }

    #[test]
    fn binfake_gitattributes_produces_binary_diff_with_utf8_content() {
        if !git_available() {
            return;
        }
        let env = GEnv::new().unwrap();
        let d = env.std_repo("unit-binfake").unwrap();
        put(&d, ".gitattributes", "*.binfake binary\n").unwrap();
        put(&d, "data.binfake", "version 1\n").unwrap();
        env.git(&d, &["add", ".gitattributes", "data.binfake"])
            .unwrap();
        env.git(&d, &["commit", "-q", "-m", "binfake"]).unwrap();
        put(&d, "data.binfake", "version 2\n").unwrap();
        let out = env
            .git(
                &d,
                &[
                    "diff",
                    "--unified=3",
                    "--no-color",
                    "--no-ext-diff",
                    "HEAD",
                    "--",
                    "data.binfake",
                ],
            )
            .unwrap();
        assert!(
            out.contains("Binary files") && out.contains("differ"),
            "unexpected git diff output: {out:?}"
        );
    }

    #[test]
    fn hunk_fixture_has_three_hunks() {
        let dir = std::env::temp_dir().join(format!("ulide-git-e2e-unit-{}", std::process::id()));
        edit_hunks(&dir).unwrap();
        let s = fs::read_to_string(dir.join("hunks.txt")).unwrap();
        let _ = fs::remove_dir_all(&dir);
        let l: Vec<&str> = s.lines().collect();
        assert_eq!(l.len(), 30);
        assert_eq!(l[2], "h 03 changed");
        assert_eq!(l[12], "h inserted");
        assert_eq!(l[24], "h 24");
        assert_eq!(l[25], "h 26");
    }
}
