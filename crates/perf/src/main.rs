//! ulide-perf：開発用の E2E・性能測定ツール（配布物に含めない：M-037 の部分集合。contracts/perf-cli.md）。
//!
//! ```text
//! ulide-perf startup [--runs 20] [--rammap <path> | --cold] [--exe <path>]
//! ulide-perf idle    [--tabs <n> [--dirty <k>] | --s2 | --s2d] [--exe <path>]
//! ulide-perf e2e     [--only shell|edit|file|tab|clip|ime|syntax|find|tree|ops|repaint|watch|recovery|terminal|settings|exit|keys|termtabs|termwin|git] [--exe <path>] [--shots <dir>]
//! ulide-perf latency [--samples 100] [--lines 1000] [--during-open <path> | --tab-switch | --page [--two-tabs] | --file [<path>] | --s2] [--warm none|pin|sibling|other] [--exe <path>]
//! ulide-perf tabmem  [--exe <path>]
//! ulide-perf synmem  [--exe <path>]
//! ulide-perf open    [--runs 20] [--file <path>] [--exe <path>]
//! ulide-perf savekill [--runs 20] [--exe <path>]
//! ulide-perf dpi     [--attach | --simulate <dpi>] [--exe <path>]
//! ulide-perf ime     [--cycles 30] [--shots <dir>] [--exe <path>]
//! ulide-perf findperf [--samples 100] [--warm none|pin|sibling|other] [--exe <path>]
//! ulide-perf treeperf [--rammap <path>] [--exe <path>]
//! ulide-perf treeopperf [--warm none|pin|sibling|other] [--exe <path>]
//! ulide-perf watchperf [--exe <path>]
//! ulide-perf recoveryperf [--exe <path>]
//! ulide-perf recoverykill [--runs 20] [--exe <path>]
//! ulide-perf paintprof --scenario find|page|tab|type [--samples 100] [--gap <ms>] [--warm none|pin|sibling|other] [--no-dup] [--exe <path>]
//! ulide-perf termbench [--bytes 10000000] [--runs 20]
//! ulide-perf settingsperf [--exe <path>] [--baseline <path>] [--only sp1,sp2,...]
//! ulide-perf gitperf   [--exe <path>] [--baseline <path>] [--only gp1,gp2,...] [--quick]
//! ulide-perf exitperf  [--exe <path>] [--baseline <path>] [--only ex1,ex2]
//! ulide-perf termperf  [--warm none|other] [--only tm1,tm2,...]
//! ulide-perf append  baseline --source <MR-id>[,<MR-id>...] --machine <id> --reason <text> | correction --target <id> --reason <text> | raw <file>  [--records <remote>] [--no-push]
//! ulide-perf soak    [--minutes 480] [--exe <path>]
//! ulide-perf run     [--kind auto|formal|soak] [--exe <path>] [--package <dir>] [--config <toml>] [--records <remote>] [--no-push|--push] [--quick] [--minutes <n>] [--baseline-file <jsonl>] [--out <file>]
//! ulide-perf termchild colors|progress|unsupported|wide|seq <n>|flood <bytes> [--per-char]|ignore-close|echo-ready
//! ```
//!
//! 標準出力に 1 行の JSON、標準エラーに人が読む要約。終了コード：0＝合格、1＝不合格あり、2＝測定できなかった。
//! 測定中はマウス・キーボードに触らないこと。

mod capture;
mod clip;
mod coldstart;
mod dialog;
mod dpi;
mod dpi_sim;
mod e2e;
mod e2e_clip;
mod e2e_ctx;
mod e2e_edit;
mod e2e_exit;
mod e2e_file;
mod e2e_find;
mod e2e_git;
mod e2e_ime;
mod e2e_keys;
mod e2e_ops;
mod e2e_recovery;
mod e2e_repaint;
mod e2e_settings;
mod e2e_syntax;
mod e2e_tab;
mod e2e_term;
mod e2e_termtabs;
mod e2e_termwin;
mod e2e_tree;
mod e2e_watch;
mod exitperf;
mod findperf;
mod fixtures;
mod gitperf;
mod harness;
mod ime;
mod input;
mod json;
mod latency;
mod layout;
mod open;
mod paintprof;
mod probe;
mod proc;
mod record;
mod recoveryperf;
mod recyclebin;
mod report;
mod savekill;
mod settings_guard;
mod settingsperf;
mod soak;
mod synmem;
mod tabmem;
mod termbench;
mod termchild;
mod termperf;
mod treeopperf;
mod treeperf;
mod verdict;
mod watchperf;

use std::path::PathBuf;
use std::process::Command;
use std::thread::sleep;
use std::time::Duration;

use paintprof::Warm;
use report::{json_bool, json_num, json_str};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};

const USAGE: &str = "usage:
  ulide-perf startup [--runs N] [--rammap <path> | --cold] [--exe <path>]
  ulide-perf idle    [--tabs N [--dirty K] | --s2 | --s2d] [--exe <path>]
  ulide-perf e2e     [--only shell|edit|file|tab|clip|ime|syntax|find|tree|ops|repaint|watch|recovery|terminal|settings|exit|keys|termtabs|termwin|git] [--exe <path>] [--shots <dir>]
  ulide-perf latency [--samples N] [--lines N] [--during-open <path> | --tab-switch | --page [--two-tabs] | --file [<path>] | --s2] [--warm none|pin|sibling|other] [--exe <path>]
  ulide-perf tabmem  [--exe <path>]
  ulide-perf synmem  [--exe <path>]
  ulide-perf open    [--runs N] [--file <path>] [--exe <path>]
  ulide-perf savekill [--runs N] [--exe <path>]
  ulide-perf dpi     [--attach | --simulate <dpi>] [--exe <path>]
  ulide-perf ime     [--cycles N] [--shots <dir>] [--exe <path>]
  ulide-perf findperf [--samples N] [--warm none|pin|sibling|other] [--exe <path>]
  ulide-perf treeperf [--rammap <path>] [--exe <path>]
  ulide-perf treeopperf [--warm none|pin|sibling|other] [--exe <path>]
  ulide-perf watchperf [--exe <path>]
  ulide-perf recoveryperf [--exe <path>]
  ulide-perf recoverykill [--runs N] [--exe <path>]
  ulide-perf paintprof --scenario find|page|tab|type [--samples N] [--gap <ms>] [--warm none|pin|sibling|other] [--no-dup] [--exe <path>]
  ulide-perf termbench [--bytes N] [--runs N]
  ulide-perf settingsperf [--exe <path>] [--baseline <path>] [--only sp1,...,sp6]
  ulide-perf gitperf   [--exe <path>] [--baseline <path>] [--only gp1,...,gp6] [--quick]
  ulide-perf exitperf  [--exe <path>] [--baseline <path>] [--only ex1,ex2]
  ulide-perf termperf  [--warm none|other] [--only tm1,...,tm8,tm10,...,tm19] [--exe <path>]
  ulide-perf append baseline --source <MR-id>[,<MR-id>...] --machine <id> --reason <text> [--records <remote>] [--no-push]
  ulide-perf append correction --target <id> --reason <text> [--records <remote>] [--no-push]
  ulide-perf append raw <file> [--records <remote>] [--no-push]
  ulide-perf soak    [--minutes N] [--exe <path>]
  ulide-perf run     [--kind auto|formal|soak] [--exe <path>] [--package <dir>] [--config <toml>] [--records <remote>] [--no-push | --push] [--quick] [--minutes N] [--baseline-file <jsonl>] [--out <file>]
  ulide-perf termchild colors|progress|unsupported|wide|seq <n>|flood <bytes> [--per-char]|ignore-close|echo-ready
exit: 0 = pass, 1 = failure, 2 = could not measure";

/// NFR-001：起動 → 編集可能状態の中央値の上限（ms）
const STARTUP_BUDGET_MS: f64 = 100.0;
/// ASM-081 の基準
const IDLE_PWS_MAX_MB: f64 = 30.0;
const IDLE_CPU_MAX_PCT: f64 = 0.1;
const MB: f64 = 1024.0 * 1024.0;

/// `e2e` で実行する範囲：シェル（E01〜E13）・編集（E20〜E34）・ファイル（E40〜E59）・タブ（E60〜E79）・
/// クリップボード（E80〜E90）・IME（E91〜E99）・構文ハイライト（E100〜E114）・検索・置換（E115〜E133）・
/// ワークスペース・ツリー・ファイル名検索（E134〜E158）・ツリーのファイル操作（E159〜E183）
#[derive(Debug, PartialEq, Clone, Copy)]
enum Only {
    /// 指定なし：E01〜E306 すべて
    Both,
    Shell,
    Edit,
    File,
    Tab,
    Clip,
    Ime,
    Syntax,
    /// 検索・置換（E115〜E133：単位 #7）
    Find,
    /// ワークスペース・ファイルツリー・ファイル名検索（E134〜E158：単位 #8）
    Tree,
    /// ツリーのファイル操作（E159〜E183：単位 #9）
    Ops,
    /// 全画面の描き直し（E233〜E242：単位 #16）
    Repaint,
    /// 外部変更の検知・反映（E184〜E208：単位 #10）
    Watch,
    /// ターミナル（E243〜E264：単位 #12）
    Terminal,
    /// 設定・テーマ・フォント（E265〜E284：単位 #14）
    Settings,
    /// 終了の確認・複数のウィンドウ（E285〜E299：単位 #14）
    Exit,
    /// ショートカット・マウスなしの操作の補い（E300〜E306：AC-076・AC-105）
    Keys,
    /// 未保存内容の退避・復元とエラーログ（E209〜E232：単位 #11）
    Recovery,
    /// 複数ターミナルのタブ（E323〜E340：単位 #19）
    Termtabs,
    Termwin,
    Git,
}

