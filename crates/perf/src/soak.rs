//! `soak`：長時間試験 L1（BAT-005、M-037 §4.2 L1、contracts/perf-cli.md §3、R-10）。
//!
//! S2 で IDE を起動し、`.opened` の 10 秒後から 60 秒の PWS の最大を「開始時」とする。指定時間が過ぎるまで次の 1 周を繰り返す：
//! (a) Ctrl+P → ファイル名 → Enter → 1 文字入力 → Ctrl+S → Ctrl+W、(b) ターミナルを開く → `dir` → 出力が止まるまで待つ → 閉じる（Alt+T, C）。
//! 終わったら 10 秒待って 60 秒の PWS の最大を「終了時」とし、比（終了時 ÷ 開始時）を出す。
//! 比 ≤ 1.10 かつ失敗 0 で 0、それ以外 1、起動できなければ 2。S2 は測定ごとに作り直す生成物なので、入力で書き換わっても構わない。

use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::{Duration, Instant};

use windows::Win32::UI::Input::KeyboardAndMouse::{VK_C, VK_P, VK_RETURN, VK_S, VK_W};

use crate::e2e_ctx::{Ed, WAIT_MS};
use crate::e2e_term::Term;
use crate::input::{self, Mods};
use crate::proc::Ide;
use crate::report::{json_bool, json_num};
use crate::{cannot_measure, treeperf};

/// 終了時 ÷ 開始時の上限（NFR-005）
pub const RATIO_MAX: f64 = 1.10;
/// MB ＝ 10^6 バイト（TBL-005）
const MB: f64 = 1_000_000.0;
/// 毎周開く S2 のファイル（`s2_files` の 1 つ。名前検索の先頭の候補は決まった順）
const FILE: &str = "m03.rs";

/// 60 秒（1 秒ごと）の PWS の最大（バイト）。IDE が終了したら None
fn pws_max_60s(ide: &Ide) -> Option<u64> {
    let mut max = 0u64;
    for i in 0..60 {
        if i > 0 {
            sleep(Duration::from_secs(1));
        }
        max = max.max(ide.memory()?.0);
    }
    Some(max)
}

/// ファイルの 1 周：Ctrl+P → 名前 → Enter → 入力 → 保存 → 閉じる
fn file_cycle(ed: &Ed) -> Result<(), String> {
    let n = ed.full()?.tabs.len();
    ed.fg()?;
    input::chord(Mods::CTRL, VK_P);
    ed.wait("Ctrl+P opens the quick-open", WAIT_MS, |f| {
        f.quick_open.as_ref().is_some_and(|q| q.open)
    })?;
    ed.fg()?;
    input::type_text(FILE);
    let want = FILE.chars().count() as u64;
    ed.wait("the quick-open has candidates", WAIT_MS, |f| {
        f.quick_open
            .as_ref()
            .is_some_and(|q| q.open && q.query_chars == want && q.total > 0 && q.status == "count")
    })?;
    input::tap(VK_RETURN);
    let f = ed.wait(&format!("{FILE} opened"), WAIT_MS, |f| {
        f.is_active(FILE) && !f.busy() && f.tabs.len() == n + 1
    })?;
    sleep(Duration::from_secs(1));
    let before = f.p.len;
    ed.fg()?;
    input::type_text("x");
    ed.wait("the typed character lands", WAIT_MS, |f| f.p.len > before)?;
    input::chord(Mods::CTRL, VK_S);
    ed.wait("saved", WAIT_MS, |f| {
        !f.busy() && !f.tabs.iter().any(|t| t.dirty)
    })?;
    input::chord(Mods::CTRL, VK_W);
    ed.wait("the tab closed", WAIT_MS, |f| {
        f.tabs.len() == n && f.dialog.is_none()
    })?;
    Ok(())
}

/// ターミナルの 1 周：開く → `dir` → 2 秒 → 閉じる。ワークスペースを開いているとシェルの作業フォルダはその中なので、
/// プロンプトの文字列には頼らず、シェルが動き出した（`running`）ことだけを待つ
fn term_cycle(tm: &Term) -> Result<(), String> {
    tm.toggle()?;
    tm.wait_t("the shell is running", 10_000, |t| {
        t.panel_visible && t.state == "running"
    })?;
    sleep(Duration::from_secs(1));
    tm.run("dir")?;
    sleep(Duration::from_secs(2));
    tm.menu(VK_C)?;
    tm.wait_t("the terminal closed", WAIT_MS, |t| !t.panel_visible)?;
    Ok(())
}

