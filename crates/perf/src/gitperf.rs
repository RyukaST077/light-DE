//! `ulide-perf gitperf [--exe <path>] [--baseline <path>] [--only gp1,gp2,...] [--quick]`：GP1〜GP6
//! （specs/021-git-status-indicators/contracts/perf-cli.md §3、spec SC-002〜SC-006）。
//!
//! 比較の相手は Git 表示を持たない前のビルド（`--baseline`、既定 `target/ulide-perf/baseline-unit21-ulide.exe`）。
//! IDE は毎回使い捨ての `LOCALAPPDATA` で起動する（`proc::launch*`）。測定用の Git リポジトリは OS の一時フォルダに
//! 本物の `git` で作る（作業ツリーの外：ulide 自身のリポジトリを上位に拾わないため）。`git` の子プロセスは環境を明示する
//! （`GIT_CONFIG_NOSYSTEM`・空の `GIT_CONFIG_GLOBAL`・標準入力なし。INC-20261203-001）。
//!
//! - GP1：非 Git（ワークスペースなし）で前のビルドと交互に、起動（READY）の中央値・アイドルの PWS 最大・入力遅延 p95 を比べる。
//!   いずれも前のビルドから +10% 以内、入力は ≤ 16.7 ms、アイドルの CPU ≤ 0.1%、現在の起動時の probe `git.runner_calls == 0`。
//! - GP2：S2 相当（99 ファイル 90 行 ＋ `big.rs` 1,000 行）の Git リポジトリと、同じ内容の非 Git フォルダを交互に開き、
//!   10 秒待ってからのアイドル PWS 最大の差 ≤ +1.0 MB。
//! - GP3：変更のある Git リポジトリを開いたままのアイドル（10 秒待ち ＋ 60 秒、`--quick` は 5 ＋ 15 秒）の CPU ≤ 0.1%、
//!   続けて画面の更新（Desktop Duplication）の数 0。放置中の `git.refreshes`・`runner_calls` の増分は記録する。
//! - GP4：変更済みの `src/big.rs`（Git 管理下）の 500 行目で文字入力（`latency --s2` と同じ方法）の p95 ≤ 16.7 ms、
//!   同じリポジトリを前のビルドで開いたときから +10% 以内。
//! - GP5：（a）クリーンなファイルに 1 文字入力して Ctrl+S を送った時刻 → probe の `git.refreshes` が増えるまで、
//!   （b）外部の `git checkout`（ブランチ切替）が返った時刻 → probe の `git.branch` が変わるまで。すべて ≤ 2,000 ms。
//! - GP6：実行ファイルの大きさの増加 ≤ 122,880 B（120 KiB。単位 #23 SC-005）、全体 ≤ 10 MB。

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::RECT;
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_F6, VK_HOME, VK_S};

use crate::e2e_tree::WORKSPACE_ENV;
use crate::fixtures;
use crate::input::{self, Mods};
use crate::latency;
use crate::open::OPEN_ENV;
use crate::paintprof::Warm;
use crate::probe::{GitInfo, ProbeWindow};
use crate::proc::{self, Ide};
use crate::report::{json_bool, json_num, json_str, median, percentile};

const MB: f64 = 1024.0 * 1024.0;
/// 既定の前のビルド
const BASELINE: &str = "target/ulide-perf/baseline-unit21-ulide.exe";
/// GP6：増加の上限（120 KiB。単位 #23 SC-005 で 100 → 120 KiB）
pub const SIZE_GROWTH_MAX: u64 = 120 * 1024;
/// GP6：実行ファイル全体の上限
pub const EXE_MAX: u64 = 10_000_000;
/// 前のビルドからの許容（%）
pub const REGRESSION_PCT: f64 = 10.0;
/// アイドルの CPU の上限（全論理 CPU 比 %）
pub const IDLE_CPU_MAX_PCT: f64 = 0.1;
/// GP2：PWS の増加の上限（MB）
pub const PWS_GROWTH_MAX_MB: f64 = 1.0;
/// GP5：自動更新の上限（ms）
pub const UPDATE_MAX_MS: f64 = 2000.0;
const WAIT_ACTIVE_MS: u64 = 15_000;
const WAIT_UPDATE_MS: u64 = 5_000;

#[derive(Debug, PartialEq, Default)]
pub struct Args {
    pub exe: Option<PathBuf>,
    pub baseline: Option<PathBuf>,
    /// 実行する項目（空ならすべて）
    pub only: Vec<String>,
    /// 短縮測定（回数・時間を減らす。合否の基準は同じ）
    pub quick: bool,
}

pub fn parse_args(args: &[String]) -> Result<Option<Args>, String> {
    let mut a = Args::default();
    let mut it = args.iter();
    while let Some(x) = it.next() {
        match x.as_str() {
            "--exe" => a.exe = Some(PathBuf::from(it.next().ok_or("--exe needs a value")?)),
            "--baseline" => {
                a.baseline = Some(PathBuf::from(it.next().ok_or("--baseline needs a value")?))
            }
            "--quick" => a.quick = true,
            "--only" => {
                a.only = it
                    .next()
                    .ok_or("--only needs a value")?
                    .split(',')
                    .map(|s| s.trim().to_ascii_lowercase())
                    .collect();
                if let Some(bad) = a
                    .only
                    .iter()
                    .find(|s| !["gp1", "gp2", "gp3", "gp4", "gp5", "gp6"].contains(&s.as_str()))
                {
                    return Err(format!("--only: gp1..gp6 expected: {bad}"));
                }
            }
            "--help" | "-h" => return Ok(None),
            other => return Err(format!("unknown argument for 'gitperf': {other}")),
        }
    }
    Ok(Some(a))
}