#[derive(Debug, PartialEq)]
enum Cmd {
    Startup {
        runs: usize,
        rammap: Option<PathBuf>,
        /// `--cold`：各試行の前に NtSetSystemInformation でスタンバイリストを破棄する（単位 #15：R-03）
        cold: bool,
        exe: Option<PathBuf>,
    },
    Idle {
        exe: Option<PathBuf>,
        /// `--tabs n --dirty k`：タブの数と、先頭から未保存にする数
        tabs: Option<(usize, usize)>,
    },
    E2e {
        exe: Option<PathBuf>,
        shots: Option<PathBuf>,
        only: Only,
    },
    Latency {
        samples: usize,
        lines: usize,
        during_open: Option<PathBuf>,
        tab_switch: bool,
        /// PageDown／PageUp を交互に送る（1 画面分の描き直しの遅延。単位 #4 の SC-002 の比較用）
        page: bool,
        /// `--two-tabs`（`--page` と組み合わせる）：`--tab-switch` と同じ 2 つの 1,000 行のタブ・同じ監視領域で PageDown／PageUp を測る
        /// （単位 #4 の SC-002 の比較を同じ条件で行う：PO 判断 2026-11-30）
        two_tabs: bool,
        /// `--file [<path>]`：ファイルを開いて 500 行目で測る（単位 #6。値を省略すると `s2_1000.rs`）
        file: Option<PathBuf>,
        /// `--warm`（`--page`・`--tab-switch` だけ）：標本の間、測定ツールが CPU を固定・空回しする
        /// （PO 判断 2026-12-01：描画の速さの予算は温めた CPU で判定し、既定の `none` は参考値）
        warm: Warm,
        exe: Option<PathBuf>,
    },
    Tabmem {
        exe: Option<PathBuf>,
    },
    Synmem {
        exe: Option<PathBuf>,
    },
    Open {
        runs: usize,
        file: Option<PathBuf>,
        exe: Option<PathBuf>,
    },
    Savekill {
        runs: usize,
        exe: Option<PathBuf>,
    },
    Dpi {
        attach: bool,
        simulate: Option<u32>,
        exe: Option<PathBuf>,
    },
    Ime {
        cycles: usize,
        shots: Option<PathBuf>,
        exe: Option<PathBuf>,
    },
    /// 検索・置換の入力の遅延・すべて置換（単位 #7：contracts/perf-cli.md §3）
    Findperf {
        samples: usize,
        /// `--warm`：同期の入力（sync）の区間だけ CPU を固定・空回しする（PO 判断 2026-12-01）
        warm: Warm,
        exe: Option<PathBuf>,
    },
    /// `idle --s2`：S2 のワークスペースを開いて `srcig.rs` を開いたまま放置する（単位 #8：contracts/perf-cli.md §4）
    IdleS2 {
        /// `--s2d`：開いた文書に 1 文字入力して 6 秒待ってから測る（S2D：単位 #15）
        dirty: bool,
        exe: Option<PathBuf>,
    },
    /// `latency --s2`：同じ起動で `big.rs` に文字を入力する（単位 #8：contracts/perf-cli.md §4）
    LatencyS2 {
        samples: usize,
        exe: Option<PathBuf>,
    },
    /// ツリーの展開・名前一覧の作成・検索語の入力・メモリ（単位 #8：contracts/perf-cli.md §3）。
    /// `--rammap` があれば 1 回目の前にスタンバイリストを空にして冷えた値も記録する（`startup --rammap` と同じ方法）
    Treeperf {
        rammap: Option<PathBuf>,
        exe: Option<PathBuf>,
    },
    /// ツリーのファイル操作の時間・入力の遅延・メモリ・後始末（単位 #9：specs/009-tree-file-ops/contracts/perf-cli.md §3）
    Treeopperf {
        /// `--warm`：TO1・TO2（名前入力の表示・入力）の区間だけ CPU を固定・空回しする（PO 判断 2026-12-01）
        warm: Warm,
        exe: Option<PathBuf>,
    },
    /// 描き直しの段階別の測定（単位 #16：specs/012-fast-full-repaint/contracts/perf-cli.md §2）
    Paintprof(paintprof::Args),
    /// 外部変更の反映の時間・大量の変更・echo・アイドル・メモリ・スレッド・除外（単位 #10：specs/010-external-change/contracts/perf-cli.md §3）
    Watchperf {
        exe: Option<PathBuf>,
    },
    /// 退避・復元・ログの時間・入力の遅延・メモリ・大きさ（単位 #11：specs/011-recovery-errlog/contracts/perf-cli.md §3）
    Recoveryperf {
        exe: Option<PathBuf>,
    },
    /// 強制終了からの復元（AC-096、SC-002：specs/011-recovery-errlog/contracts/perf-cli.md §4）
    Recoverykill {
        runs: usize,
        exe: Option<PathBuf>,
    },
    /// ターミナルのモデルへ 10 MB を流し込む時間（単位 #12：contracts/perf-cli.md §4）
    Termbench(termbench::Args),
    Termperf(termperf::Args),
    /// 設定・テーマ・フォントの測定 SP1〜SP6（単位 #14：contracts/perf-cli.md §3）
    Settingsperf(settingsperf::Args),
    Exitperf(exitperf::Args),
    /// Git 状態表示の測定 GP1〜GP6（単位 #21：contracts/perf-cli.md §3）
    Gitperf(gitperf::Args),
    /// 長時間試験 L1（単位 #15：contracts/perf-cli.md §3）
    Soak {
        minutes: u64,
        exe: Option<PathBuf>,
    },
    /// 自動測定の一括実行（単位 #15：contracts/perf-cli.md §1）
    Run(harness::Args),
    /// 測定記録の追記（単位 #16：contracts/perf-cli.md §2）
    Append(record::AppendArgs),
    /// ターミナルの中で動かす試験用の子プログラム（単位 #12：contracts/perf-cli.md §1）。引数は `termchild` の後ろ
    Termchild(Vec<String>),
    Help,
}

fn parse_args(args: &[String]) -> Result<Cmd, String> {
    let Some(sub) = args.first() else {
        return Err("missing subcommand".into());
    };
    if sub == "paintprof" {
        return Ok(paintprof::parse_args(&args[1..])?.map_or(Cmd::Help, Cmd::Paintprof));
    }
    if sub == "termperf" {
        return Ok(termperf::parse_args(&args[1..])?.map_or(Cmd::Help, Cmd::Termperf));
    }
    if sub == "exitperf" {
        return Ok(exitperf::parse_args(&args[1..])?.map_or(Cmd::Help, Cmd::Exitperf));
    }
    if sub == "gitperf" {
        return Ok(gitperf::parse_args(&args[1..])?.map_or(Cmd::Help, Cmd::Gitperf));
    }
    if sub == "settingsperf" {
        return Ok(settingsperf::parse_args(&args[1..])?.map_or(Cmd::Help, Cmd::Settingsperf));
    }
    if sub == "termbench" {
        return Ok(termbench::parse_args(&args[1..])?.map_or(Cmd::Help, Cmd::Termbench));
    }
    if sub == "run" {
        return Ok(harness::parse_args(&args[1..])?.map_or(Cmd::Help, Cmd::Run));
    }
    if sub == "append" {
        return record::parse_append_args(&args[1..]).map(Cmd::Append);
    }
    if sub == "termchild" {
        return Ok(Cmd::Termchild(args[1..].to_vec()));
    }
    let mut runs = 20usize;
    let mut cycles = 30usize;
    let (mut samples, mut lines) = (100usize, 1000usize);
    let (mut rammap, mut exe, mut shots) = (None, None, None);
    let (mut only, mut attach, mut simulate) = (Only::Both, false, None);
    let (mut file, mut during_open) = (None, None);
    let (mut tabs, mut dirty, mut tab_switch) = (None::<usize>, None::<usize>, false);
    let (mut page, mut two_tabs) = (false, false);
    let mut lat_file: Option<PathBuf> = None;
    let (mut s2, mut s2d, mut cold) = (false, false, false);
    let mut minutes = 480u64;
    let mut warm = Warm::None;
    let mut it = args[1..].iter();
    while let Some(a) = it.next() {
        // `--file` の値は省略できる：次が値（`--` で始まらない）か
        let next_is_value = it.clone().next().is_some_and(|p| !p.starts_with("--"));
        let mut value = |name: &str| {
            it.next()
                .cloned()
                .ok_or_else(|| format!("{name} needs a value"))
        };
        match (sub.as_str(), a.as_str()) {
            ("open", "--file") => file = Some(PathBuf::from(value("--file")?)),
            ("latency", "--during-open") => {
                during_open = Some(PathBuf::from(value("--during-open")?))
            }
            ("startup" | "open" | "savekill" | "recoverykill", "--runs") => {
                let v = value("--runs")?;
                runs = v
                    .parse()
                    .ok()
                    .filter(|&n| n > 0)
                    .ok_or_else(|| format!("--runs: positive integer expected: {v}"))?;
            }
            ("startup" | "treeperf", "--rammap") => {
                rammap = Some(PathBuf::from(value("--rammap")?))
            }
            ("idle" | "latency", "--s2") => s2 = true,
            ("idle", "--s2d") => s2d = true,
            ("startup", "--cold") => cold = true,
            ("soak", "--minutes") => {
                let v = value("--minutes")?;
                minutes = v
                    .parse()
                    .ok()
                    .filter(|&n| n > 0)
                    .ok_or_else(|| format!("--minutes: positive integer expected: {v}"))?;
            }
            ("latency", "--tab-switch") => tab_switch = true,
            ("latency", "--page") => page = true,
            ("latency", "--two-tabs") => two_tabs = true,
            // 値を省略すると既定の準備ファイル
            ("latency", "--file") => {
                lat_file = Some(if next_is_value {
                    PathBuf::from(value("--file")?)
                } else {
                    PathBuf::from(latency::DEFAULT_FILE)
                });
            }
            ("idle", "--tabs") => tabs = Some(positive(&value("--tabs")?, "--tabs")?),
            ("idle", "--dirty") => {
                let v = value("--dirty")?;
                dirty = Some(
                    v.parse()
                        .map_err(|_| format!("--dirty: non-negative integer expected: {v}"))?,
                );
            }
            ("latency" | "findperf" | "treeopperf", "--warm") => {
                warm = Warm::parse(&value("--warm")?)?
            }
            ("latency" | "findperf", "--samples") => {
                samples = positive(&value("--samples")?, "--samples")?
            }
            ("latency", "--lines") => lines = positive(&value("--lines")?, "--lines")?,
            ("e2e", "--only") => {
                only = match value("--only")?.as_str() {
                    "edit" => Only::Edit,
                    "shell" => Only::Shell,
                    "file" => Only::File,
                    "tab" => Only::Tab,
                    "clip" => Only::Clip,
                    "ime" => Only::Ime,
                    "syntax" => Only::Syntax,
                    "find" => Only::Find,
                    "tree" => Only::Tree,
                    "ops" => Only::Ops,
                    "repaint" => Only::Repaint,
                    "watch" => Only::Watch,
                    "recovery" => Only::Recovery,
                    "terminal" => Only::Terminal,
                    "settings" => Only::Settings,
                    "exit" => Only::Exit,
                    "keys" => Only::Keys,
                    "termtabs" => Only::Termtabs,
                    "termwin" => Only::Termwin,
                    "git" => Only::Git,
                    other => {
                        return Err(format!(
                            "--only: shell, edit, file, tab, clip, ime, syntax, find, repaint, tree, ops, watch, recovery, terminal, settings, exit, keys, termtabs, termwin or git expected: {other}"
                        ));
                    }
                }
            }
            ("ime", "--cycles") => cycles = positive(&value("--cycles")?, "--cycles")?,
            ("dpi", "--attach") => attach = true,
            ("dpi", "--simulate") => {
                let v = value("--simulate")?;
                simulate = Some(
                    v.parse::<u32>()
                        .ok()
                        .filter(|d| (97..=960).contains(d))
                        .ok_or_else(|| format!("--simulate: DPI in 97..=960 expected: {v}"))?,
                );
            }
            (
                "startup" | "idle" | "e2e" | "latency" | "dpi" | "open" | "savekill" | "tabmem"
                | "ime" | "synmem" | "findperf" | "treeperf" | "treeopperf" | "watchperf"
                | "recoveryperf" | "recoverykill" | "soak",
                "--exe",
            ) => exe = Some(PathBuf::from(value("--exe")?)),
            ("e2e" | "ime", "--shots") => shots = Some(PathBuf::from(value("--shots")?)),
            (_, "--help" | "-h") => return Ok(Cmd::Help),
            (s, other) => return Err(format!("unknown argument for '{s}': {other}")),
        }
    }
    match sub.as_str() {
        "startup" if cold && rammap.is_some() => {
            Err("--cold cannot be combined with --rammap".into())
        }
        "startup" => Ok(Cmd::Startup {
            runs,
            rammap,
            cold,
            exe,
        }),
        "idle" if s2 && s2d => Err("--s2 cannot be combined with --s2d".into()),
        "idle" if (s2 || s2d) && (tabs.is_some() || dirty.is_some()) => {
            Err("--s2 and --s2d cannot be combined with --tabs or --dirty".into())
        }
        "idle" if s2 || s2d => Ok(Cmd::IdleS2 { dirty: s2d, exe }),
        "soak" => Ok(Cmd::Soak { minutes, exe }),
        "idle" => match (tabs, dirty) {
            (None, Some(_)) => Err("--dirty needs --tabs".into()),
            (Some(n), d) if d.unwrap_or(0) > n => {
                Err(format!("--dirty must not exceed --tabs ({n})"))
            }
            (t, d) => Ok(Cmd::Idle {
                exe,
                tabs: t.map(|n| (n, d.unwrap_or(0))),
            }),
        },
        "tabmem" => Ok(Cmd::Tabmem { exe }),
        "synmem" => Ok(Cmd::Synmem { exe }),
        "e2e" => Ok(Cmd::E2e { exe, shots, only }),
        "latency" if tab_switch && during_open.is_some() => {
            Err("--tab-switch cannot be combined with --during-open".into())
        }
        "latency" if page && (tab_switch || during_open.is_some()) => {
            Err("--page cannot be combined with --tab-switch or --during-open".into())
        }
        "latency" if s2 && (tab_switch || page || two_tabs || during_open.is_some() || lat_file.is_some()) => {
            Err("--s2 cannot be combined with --tab-switch, --page, --two-tabs, --during-open or --file".into())
        }
        "latency" if warm != Warm::None && !(page || tab_switch) => {
            Err("--warm needs --page or --tab-switch".into())
        }
        "latency" if s2 => Ok(Cmd::LatencyS2 { samples, exe }),
        "latency" if two_tabs && !page => Err("--two-tabs needs --page".into()),
        "latency" if lat_file.is_some() && (tab_switch || page || during_open.is_some()) => {
            Err("--file cannot be combined with --tab-switch, --page or --during-open".into())
        }
        "latency" => Ok(Cmd::Latency {
            samples,
            lines,
            during_open,
            tab_switch,
            page,
            two_tabs,
            file: lat_file,
            warm,
            exe,
        }),
        "open" => Ok(Cmd::Open { runs, file, exe }),
        "savekill" => Ok(Cmd::Savekill { runs, exe }),
        "dpi" if attach && simulate.is_some() => {
            Err("--simulate launches its own IDE; it cannot be combined with --attach".into())
        }
        "dpi" => Ok(Cmd::Dpi {
            attach,
            simulate,
            exe,
        }),
        "ime" => Ok(Cmd::Ime { cycles, shots, exe }),
        "findperf" => Ok(Cmd::Findperf { samples, warm, exe }),
        "treeperf" => Ok(Cmd::Treeperf { rammap, exe }),
        "treeopperf" => Ok(Cmd::Treeopperf { warm, exe }),
        "watchperf" => Ok(Cmd::Watchperf { exe }),
        "recoveryperf" => Ok(Cmd::Recoveryperf { exe }),
        "recoverykill" => Ok(Cmd::Recoverykill { runs, exe }),
        "--help" | "-h" | "help" => Ok(Cmd::Help),
        other => Err(format!("unknown subcommand: {other}")),
    }
}