pub fn run(minutes: u64, exe: &Path) -> i32 {
    let s2 = match treeperf::s2_env() {
        Ok(e) => e,
        Err(e) => return cannot_measure("soak", &e),
    };
    let Ok(home) = std::env::var("USERPROFILE") else {
        return cannot_measure("soak", "USERPROFILE is not set");
    };
    let mut env: Vec<(&str, &str)> = s2.iter().map(|(k, v)| (*k, v.as_str())).collect();
    env.push(("PROMPT", "$P$G"));
    let ed = match Ed::launch_bare(exe, None, &env) {
        Ok(e) => e,
        Err(e) => return cannot_measure("soak", &e),
    };
    // 後始末（IDE を閉じる）を 1 か所で行う
    let tm = Term {
        ed,
        tc: PathBuf::new(),
        home,
    };
    let r = measure(&tm, minutes);
    tm.ed.finish();
    match r {
        Ok(j) => {
            println!("{}", j.json());
            eprintln!(
                "soak: {} min, {} cycles, PWS {:.2} -> {} MB, ratio {} (<= {RATIO_MAX}), failures {} -> {}",
                j.minutes,
                j.cycles,
                j.start_mb,
                j.end_mb.map_or("n/a".into(), |v| format!("{v:.2}")),
                j.ratio().map_or("n/a".into(), |v| format!("{v:.3}")),
                j.failures,
                if j.pass() { "PASS" } else { "FAIL" }
            );
            if j.pass() { 0 } else { 1 }
        }
        Err(e) => cannot_measure("soak", &e),
    }
}

struct SoakResult {
    minutes: u64,
    cycles: u32,
    start_mb: f64,
    end_mb: Option<f64>,
    failures: u32,
}

impl SoakResult {
    fn ratio(&self) -> Option<f64> {
        self.end_mb
            .filter(|_| self.start_mb > 0.0)
            .map(|e| e / self.start_mb)
    }

    fn pass(&self) -> bool {
        self.failures == 0 && self.ratio().is_some_and(|r| r <= RATIO_MAX)
    }

    fn json(&self) -> String {
        let opt = |v: Option<f64>| v.map_or("null".to_string(), json_num);
        format!(
            "{{\"kind\":\"soak\",\"minutes\":{},\"cycles\":{},\"start_pws_mb\":{},\"end_pws_mb\":{},\"ratio\":{},\"failures\":{},\"pass\":{}}}",
            self.minutes,
            self.cycles,
            json_num(self.start_mb),
            opt(self.end_mb),
            opt(self.ratio()),
            self.failures,
            json_bool(self.pass())
        )
    }
}

/// 開始時の値を取る前の慣らしの周回数（A-024）
const WARMUP_CYCLES: u32 = 3;

fn measure(tm: &Term, minutes: u64) -> Result<SoakResult, String> {
    let ide = &tm.ed.ide;
    ide.wait_opened(30_000)
        .ok_or(".opened did not arrive within 30 s (or the IDE exited)")?;
    // 慣らし：最初の数周はファイル名の索引・ターミナル・フォントなどの一度きりの確保を含むので、
    // 開始時の値はその後に取る（NFR-012 の「開始時」＝繰り返し操作を続けている状態の始まり：A-024）
    for i in 0..WARMUP_CYCLES {
        file_cycle(&tm.ed)
            .and_then(|()| term_cycle(tm))
            .map_err(|e| format!("warm-up cycle {} failed: {e}", i + 1))?;
    }
    eprintln!(
        "soak: {WARMUP_CYCLES} warm-up cycles done; waiting 10 s, then sampling the start PWS for 60 s"
    );
    sleep(Duration::from_secs(10));
    let start = pws_max_60s(ide).ok_or("the IDE exited before the start sample")?;
    eprintln!(
        "soak: start PWS max {:.2} MB; cycling for {minutes} min",
        start as f64 / MB
    );
    let deadline = Instant::now() + Duration::from_secs(minutes * 60);
    let (mut cycles, mut failures) = (0u32, 0u32);
    while Instant::now() < deadline {
        let r = file_cycle(&tm.ed).and_then(|()| term_cycle(tm));
        match r {
            Ok(()) => {
                cycles += 1;
                if cycles.is_multiple_of(10) {
                    eprintln!("soak: {cycles} cycles");
                }
            }
            Err(e) => {
                eprintln!("soak: cycle {} failed: {e}", cycles + 1);
                failures += 1;
                break;
            }
        }
    }
    eprintln!("soak: {cycles} cycles done; waiting 10 s, then sampling the end PWS for 60 s");
    sleep(Duration::from_secs(10));
    let end = pws_max_60s(ide);
    if end.is_none() {
        failures += 1;
    }
    Ok(SoakResult {
        minutes,
        cycles,
        start_mb: start as f64 / MB,
        end_mb: end.map(|e| e as f64 / MB),
        failures,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(start: f64, end: Option<f64>, failures: u32) -> SoakResult {
        SoakResult {
            minutes: 480,
            cycles: 100,
            start_mb: start,
            end_mb: end,
            failures,
        }
    }

    #[test]
    fn ratio_and_pass() {
        assert!(r(20.0, Some(22.0), 0).pass()); // 1.10 ちょうどは合格
        assert!(!r(20.0, Some(22.1), 0).pass());
        assert!(!r(20.0, Some(20.0), 1).pass());
        assert!(!r(20.0, None, 1).pass());
        assert!(!r(0.0, Some(1.0), 0).pass());
    }

    #[test]
    fn json_shape() {
        assert_eq!(
            r(20.0, Some(21.0), 0).json(),
            "{\"kind\":\"soak\",\"minutes\":480,\"cycles\":100,\"start_pws_mb\":20.00,\"end_pws_mb\":21.00,\"ratio\":1.05,\"failures\":0,\"pass\":true}"
        );
        assert!(
            r(20.0, None, 1)
                .json()
                .contains("\"end_pws_mb\":null,\"ratio\":null")
        );
    }
}