// ---------------------------------------------------------------------------------------------
// 純粋な判定

/// `cur` が `base` から `pct`% 以内か（どちらかが有限でない・`base <= 0` は不合格）
pub fn within_pct(cur: f64, base: f64, pct: f64) -> bool {
    cur.is_finite() && base.is_finite() && base > 0.0 && cur <= base * (1.0 + pct / 100.0)
}

/// 値が `limit` 以下か（NaN は不合格）
pub fn within(v: f64, limit: f64) -> bool {
    v.is_finite() && v <= limit
}

/// 変化の割合（%）
pub fn pct_change(cur: f64, base: f64) -> f64 {
    if base > 0.0 {
        (cur / base - 1.0) * 100.0
    } else {
        f64::NAN
    }
}

/// GP6：増加の大きさと全体の大きさの判定
pub fn size_ok(cur: u64, base: u64) -> bool {
    cur.saturating_sub(base) <= SIZE_GROWTH_MAX && cur <= EXE_MAX
}

/// 測定の回数・時間
#[derive(Debug, PartialEq, Clone, Copy)]
pub struct Plan {
    pub startup_runs: usize,
    pub idle_settle_s: u64,
    pub idle_s: u64,
    pub idle_runs: usize,
    pub paint_s: u64,
    pub samples: usize,
    pub updates: usize,
}

pub fn plan(quick: bool) -> Plan {
    if quick {
        Plan {
            startup_runs: 5,
            idle_settle_s: 5,
            idle_s: 15,
            idle_runs: 1,
            paint_s: 5,
            samples: 40,
            updates: 3,
        }
    } else {
        Plan {
            startup_runs: 10,
            idle_settle_s: 10,
            idle_s: 60,
            idle_runs: 2,
            paint_s: 10,
            samples: 100,
            updates: 5,
        }
    }
}

// ---------------------------------------------------------------------------------------------
// フィクスチャ（OS の一時フォルダ）

/// 変更済みにするファイル（コミット後に書き換える）
pub const BIG: &str = "src/big.rs";
/// 変更するが小さいファイル
pub const SMALL_MODIFIED: &str = "src/app/m00.rs";
/// GP5 の保存で使うクリーンなファイル
pub const CLEAN: &str = "lib/app/m01.rs";
/// 未追跡のファイル
pub const UNTRACKED: &str = "src/untracked.rs";

/// `big.rs` を「変更・追加・削除」の 3 種のハンクになるよう書き換える（100 行目を変更、300 行目の後に 1 行追加、600 行目を削除。
/// 500 行目より前後で行数が変わらないよう、追加は 300 行目の後・削除は 600 行目）
pub fn modify_big(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 64);
    for (i, l) in text.lines().enumerate() {
        let n = i + 1;
        match n {
            100 => out.push_str("// gitperf: modified line\n"),
            600 => {}
            _ => {
                out.push_str(l);
                out.push('\n');
            }
        }
        if n == 300 {
            out.push_str("// gitperf: added line\n");
        }
    }
    out
}

/// 使い捨てのフォルダ（`Drop` で消す。IDE のハンドルが残ることがあるので数回やり直す）
struct Tmp(PathBuf);

impl Tmp {
    fn new(tag: &str) -> Result<Tmp, String> {
        let p = std::env::temp_dir().join(format!("ulide-gitperf-{tag}-{}", std::process::id()));
        let _ = remove_tree(&p);
        fs::create_dir_all(&p).map_err(|e| format!("{}: {e}", p.display()))?;
        Ok(Tmp(p))
    }
}

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = remove_tree(&self.0);
    }
}

/// 読み取り専用の属性（`.git\objects` の中身）があっても消す
fn remove_tree(p: &Path) -> Result<(), String> {
    for _ in 0..5 {
        if !p.exists() {
            return Ok(());
        }
        let _ = clear_readonly(p);
        if fs::remove_dir_all(p).is_ok() {
            return Ok(());
        }
        sleep(Duration::from_millis(200));
    }
    if p.exists() {
        Err(format!("cannot remove {}", p.display()))
    } else {
        Ok(())
    }
}

fn clear_readonly(p: &Path) -> std::io::Result<()> {
    for e in fs::read_dir(p)? {
        let e = e?;
        let path = e.path();
        let md = e.metadata()?;
        if md.is_dir() {
            let _ = clear_readonly(&path);
        } else if md.permissions().readonly() {
            let mut perm = md.permissions();
            #[allow(clippy::permissions_set_readonly_false)]
            perm.set_readonly(false);
            let _ = fs::set_permissions(&path, perm);
        }
    }
    Ok(())
}

fn write_files(root: &Path, files: &[(String, String)]) -> Result<(), String> {
    for (rel, text) in files {
        let p = root.join(rel.replace('/', "\\"));
        if let Some(d) = p.parent() {
            fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
        }
        fs::write(&p, text).map_err(|e| format!("{}: {e}", p.display()))?;
    }
    Ok(())
}