fn positive(v: &str, name: &str) -> Result<usize, String> {
    v.parse()
        .ok()
        .filter(|&n| n > 0)
        .ok_or_else(|| format!("{name}: positive integer expected: {v}"))
}

/// 既定の IDE：ulide-perf.exe と同じフォルダの ulide.exe、無ければカレントの target\release\ulide.exe
fn default_exe() -> PathBuf {
    let sibling = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("ulide.exe")));
    match sibling {
        Some(p) if p.exists() => p,
        _ => PathBuf::from(r"target\release\ulide.exe"),
    }
}

/// 測定できなかったとき：1 行 JSON（error 付き）と要約を出して 2
fn cannot_measure(kind: &str, why: &str) -> i32 {
    println!(
        "{{\"kind\":{},\"error\":{}}}",
        json_str(kind),
        json_str(why)
    );
    eprintln!("{kind}: could not measure: {why}");
    2
}

fn startup(runs: usize, rammap: Option<PathBuf>, cold_purge: bool, exe: PathBuf) -> i32 {
    let cold = rammap.is_some() || cold_purge;
    if cold_purge && let Err(e) = coldstart::enable_privilege() {
        return cannot_measure("startup", &e);
    }
    let mut vals: Vec<f64> = Vec::new();
    let mut failures = 0usize;
    let mut last_err = String::new();
    for i in 0..runs {
        if cold_purge {
            // スタンバイリストを自分で破棄する（SeProfileSingleProcessPrivilege が必要：R-03）
            if let Err(e) = coldstart::purge_standby() {
                return cannot_measure("startup", &format!("run {}: {e}", i + 1));
            }
            sleep(Duration::from_millis(500));
        }
        if let Some(r) = &rammap {
            // スタンバイリストを空にしてコールドにする（管理者権限が必要）
            match Command::new(r).arg("-Et").status() {
                Ok(s) if s.success() => {}
                Ok(s) => {
                    return cannot_measure(
                        "startup",
                        &format!("run {}: rammap exited with {s}", i + 1),
                    );
                }
                Err(e) => return cannot_measure("startup", &format!("cannot run rammap: {e}")),
            }
            sleep(Duration::from_millis(500));
        }
        match proc::launch(&exe) {
            Ok(mut ide) => {
                vals.push(ide.ready_ms);
                eprintln!("run {:>2}/{runs}: {:.1} ms", i + 1, ide.ready_ms);
                sleep(Duration::from_millis(300));
                if !ide.close() {
                    eprintln!(
                        "run {:>2}/{runs}: did not exit within 5 s (terminated)",
                        i + 1
                    );
                    failures += 1;
                }
            }
            Err(e) => {
                eprintln!("run {:>2}/{runs}: {e}", i + 1);
                last_err = e;
                failures += 1;
            }
        }
        sleep(Duration::from_millis(500));
    }
    let (Some(median), Some(p95), Some(max)) = (
        report::median(&vals),
        report::percentile(&vals, 95),
        report::percentile(&vals, 100),
    ) else {
        return cannot_measure("startup", &format!("no successful run ({last_err})"));
    };
    // 合否は cold のときだけ NFR-001（中央値 ≤ 100 ms、起動の失敗なし）で判定する
    let pass = cold.then_some(median <= STARTUP_BUDGET_MS && failures == 0);
    let pass_s = pass.map_or("null", json_bool);
    println!(
        "{{\"kind\":\"startup\",\"mode\":\"{}\",\"runs\":{runs},\"median_ms\":{},\"p95_ms\":{},\"max_ms\":{},\"failures\":{failures},\"budget_ms\":{},\"pass\":{pass_s}}}",
        if cold { "cold" } else { "warm" },
        json_num(median),
        json_num(p95),
        json_num(max),
        STARTUP_BUDGET_MS as u32,
    );
    eprintln!(
        "startup ({}): median {median:.1} ms, p95 {p95:.1} ms, max {max:.1} ms, failures {failures}/{runs}, budget {} ms -> {}",
        if cold { "cold" } else { "warm" },
        STARTUP_BUDGET_MS as u32,
        pass.map_or("n/a (warm)", |p| if p { "PASS" } else { "FAIL" }),
    );
    match pass {
        Some(false) => 1,
        _ if failures > 0 => 1,
        _ => 0,
    }
}

fn idle(exe: PathBuf, tabs: Option<(usize, usize)>) -> i32 {
    idle_run(exe, tabs, false, false)
}

/// `idle --s2`：S2 のワークスペースを開いて `srcig.rs` を開いたまま放置する（`.opened` から 10 秒後を起点に 60 秒：ASM-081）
fn idle_s2(exe: PathBuf, dirty: bool) -> i32 {
    idle_run(exe, None, true, dirty)
}

/// `dirty`（`idle --s2d`）：S2 で `.opened` の後に 1 文字入力して未保存にし、退避の書き込み（5 秒）が済む 6 秒を待つ
fn idle_run(exe: PathBuf, tabs: Option<(usize, usize)>, s2: bool, dirty: bool) -> i32 {
    let s2_env = if s2 {
        match treeperf::s2_env() {
            Ok(e) => Some(e),
            Err(e) => return cannot_measure("idle", &e),
        }
    } else {
        None
    };
    let env: Vec<(&str, &str)> = s2_env
        .iter()
        .flat_map(|e| e.iter().map(|(k, v)| (*k, v.as_str())))
        .collect();
    let mut ide = match proc::launch_with_env(&exe, &env) {
        Ok(i) => i,
        Err(e) => return cannot_measure("idle", &e),
    };
    if let Some((n, k)) = tabs
        && let Err(e) = make_idle_tabs(&ide, n, k)
    {
        return cannot_measure("idle", &e);
    }
    if s2 {
        // 文書が開いて最初の描画が済む（`.opened`）まで待ち、その時点から 10 秒
        if ide.wait_opened(30_000).is_none() {
            return cannot_measure(
                "idle",
                ".opened did not arrive within 30 s (or the IDE exited)",
            );
        }
        if dirty {
            if let Err(e) = make_s2_dirty(&ide) {
                return cannot_measure("idle", &e);
            }
            eprintln!("idle --s2d: typed 1 character; waiting 6 s for the recovery write");
            sleep(Duration::from_secs(6));
        }
    }
    eprintln!(
        "idle: READY in {:.1} ms; waiting 10 s, then sampling for 60 s",
        ide.ready_ms
    );
    sleep(Duration::from_secs(10));
    let (mut pws_max, mut commit_max) = (0u64, 0u64);
    let mut first: Option<(u64, i64)> = None;
    let mut last: Option<(u64, i64)> = None;
    for i in 0..60 {
        if i > 0 {
            sleep(Duration::from_secs(1));
        }
        let (Some((pws, commit)), Some(cpu)) = (ide.memory(), ide.cpu_100ns()) else {
            return cannot_measure("idle", "the IDE exited during sampling");
        };
        pws_max = pws_max.max(pws);
        commit_max = commit_max.max(commit);
        let point = (cpu, proc::qpc());
        first.get_or_insert(point);
        last = Some(point);
    }
    let children = ide.children();
    // IDE ＋ 子孫の PWS の合計（単位 #15 の total_mem_mb：IDE は 60 秒の最大、子孫は終了直前の値）
    let desc_ws = termperf::descendants_pws(ide.pid);
    // GPU メモリは内訳として記録する（全モード。typeperf で `GPU Process Memory` を 1 回読む。読めなければ null）
    let gpu = treeperf::gpu_memory_mb(ide.pid);
    let exited = ide.close();
    let ((c0, q0), (c1, q1)) = (first.expect("sampled"), last.expect("sampled"));
    let wall_ms = proc::qpc_ms(q0, q1);
    // NFR-004：全論理 CPU 容量に対する平均（参考に 1 コア基準の値も出す）
    let core_pct = if wall_ms > 0.0 {
        (c1 - c0) as f64 / 10_000.0 / wall_ms * 100.0
    } else {
        f64::NAN
    };
    let cpus = std::thread::available_parallelism().map_or(1, |n| n.get());
    let cpu_pct = core_pct / cpus as f64;
    let (pws_mb, commit_mb) = (pws_max as f64 / MB, commit_max as f64 / MB);
    // NFR-003：実行ファイルの大きさ（参考に同じ出力へ含める。読めなければ 0）
    let exe_bytes = std::fs::metadata(&exe).map_or(0, |m| m.len());
    // タブありのときの PWS は記録のみ（基準の 30 MB はタブなしの idle で判定する：contracts/perf-cli.md §3.3）
    let p_pws = tabs.is_none().then_some(pws_mb <= IDLE_PWS_MAX_MB);
    let (p_cpu, p_ch) = (cpu_pct <= IDLE_CPU_MAX_PCT, children == 0);
    let mut tabs_json = tabs.map_or(String::new(), |(n, k)| {
        format!(",\"tabs\":{n},\"dirty\":{k}")
    });
    let opt = |v: Option<f64>| v.map_or("null".to_string(), json_num);
    if s2 {
        tabs_json = format!(",\"workspace\":\"{}\"", if dirty { "s2d" } else { "s2" });
    }
    tabs_json.push_str(&format!(
        ",\"gpu_dedicated_mb\":{},\"gpu_shared_mb\":{}",
        opt(gpu.map(|g| g.0)),
        opt(gpu.map(|g| g.1))
    ));
    let total_ws_mb = pws_mb + desc_ws as f64 / MB;
    println!(
        "{{\"kind\":\"idle\"{tabs_json},\"pws_max_mb\":{},\"commit_max_mb\":{},\"cpu_avg_pct\":{},\"cpu_core_pct\":{},\"logical_cpus\":{cpus},\"children\":{children},\"exe_bytes\":{exe_bytes},\"total_ws_mb\":{},\"pass\":{{\"pws\":{},\"cpu\":{},\"children\":{}}}}}",
        json_num(pws_mb),
        json_num(commit_mb),
        json_num(cpu_pct),
        json_num(core_pct),
        json_num(total_ws_mb),
        p_pws.map_or("null", json_bool),
        json_bool(p_cpu),
        json_bool(p_ch),
    );
    {
        eprintln!(
            "idle: GPU memory (recorded only) dedicated {:?} MB, shared {:?} MB",
            gpu.map(|g| g.0),
            gpu.map(|g| g.1)
        );
    }
    eprintln!(
        "idle: PWS max {pws_mb:.1} MB ({}), commit max {commit_mb:.1} MB, CPU avg {cpu_pct:.4}% of {cpus} logical CPUs (<= {IDLE_CPU_MAX_PCT}; {core_pct:.3}% of one core), children {children} (= 0), exited by itself: {exited}",
        if tabs.is_some() {
            "recorded only with tabs".to_string()
        } else {
            format!("<= {IDLE_PWS_MAX_MB}")
        }
    );
    if p_pws.unwrap_or(true) && p_cpu && p_ch {
        0
    } else {
        1
    }
}

