//! `ulide-perf e2e --only git`：E359〜E374（specs/021-git-status-indicators/contracts/perf-cli.md §2）。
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

use crate::capture::{DARK, LIGHT, Theme};
use crate::dialog;
use crate::e2e::Step;
use crate::e2e_ctx::{Ed, R, WAIT_MS};
use crate::e2e_ops::{focus_tree, launch_ws_env, select_row, tree_of};
use crate::e2e_term::THEME_ENV;
use crate::fixtures::{DataArea, Fixtures};
use crate::input::{self, Mods};
use crate::layout::Panels;
use crate::probe::{Full, GitInfo, ProbeWindow};
use crate::proc::{self, Ide};
use crate::settings_guard::{APP_DIR, SettingsFile};

/// この群のステップ（16 個）
#[allow(dead_code)] // 単体テストが番号を確かめる
pub const STEP_IDS: [&str; 16] = [
    "E359", "E360", "E361", "E362", "E363", "E364", "E365", "E366", "E367", "E368", "E369", "E370",
    "E371", "E372", "E373", "E374",
];

/// 自動更新の上限（spec SC：保存・外部操作から 2 秒）
const UPD_MS: u64 = 2_000;
/// 起きないことを見張る時間
const QUIET_MS: u64 = 1_000;
/// IDE 終了の後に子プロセスが残らないことを確かめるまでの時間（SC-006）
const ORPHAN_MS: u64 = 4_000;
/// 通知（I-40x）が出るまでの上限
const NOTICE_MS: u64 = 3_000;
/// 色の比較の許容（文字のにじみ）
const INK_TOL: u32 = 24;
/// 装飾の判定：その色に近い画素がこれ以上あれば「その色の文字／バッジがある」
const INK_MIN: usize = 4;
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

/// Alt+G を他のアプリがグローバルホットキーとして登録していないか（登録済みだと OS がキーを横取りして IDE に届かない）。
/// 登録を試みて、すぐ解除する（`e2e_watch::alt_r_is_free` と同じ方式）
fn alt_g_is_free() -> bool {
    // SAFETY: ウィンドウなし（None）のホットキーを 1 つ登録して直ちに解除するだけ
    unsafe {
        let ok = RegisterHotKey(None, 0x2E2F, MOD_ALT | MOD_NOREPEAT, u32::from(VK_G.0)).is_ok();
        if ok {
            let _ = UnregisterHotKey(None, 0x2E2F);
        }
        ok
    }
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
    let table: [(&'static str, F); 16] = [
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
    fn steps_are_e359_to_e374_in_order() {
        assert_eq!(STEP_IDS.len(), 16);
        for (i, id) in STEP_IDS.iter().enumerate() {
            assert_eq!(*id, format!("E{}", 359 + i));
        }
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