fn path_s(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

/// 環境を明示した `git`（システム・利用者の設定を読まない。標準入力なし）
fn git_cmd(dir: &Path, cfg: &Path) -> Command {
    let mut c = Command::new("git");
    c.current_dir(dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", cfg)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_AUTHOR_DATE", "2026-01-01T00:00:00Z")
        .env("GIT_COMMITTER_DATE", "2026-01-01T00:00:00Z")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_CONFIG_PARAMETERS")
        .stdin(Stdio::null())
        .args([
            "-c",
            "user.name=ulide-perf",
            "-c",
            "user.email=perf@example.invalid",
            "-c",
            "init.defaultBranch=main",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.autocrlf=false",
        ]);
    c
}

fn git(dir: &Path, cfg: &Path, args: &[&str]) -> Result<(), String> {
    let out = git_cmd(dir, cfg)
        .args(args)
        .output()
        .map_err(|e| format!("cannot run git: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!(
            "git {} failed ({}): {}",
            args.join(" "),
            out.status,
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

/// 測定用のフォルダ：`git`（変更のある Git リポジトリ）と `plain`（同じ内容の非 Git フォルダ）
struct Repos {
    _tmp: Tmp,
    cfg: PathBuf,
    git: PathBuf,
    plain: PathBuf,
}

impl Repos {
    fn new() -> Result<Repos, String> {
        let tmp = Tmp::new("ws")?;
        let cfg = tmp.0.join("empty.gitconfig");
        fs::write(&cfg, "").map_err(|e| format!("{}: {e}", cfg.display()))?;
        let files = fixtures::s2_files();
        let (git_dir, plain) = (tmp.0.join("git"), tmp.0.join("plain"));
        write_files(&git_dir, &files)?;
        write_files(&plain, &files)?;
        git(&git_dir, &cfg, &["init", "-q"])?;
        git(&git_dir, &cfg, &["add", "-A"])?;
        git(&git_dir, &cfg, &["commit", "-q", "-m", "initial"])?;
        git(&git_dir, &cfg, &["branch", "alt"])?;
        // コミットの後で変更する（git 側だけ。plain は元のまま）：big.rs に 3 種のハンク、小さいファイルの変更、未追跡
        let big = git_dir.join(BIG.replace('/', "\\"));
        let text = fs::read_to_string(&big).map_err(|e| format!("{}: {e}", big.display()))?;
        fs::write(&big, modify_big(&text)).map_err(|e| format!("{}: {e}", big.display()))?;
        let small = git_dir.join(SMALL_MODIFIED.replace('/', "\\"));
        let t = fs::read_to_string(&small).map_err(|e| format!("{}: {e}", small.display()))?;
        fs::write(&small, format!("// gitperf: modified\n{t}"))
            .map_err(|e| format!("{}: {e}", small.display()))?;
        fs::write(git_dir.join(UNTRACKED.replace('/', "\\")), "// untracked\n")
            .map_err(|e| e.to_string())?;
        Ok(Repos {
            _tmp: tmp,
            cfg,
            git: git_dir,
            plain,
        })
    }

    fn big(&self, plain: bool) -> PathBuf {
        let root = if plain { &self.plain } else { &self.git };
        root.join(BIG.replace('/', "\\"))
    }
}

// ---------------------------------------------------------------------------------------------
// 道具

/// 結果の 1 項目
struct Gp {
    id: &'static str,
    pass: bool,
    json: String,
    text: String,
}

type Res = Result<Gp, String>;

fn med(v: &[f64]) -> f64 {
    median(v).unwrap_or(f64::NAN)
}

fn mb(bytes: u64) -> f64 {
    bytes as f64 / MB
}

fn num_list(v: &[f64]) -> String {
    format!(
        "[{}]",
        v.iter().map(|x| json_num(*x)).collect::<Vec<_>>().join(",")
    )
}

struct Session {
    ide: Ide,
    win: ProbeWindow,
}

/// 起動して、probe が答えるのを確かめる。`ws` があれば `ULIDE_PERF_WORKSPACE`、`open` があれば `ULIDE_PERF_OPEN`（`.opened` まで待つ）
fn launch(exe: &Path, ws: Option<&Path>, open: Option<&Path>) -> Result<Session, String> {
    let (ws_s, open_s) = (ws.map(path_s), open.map(path_s));
    let mut env: Vec<(&str, &str)> = Vec::new();
    if let Some(w) = &ws_s {
        env.push((WORKSPACE_ENV, w));
    }
    if let Some(o) = &open_s {
        env.push((OPEN_ENV, o));
    }
    let ide = proc::launch_with_env(exe, &env)?;
    if ide.hwnd.0.is_null() {
        return Err("main window not found".into());
    }
    let win = ProbeWindow::new().ok_or("cannot create the probe window")?;
    if open.is_some() && ide.wait_opened(30_000).is_none() {
        return Err(".opened did not arrive within 30 s (or the IDE exited)".into());
    }
    if ws.is_some() {
        wait_until("the workspace root is listed", WAIT_ACTIVE_MS, || {
            win.probe_full_diag(ide.hwnd, 0).ok().is_some_and(|f| {
                f.tree
                    .as_ref()
                    .is_some_and(|t| t.rows.iter().any(|r| r.depth == 0 && r.state == "loaded"))
            })
        })?;
    }
    let _ = input::ensure_foreground(ide.hwnd);
    Ok(Session { ide, win })
}

fn wait_until(what: &str, ms: u64, mut f: impl FnMut() -> bool) -> Result<(), String> {
    let end = Instant::now() + Duration::from_millis(ms);
    loop {
        if f() {
            return Ok(());
        }
        if Instant::now() >= end {
            return Err(format!("{what}: not reached within {ms} ms"));
        }
        sleep(Duration::from_millis(20));
    }
}

impl Session {
    fn git(&self) -> Result<GitInfo, String> {
        self.win
            .git(self.ide.hwnd)
            .ok_or_else(|| "the probe has no git object (or did not answer)".to_string())
    }

    /// Git が有効になり、最初の更新が済むまで待つ
    fn wait_git_active(&self) -> Result<GitInfo, String> {
        wait_until("git becomes active", WAIT_ACTIVE_MS, || {
            self.win
                .git(self.ide.hwnd)
                .is_some_and(|g| g.active && g.refreshes >= 1)
        })?;
        self.git()
    }

    fn close(mut self) {
        self.ide.close();
        sleep(Duration::from_millis(500));
    }
}

/// アイドルの測定結果
struct Idle {
    pws_max_mb: f64,
    cpu_pct: f64,
    /// 画面の更新の数（`paint_s == 0` なら None）
    paints: Option<usize>,
    /// 放置の前後の `git`（Git のないビルド・ワークスペースなしでは None）
    before: Option<GitInfo>,
    after: Option<GitInfo>,
}

/// `settle_s` 待ち → `secs` 秒（1 秒ごと）の PWS の最大と CPU → `paint_s` 秒の画面更新の数
fn idle_measure(s: &Session, settle_s: u64, secs: u64, paint_s: u64) -> Result<Idle, String> {
    sleep(Duration::from_secs(settle_s));
    let before = s.win.git(s.ide.hwnd);
    let (mut pws_max, mut first, mut last) = (0u64, None, None);
    for i in 0..secs {
        if i > 0 {
            sleep(Duration::from_secs(1));
        }
        let (Some((pws, _)), Some(cpu)) = (s.ide.memory(), s.ide.cpu_100ns()) else {
            return Err("the IDE exited during sampling".into());
        };
        pws_max = pws_max.max(pws);
        let p = (cpu, proc::qpc());
        first.get_or_insert(p);
        last = Some(p);
    }
    let ((c0, q0), (c1, q1)) = (first.ok_or("no sample")?, last.ok_or("no sample")?);
    let wall = proc::qpc_ms(q0, q1);
    let cpus = std::thread::available_parallelism().map_or(1, |n| n.get()) as f64;
    let cpu_pct = if wall > 0.0 {
        (c1 - c0) as f64 / 10_000.0 / wall * 100.0 / cpus
    } else {
        f64::NAN
    };
    let paints = if paint_s > 0 {
        let (ox, oy, w, h, _) = crate::e2e::client_info(s.ide.hwnd).ok_or("client area")?;
        let region = RECT {
            left: ox,
            top: oy,
            right: ox + w,
            bottom: oy + h,
        };
        Some(latency::count_updates(
            region,
            Duration::from_secs(paint_s),
        )?)
    } else {
        None
    };
    let after = s.win.git(s.ide.hwnd);
    Ok(Idle {
        pws_max_mb: mb(pws_max),
        cpu_pct,
        paints,
        before,
        after,
    })
}

// ---------------------------------------------------------------------------------------------
// GP1〜GP6

fn gp1(exe: &Path, base: &Path, p: &Plan) -> Res {
    // 起動：現在と前のビルドを交互に。現在の probe の git.runner_calls（ワークスペースなし）
    let (mut cur, mut prev) = (Vec::new(), Vec::new());
    let mut runner_calls = None;
    for i in 0..p.startup_runs {
        for k in 0..2 {
            let is_cur = (i + k) % 2 == 0;
            let path = if is_cur { exe } else { base };
            let mut ide = proc::launch(path)?;
            let ms = ide.ready_ms;
            if is_cur && runner_calls.is_none() {
                let win = ProbeWindow::new().ok_or("cannot create the probe window")?;
                sleep(Duration::from_millis(500));
                let g = win
                    .git(ide.hwnd)
                    .ok_or("the probe has no git object (startup)")?;
                runner_calls = Some((g.runner_calls, g.active));
            }
            sleep(Duration::from_millis(300));
            ide.close();
            if is_cur { &mut cur } else { &mut prev }.push(ms);
            sleep(Duration::from_millis(500));
        }
        eprintln!(
            "gp1 startup {:>2}/{}: current {:.1}, baseline {:.1} ms",
            i + 1,
            p.startup_runs,
            cur[cur.len() - 1],
            prev[prev.len() - 1]
        );
    }
    let (mc, mp) = (med(&cur), med(&prev));
    let startup_ok = within_pct(mc, mp, REGRESSION_PCT);
    let (rc, active) = runner_calls.ok_or("no startup probe")?;

    // アイドル（ワークスペースなし）：PWS 最大は前のビルドから +10% 以内、CPU は絶対値
    let (mut ic, mut ip) = (Vec::new(), Vec::new());
    for i in 0..p.idle_runs {
        for k in 0..2 {
            let is_cur = (i + k) % 2 == 0;
            let s = launch(if is_cur { exe } else { base }, None, None)?;
            let r = idle_measure(&s, p.idle_settle_s, p.idle_s, 0)?;
            eprintln!(
                "gp1 idle {}: PWS max {:.2} MB, CPU {:.4}%",
                if is_cur { "current" } else { "baseline" },
                r.pws_max_mb,
                r.cpu_pct
            );
            s.close();
            if is_cur { &mut ic } else { &mut ip }.push((r.pws_max_mb, r.cpu_pct));
        }
    }
    let avg = |v: &[(f64, f64)], f: fn(&(f64, f64)) -> f64| {
        v.iter().map(f).sum::<f64>() / v.len().max(1) as f64
    };
    let (pc, pp) = (avg(&ic, |x| x.0), avg(&ip, |x| x.0));
    let (cc, cp) = (avg(&ic, |x| x.1), avg(&ip, |x| x.1));
    let idle_ok = within_pct(pc, pp, REGRESSION_PCT) && within(cc, IDLE_CPU_MAX_PCT);

    // 入力遅延（既定の空文書への文字入力）：≤ 16.7 ms かつ前のビルドから +10% 以内。
    // 直前の長時間アイドル測定で CPU クロックが落ちている影響を打ち消すため、AB/BA 交互で比べる。
    let (mut lat_c, mut lat_p) = (Vec::new(), Vec::new());
    let mut lat_fail = false;
    for (i, pair) in [[true, false], [false, true]].into_iter().enumerate() {
        for is_cur in pair {
            let target = if is_cur { exe } else { base };
            let r = match latency::run(target, p.samples, 1000, false, None, Warm::None) {
                Ok(r) => r,
                Err(e) if e.contains("content/cursor not as built") => {
                    latency::run(target, p.samples, 1000, false, None, Warm::None)?
                }
                Err(e) => return Err(e),
            };
            if r.failures != 0 {
                lat_fail = true;
            }
            if is_cur { &mut lat_c } else { &mut lat_p }.push(r.stats.input_p95);
        }
        eprintln!(
            "gp1 latency {}/2: current {:.2}, baseline {:.2} ms",
            i + 1,
            lat_c[i],
            lat_p[i]
        );
    }
    let lc = lat_c.iter().sum::<f64>() / lat_c.len() as f64;
    let lp = lat_p.iter().sum::<f64>() / lat_p.len() as f64;
    let lat_ok = !lat_fail && within(lc, latency::BUDGET_MS) && within_pct(lc, lp, REGRESSION_PCT);

    let pass = startup_ok && idle_ok && lat_ok && rc == 0 && !active;
    Ok(Gp {
        id: "GP1",
        pass,
        json: format!(
            "\"startup_median_ms\":{},\"startup_median_ms_baseline\":{},\"startup_change_pct\":{},\"startup_ok\":{},\"startup_runner_calls\":{rc},\"startup_git_active\":{},\"idle_pws_max_mb\":{},\"idle_pws_max_mb_baseline\":{},\"idle_pws_change_pct\":{},\"idle_cpu_pct\":{},\"idle_cpu_pct_baseline\":{},\"idle_ok\":{},\"input_p95_ms\":{},\"input_p95_ms_baseline\":{},\"input_change_pct\":{},\"input_ok\":{},\"limit_pct\":{},\"runs\":{}",
            json_num(mc),
            json_num(mp),
            json_num(pct_change(mc, mp)),
            json_bool(startup_ok),
            json_bool(active),
            json_num(pc),
            json_num(pp),
            json_num(pct_change(pc, pp)),
            json_num(cc),
            json_num(cp),
            json_bool(idle_ok),
            json_num(lc),
            json_num(lp),
            json_num(pct_change(lc, lp)),
            json_bool(lat_ok),
            json_num(REGRESSION_PCT),
            p.startup_runs
        ),
        text: format!(
            "non-git: startup median {mc:.1} vs {mp:.1} ms ({:+.1}%), idle PWS {pc:.2} vs {pp:.2} MB ({:+.1}%), idle CPU {cc:.4}% (<= {IDLE_CPU_MAX_PCT}), input p95 {lc:.2} vs {lp:.2} ms ({:+.1}%, <= {}), startup git.runner_calls {rc} (= 0), active {active} (= false); limit +{REGRESSION_PCT}%",
            pct_change(mc, mp),
            pct_change(pc, pp),
            pct_change(lc, lp),
            latency::BUDGET_MS
        ),
    })
}

fn gp2(exe: &Path, repos: &Repos, p: &Plan) -> Res {
    // 0＝Git リポジトリ、1＝同じ内容の非 Git。順番を回して交互に
    let (mut g, mut n) = (Vec::new(), Vec::new());
    for i in 0..p.idle_runs {
        for k in 0..2 {
            let plain = (i + k) % 2 == 1;
            let ws = if plain { &repos.plain } else { &repos.git };
            let s = launch(exe, Some(ws), Some(&repos.big(plain)))?;
            if plain {
                if s.git()?.active {
                    return Err("the plain S2 folder was recognized as a git repository".into());
                }
            } else if !s.wait_git_active()?.active {
                return Err("the git S2 repository did not become active".into());
            }
            let r = idle_measure(&s, p.idle_settle_s, p.idle_s, 0)?;
            eprintln!(
                "gp2 {}: PWS max {:.2} MB",
                if plain { "plain" } else { "git" },
                r.pws_max_mb
            );
            s.close();
            if plain { &mut n } else { &mut g }.push(r.pws_max_mb);
        }
    }
    let (mg, mn) = (med(&g), med(&n));
    let d = mg - mn;
    Ok(Gp {
        id: "GP2",
        pass: within(d, PWS_GROWTH_MAX_MB),
        json: format!(
            "\"pws_max_mb_git\":{},\"pws_max_mb_plain\":{},\"pws_diff_mb\":{},\"limit_mb\":{},\"samples_git\":{},\"samples_plain\":{}",
            json_num(mg),
            json_num(mn),
            json_num(d),
            json_num(PWS_GROWTH_MAX_MB),
            num_list(&g),
            num_list(&n)
        ),
        text: format!(
            "S2-equivalent idle PWS max: git {mg:.2} vs plain {mn:.2} MB (diff {d:+.2}, <= +{PWS_GROWTH_MAX_MB})"
        ),
    })
}

fn gp3(exe: &Path, repos: &Repos, p: &Plan) -> Res {
    let s = launch(exe, Some(&repos.git), Some(&repos.big(false)))?;
    let g0 = s.wait_git_active()?;
    if g0.dirty_count == 0 {
        return Err("the fixture repository shows no changes (dirty_count 0)".into());
    }
    let r = idle_measure(&s, p.idle_settle_s, p.idle_s, p.paint_s)?;
    s.close();
    let paints = r.paints.unwrap_or(usize::MAX);
    let (d_ref, d_run) = match (&r.before, &r.after) {
        (Some(a), Some(b)) => (
            b.refreshes.saturating_sub(a.refreshes),
            b.runner_calls.saturating_sub(a.runner_calls),
        ),
        _ => (0, 0),
    };
    let pass = within(r.cpu_pct, IDLE_CPU_MAX_PCT) && paints == 0;
    Ok(Gp {
        id: "GP3",
        pass,
        json: format!(
            "\"cpu_pct\":{},\"cpu_limit_pct\":{},\"idle_s\":{},\"paints\":{},\"pws_max_mb\":{},\"refreshes_during_idle\":{d_ref},\"runner_calls_during_idle\":{d_run},\"dirty_count\":{}",
            json_num(r.cpu_pct),
            json_num(IDLE_CPU_MAX_PCT),
            p.idle_s,
            paints,
            json_num(r.pws_max_mb),
            g0.dirty_count
        ),
        text: format!(
            "idle {} s with git active ({} changes): CPU {:.4}% (<= {IDLE_CPU_MAX_PCT}), screen updates in {} s: {paints} (= 0); during idle refreshes +{d_ref}, runner_calls +{d_run} (recorded)",
            p.idle_s, g0.dirty_count, r.cpu_pct, p.paint_s
        ),
    })
}

fn gp4(exe: &Path, base: &Path, repos: &Repos, p: &Plan) -> Res {
    let big = repos.big(false);
    let ws = path_s(&repos.git);
    let env = [(WORKSPACE_ENV, ws.as_str())];
    let cur = latency::run_env(exe, p.samples, 1000, false, Some(&big), &env, Warm::None)?;
    let prev = latency::run_env(base, p.samples, 1000, false, Some(&big), &env, Warm::None)?;
    let (c, b) = (cur.stats.input_p95, prev.stats.input_p95);
    let pass = within(c, latency::BUDGET_MS)
        && within_pct(c, b, REGRESSION_PCT)
        && cur.failures == 0
        && prev.failures == 0;
    Ok(Gp {
        id: "GP4",
        pass,
        json: format!(
            "\"p50_ms\":{},\"p95_ms\":{},\"p95_ms_baseline\":{},\"change_pct\":{},\"budget_ms\":{},\"limit_pct\":{},\"samples\":{},\"failures\":{}",
            json_num(cur.stats.input_p50),
            json_num(c),
            json_num(b),
            json_num(pct_change(c, b)),
            json_num(latency::BUDGET_MS),
            json_num(REGRESSION_PCT),
            p.samples,
            cur.failures
        ),
        text: format!(
            "typing in a modified file of a git repo: p95 {c:.2} ms (<= {}), baseline build {b:.2} ms ({:+.1}%, <= +{REGRESSION_PCT}%), failures {}",
            latency::BUDGET_MS,
            pct_change(c, b),
            cur.failures
        ),
    })
}

/// エディタに 1 文字入力して、文書の長さが増えるまで待つ（フォーカスがエディタにないなら F6 を 1 回）
fn type_one(s: &Session) -> Result<(), String> {
    let len = |s: &Session| s.win.probe(s.ide.hwnd, 0).map(|p| p.len);
    let before = len(s).ok_or("EditorProbe did not answer")?;
    for attempt in 0..2 {
        if !input::ensure_foreground(s.ide.hwnd) {
            return Err("could not bring the IDE to the foreground".into());
        }
        input::chord(Mods::CTRL, VK_HOME);
        input::type_text("x");
        let ok = wait_until("the typed character lands", 1000, || {
            len(s).is_some_and(|n| n > before)
        })
        .is_ok();
        if ok {
            return Ok(());
        }
        if attempt == 0 {
            input::tap(VK_F6);
        }
    }
    Err("typed characters did not reach the editor".into())
}

fn gp5(exe: &Path, repos: &Repos, p: &Plan) -> Res {
    let clean = repos.git.join(CLEAN.replace('/', "\\"));
    let s = launch(exe, Some(&repos.git), Some(&clean))?;
    let g0 = s.wait_git_active()?;
    if g0.branch != "main" {
        return Err(format!("unexpected branch {:?} at start", g0.branch));
    }
    sleep(Duration::from_secs(1));
    // (a) 保存
    let mut save_ms = Vec::new();
    let mut dirty_quiet = true;
    for i in 0..p.updates {
        let r0 = s.git()?;
        type_one(&s)?;
        sleep(Duration::from_millis(400));
        // 未保存の編集だけでは更新しない（E366）：記録する
        dirty_quiet &= s.git()?.refreshes == r0.refreshes;
        let first = i == 0;
        input::chord(Mods::CTRL, VK_S);
        let t0 = proc::qpc();
        wait_until("save is reflected", WAIT_UPDATE_MS, || {
            s.win
                .git(s.ide.hwnd)
                .is_some_and(|g| g.refreshes > r0.refreshes && (!first || g.hunks >= 1))
        })?;
        let ms = proc::qpc_ms(t0, proc::qpc());
        eprintln!("gp5 save {:>2}/{}: {ms:.1} ms", i + 1, p.updates);
        save_ms.push(ms);
        sleep(Duration::from_millis(700));
    }
    // (b) 外部の git checkout（同じコミットの 2 つのブランチを往復）
    let mut checkout_ms = Vec::new();
    for i in 0..p.updates {
        let target = if i % 2 == 0 { "alt" } else { "main" };
        git(&repos.git, &repos.cfg, &["checkout", "-q", target])?;
        let t0 = proc::qpc();
        wait_until("checkout is reflected", WAIT_UPDATE_MS, || {
            s.win.git(s.ide.hwnd).is_some_and(|g| g.branch == target)
        })?;
        let ms = proc::qpc_ms(t0, proc::qpc());
        eprintln!(
            "gp5 checkout {target} {:>2}/{}: {ms:.1} ms",
            i + 1,
            p.updates
        );
        checkout_ms.push(ms);
        sleep(Duration::from_millis(700));
    }
    s.close();
    let max_of = |v: &[f64]| percentile(v, 100).unwrap_or(f64::NAN);
    let (ms_save, ms_co) = (max_of(&save_ms), max_of(&checkout_ms));
    let pass = within(ms_save, UPDATE_MAX_MS) && within(ms_co, UPDATE_MAX_MS);
    Ok(Gp {
        id: "GP5",
        pass,
        json: format!(
            "\"save_ms\":{},\"save_max_ms\":{},\"checkout_ms\":{},\"checkout_max_ms\":{},\"limit_ms\":{},\"no_refresh_while_unsaved\":{}",
            num_list(&save_ms),
            json_num(ms_save),
            num_list(&checkout_ms),
            json_num(ms_co),
            json_num(UPDATE_MAX_MS),
            json_bool(dirty_quiet)
        ),
        text: format!(
            "auto-update: after save max {ms_save:.1} ms (median {:.1}), after external git checkout max {ms_co:.1} ms (median {:.1}), limit {UPDATE_MAX_MS} ms; no refresh while unsaved: {dirty_quiet} (recorded)",
            med(&save_ms),
            med(&checkout_ms)
        ),
    })
}

fn gp6(exe: &Path, base: &Path) -> Res {
    let len = |p: &Path| {
        fs::metadata(p)
            .map(|m| m.len())
            .map_err(|e| format!("{}: {e}", p.display()))
    };
    let (c, b) = (len(exe)?, len(base)?);
    let growth = c as i64 - b as i64;
    Ok(Gp {
        id: "GP6",
        pass: size_ok(c, b),
        json: format!(
            "\"exe_bytes\":{c},\"baseline_bytes\":{b},\"growth_bytes\":{growth},\"growth_limit_bytes\":{SIZE_GROWTH_MAX},\"exe_limit_bytes\":{EXE_MAX}"
        ),
        text: format!(
            "exe {c} B vs baseline {b} B: growth {growth:+} B (<= {SIZE_GROWTH_MAX}), whole <= {EXE_MAX} B"
        ),
    })
}

// ---------------------------------------------------------------------------------------------

/// 前のビルドの場所：指定、無ければ作業フォルダ、`exe` の祖先（`target\release\ulide.exe` ならワークスペースの根）
fn find_baseline(given: Option<&PathBuf>, exe: &Path) -> Option<PathBuf> {
    let cands = given.cloned().into_iter().chain(
        std::iter::once(PathBuf::from(BASELINE))
            .chain(exe.ancestors().skip(1).take(4).map(|d| d.join(BASELINE))),
    );
    // CreateProcess は `/` 区切りの相対パスを開けないので、絶対パス（`\` 区切り）にする
    cands
        .into_iter()
        .find(|p| p.exists())
        .map(|p| std::path::absolute(&p).unwrap_or(p))
}

pub fn run(exe: &Path, a: &Args) -> i32 {
    let want = |id: &str| a.only.is_empty() || a.only.iter().any(|s| s == id);
    let base = find_baseline(a.baseline.as_ref(), exe);
    let plan = plan(a.quick);
    let need_repos = ["gp2", "gp3", "gp4", "gp5"].iter().any(|k| want(k));
    let repos = if need_repos {
        match Repos::new() {
            Ok(r) => Some(r),
            Err(e) => return cannot(&e),
        }
    } else {
        None
    };
    let need_base = |id: &str| -> Result<&Path, String> {
        base.as_deref()
            .ok_or_else(|| format!("{id} needs the baseline exe ({BASELINE}); use --baseline"))
    };
    let need_repos = |id: &str| -> Result<&Repos, String> {
        repos.as_ref().ok_or_else(|| format!("{id}: no fixture"))
    };
    let mut out: Vec<Gp> = Vec::new();
    let ids = [
        ("gp1", "GP1"),
        ("gp2", "GP2"),
        ("gp3", "GP3"),
        ("gp4", "GP4"),
        ("gp5", "GP5"),
        ("gp6", "GP6"),
    ];
    for (key, id) in ids {
        if !want(key) {
            continue;
        }
        eprintln!("gitperf: {id} ...");
        let r = match key {
            "gp1" => need_base(id).and_then(|b| gp1(exe, b, &plan)),
            "gp2" => need_repos(id).and_then(|r| gp2(exe, r, &plan)),
            "gp3" => need_repos(id).and_then(|r| gp3(exe, r, &plan)),
            "gp4" => need_base(id).and_then(|b| need_repos(id).and_then(|r| gp4(exe, b, r, &plan))),
            "gp5" => need_repos(id).and_then(|r| gp5(exe, r, &plan)),
            _ => need_base(id).and_then(|b| gp6(exe, b)),
        };
        match r {
            Ok(g) => {
                eprintln!(
                    "{} {} {}",
                    g.id,
                    if g.pass { "PASS" } else { "FAIL" },
                    g.text
                );
                out.push(g);
            }
            Err(e) => {
                eprintln!("{id} could not be measured: {e}");
                out.push(Gp {
                    id,
                    pass: false,
                    json: format!("\"error\":{}", json_str(&e)),
                    text: e,
                });
            }
        }
    }
    let all = out.iter().all(|g| g.pass);
    let items: Vec<String> = out
        .iter()
        .map(|g| {
            format!(
                "{{\"id\":\"{}\",\"pass\":{},{}}}",
                g.id,
                json_bool(g.pass),
                g.json
            )
        })
        .collect();
    println!(
        "{{\"kind\":\"gitperf\",\"quick\":{},\"results\":[{}],\"pass\":{}}}",
        json_bool(a.quick),
        items.join(","),
        json_bool(all)
    );
    if all { 0 } else { 1 }
}

fn cannot(why: &str) -> i32 {
    println!("{{\"kind\":\"gitperf\",\"error\":{}}}", json_str(why));
    eprintln!("gitperf: could not measure: {why}");
    2
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn parses_args() {
        assert_eq!(parse_args(&a(&[])).unwrap(), Some(Args::default()));
        let x = parse_args(&a(&[
            "--exe",
            "u.exe",
            "--baseline",
            "b.exe",
            "--only",
            "GP1,gp6",
            "--quick",
        ]))
        .unwrap()
        .unwrap();
        assert_eq!(x.exe, Some("u.exe".into()));
        assert_eq!(x.baseline, Some("b.exe".into()));
        assert_eq!(x.only, vec!["gp1", "gp6"]);
        assert!(x.quick);
        assert!(parse_args(&a(&["--only", "gp7"])).is_err());
        assert!(parse_args(&a(&["--exe"])).is_err());
        assert!(parse_args(&a(&["--x"])).is_err());
        assert_eq!(parse_args(&a(&["-h"])).unwrap(), None);
    }

    #[test]
    fn thresholds() {
        assert!(within_pct(110.0, 100.0, 10.0));
        assert!(!within_pct(110.1, 100.0, 10.0));
        assert!(!within_pct(f64::NAN, 100.0, 10.0));
        assert!(!within_pct(1.0, 0.0, 10.0));
        assert!(within(1.0, 1.0) && !within(1.1, 1.0) && !within(f64::NAN, 1.0));
        assert!((pct_change(110.0, 100.0) - 10.0).abs() < 1e-9);
        assert!(pct_change(1.0, 0.0).is_nan());
    }

    #[test]
    fn size_budget_is_120_kib_and_10_mb() {
        assert!(size_ok(5_000_000 + 122_880, 5_000_000));
        assert!(!size_ok(5_000_000 + 122_881, 5_000_000));
        assert!(size_ok(4_000_000, 5_000_000));
        assert!(!size_ok(10_000_001, 9_999_000));
    }

    #[test]
    fn quick_plan_is_shorter() {
        let (q, f) = (plan(true), plan(false));
        assert!(q.idle_s < f.idle_s && q.samples < f.samples && q.updates <= f.updates);
        assert_eq!(f.idle_s, 60);
    }

    #[test]
    fn modify_big_makes_three_kinds_of_hunks() {
        let src: String = (1..=1000).map(|i| format!("line {i}\n")).collect();
        let out = modify_big(&src);
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines.len(), 1000); // 変更 ±0、追加 +1、削除 −1
        assert_eq!(lines[99], "// gitperf: modified line");
        assert_eq!(lines[299], "line 300");
        assert_eq!(lines[300], "// gitperf: added line");
        assert!(!out.contains("line 600\n"));
        assert!(out.contains("line 601\n"));
    }

    #[test]
    fn s2_fixture_is_100_files_10k_lines() {
        let files = fixtures::s2_files();
        assert_eq!(files.len(), 100);
        let lines: usize = files.iter().map(|(_, t)| t.lines().count()).sum();
        assert!((9_000..=10_100).contains(&lines), "{lines}");
        assert!(files.iter().any(|(p, _)| p == BIG));
        assert!(files.iter().any(|(p, _)| p == SMALL_MODIFIED));
        assert!(files.iter().any(|(p, _)| p == CLEAN));
    }

    /// 本物の git で作る（git が無い環境では何もしない）。GUI は使わない
    #[test]
    fn builds_a_hermetic_repository() {
        if Command::new("git").arg("--version").output().is_err() {
            return;
        }
        let r = Repos::new().expect("fixture");
        let out = git_cmd(&r.git, &r.cfg)
            .args(["status", "--porcelain"])
            .output()
            .unwrap();
        let s = String::from_utf8_lossy(&out.stdout).into_owned();
        assert!(
            s.contains("src/big.rs") && s.contains("src/app/m00.rs"),
            "{s}"
        );
        assert!(s.contains("?? src/untracked.rs"), "{s}");
        assert_eq!(s.lines().count(), 3, "{s}");
        let b = git_cmd(&r.git, &r.cfg)
            .args(["rev-parse", "--abbrev-ref", "HEAD"])
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&b.stdout).trim(), "main");
        assert!(!r.plain.join(".git").exists());
        let root = r._tmp.0.clone();
        drop(r);
        assert!(!root.exists());
    }
}