/// `idle --s2d`：開いている文書へ 1 文字入力して未保存にする（`.opened` の後。キーボードだけで操作する）
fn make_s2_dirty(ide: &proc::Ide) -> Result<(), String> {
    if ide.hwnd.0.is_null() {
        return Err(format!(
            "main window (class {}) not found",
            proc::MAIN_CLASS
        ));
    }
    if !probe::ProbeWindow::available(ide.hwnd) {
        return Err(
            "the IDE window has no ULIDE.EditorProbe property (EditorProbe not implemented?)"
                .into(),
        );
    }
    let win = probe::ProbeWindow::new().ok_or("cannot create the probe window")?;
    if !input::ensure_foreground(ide.hwnd) {
        return Err("could not bring the IDE window to the foreground".into());
    }
    let before = win
        .probe(ide.hwnd, 0)
        .ok_or("EditorProbe did not answer")?
        .len;
    // フォーカスがツリーにあるときは届かないので、F6 でエディタへ移して打ち直す（latency の go_to_line_500 と同じ）
    for attempt in 0..2 {
        if attempt == 1 {
            input::tap(windows::Win32::UI::Input::KeyboardAndMouse::VK_F6);
        }
        input::type_text("x");
        for _ in 0..20 {
            sleep(Duration::from_millis(100));
            if win.probe(ide.hwnd, 0).is_some_and(|p| p.len > before) {
                return Ok(());
            }
        }
    }
    Err("the typed character did not reach the editor (the document did not become dirty)".into())
}

/// `idle --tabs n --dirty k`：タブを `n` 個にして先頭から `k` 個を未保存にする（キーボードだけで操作する）
fn make_idle_tabs(ide: &proc::Ide, n: usize, k: usize) -> Result<(), String> {
    if ide.hwnd.0.is_null() {
        return Err(format!(
            "main window (class {}) not found",
            proc::MAIN_CLASS
        ));
    }
    if !probe::ProbeWindow::available(ide.hwnd) {
        return Err(
            "the IDE window has no ULIDE.EditorProbe property (EditorProbe not implemented?)"
                .into(),
        );
    }
    let win = probe::ProbeWindow::new().ok_or("cannot create the probe window")?;
    eprintln!("idle: making {n} tabs, {k} of them dirty ...");
    e2e_tab::make_tabs(ide, &win, n, k)
}

fn e2e(exe: PathBuf, shots: Option<PathBuf>, only: Only) -> i32 {
    // シェル（E01〜E13、E13 で IDE を終了）→ 編集（IDE を起動し直す）→ ファイル → タブ → クリップボード → IME → 構文ハイライト（それぞれ起動し直す）の順
    let mut steps = Vec::new();
    let both = only == Only::Both;
    if both || only == Only::Shell {
        match e2e::run_shell(&exe, shots.as_deref()) {
            Ok(s) => steps.extend(s),
            Err(e) => return cannot_measure("e2e", &format!("phase {}: {e}", steps.len())),
        }
    }
    if both || only == Only::Edit {
        match e2e_edit::run(&exe, shots.as_deref()) {
            Ok(s) => steps.extend(s),
            Err(e) => return cannot_measure("e2e", &format!("phase {}: {e}", steps.len())),
        }
    }
    if both || only == Only::File {
        match e2e_file::run(&exe, shots.as_deref()) {
            Ok(s) => steps.extend(s),
            Err(e) => return cannot_measure("e2e", &format!("phase {}: {e}", steps.len())),
        }
    }
    if both || only == Only::Tab {
        match e2e_tab::run(&exe, shots.as_deref()) {
            Ok(s) => steps.extend(s),
            Err(e) => return cannot_measure("e2e", &format!("phase {}: {e}", steps.len())),
        }
    }
    if both || only == Only::Clip {
        match e2e_clip::run(&exe, shots.as_deref()) {
            Ok(s) => steps.extend(s),
            Err(e) => return cannot_measure("e2e", &format!("phase {}: {e}", steps.len())),
        }
    }
    if both || only == Only::Ime {
        match e2e_ime::run(&exe, shots.as_deref()) {
            Ok(s) => steps.extend(s),
            // 日本語 IME が無い：契約どおり `"error":"no Japanese IME"`
            Err(e) if e == "no Japanese IME" => return cannot_measure("e2e", &e),
            Err(e) => return cannot_measure("e2e", &format!("phase {}: {e}", steps.len())),
        }
    }
    if both || only == Only::Syntax {
        match e2e_syntax::run(&exe, shots.as_deref()) {
            Ok(s) => steps.extend(s),
            Err(e) => return cannot_measure("e2e", &format!("phase {}: {e}", steps.len())),
        }
    }
    if both || only == Only::Find {
        match e2e_find::run(&exe, shots.as_deref()) {
            Ok(s) => steps.extend(s),
            Err(e) if e == "no Japanese IME" => return cannot_measure("e2e", &e),
            Err(e) => return cannot_measure("e2e", &format!("phase {}: {e}", steps.len())),
        }
    }
    if both || only == Only::Tree {
        match e2e_tree::run(&exe, shots.as_deref()) {
            Ok(s) => steps.extend(s),
            Err(e) => return cannot_measure("e2e", &format!("phase {}: {e}", steps.len())),
        }
    }
    if both || only == Only::Repaint {
        match e2e_repaint::run(&exe, shots.as_deref()) {
            Ok(s) => steps.extend(s),
            Err(e) => return cannot_measure("e2e", &format!("phase {}: {e}", steps.len())),
        }
    }
    if both || only == Only::Ops {
        match e2e_ops::run(&exe, shots.as_deref()) {
            Ok(s) => steps.extend(s),
            Err(e) => return cannot_measure("e2e", &format!("phase {}: {e}", steps.len())),
        }
    }
    if both || only == Only::Watch {
        match e2e_watch::run(&exe, shots.as_deref()) {
            Ok(s) => steps.extend(s),
            Err(e) => return cannot_measure("e2e", &format!("phase {}: {e}", steps.len())),
        }
    }
    if both || only == Only::Recovery {
        match e2e_recovery::run(&exe, shots.as_deref()) {
            Ok(s) => steps.extend(s),
            Err(e) => return cannot_measure("e2e", &format!("phase {}: {e}", steps.len())),
        }
    }
    if both || only == Only::Terminal {
        match e2e_term::run(&exe, shots.as_deref()) {
            Ok(s) => steps.extend(s),
            Err(e) => return cannot_measure("e2e", &format!("phase {}: {e}", steps.len())),
        }
    }
    if both || only == Only::Settings {
        match e2e_settings::run(&exe, shots.as_deref()) {
            Ok(s) => steps.extend(s),
            Err(e) => return cannot_measure("e2e", &format!("phase {}: {e}", steps.len())),
        }
    }
    if both || only == Only::Exit {
        match e2e_exit::run(&exe, shots.as_deref()) {
            Ok(s) => steps.extend(s),
            Err(e) => return cannot_measure("e2e", &format!("phase {}: {e}", steps.len())),
        }
    }
    if both || only == Only::Keys {
        match e2e_keys::run(&exe, shots.as_deref()) {
            Ok(s) => steps.extend(s),
            Err(e) => return cannot_measure("e2e", &format!("phase {}: {e}", steps.len())),
        }
    }
    if both || only == Only::Termtabs {
        match e2e_termtabs::run(&exe, shots.as_deref()) {
            Ok(s) => steps.extend(s),
            Err(e) => return cannot_measure("e2e", &format!("phase {}: {e}", steps.len())),
        }
    }
    if both || only == Only::Termwin {
        match e2e_termwin::run(&exe, shots.as_deref()) {
            Ok(s) => steps.extend(s),
            Err(e) => return cannot_measure("e2e", &format!("phase {}: {e}", steps.len())),
        }
    }
    if both || only == Only::Git {
        match e2e_git::run(&exe, shots.as_deref()) {
            Ok(s) => steps.extend(s),
            Err(e) => return cannot_measure("e2e", &format!("phase {}: {e}", steps.len())),
        }
    }
    let all = steps.iter().all(|s| s.pass);
    let items: Vec<String> = steps
        .iter()
        .map(|s| {
            format!(
                "{{\"id\":{},\"pass\":{},\"detail\":{}}}",
                json_str(s.id),
                json_bool(s.pass),
                json_str(&s.detail)
            )
        })
        .collect();
    println!(
        "{{\"kind\":\"e2e\",\"steps\":[{}],\"pass\":{}}}",
        items.join(","),
        json_bool(all)
    );
    for s in &steps {
        eprintln!(
            "{} {} {}",
            s.id,
            if s.pass { "PASS" } else { "FAIL" },
            s.detail
        );
    }
    eprintln!(
        "e2e: {}/{} passed",
        steps.iter().filter(|s| s.pass).count(),
        steps.len()
    );
    if all { 0 } else { 1 }
}

fn open_cmd(exe: PathBuf, runs: usize, file: Option<PathBuf>) -> i32 {
    match open::run(&exe, runs, file) {
        Ok(r) => {
            println!("{}", r.to_json());
            eprintln!(
                "open: p50 {:.1} ms, p95 {:.1} ms, max {:.1} ms (budget {} ms), failures {}/{} -> {}",
                r.p50,
                r.p95,
                r.max,
                open::BUDGET_MS,
                r.failures,
                r.runs,
                if r.pass() { "PASS" } else { "FAIL" }
            );
            if r.pass() { 0 } else { 1 }
        }
        Err(e) => cannot_measure("open", &e),
    }
}

fn savekill_cmd(exe: PathBuf, runs: usize) -> i32 {
    match savekill::run(&exe, runs) {
        Ok(r) => {
            println!("{}", r.to_json());
            eprintln!(
                "savekill: before {}, after {}, corrupt {}, errors {}, leftover tmp/bak {} -> {}",
                r.before,
                r.after,
                r.corrupt,
                r.errors,
                r.leftover_tmp,
                if r.pass() { "PASS" } else { "FAIL" }
            );
            if r.pass() { 0 } else { 1 }
        }
        Err(e) => cannot_measure("savekill", &e),
    }
}

fn latency_during_open(exe: PathBuf, file: PathBuf, samples: usize) -> i32 {
    match latency::run_during_open(&exe, &file, samples) {
        Ok(r) => {
            println!("{}", r.to_json());
            eprintln!(
                "latency --during-open: p50 {:.2} ms, p95 {:.2} ms, max {:.2} ms (budget {} ms), {}/{} samples in {} launches, hung {} -> {}",
                r.p50,
                r.p95,
                r.max,
                latency::DURING_BUDGET_MS,
                r.got,
                r.samples,
                r.launches,
                r.hung,
                if r.pass() { "PASS" } else { "FAIL" }
            );
            if r.pass() { 0 } else { 1 }
        }
        Err(e) => cannot_measure("latency_during_open", &e),
    }
}

fn latency(
    exe: PathBuf,
    samples: usize,
    lines: usize,
    page: bool,
    file: Option<PathBuf>,
    warm: Warm,
) -> i32 {
    let file = match file.map(|f| latency::resolve_file(&f)).transpose() {
        Ok(f) => f,
        Err(e) => return cannot_measure("latency", &e),
    };
    match latency::run(&exe, samples, lines, page, file.as_deref(), warm) {
        Ok(r) => {
            println!("{}", paintprof::with_warm(&r.to_json(), warm));
            let s = &r.stats;
            eprintln!(
                "latency{}: input p50 {:.2} ms, p95 {:.2} ms, max {:.2} ms (budget {} ms); e2e p50 {:.2} / p95 {:.2} ms; send->recv p95 {:.2}, done->present p95 {:.2}; failures {}/{}; {} Hz, dpi {} -> {}",
                if r.page {
                    format!(" --page{}", warm_suffix(warm))
                } else if let Some(f) = &r.file {
                    format!(" --file {f}")
                } else {
                    String::new()
                },
                s.input_p50,
                s.input_p95,
                s.input_max,
                latency::BUDGET_MS,
                s.e2e_p50,
                s.e2e_p95,
                s.send_to_recv_p95,
                s.done_to_present_p95,
                r.failures,
                r.samples,
                r.refresh_hz,
                r.dpi,
                if r.pass() { "PASS" } else { "FAIL" }
            );
            if r.pass() { 0 } else { 1 }
        }
        Err(e) => cannot_measure("latency", &e),
    }
}

/// `latency --s2`：S2 のワークスペースを開いて `srcig.rs` の 500 行目で文字入力 100 回（AC-090。区間は ASM-082）
fn latency_s2(exe: PathBuf, samples: usize) -> i32 {
    let env = match treeperf::s2_env() {
        Ok(e) => e,
        Err(e) => return cannot_measure("latency_s2", &e),
    };
    let big = std::path::PathBuf::from(&env[1].1);
    // `ULIDE_PERF_OPEN` は `run_env` が `file`（big.rs）から足す。ここでは `ULIDE_PERF_WORKSPACE` だけ
    let ws_env = [(env[0].0, env[0].1.as_str())];
    match latency::run_env(&exe, samples, 1000, false, Some(&big), &ws_env, Warm::None) {
        Ok(r) => {
            let base = r
                .to_json()
                .replacen("\"kind\":\"latency\"", "\"kind\":\"latency_s2\"", 1);
            // 末尾の `}` の前へ項目を足す（既存の項目はそのまま）
            println!(
                "{},{}}}",
                base.trim_end_matches('}'),
                r.s2_extra_json().trim_start_matches(',')
            );
            let s = &r.stats;
            eprintln!(
                "latency --s2: input p50 {:.2} ms, p95 {:.2} ms, max {:.2} ms (budget {} ms); failures {}/{} -> {}",
                s.input_p50,
                s.input_p95,
                s.input_max,
                latency::BUDGET_MS,
                r.failures,
                r.samples,
                if r.pass() { "PASS" } else { "FAIL" }
            );
            if r.pass() { 0 } else { 1 }
        }
        Err(e) => cannot_measure("latency_s2", &e),
    }
}

/// `treeperf`：SC-008〜SC-012（contracts/perf-cli.md §3）。1 行の JSON、合格 0／不合格 1／測定失敗 2
fn treeperf_cmd(exe: PathBuf, rammap: Option<PathBuf>) -> i32 {
    match treeperf::run(&exe, rammap.as_deref()) {
        Ok(r) => {
            println!("{}", r.json());
            eprintln!("{}", r.summary());
            if r.pass() { 0 } else { 1 }
        }
        Err(e) => cannot_measure("treeperf", &e),
    }
}

/// `watchperf`：SC-001・SC-002・SC-005〜SC-009（specs/010-external-change/contracts/perf-cli.md §3）。1 行の JSON、合格 0／不合格 1／測定失敗 2
fn watchperf_cmd(exe: PathBuf) -> i32 {
    match watchperf::run(&exe) {
        Ok(r) => {
            println!("{}", r.json());
            eprintln!("{}", r.summary());
            if r.pass() { 0 } else { 1 }
        }
        Err(e) => cannot_measure("watchperf", &e),
    }
}

/// `recoveryperf`：SC-008〜SC-015（specs/011-recovery-errlog/contracts/perf-cli.md §3）。1 行の JSON、合格 0／不合格 1／測定失敗 2
fn recoveryperf_cmd(exe: PathBuf) -> i32 {
    match recoveryperf::run(&exe) {
        Ok(r) => {
            println!("{}", r.json);
            eprintln!("{}", r.summary);
            if r.pass { 0 } else { 1 }
        }
        Err(e) => cannot_measure("recoveryperf", &e),
    }
}

/// `recoverykill`：AC-096・SC-002（同 §4）。1 行の JSON、合格 0／不合格 1／測定失敗 2
fn recoverykill_cmd(exe: PathBuf, runs: usize) -> i32 {
    match recoveryperf::run_kill(&exe, runs) {
        Ok(r) => {
            println!("{}", r.json);
            eprintln!("{}", r.summary);
            if r.pass { 0 } else { 1 }
        }
        Err(e) => cannot_measure("recoverykill", &e),
    }
}

/// `treeopperf`：SC-008〜SC-013（specs/009-tree-file-ops/contracts/perf-cli.md §3）。1 行の JSON、合格 0／不合格 1／測定失敗 2
fn treeopperf_cmd(exe: PathBuf, warm: Warm) -> i32 {
    match treeopperf::run(&exe, warm) {
        Ok(r) => {
            println!("{}", paintprof::with_warm(&r.json(), warm));
            eprintln!("{}{}", r.summary(), warm_suffix(warm));
            if r.pass() { 0 } else { 1 }
        }
        Err(e) => cannot_measure("treeopperf", &e),
    }
}

fn latency_tab_switch(exe: PathBuf, samples: usize, page: bool, warm: Warm) -> i32 {
    let name = if page {
        "latency --page --two-tabs"
    } else {
        "latency --tab-switch"
    };
    let name = format!("{name}{}", warm_suffix(warm));
    match latency::run_tab_switch(&exe, samples, page, warm) {
        Ok(r) => {
            println!("{}", paintprof::with_warm(&r.to_json(), warm));
            let s = &r.stats;
            eprintln!(
                "{name}: input p50 {:.2} ms, p95 {:.2} ms, max {:.2} ms (budget {} ms); e2e p50 {:.2} / p95 {:.2} ms; failures {}/{} -> {}",
                s.input_p50,
                s.input_p95,
                s.input_max,
                r.budget_ms(),
                s.e2e_p50,
                s.e2e_p95,
                r.failures,
                r.samples,
                if r.pass() { "PASS" } else { "FAIL" }
            );
            if r.pass() { 0 } else { 1 }
        }
        Err(e) => cannot_measure(
            if page {
                "latency_page_two_tabs"
            } else {
                "latency_tab_switch"
            },
            &e,
        ),
    }
}

fn tabmem_cmd(exe: PathBuf) -> i32 {
    match tabmem::run(&exe) {
        Ok(r) => {
            println!("{}", r.to_json());
            eprintln!(
                "tabmem: m0 {:.1} / m1 {:.1} / m2 {:.1} / m3 {:.1} MB; Ctrl+N x100 +{:.2} MB (<= {}); 10 MB open/close x10 +{:.2} MB (< {}) -> {}",
                r.m[0],
                r.m[1],
                r.m[2],
                r.m[3],
                r.new100_mb(),
                tabmem::NEW100_MAX_MB,
                r.reopen_growth_mb(),
                tabmem::REOPEN_MAX_MB,
                if r.pass() { "PASS" } else { "FAIL" }
            );
            if r.pass() { 0 } else { 1 }
        }
        Err(e) => cannot_measure("tabmem", &e),
    }
}

/// `findperf`：SC-005〜SC-007（contracts/perf-cli.md §3）。1 行の JSON、合格 0／不合格 1／測定失敗 2
/// 要約の行に付ける `--warm` の表示（`none` は空）
fn warm_suffix(warm: Warm) -> String {
    match warm {
        Warm::None => String::new(),
        w => format!(" --warm {}", w.name()),
    }
}

fn findperf_cmd(exe: PathBuf, samples: usize, warm: Warm) -> i32 {
    match findperf::run(&exe, samples, warm) {
        Ok(r) => {
            println!("{}", paintprof::with_warm(&r.json(), warm));
            eprintln!(
                "findperf{}: sync p50 {:.2} / p95 {:.2} ms (<= {}), async p95 {:.2} ms (<= {}), hangs {}, settle {:.0} ms (<= {}), replace all {:.0} ms ({} matches, ok {}), undo {} -> {}",
                warm_suffix(warm),
                r.sync_p50_ms,
                r.sync_p95_ms,
                latency::BUDGET_MS,
                r.async_p95_ms,
                latency::DURING_BUDGET_MS,
                r.hangs,
                r.settle_ms,
                findperf::SETTLE_BUDGET_MS,
                r.replace_all_ms,
                r.replaced,
                r.replaced_ok,
                r.undo_ok,
                if r.pass() { "PASS" } else { "FAIL" }
            );
            if r.pass() { 0 } else { 1 }
        }
        Err(e) => cannot_measure("findperf", &e),
    }
}

fn synmem_cmd(exe: PathBuf) -> i32 {
    match synmem::run(&exe) {
        Ok(r) => {
            println!("{}", r.to_json());
            eprintln!(
                "synmem: .rs +{:.2} MB, .txt +{:.2} MB -> syntax {:.2} MB (<= {}) -> {}",
                r.rs_delta_mb,
                r.txt_delta_mb,
                r.syntax_mb(),
                synmem::BUDGET_MB,
                if r.pass() { "PASS" } else { "FAIL" }
            );
            if r.pass() { 0 } else { 1 }
        }
        Err(e) => cannot_measure("synmem", &e),
    }
}

fn dpi_sim(dpi: u32, exe: PathBuf) -> i32 {
    match dpi_sim::run(dpi, &exe) {
        Ok(r) => {
            println!("{}", r.to_json());
            for (name, ok, detail) in &r.checks {
                eprintln!(
                    "dpi_sim {dpi}: {} {name}: {detail}",
                    if *ok { "PASS" } else { "FAIL" }
                );
            }
            for n in &r.notes {
                eprintln!("dpi_sim {dpi}: note: {n}");
            }
            if r.pass() { 0 } else { 1 }
        }
        Err(e) => cannot_measure("dpi_sim", &e),
    }
}

fn ime_cmd(exe: PathBuf, cycles: usize, shots: Option<PathBuf>) -> i32 {
    match ime::run(&exe, cycles, shots.as_deref()) {
        Ok(r) => {
            println!("{}", r.to_json());
            eprintln!(
                "ime: commit {}/{}, double insert {} (= 0), candidate below line {}/{}; latency p50 {:.2} / p95 {:.2} (<= {}) / max {:.2} ms (n={}); PWS {:.2} -> {:.2} MB (delta {:.2} <= {}); idle CPU {:.4}% (<= {}); dpi {} -> {}",
                r.commit_ok,
                r.cycles,
                r.double_insert,
                r.candidate_below_line,
                r.cycles,
                r.lat.0,
                r.lat.1,
                ime::IME_BUDGET_MS,
                r.lat.2,
                r.lat_n,
                r.pws.0,
                r.pws.1,
                r.pws_delta(),
                ime::PWS_DELTA_MAX_MB,
                r.idle_cpu_pct,
                ime::IDLE_CPU_MAX_PCT,
                r.dpi,
                if r.pass() { "PASS" } else { "FAIL" }
            );
            if r.pass() { 0 } else { 1 }
        }
        Err(e) => cannot_measure("ime", &e),
    }
}

fn dpi(attach: bool, exe: PathBuf) -> i32 {
    match dpi::run(attach, &exe) {
        Ok(r) => {
            println!("{}", r.to_json());
            eprintln!(
                "dpi: {} dpi ({}%), PerMonitorV2 {}, monitor dpi {:?}, line pitch {:?} px (expected {:?}), edge contrast {:?} -> {}",
                r.dpi,
                r.scale_pct,
                r.awareness_pmv2,
                r.monitor_dpi,
                r.line_pitch_px,
                r.expected_px,
                r.edge_contrast,
                if r.pass { "PASS" } else { "FAIL" }
            );
            for n in &r.notes {
                eprintln!("dpi: note: {n}");
            }
            if r.pass { 0 } else { 1 }
        }
        Err(e) => cannot_measure("dpi", &e),
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cmd = match parse_args(&args) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("ulide-perf: {e}\n{USAGE}");
            std::process::exit(2);
        }
    };
    // 試験用の子プログラムはターミナルの中で動く：測定ツールの後始末・DPI の設定をせずにすぐ実行する
    if let Cmd::Termchild(a) = &cmd {
        std::process::exit(termchild::run(a));
    }
    // 記録の追記は IDE を起動しない：測定の準備（後始末・DPI・設定の退避）をせずに実行する
    if let Cmd::Append(a) = &cmd {
        std::process::exit(record::run_append(a));
    }
    // 前回の異常終了で残った子プロセス用の使い捨て AppData（data\appdata-*）を消す
    fixtures::cleanup_stale_appdata();
    fixtures::cleanup_stale_rc();
    // 画面座標を物理ピクセルで扱う（SendInput・BitBlt・GetClientRect を揃える）
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    // IDE を起動するすべての測定は、開始時に本物の設定ファイルを退避して既定の設定で走らせる（A-016）。
    // `process::exit` は `Drop` を走らせないので、終了コードを得た後で明示的に元へ戻す
    let guard = match &cmd {
        // `run` は自分では IDE を操作しない（子が各自で退避する。描画方式の確認は使い捨ての LOCALAPPDATA）
        Cmd::Help | Cmd::Termbench(_) | Cmd::Termchild(_) | Cmd::Append(_) | Cmd::Run(_) => None,
        _ => match settings_guard::SettingsGuard::new() {
            Ok(g) => Some(g),
            Err(e) => {
                eprintln!("ulide-perf: settings guard: {e}");
                std::process::exit(2);
            }
        },
    };
    let code = match cmd {
        Cmd::Help => {
            println!("{USAGE}");
            0
        }
        Cmd::Termbench(a) => termbench::run(&a),
        Cmd::Termperf(a) => {
            let exe = a.exe.clone().unwrap_or_else(default_exe);
            termperf::run(&exe, &a)
        }
        Cmd::Settingsperf(a) => {
            let exe = a.exe.clone().unwrap_or_else(default_exe);
            settingsperf::run(&exe, &a)
        }
        Cmd::Gitperf(a) => {
            let exe = a.exe.clone().unwrap_or_else(default_exe);
            gitperf::run(&exe, &a)
        }
        Cmd::Exitperf(a) => {
            let exe = a.exe.clone().unwrap_or_else(default_exe);
            exitperf::run(&exe, &a)
        }
        Cmd::Termchild(a) => termchild::run(&a),
        Cmd::Append(a) => record::run_append(&a),
        Cmd::Startup {
            runs,
            rammap,
            cold,
            exe,
        } => startup(runs, rammap, cold, exe.unwrap_or_else(default_exe)),
        Cmd::Soak { minutes, exe } => soak::run(minutes, &exe.unwrap_or_else(default_exe)),
        Cmd::Run(a) => harness::run(&a),
        Cmd::Idle { exe, tabs } => idle(exe.unwrap_or_else(default_exe), tabs),
        Cmd::IdleS2 { dirty, exe } => idle_s2(exe.unwrap_or_else(default_exe), dirty),
        Cmd::LatencyS2 { samples, exe } => latency_s2(exe.unwrap_or_else(default_exe), samples),
        Cmd::Treeperf { rammap, exe } => treeperf_cmd(exe.unwrap_or_else(default_exe), rammap),
        Cmd::Treeopperf { warm, exe } => treeopperf_cmd(exe.unwrap_or_else(default_exe), warm),
        Cmd::Watchperf { exe } => watchperf_cmd(exe.unwrap_or_else(default_exe)),
        Cmd::Recoveryperf { exe } => recoveryperf_cmd(exe.unwrap_or_else(default_exe)),
        Cmd::Recoverykill { runs, exe } => recoverykill_cmd(exe.unwrap_or_else(default_exe), runs),
        Cmd::Tabmem { exe } => tabmem_cmd(exe.unwrap_or_else(default_exe)),
        Cmd::Synmem { exe } => synmem_cmd(exe.unwrap_or_else(default_exe)),
        Cmd::E2e { exe, shots, only } => e2e(exe.unwrap_or_else(default_exe), shots, only),
        Cmd::Findperf { samples, warm, exe } => {
            findperf_cmd(exe.unwrap_or_else(default_exe), samples, warm)
        }
        Cmd::Paintprof(a) => {
            let exe = a.exe.clone().unwrap_or_else(default_exe);
            match paintprof::run(&a, &exe) {
                Ok(r) => {
                    println!("{}", r.json());
                    0
                }
                Err(e) => cannot_measure("paintprof", &e),
            }
        }
        Cmd::Latency {
            samples,
            during_open: Some(file),
            exe,
            ..
        } => latency_during_open(exe.unwrap_or_else(default_exe), file, samples),
        Cmd::Latency {
            samples,
            tab_switch: true,
            warm,
            exe,
            ..
        } => latency_tab_switch(exe.unwrap_or_else(default_exe), samples, false, warm),
        Cmd::Latency {
            samples,
            page: true,
            two_tabs: true,
            warm,
            exe,
            ..
        } => latency_tab_switch(exe.unwrap_or_else(default_exe), samples, true, warm),
        Cmd::Latency {
            samples,
            lines,
            page,
            file,
            warm,
            exe,
            ..
        } => latency(
            exe.unwrap_or_else(default_exe),
            samples,
            lines,
            page,
            file,
            warm,
        ),
        Cmd::Open { runs, file, exe } => open_cmd(exe.unwrap_or_else(default_exe), runs, file),
        Cmd::Savekill { runs, exe } => savekill_cmd(exe.unwrap_or_else(default_exe), runs),
        Cmd::Dpi {
            simulate: Some(d),
            exe,
            ..
        } => dpi_sim(d, exe.unwrap_or_else(default_exe)),
        Cmd::Dpi { attach, exe, .. } => dpi(attach, exe.unwrap_or_else(default_exe)),
        Cmd::Ime { cycles, shots, exe } => ime_cmd(exe.unwrap_or_else(default_exe), cycles, shots),
    };
    drop(guard);
    std::process::exit(code);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn parses_append() {
        assert!(matches!(
            parse_args(&a(&["append", "raw", "f.jsonl", "--no-push"])),
            Ok(Cmd::Append(_))
        ));
        assert!(parse_args(&a(&["append", "baseline"])).is_err());
    }

    #[test]
    fn parses_startup() {
        assert_eq!(
            parse_args(&a(&["startup"])),
            Ok(Cmd::Startup {
                runs: 20,
                rammap: None,
                cold: false,
                exe: None
            })
        );
        assert_eq!(
            parse_args(&a(&["startup", "--cold", "--runs", "2"])),
            Ok(Cmd::Startup {
                runs: 2,
                rammap: None,
                cold: true,
                exe: None
            })
        );
        assert!(parse_args(&a(&["startup", "--cold", "--rammap", "r.exe"])).is_err());
        assert!(parse_args(&a(&["idle", "--cold"])).is_err());
        assert_eq!(
            parse_args(&a(&[
                "startup",
                "--runs",
                "5",
                "--rammap",
                "C:\\r.exe",
                "--exe",
                "x.exe"
            ])),
            Ok(Cmd::Startup {
                runs: 5,
                rammap: Some("C:\\r.exe".into()),
                cold: false,
                exe: Some("x.exe".into())
            })
        );
    }

    #[test]
    fn parses_idle_and_e2e() {
        assert_eq!(
            parse_args(&a(&["idle", "--exe", "u.exe"])),
            Ok(Cmd::Idle {
                exe: Some("u.exe".into()),
                tabs: None
            })
        );
        assert_eq!(
            parse_args(&a(&["e2e", "--shots", "out"])),
            Ok(Cmd::E2e {
                exe: None,
                shots: Some("out".into()),
                only: Only::Both
            })
        );
        assert_eq!(parse_args(&a(&["--help"])), Ok(Cmd::Help));
        assert_eq!(parse_args(&a(&["e2e", "--help"])), Ok(Cmd::Help));
    }

    #[test]
    fn parses_e2e_only() {
        let e2e = |only| {
            Ok(Cmd::E2e {
                exe: None,
                shots: None,
                only,
            })
        };
        assert_eq!(parse_args(&a(&["e2e", "--only", "edit"])), e2e(Only::Edit));
        assert_eq!(
            parse_args(&a(&["e2e", "--only", "shell"])),
            e2e(Only::Shell)
        );
        assert!(parse_args(&a(&["e2e", "--only", "both"])).is_err());
        assert!(parse_args(&a(&["e2e", "--only"])).is_err());
        assert!(parse_args(&a(&["idle", "--only", "edit"])).is_err());
    }

    #[test]
    fn parses_latency() {
        assert_eq!(
            parse_args(&a(&["latency"])),
            Ok(Cmd::Latency {
                samples: 100,
                lines: 1000,
                during_open: None,
                tab_switch: false,
                page: false,
                two_tabs: false,
                file: None,
                warm: Warm::None,
                exe: None
            })
        );
        assert_eq!(
            parse_args(&a(&[
                "latency",
                "--samples",
                "20",
                "--lines",
                "300",
                "--exe",
                "u.exe"
            ])),
            Ok(Cmd::Latency {
                samples: 20,
                lines: 300,
                during_open: None,
                tab_switch: false,
                page: false,
                two_tabs: false,
                file: None,
                warm: Warm::None,
                exe: Some("u.exe".into())
            })
        );
        assert!(parse_args(&a(&["latency", "--samples", "0"])).is_err());
        assert!(parse_args(&a(&["latency", "--lines", "x"])).is_err());
        assert!(parse_args(&a(&["latency", "--lines"])).is_err());
        assert!(parse_args(&a(&["latency", "--attach"])).is_err());
        assert!(parse_args(&a(&["e2e", "--samples", "5"])).is_err());
    }

    #[test]
    fn parses_e2e_only_file() {
        assert_eq!(
            parse_args(&a(&["e2e", "--only", "file"])),
            Ok(Cmd::E2e {
                exe: None,
                shots: None,
                only: Only::File
            })
        );
    }

    #[test]
    fn parses_tab_options() {
        assert_eq!(
            parse_args(&a(&["e2e", "--only", "tab"])),
            Ok(Cmd::E2e {
                exe: None,
                shots: None,
                only: Only::Tab
            })
        );
        assert_eq!(
            parse_args(&a(&["latency", "--tab-switch", "--samples", "30"])),
            Ok(Cmd::Latency {
                samples: 30,
                lines: 1000,
                during_open: None,
                tab_switch: true,
                page: false,
                two_tabs: false,
                file: None,
                warm: Warm::None,
                exe: None
            })
        );
        assert!(parse_args(&a(&["latency", "--tab-switch", "--during-open", "x"])).is_err());
        assert!(parse_args(&a(&["e2e", "--tab-switch"])).is_err());
        assert_eq!(
            parse_args(&a(&["latency", "--page"])),
            Ok(Cmd::Latency {
                samples: 100,
                lines: 1000,
                during_open: None,
                tab_switch: false,
                page: true,
                two_tabs: false,
                file: None,
                warm: Warm::None,
                exe: None
            })
        );
        assert!(parse_args(&a(&["latency", "--page", "--tab-switch"])).is_err());
        assert_eq!(
            parse_args(&a(&["latency", "--page", "--two-tabs", "--samples", "30"])),
            Ok(Cmd::Latency {
                samples: 30,
                lines: 1000,
                during_open: None,
                tab_switch: false,
                page: true,
                two_tabs: true,
                file: None,
                warm: Warm::None,
                exe: None
            })
        );
        assert!(parse_args(&a(&["latency", "--two-tabs"])).is_err());
        assert!(parse_args(&a(&["e2e", "--two-tabs"])).is_err());
        assert!(parse_args(&a(&["e2e", "--page"])).is_err());
        assert_eq!(
            parse_args(&a(&["tabmem", "--exe", "u.exe"])),
            Ok(Cmd::Tabmem {
                exe: Some("u.exe".into())
            })
        );
        assert!(parse_args(&a(&["tabmem", "--runs", "3"])).is_err());
        assert_eq!(
            parse_args(&a(&["idle", "--tabs", "10", "--dirty", "3"])),
            Ok(Cmd::Idle {
                exe: None,
                tabs: Some((10, 3))
            })
        );
        assert_eq!(
            parse_args(&a(&["idle", "--tabs", "2"])),
            Ok(Cmd::Idle {
                exe: None,
                tabs: Some((2, 0))
            })
        );
        assert!(parse_args(&a(&["idle", "--dirty", "1"])).is_err());
        assert!(parse_args(&a(&["idle", "--tabs", "2", "--dirty", "3"])).is_err());
        assert!(parse_args(&a(&["idle", "--tabs", "0"])).is_err());
        assert!(parse_args(&a(&["idle", "--tabs", "x"])).is_err());
        assert!(parse_args(&a(&["e2e", "--tabs", "3"])).is_err());
    }

    #[test]
    fn parses_open_and_savekill() {
        assert_eq!(
            parse_args(&a(&["open"])),
            Ok(Cmd::Open {
                runs: 20,
                file: None,
                exe: None
            })
        );
        assert_eq!(
            parse_args(&a(&[
                "open", "--runs", "3", "--file", "f.txt", "--exe", "u.exe"
            ])),
            Ok(Cmd::Open {
                runs: 3,
                file: Some("f.txt".into()),
                exe: Some("u.exe".into())
            })
        );
        assert_eq!(
            parse_args(&a(&["savekill", "--runs", "5"])),
            Ok(Cmd::Savekill { runs: 5, exe: None })
        );
        assert!(parse_args(&a(&["open", "--runs", "0"])).is_err());
        assert!(parse_args(&a(&["open", "--file"])).is_err());
        assert!(parse_args(&a(&["savekill", "--file", "x"])).is_err());
        assert!(parse_args(&a(&["idle", "--file", "x"])).is_err());
    }

    #[test]
    fn parses_latency_during_open() {
        assert_eq!(
            parse_args(&a(&[
                "latency",
                "--during-open",
                "big.txt",
                "--samples",
                "50"
            ])),
            Ok(Cmd::Latency {
                samples: 50,
                lines: 1000,
                during_open: Some("big.txt".into()),
                tab_switch: false,
                page: false,
                two_tabs: false,
                file: None,
                warm: Warm::None,
                exe: None
            })
        );
        assert!(parse_args(&a(&["latency", "--during-open"])).is_err());
        assert!(parse_args(&a(&["e2e", "--during-open", "x"])).is_err());
    }

    #[test]
    fn parses_clip_and_ime_only() {
        let e2e = |only| {
            Ok(Cmd::E2e {
                exe: None,
                shots: None,
                only,
            })
        };
        assert_eq!(parse_args(&a(&["e2e", "--only", "clip"])), e2e(Only::Clip));
        assert_eq!(parse_args(&a(&["e2e", "--only", "ime"])), e2e(Only::Ime));
        assert!(parse_args(&a(&["e2e", "--only", "IME"])).is_err());
    }

    #[test]
    fn parses_e2e_only_syntax() {
        assert_eq!(
            parse_args(&a(&["e2e", "--only", "syntax", "--shots", "out"])),
            Ok(Cmd::E2e {
                exe: None,
                shots: Some("out".into()),
                only: Only::Syntax
            })
        );
        assert!(parse_args(&a(&["e2e", "--only", "Syntax"])).is_err());
        assert!(USAGE.contains("ime|syntax"));
    }

    #[test]
    fn parses_e2e_only_find_and_findperf() {
        assert_eq!(
            parse_args(&a(&["e2e", "--only", "find"])),
            Ok(Cmd::E2e {
                exe: None,
                shots: None,
                only: Only::Find
            })
        );
        assert!(parse_args(&a(&["e2e", "--only", "Find"])).is_err());
        assert!(USAGE.contains("syntax|find"));
        assert_eq!(
            parse_args(&a(&["findperf"])),
            Ok(Cmd::Findperf {
                samples: 100,
                warm: Warm::None,
                exe: None
            })
        );
        assert_eq!(
            parse_args(&a(&["findperf", "--samples", "40", "--exe", "x.exe"])),
            Ok(Cmd::Findperf {
                samples: 40,
                warm: Warm::None,
                exe: Some("x.exe".into())
            })
        );
        assert!(parse_args(&a(&["findperf", "--samples", "0"])).is_err());
        assert!(parse_args(&a(&["findperf", "--lines", "5"])).is_err());
        assert!(USAGE.contains("findperf [--samples N]"));
    }

    /// PO 判断 2026-12-01：受入のコマンドの `--warm`（既定は none で出力・動作は変わらない）
    #[test]
    fn parses_warm_for_acceptance_commands() {
        assert_eq!(
            parse_args(&a(&["findperf", "--warm", "other"])),
            Ok(Cmd::Findperf {
                samples: 100,
                warm: Warm::Other,
                exe: None
            })
        );
        let lat = |args: &[&str]| match parse_args(&a(args)) {
            Ok(Cmd::Latency {
                warm,
                page,
                tab_switch,
                ..
            }) => Some((warm, page, tab_switch)),
            _ => None,
        };
        assert_eq!(
            lat(&["latency", "--page", "--warm", "other"]),
            Some((Warm::Other, true, false))
        );
        assert_eq!(
            lat(&["latency", "--tab-switch", "--warm", "sibling"]),
            Some((Warm::Sibling, false, true))
        );
        assert_eq!(lat(&["latency", "--page"]), Some((Warm::None, true, false)));
        assert_eq!(
            lat(&["latency", "--tab-switch", "--warm", "none"]),
            Some((Warm::None, false, true))
        );
        // 文字入力・--file・--s2 には付けない（SC-004 は同じ時間帯の A/B で判定）
        assert!(parse_args(&a(&["latency", "--warm", "other"])).is_err());
        assert!(parse_args(&a(&["latency", "--s2", "--warm", "other"])).is_err());
        assert!(parse_args(&a(&["findperf", "--warm", "hot"])).is_err());
        assert!(parse_args(&a(&["findperf", "--warm"])).is_err());
        assert!(USAGE.contains("findperf [--samples N] [--warm none|pin|sibling|other]"));
        assert!(USAGE.contains("--s2] [--warm none|pin|sibling|other] [--exe <path>]"));
    }

    #[test]
    fn with_warm_adds_the_field_only_when_warm() {
        let j = "{\"kind\":\"findperf\",\"pass\":true}";
        assert_eq!(paintprof::with_warm(j, Warm::None), j);
        assert_eq!(
            paintprof::with_warm(j, Warm::Other),
            "{\"kind\":\"findperf\",\"pass\":true,\"warm\":\"other\"}"
        );
        assert_eq!(paintprof::with_warm("oops", Warm::Other), "oops");
    }

    #[test]
    fn parses_e2e_only_tree() {
        assert_eq!(
            parse_args(&a(&["e2e", "--only", "tree", "--shots", "out"])),
            Ok(Cmd::E2e {
                exe: None,
                shots: Some("out".into()),
                only: Only::Tree
            })
        );
        assert!(parse_args(&a(&["e2e", "--only", "Tree"])).is_err());
        assert!(parse_args(&a(&["idle", "--only", "tree"])).is_err());
        assert!(USAGE.contains("syntax|find|tree"));
    }

    #[test]
    fn parses_treeperf() {
        assert_eq!(
            parse_args(&a(&["treeperf"])),
            Ok(Cmd::Treeperf {
                rammap: None,
                exe: None
            })
        );
        assert_eq!(
            parse_args(&a(&["treeperf", "--exe", "u.exe", "--rammap", "C:\r.exe"])),
            Ok(Cmd::Treeperf {
                rammap: Some("C:\r.exe".into()),
                exe: Some("u.exe".into())
            })
        );
        assert!(parse_args(&a(&["treeperf", "--rammap"])).is_err());
        assert!(parse_args(&a(&["treeperf", "--samples", "5"])).is_err());
        assert!(parse_args(&a(&["treeperf", "--s2"])).is_err());
        assert!(parse_args(&a(&["e2e", "--rammap", "x"])).is_err());
        assert_eq!(parse_args(&a(&["treeperf", "--help"])), Ok(Cmd::Help));
        assert!(USAGE.contains("ulide-perf treeperf [--rammap <path>] [--exe <path>]"));
    }

    #[test]
    fn parses_e2e_only_ops() {
        assert_eq!(
            parse_args(&a(&["e2e", "--only", "ops", "--shots", "out"])),
            Ok(Cmd::E2e {
                exe: None,
                shots: Some("out".into()),
                only: Only::Ops
            })
        );
        assert_eq!(
            parse_args(&a(&["e2e", "--exe", "u.exe", "--only", "ops"])),
            Ok(Cmd::E2e {
                exe: Some("u.exe".into()),
                shots: None,
                only: Only::Ops
            })
        );
        assert!(parse_args(&a(&["e2e", "--only", "Ops"])).is_err());
        assert!(parse_args(&a(&["e2e", "--only", "op"])).is_err());
        assert!(parse_args(&a(&["idle", "--only", "ops"])).is_err());
        let err = parse_args(&a(&["e2e", "--only", "x"])).unwrap_err();
        assert!(
            err.contains("settings, exit, keys, termtabs, termwin or git"),
            "{err}"
        );
        assert!(USAGE.contains("syntax|find|tree|ops"));
    }

    #[test]
    fn parses_e2e_only_repaint() {
        assert_eq!(
            parse_args(&a(&["e2e", "--only", "repaint"])),
            Ok(Cmd::E2e {
                exe: None,
                shots: None,
                only: Only::Repaint
            })
        );
        assert!(
            USAGE.contains(
                "|repaint|watch|recovery|terminal|settings|exit|keys|termtabs|termwin|git]"
            )
        );
        assert!(matches!(
            parse_args(&a(&["paintprof", "--scenario", "page"])),
            Ok(Cmd::Paintprof(_))
        ));
        assert!(parse_args(&a(&["paintprof"])).is_err());
    }

    #[test]
    fn parses_e2e_only_watch_and_watchperf() {
        assert_eq!(
            parse_args(&a(&["e2e", "--only", "watch"])),
            Ok(Cmd::E2e {
                exe: None,
                shots: None,
                only: Only::Watch
            })
        );
        assert!(parse_args(&a(&["e2e", "--only", "Watch"])).is_err());
        assert!(
            USAGE.contains(
                "|repaint|watch|recovery|terminal|settings|exit|keys|termtabs|termwin|git]"
            )
        );
        assert_eq!(
            parse_args(&a(&["watchperf"])),
            Ok(Cmd::Watchperf { exe: None })
        );
        assert_eq!(
            parse_args(&a(&["watchperf", "--exe", "u.exe"])),
            Ok(Cmd::Watchperf {
                exe: Some("u.exe".into())
            })
        );
        assert!(parse_args(&a(&["watchperf", "--exe"])).is_err());
        assert!(parse_args(&a(&["watchperf", "--warm", "pin"])).is_err());
        assert!(parse_args(&a(&["watchperf", "--only", "watch"])).is_err());
        assert_eq!(parse_args(&a(&["watchperf", "--help"])), Ok(Cmd::Help));
        assert!(USAGE.contains("ulide-perf watchperf [--exe <path>]"));
    }

    #[test]
    fn parses_treeopperf() {
        assert_eq!(
            parse_args(&a(&["treeopperf"])),
            Ok(Cmd::Treeopperf {
                warm: Warm::None,
                exe: None
            })
        );
        assert_eq!(
            parse_args(&a(&["treeopperf", "--warm", "other"])),
            Ok(Cmd::Treeopperf {
                warm: Warm::Other,
                exe: None
            })
        );
        assert!(parse_args(&a(&["treeopperf", "--warm", "hot"])).is_err());
        assert_eq!(
            parse_args(&a(&["treeopperf", "--exe", "u.exe"])),
            Ok(Cmd::Treeopperf {
                warm: Warm::None,
                exe: Some("u.exe".into())
            })
        );
        assert!(parse_args(&a(&["treeopperf", "--exe"])).is_err());
        assert!(parse_args(&a(&["treeopperf", "--rammap", "r.exe"])).is_err());
        assert!(parse_args(&a(&["treeopperf", "--samples", "5"])).is_err());
        assert!(parse_args(&a(&["treeopperf", "--s2"])).is_err());
        assert!(parse_args(&a(&["treeopperf", "--only", "ops"])).is_err());
        assert!(parse_args(&a(&["treeopperf", "--shots", "out"])).is_err());
        assert_eq!(parse_args(&a(&["treeopperf", "--help"])), Ok(Cmd::Help));
        assert!(
            USAGE.contains("ulide-perf treeopperf [--warm none|pin|sibling|other] [--exe <path>]")
        );
        // 単位 #8 の treeperf は変わらない
        assert_eq!(
            parse_args(&a(&["treeperf"])),
            Ok(Cmd::Treeperf {
                rammap: None,
                exe: None
            })
        );
    }

    #[test]
    fn parses_s2_for_idle_and_latency() {
        assert_eq!(
            parse_args(&a(&["idle", "--s2"])),
            Ok(Cmd::IdleS2 {
                dirty: false,
                exe: None
            })
        );
        assert_eq!(
            parse_args(&a(&["idle", "--s2d"])),
            Ok(Cmd::IdleS2 {
                dirty: true,
                exe: None
            })
        );
        assert!(parse_args(&a(&["idle", "--s2d", "--s2"])).is_err());
        assert!(parse_args(&a(&["idle", "--s2d", "--tabs", "3"])).is_err());
        assert_eq!(
            parse_args(&a(&["soak"])),
            Ok(Cmd::Soak {
                minutes: 480,
                exe: None
            })
        );
        assert_eq!(
            parse_args(&a(&["soak", "--minutes", "1", "--exe", "u.exe"])),
            Ok(Cmd::Soak {
                minutes: 1,
                exe: Some("u.exe".into())
            })
        );
        assert!(parse_args(&a(&["soak", "--minutes", "0"])).is_err());
        assert!(matches!(
            parse_args(&a(&["run", "--quick"])),
            Ok(Cmd::Run(_))
        ));
        assert_eq!(
            parse_args(&a(&["idle", "--exe", "u.exe", "--s2"])),
            Ok(Cmd::IdleS2 {
                dirty: false,
                exe: Some("u.exe".into())
            })
        );
        assert_eq!(
            parse_args(&a(&["latency", "--s2"])),
            Ok(Cmd::LatencyS2 {
                samples: 100,
                exe: None
            })
        );
        assert_eq!(
            parse_args(&a(&[
                "latency",
                "--s2",
                "--samples",
                "20",
                "--exe",
                "u.exe"
            ])),
            Ok(Cmd::LatencyS2 {
                samples: 20,
                exe: Some("u.exe".into())
            })
        );
        // 他の測定の種類とは同時に指定できない。`--s2` は idle と latency だけ
        assert!(parse_args(&a(&["idle", "--s2", "--tabs", "3"])).is_err());
        assert!(parse_args(&a(&["idle", "--s2", "--dirty", "1"])).is_err());
        assert!(parse_args(&a(&["latency", "--s2", "--page"])).is_err());
        assert!(parse_args(&a(&["latency", "--s2", "--tab-switch"])).is_err());
        assert!(parse_args(&a(&["latency", "--s2", "--two-tabs"])).is_err());
        assert!(parse_args(&a(&["latency", "--s2", "--file", "x.rs"])).is_err());
        assert!(parse_args(&a(&["latency", "--s2", "--during-open", "x"])).is_err());
        assert!(parse_args(&a(&["e2e", "--s2"])).is_err());
        assert!(parse_args(&a(&["startup", "--s2"])).is_err());
        assert!(parse_args(&a(&["findperf", "--s2"])).is_err());
        // これまでの idle・latency は変わらない
        assert_eq!(
            parse_args(&a(&["idle"])),
            Ok(Cmd::Idle {
                exe: None,
                tabs: None
            })
        );
        assert!(USAGE.contains("[--tabs N [--dirty K] | --s2 | --s2d]"));
        assert!(USAGE.contains("--file [<path>] | --s2]"));
    }

    #[test]
    fn parses_latency_file() {
        let lat = |file: Option<&str>, samples| {
            Ok(Cmd::Latency {
                samples,
                lines: 1000,
                during_open: None,
                tab_switch: false,
                page: false,
                two_tabs: false,
                file: file.map(PathBuf::from),
                warm: Warm::None,
                exe: None,
            })
        };
        assert_eq!(
            parse_args(&a(&["latency", "--file", "x.rs"])),
            lat(Some("x.rs"), 100)
        );
        // 値を省略すると既定の準備ファイル（次がオプションでも、最後でも）
        assert_eq!(
            parse_args(&a(&["latency", "--file"])),
            lat(Some("s2_1000.rs"), 100)
        );
        assert_eq!(
            parse_args(&a(&["latency", "--file", "--samples", "20"])),
            lat(Some("s2_1000.rs"), 20)
        );
        assert_eq!(
            parse_args(&a(&["latency", "--samples", "20", "--file", "C:\\d\\y.rs"])),
            lat(Some("C:\\d\\y.rs"), 20)
        );
        // 他の測定の種類とは同時に指定できない。`--file` は latency だけ
        assert!(parse_args(&a(&["latency", "--file", "x.rs", "--page"])).is_err());
        assert!(parse_args(&a(&["latency", "--file", "x.rs", "--tab-switch"])).is_err());
        assert!(parse_args(&a(&["latency", "--file", "x.rs", "--during-open", "y"])).is_err());
        assert!(parse_args(&a(&["e2e", "--file", "x.rs"])).is_err());
        assert!(USAGE.contains("--file [<path>]"));
    }

    #[test]
    fn parses_synmem() {
        assert_eq!(parse_args(&a(&["synmem"])), Ok(Cmd::Synmem { exe: None }));
        assert_eq!(
            parse_args(&a(&["synmem", "--exe", "u.exe"])),
            Ok(Cmd::Synmem {
                exe: Some("u.exe".into())
            })
        );
        assert!(parse_args(&a(&["synmem", "--runs", "3"])).is_err());
        assert!(parse_args(&a(&["synmem", "--file", "x"])).is_err());
        assert!(parse_args(&a(&["idle", "--exe"])).is_err());
        assert_eq!(parse_args(&a(&["synmem", "--help"])), Ok(Cmd::Help));
        assert!(USAGE.contains("ulide-perf synmem  [--exe <path>]"));
    }

    #[test]
    fn parses_ime_subcommand() {
        assert_eq!(
            parse_args(&a(&["ime"])),
            Ok(Cmd::Ime {
                cycles: 30,
                shots: None,
                exe: None
            })
        );
        assert_eq!(
            parse_args(&a(&[
                "ime", "--cycles", "3", "--shots", "out", "--exe", "u.exe"
            ])),
            Ok(Cmd::Ime {
                cycles: 3,
                shots: Some("out".into()),
                exe: Some("u.exe".into())
            })
        );
        assert!(parse_args(&a(&["ime", "--cycles", "0"])).is_err());
        assert!(parse_args(&a(&["ime", "--cycles", "x"])).is_err());
        assert!(parse_args(&a(&["ime", "--cycles"])).is_err());
        assert!(parse_args(&a(&["ime", "--runs", "3"])).is_err());
        assert!(parse_args(&a(&["idle", "--cycles", "3"])).is_err());
        assert_eq!(parse_args(&a(&["ime", "--help"])), Ok(Cmd::Help));
    }

    #[test]
    fn parses_dpi() {
        assert_eq!(
            parse_args(&a(&["dpi"])),
            Ok(Cmd::Dpi {
                attach: false,
                simulate: None,
                exe: None
            })
        );
        assert_eq!(
            parse_args(&a(&["dpi", "--attach", "--exe", "u.exe"])),
            Ok(Cmd::Dpi {
                attach: true,
                simulate: None,
                exe: Some("u.exe".into())
            })
        );
        assert_eq!(
            parse_args(&a(&["dpi", "--simulate", "144", "--exe", "u.exe"])),
            Ok(Cmd::Dpi {
                attach: false,
                simulate: Some(144),
                exe: Some("u.exe".into())
            })
        );
        assert!(parse_args(&a(&["dpi", "--simulate"])).is_err());
        assert!(parse_args(&a(&["dpi", "--simulate", "96"])).is_err());
        assert!(parse_args(&a(&["dpi", "--simulate", "abc"])).is_err());
        assert!(parse_args(&a(&["dpi", "--simulate", "144", "--attach"])).is_err());
        assert!(parse_args(&a(&["idle", "--simulate", "144"])).is_err());
        assert!(parse_args(&a(&["dpi", "--runs", "3"])).is_err());
        assert!(parse_args(&a(&["idle", "--attach"])).is_err());
        assert_eq!(parse_args(&a(&["dpi", "--help"])), Ok(Cmd::Help));
    }

    #[test]
    fn rejects_bad_args() {
        assert!(parse_args(&a(&[])).is_err());
        assert!(parse_args(&a(&["bogus"])).is_err());
        assert!(parse_args(&a(&["startup", "--runs"])).is_err());
        assert!(parse_args(&a(&["startup", "--runs", "0"])).is_err());
        assert!(parse_args(&a(&["idle", "--runs", "3"])).is_err());
        assert!(parse_args(&a(&["e2e", "--rammap", "x"])).is_err());
    }

    #[test]
    fn parses_e2e_only_recovery() {
        assert_eq!(
            parse_args(&a(&["e2e", "--only", "recovery"])),
            Ok(Cmd::E2e {
                exe: None,
                shots: None,
                only: Only::Recovery
            })
        );
        assert_eq!(
            parse_args(&a(&[
                "e2e", "--only", "recovery", "--exe", "u.exe", "--shots", "out"
            ])),
            Ok(Cmd::E2e {
                exe: Some("u.exe".into()),
                shots: Some("out".into()),
                only: Only::Recovery
            })
        );
        assert!(parse_args(&a(&["e2e", "--only", "Recovery"])).is_err());
        assert_eq!(
            parse_args(&a(&["e2e", "--only", "keys"])),
            Ok(Cmd::E2e {
                exe: None,
                shots: None,
                only: Only::Keys
            })
        );
        assert_eq!(
            parse_args(&a(&["e2e", "--only", "termtabs"])),
            Ok(Cmd::E2e {
                exe: None,
                shots: None,
                only: Only::Termtabs
            })
        );
        assert!(parse_args(&a(&["e2e", "--only", "Termtabs"])).is_err());
        assert_eq!(
            parse_args(&a(&["e2e", "--only", "termwin"])),
            Ok(Cmd::E2e {
                exe: None,
                shots: None,
                only: Only::Termwin
            })
        );
        assert!(parse_args(&a(&["e2e", "--only", "Termwin"])).is_err());
        assert!(parse_args(&a(&["e2e", "--only"])).is_err());
        assert!(
            USAGE.contains(
                "repaint|watch|recovery|terminal|settings|exit|keys|termtabs|termwin|git]"
            )
        );
        assert_eq!(
            parse_args(&a(&["e2e", "--only", "terminal"])),
            Ok(Cmd::E2e {
                exe: None,
                shots: None,
                only: Only::Terminal
            })
        );
        assert!(parse_args(&a(&["e2e", "--only", "Terminal"])).is_err());
    }

    #[test]
    fn parses_recoveryperf() {
        assert_eq!(
            parse_args(&a(&["recoveryperf"])),
            Ok(Cmd::Recoveryperf { exe: None })
        );
        assert_eq!(
            parse_args(&a(&["recoveryperf", "--exe", "u.exe"])),
            Ok(Cmd::Recoveryperf {
                exe: Some("u.exe".into())
            })
        );
        assert!(parse_args(&a(&["recoveryperf", "--exe"])).is_err());
        assert!(parse_args(&a(&["recoveryperf", "--runs", "3"])).is_err());
        assert!(parse_args(&a(&["recoveryperf", "--warm", "pin"])).is_err());
        assert!(parse_args(&a(&["recoveryperf", "--only", "recovery"])).is_err());
        assert_eq!(parse_args(&a(&["recoveryperf", "--help"])), Ok(Cmd::Help));
        assert!(USAGE.contains("ulide-perf recoveryperf [--exe <path>]"));
    }

    #[test]
    fn parses_recoverykill() {
        assert_eq!(
            parse_args(&a(&["recoverykill"])),
            Ok(Cmd::Recoverykill {
                runs: 20,
                exe: None
            })
        );
        assert_eq!(
            parse_args(&a(&["recoverykill", "--runs", "5", "--exe", "u.exe"])),
            Ok(Cmd::Recoverykill {
                runs: 5,
                exe: Some("u.exe".into())
            })
        );
        assert!(parse_args(&a(&["recoverykill", "--runs", "0"])).is_err());
        assert!(parse_args(&a(&["recoverykill", "--runs", "x"])).is_err());
        assert!(parse_args(&a(&["recoverykill", "--runs"])).is_err());
        assert!(parse_args(&a(&["recoverykill", "--file", "x"])).is_err());
        assert!(parse_args(&a(&["recoverykill", "--only", "recovery"])).is_err());
        assert_eq!(parse_args(&a(&["recoverykill", "--help"])), Ok(Cmd::Help));
        assert!(USAGE.contains("ulide-perf recoverykill [--runs N] [--exe <path>]"));
        // 単位 #4 の savekill は変わらない
        assert_eq!(
            parse_args(&a(&["savekill", "--runs", "5"])),
            Ok(Cmd::Savekill { runs: 5, exe: None })
        );
    }
}
