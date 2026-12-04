//! 準備ファイル（specs/003-file-open-save/contracts/perf-cli.md §1）の生成と、ACL・属性・ロックのガード（R-13）。
//!
//! テスト用のファイルは `target/ulide-perf/data/`、作業フォルダは `target/ulide-perf/work/<run>/`。
//! 読み取り不可（`icacls /deny`）・読み取り専用（属性）・排他ロック（共有 0）は `Drop` で必ず元に戻す。管理者権限は使わない。

use std::fs::{self, File, OpenOptions};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// 50,000,000 バイト（開ける上限：BRL-001）
pub const MAX_BYTES: u64 = 50_000_000;
/// S3：10,000,000 バイト
pub const S3_BYTES: u64 = 10_000_000;
/// savekill 用：1 MiB
pub const ONE_MB_BYTES: u64 = 1_048_576;

// ---------------------------------------------------------------------------------------------
// 内容（純粋関数）

pub const UTF8_JA: &str = "日本語のテキスト\nSecond line\n";
/// 「日本語」の Shift_JIS ＋ CRLF
pub const SJIS: [u8; 8] = [0x93, 0xFA, 0x96, 0x7B, 0x8C, 0xEA, 0x0D, 0x0A];
pub const BOM: [u8; 3] = [0xEF, 0xBB, 0xBF];
pub const RUN_BAT: &str = "@echo off\r\necho hi\r\n";
pub const BUILD_RS: &str = "fn main() {}\n";
/// `bom.txt`・`nobom.txt`・`crlf.txt` の本文（3 行）
pub const LINES3: [&str; 3] = ["alpha", "beta", "gamma"];
pub const RO_TXT: &str = "read only\n";
pub const TARGET_TXT: &str = "target\n";
pub const NOREAD_TXT: &str = "secret\n";
pub const LOCKED_TXT: &str = "locked\n";
/// 単位 #4：`dup\a\main.rs`・`dup\b\main.rs`（同名ファイルのタブの表示名の判定用）
pub const DUP_A: &str = "fn a() {}\n";
pub const DUP_B: &str = "fn b() {}\n";

/// `tab_a.txt`〜`tab_c.txt`（`c` は 'a'・'b'・'c'）：互いに異なる 3 行の ASCII（LF）
pub fn tab_text(c: char) -> String {
    format!("tab {c} line 1\ntab {c} line 2\ntab {c} line 3\n")
}

/// `lines100.txt`：`line 001`〜`line 100`（LF）
pub fn lines100() -> String {
    (1..=100).map(|i| format!("line {i:03}\n")).collect()
}

/// `lines1000_a.rs`（`x` = 1）・`lines1000_b.rs`（`x` = 2）：単位 #2 の `latency` と同じ形式の 1,000 行（LF）
pub fn lines1000(x: u32) -> String {
    (1..=1000)
        .map(|i| format!("fn f{i:04}() {{ let x = {x}; }}\n"))
        .collect()
}

/// 3 行を `eol` でつなぎ、各行の終わりに `eol` を付けたもの。`bom` なら先頭に BOM
pub fn lines3(bom: bool, eol: &str) -> Vec<u8> {
    let mut v = Vec::new();
    if bom {
        v.extend_from_slice(&BOM);
    }
    for l in LINES3 {
        v.extend_from_slice(l.as_bytes());
        v.extend_from_slice(eol.as_bytes());
    }
    v
}

/// LF 3 行 ＋ CRLF 1 行（`mixed31.txt`）
pub fn mixed31() -> Vec<u8> {
    b"one\ntwo\nthree\nfour\r\n".to_vec()
}

/// LF 1 行 ＋ CRLF 1 行（`mixed11.txt`）
pub fn mixed11() -> Vec<u8> {
    b"one\ntwo\r\n".to_vec()
}

/// ちょうど `size` バイトの ASCII の行（LF、1 行 80 バイト。最後の行だけ短い）
pub fn ascii_lines(size: u64) -> Vec<u8> {
    let mut v = Vec::with_capacity(size as usize);
    let mut n = 0u64;
    while (v.len() as u64) + 80 <= size {
        n += 1;
        let head = format!("line {n:09} ");
        v.extend_from_slice(head.as_bytes());
        v.resize(v.len() + (79 - head.len()), b'x');
        v.push(b'\n');
    }
    let rest = size as usize - v.len();
    if rest > 0 {
        v.resize(v.len() + rest - 1, b'x');
        v.push(b'\n');
    }
    v
}

/// S3（M-037 §4.5、Phase 0 `measure5.ps1` の `New-TestFile` と同じ規則）：BOM なし・LF・1 行約 50 バイト・偶数行に日本語。
/// ちょうど `size` バイト
pub fn s3_bytes(size: u64) -> Vec<u8> {
    let jp = "日本語のテスト"; // 7 文字・21 バイト
    let mut out = String::with_capacity(size as usize);
    let mut bytes = 0u64;
    let mut n = 0u64;
    loop {
        n += 1;
        let line = if n.is_multiple_of(2) {
            format!("{n:07} let v = f({}); // {jp}", n % 1000)
        } else {
            format!(
                "{n:07} fn line_{}(x: u32) -> u32 {{ x + {} }}",
                n % 1000,
                n % 97
            )
        };
        let len = line.len() as u64 + 1;
        if bytes + len + 60 > size {
            break;
        }
        out.push_str(&line);
        out.push('\n');
        bytes += len;
    }
    let rest = (size - bytes - 1) as usize;
    out.extend(std::iter::repeat_n('x', rest));
    out.push('\n');
    out.into_bytes()
}

// ---------------------------------------------------------------------------------------------
// 場所

/// `target` フォルダ：`ulide-perf.exe` が `target\<profile>\` にあればその親、無ければカレントの `target`
pub fn target_dir() -> PathBuf {
    let from_exe = std::env::current_exe().ok().and_then(|e| {
        let t = e.parent()?.parent()?.to_path_buf();
        (t.file_name()? == "target").then_some(t)
    });
    from_exe.unwrap_or_else(|| PathBuf::from("target"))
}

pub fn data_dir() -> PathBuf {
    target_dir().join("ulide-perf").join("data")
}

pub fn work_root() -> PathBuf {
    target_dir().join("ulide-perf").join("work")
}

// ---------------------------------------------------------------------------------------------
// 子プロセス専用の `LOCALAPPDATA`（利用者の本物の `%LOCALAPPDATA%\UltraLightIDE` に触れない：perf-cli.md §0）

/// 作る使い捨ての AppData の名前の前置き（実行の始めに残りを消すときの目印）
const APPDATA_PREFIX: &str = "appdata-";

/// `data\appdata-<乱数 8 桁>\` の名前の乱数部分（標準ライブラリだけ：`RandomState` ＋ 時刻 ＋ PID ＋ 連番）
fn rand8(seq: u32) -> u32 {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u32(std::process::id());
    h.write_u32(seq);
    if let Ok(t) = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
        h.write_u128(t.as_nanos());
    }
    (h.finish() % 100_000_000) as u32
}

/// `data\appdata-<8 桁>\` を作り、`Drop` で消す（消せなければ残し、次の実行の始めに `cleanup_stale_appdata` が消す）
pub struct AppDataDir {
    path: PathBuf,
}

impl AppDataDir {
    pub fn create() -> Result<AppDataDir, String> {
        static SEQ: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let base = absolute(data_dir());
        fs::create_dir_all(&base).map_err(|e| format!("create {}: {e}", base.display()))?;
        for _ in 0..16 {
            let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let path = base.join(format!("{APPDATA_PREFIX}{:08}", rand8(n)));
            match fs::create_dir(&path) {
                Ok(()) => return Ok(AppDataDir { path }),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(format!("create {}: {e}", path.display())),
            }
        }
        Err("could not create a unique appdata folder".into())
    }

    #[allow(dead_code)] // `DataArea::path` が使う（bin では未使用の間）
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn path_str(&self) -> &str {
        self.path.to_str().unwrap_or_default()
    }
}

impl Drop for AppDataDir {
    fn drop(&mut self) {
        // 終了直後は IDE のハンドルが残ることがあるので数回やり直す
        for i in 0..5 {
            if !self.path.exists() || fs::remove_dir_all(&self.path).is_ok() {
                return;
            }
            if i < 4 {
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
        }
        // 残ったものは次の実行の始めに消える
    }
}

/// 同じ `LOCALAPPDATA` を続けて起動する IDE に渡すための使い捨てフォルダ（`Drop` で消す）。
/// 呼び出し側が `area.env()` を `launch_with_env` の `extra_env` に入れる
#[allow(dead_code)] // 復元テスト（011 の後続タスク）が使う
pub struct DataArea {
    dir: AppDataDir,
}

#[allow(dead_code)] // 同上
impl DataArea {
    pub fn new() -> Result<DataArea, String> {
        Ok(DataArea {
            dir: AppDataDir::create()?,
        })
    }

    pub fn path(&self) -> &Path {
        self.dir.path()
    }

    pub fn path_str(&self) -> &str {
        self.dir.path_str()
    }

    /// `("LOCALAPPDATA", <path>)`
    pub fn env(&self) -> (&'static str, &str) {
        ("LOCALAPPDATA", self.path_str())
    }
}

/// 前回の異常終了で残った `data\appdata-*` を消す（実行の始めに呼ぶ）
pub fn cleanup_stale_appdata() {
    let Ok(rd) = fs::read_dir(absolute(data_dir())) else {
        return;
    };
    for e in rd.flatten() {
        if e.file_name().to_string_lossy().starts_with(APPDATA_PREFIX) && e.path().is_dir() {
            let _ = fs::remove_dir_all(e.path());
        }
    }
}

fn user_name() -> String {
    std::env::var("USERNAME").unwrap_or_else(|_| "Everyone".into())
}

/// フルパス（相対でも絶対にする。IDE に渡すパスと比べるため）
fn absolute(p: PathBuf) -> PathBuf {
    std::path::absolute(&p).unwrap_or(p)
}

// ---------------------------------------------------------------------------------------------
// icacls・属性・ロック

fn icacls(args: &[&str]) -> Result<(), String> {
    let out = Command::new("icacls")
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("icacls: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!(
            "icacls {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stdout).trim()
        ))
    }
}

/// `icacls <path> /deny <user>:<perm>` を付け、`Drop` で `/remove:d` する（`perm` は `(R)`・`(WD,AD)`）
pub struct DenyGuard {
    path: PathBuf,
    user: String,
}

impl DenyGuard {
    pub fn new(path: &Path, perm: &str) -> Result<DenyGuard, String> {
        let user = user_name();
        let p = path.to_string_lossy().into_owned();
        icacls(&[&p, "/deny", &format!("{user}:{perm}")])?;
        Ok(DenyGuard {
            path: path.to_path_buf(),
            user,
        })
    }
}

impl Drop for DenyGuard {
    fn drop(&mut self) {
        let p = self.path.to_string_lossy().into_owned();
        if let Err(e) = icacls(&[&p, "/remove:d", &self.user]) {
            eprintln!("fixtures: could not restore the ACL of {p}: {e}");
        }
    }
}

/// `FILE_ATTRIBUTE_READONLY` を付け、`Drop` で外す
pub struct ReadOnlyGuard {
    path: PathBuf,
}

fn set_readonly(path: &Path, on: bool) -> std::io::Result<()> {
    let mut perm = fs::metadata(path)?.permissions();
    perm.set_readonly(on);
    fs::set_permissions(path, perm)
}

impl ReadOnlyGuard {
    pub fn new(path: &Path) -> Result<ReadOnlyGuard, String> {
        set_readonly(path, true).map_err(|e| format!("read-only {}: {e}", path.display()))?;
        Ok(ReadOnlyGuard {
            path: path.to_path_buf(),
        })
    }
}

impl Drop for ReadOnlyGuard {
    fn drop(&mut self) {
        let _ = set_readonly(&self.path, false);
    }
}

/// 共有 0 で開いたままにする（他のプロセスは読めない）。`Drop` で閉じる
pub struct LockGuard {
    _file: File,
}

impl LockGuard {
    pub fn new(path: &Path) -> Result<LockGuard, String> {
        let f = OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(path)
            .map_err(|e| format!("lock {}: {e}", path.display()))?;
        Ok(LockGuard { _file: f })
    }
}

/// 前回の異常終了で残った deny・読み取り専用を外す（無ければ何もしない）。ファイルでもフォルダでもよい
fn reset_path(path: &Path) {
    if !path.exists() {
        return;
    }
    let p = path.to_string_lossy().into_owned();
    let _ = icacls(&[&p, "/remove:d", &user_name()]);
    let _ = set_readonly(path, false);
}

// ---------------------------------------------------------------------------------------------
// 準備ファイル一式

/// E2E の準備ファイルと作業フォルダ。`Drop` で ACL・属性・ロックを戻し、作業フォルダを消す
pub struct Fixtures {
    pub data: PathBuf,
    pub work: PathBuf,
    // ガードは宣言の逆順ではなく `Drop::drop` の中で明示的に先に外す（作業フォルダを消す前）
    guards: Vec<Box<dyn std::any::Any>>,
    lock: Option<LockGuard>,
}

impl Fixtures {
    /// 全部の準備ファイルを作る（小さいファイルは毎回作り直す。E2E が書き換えるため。大きいものは大きさが合えば再利用）。
    /// `run` は作業フォルダの名前
    pub fn prepare(run: &str, exe_copy_src: &Path) -> Result<Fixtures, String> {
        let data = absolute(data_dir());
        let work = absolute(work_root().join(run));
        for d in [&data, &work] {
            fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
        }
        // 前回の異常終了の後始末
        for n in ["noread.txt", "ro.txt", "nocreate"] {
            reset_path(&data.join(n));
        }
        reset_path(&data.join("nocreate").join("target.txt"));

        let w = |name: &str, bytes: &[u8]| -> Result<(), String> {
            let p = data.join(name);
            reset_path(&p);
            fs::write(&p, bytes).map_err(|e| format!("{}: {e}", p.display()))
        };
        w("utf8_ja.txt", UTF8_JA.as_bytes())?;
        w("sjis.txt", &SJIS)?;
        w("empty.txt", b"")?;
        w("bom.txt", &lines3(true, "\n"))?;
        w("nobom.txt", &lines3(false, "\n"))?;
        w("crlf.txt", &lines3(false, "\r\n"))?;
        w("mixed31.txt", &mixed31())?;
        w("mixed11.txt", &mixed11())?;
        w("run.bat", RUN_BAT.as_bytes())?;
        w("build.rs", BUILD_RS.as_bytes())?;
        w("noread.txt", NOREAD_TXT.as_bytes())?;
        w("ro.txt", RO_TXT.as_bytes())?;
        let bin = data.join("binary.exe");
        reset_path(&bin);
        fs::copy(exe_copy_src, &bin).map_err(|e| format!("binary.exe: {e}"))?;
        let nocreate = data.join("nocreate");
        fs::create_dir_all(&nocreate).map_err(|e| format!("nocreate: {e}"))?;
        w("nocreate\\target.txt", TARGET_TXT.as_bytes())?;
        write_tab_files(&data)?;
        fs::write(work.join("locked.txt"), LOCKED_TXT).map_err(|e| format!("locked.txt: {e}"))?;
        ensure_sized(&data.join("max.txt"), MAX_BYTES, ascii_lines)?;
        ensure_sized(&data.join("over.txt"), MAX_BYTES + 1, ascii_lines)?;
        ensure_sized(&data.join("s3_10mb.txt"), S3_BYTES, s3_bytes)?;
        ensure_sized(&data.join("one_mb.txt"), ONE_MB_BYTES, ascii_lines)?;

        // ガード（作った後に付ける）
        let mut fx = Fixtures {
            data: data.clone(),
            work,
            guards: Vec::new(),
            lock: None,
        };
        fx.guards
            .push(Box::new(DenyGuard::new(&data.join("noread.txt"), "(RD)")?));
        fx.guards
            .push(Box::new(ReadOnlyGuard::new(&data.join("ro.txt"))?));
        // フォルダ自身にだけ：作成（WD＝ファイルの追加、AD＝サブフォルダの追加）を拒否。継承なし
        fx.guards
            .push(Box::new(DenyGuard::new(&nocreate, "(WD,AD)")?));
        Ok(fx)
    }

    /// 準備ファイルもガードも作らない（単位 #8：作業フォルダとデータフォルダの場所だけ）。作業フォルダは `Drop` で消す
    pub fn bare(run: &str) -> Result<Fixtures, String> {
        let data = absolute(data_dir());
        let work = absolute(work_root().join(run));
        for d in [&data, &work] {
            fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
        }
        Ok(Fixtures {
            data,
            work,
            guards: Vec::new(),
            lock: None,
        })
    }

    pub fn data(&self, name: &str) -> PathBuf {
        self.data.join(name)
    }

    pub fn work(&self, name: &str) -> PathBuf {
        self.work.join(name)
    }

    /// 作業フォルダの `name` を共有 0 で開いたままにする
    pub fn lock(&mut self, name: &str) -> Result<(), String> {
        self.lock = Some(LockGuard::new(&self.work.join(name))?);
        Ok(())
    }

    pub fn unlock(&mut self) {
        self.lock = None;
    }
}

impl Drop for Fixtures {
    fn drop(&mut self) {
        self.lock = None;
        self.guards.clear(); // DenyGuard／ReadOnlyGuard の Drop が元に戻す
        let _ = fs::remove_dir_all(&self.work);
    }
}

/// 単位 #4 の準備ファイル（毎回作り直す。E2E が書き換えるため）
fn write_tab_files(data: &Path) -> Result<(), String> {
    let w = |name: &str, text: &str| -> Result<(), String> {
        let p = data.join(name);
        if let Some(dir) = p.parent() {
            fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        fs::write(&p, text).map_err(|e| format!("{}: {e}", p.display()))
    };
    for c in ['a', 'b', 'c'] {
        w(&format!("tab_{c}.txt"), &tab_text(c))?;
    }
    w("lines100.txt", &lines100())?;
    w("lines1000_a.rs", &lines1000(1))?;
    w("lines1000_b.rs", &lines1000(2))?;
    w("dup/a/main.rs", DUP_A)?;
    w("dup/b/main.rs", DUP_B)
}

/// `latency --tab-switch` 用：単位 #4 の準備ファイルを作り直し、データフォルダを返す
pub fn ensure_tab_files() -> Result<PathBuf, String> {
    let dir = absolute(data_dir());
    fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    write_tab_files(&dir)?;
    Ok(dir)
}

/// ちょうど `size` バイトのファイルがあれば何もせず、無ければ（大きさが違えば）`make(size)` で作る
fn ensure_sized(path: &Path, size: u64, make: fn(u64) -> Vec<u8>) -> Result<(), String> {
    if fs::metadata(path).is_ok_and(|m| m.len() == size) {
        return Ok(());
    }
    fs::write(path, make(size)).map_err(|e| format!("{}: {e}", path.display()))
}

/// `run` の H1 用：ちょうど 50,000,000 バイト（`MAX_BYTES`）のファイル（無ければ作る。`Fixtures` の `max.txt` と同じ内容）
pub fn ensure_h1() -> Result<PathBuf, String> {
    let dir = absolute(data_dir());
    fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let p = dir.join("max.txt");
    ensure_sized(&p, MAX_BYTES, ascii_lines)?;
    Ok(p)
}

/// `open` サブコマンド用：S3 のファイル（無ければ作る）
pub fn ensure_s3() -> Result<PathBuf, String> {
    let dir = absolute(data_dir());
    fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let p = dir.join("s3_10mb.txt");
    ensure_sized(&p, S3_BYTES, s3_bytes)?;
    Ok(p)
}

// ---------------------------------------------------------------------------------------------
// 単位 #6（構文ハイライト）の準備ファイル（specs/006-syntax-highlight/contracts/perf-cli.md §1）

/// `ac035.rs`／`ac035.txt`／`caps/AC035.RS` の本文（9 行、LF、末尾の改行なし）。トークンの行・列は
/// `e2e_syntax.rs` の `AC035_TOKS` が決め打ちで使う
pub const AC035: &str = "fn main() {\n    let s = \"abc\";\n    let c = 'x';\n    // comment\n    let n = 12345;\n}\n\n/* a\nb */";

/// `edit_base.rs` の行数
pub const EDIT_BASE_LINES: usize = 40;

/// `edit_base.rs`：40 行（LF、末尾の改行なし）。各行 `let vNN = NN; // cNN`
pub fn edit_base() -> String {
    (1..=EDIT_BASE_LINES)
        .map(|n| format!("let v{n:02} = {n:02}; // c{n:02}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// `long_line.rs` の 1 行目：`let a = "` ＋ `x` × 19,990 ＋ `";`（20,001 バイト）。2 行目は `fn x() {}`
pub fn long_line() -> String {
    format!("let a = \"{}\";\nfn x() {{}}\n", "x".repeat(19_990))
}

/// 乱数（xorshift32）。種は固定（準備ファイルを毎回同じ内容にする）
fn syn_rand(s: &mut u32) -> u32 {
    let mut x = *s;
    x ^= x << 13;
    x ^= x >> 17;
    x ^= x << 5;
    *s = x;
    x
}

const SYN_SEED: u32 = 0x5EED_0006;

/// 1 ブロック（100 行）の Rust のコード：関数・文字列・コメント・数値・文字を周期的に含み、21〜23 行目に複数行のブロック
/// コメント、61〜63 行目に複数行の文字列を置く（どちらもブロックの中で閉じる）
fn syn_block(rng: &mut u32, out: &mut String) {
    use std::fmt::Write;
    for p in 1..=100u32 {
        let (r5, r3, r2) = (
            syn_rand(rng) % 100_000,
            syn_rand(rng) % 1000,
            syn_rand(rng) % 100,
        );
        let _ = match p {
            21 => writeln!(out, "/* block comment {r3:03} begins here"),
            22 => writeln!(out, " * second line of the comment {r5:05}"),
            23 => writeln!(out, " */"),
            61 => writeln!(out, "    let multi = \"first line {r3:03} of text"),
            62 => writeln!(out, "second line of the string {r5:05}"),
            63 => writeln!(out, "last line {r2:02}\"; // end"),
            _ => match p % 10 {
                1 => writeln!(out, "fn func_{r3:03}(alpha: u32, beta: &str) -> u32 {{"),
                2 => writeln!(out, "    let label = \"message number {r5:05} ok\"; // str"),
                3 => writeln!(out, "    // note {r5:05}: this line is a plain comment"),
                4 => writeln!(out, "    let total = {r5} + {r3} * 2; // numbers"),
                5 => writeln!(out, "    let ch = 'x'; let up = 'Y'; // chars"),
                6 => writeln!(out, "    if alpha > {r3} {{ return beta.len() as u32; }}"),
                7 => writeln!(out, "    for i in 0..{r3} {{ sum += i * {r2}; }}"),
                8 => writeln!(out, "    let items = vec![1, 2, 3, 4, 5, 6, 7, 8];"),
                9 => writeln!(out, "    println!(\"{{}} {{}} {{}}\", alpha, beta, {r3});"),
                _ => writeln!(out, "}}"),
            },
        };
    }
}

/// `s2_1000.rs`：S2 相当の 1,000 行（10 ブロック。LF。平均 40 バイト前後）
pub fn s2_1000() -> String {
    let mut rng = SYN_SEED;
    let mut out = String::with_capacity(45_000);
    for _ in 0..10 {
        syn_block(&mut rng, &mut out);
    }
    out
}

/// `s3_10mb.rs`・`s3_10mb_syn.txt`：ちょうど `size` バイト（LF）。`s2_1000.rs` の規則のブロックを（次のブロックと最後の
/// 詰め物が収まる間）繰り返し、詰め物の `// pad` の行を足し、最後の 1 行を `// xxx…` でちょうどの大きさにする
/// （最後の行は必ずコメント：E113 が末尾の表示行の色を確かめる）。どのブロックも閉じているので末尾の字句の状態は通常
pub fn syn_bytes(size: u64) -> Vec<u8> {
    const PAD: usize = 40; // 詰め物 1 行の長さ（LF を含む）
    let size = size as usize;
    let mut rng = SYN_SEED;
    let mut out = String::with_capacity(size + 8192);
    let mut block = String::with_capacity(8192);
    loop {
        block.clear();
        syn_block(&mut rng, &mut block);
        if out.len() + block.len() + PAD + 4 > size {
            break;
        }
        out.push_str(&block);
    }
    let mut n = 0u32;
    while size - out.len() >= PAD + 4 {
        n += 1;
        out.push_str(&format!("// pad {n:06} {}\n", "-".repeat(PAD - 16)));
    }
    // 最後の 1 行：`// ` ＋ 'x' ＋ LF でちょうどの大きさにする。足りない（1〜3 バイト）ときは詰め物を 1 行外して作り直す
    let mut rest = size - out.len();
    if rest > 0 && rest < 4 {
        let keep = out.len() - PAD;
        out.truncate(keep);
        rest = size - out.len();
    }
    if rest >= 4 {
        out.push_str("// ");
        out.extend(std::iter::repeat_n('x', rest - 4));
        out.push('\n');
    }
    out.into_bytes()
}

/// 内容が `bytes` と同じなら何もせず、違えば（無ければ）書く（10 MB でも十分速い）
fn ensure_exact(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if fs::read(path).is_ok_and(|b| b == bytes) {
        return Ok(());
    }
    fs::write(path, bytes).map_err(|e| format!("{}: {e}", path.display()))
}

/// 単位 #6 の準備ファイル一式をデータフォルダに作り（小さいものは毎回、大きいものは内容が違うときだけ書く）、
/// そのフォルダを返す。`AC035.RS` は大文字小文字を区別しない OS で `ac035.rs` と衝突しないよう `caps\` に置く。
/// `s3_10mb.txt`（単位 #3 の S3）とは別に、比較用の同じバイト列を `s3_10mb_syn.txt` に置く
pub fn ensure_syntax_files() -> Result<PathBuf, String> {
    let dir = absolute(data_dir());
    let caps = dir.join("caps");
    fs::create_dir_all(&caps).map_err(|e| format!("{}: {e}", caps.display()))?;
    let w = |p: PathBuf, bytes: &[u8]| -> Result<(), String> {
        fs::write(&p, bytes).map_err(|e| format!("{}: {e}", p.display()))
    };
    w(dir.join("ac035.rs"), AC035.as_bytes())?;
    w(dir.join("ac035.txt"), AC035.as_bytes())?;
    w(caps.join("AC035.RS"), AC035.as_bytes())?;
    w(dir.join("edit_base.rs"), edit_base().as_bytes())?;
    w(dir.join("long_line.rs"), long_line().as_bytes())?;
    w(dir.join("s2_1000.rs"), s2_1000().as_bytes())?;
    let big = syn_bytes(S3_BYTES);
    ensure_exact(&dir.join("s3_10mb.rs"), &big)?;
    ensure_exact(&dir.join("s3_10mb_syn.txt"), &big)?;
    Ok(dir)
}

// ---------------------------------------------------------------------------------------------
// 単位 #7（検索・置換）の準備ファイル（specs/007-find-replace/contracts/perf-cli.md §1）

/// `ac036.txt`：`foo` は区別なしで 3 件・区別ありで 1 件、`bar` は無い（AC-036）
pub const AC036: &str = "Foo foo FOO\n";
/// `ac037.txt`・`ro_find.txt`：`foo` が 3 件（AC-037）。`ro_find.txt` の読み取り専用属性は E2E が `ReadOnlyGuard` で付ける
pub const AC037: &str = "foo\nfoo\nfoo\n";
/// `find_ja.txt`：「日本」が 2 件
pub const FIND_JA: &str = "日本語のテキスト\n日本の本\n";
/// `find_tab2.txt`：`foo` が 5 件（タブの切り替え：`ac037.txt` の 3 件と区別する）
pub const FIND_TAB2: &str = "foo\nfoo\nfoo\nfoo\nfoo\n";
/// `find_1mb.txt` の大きさ（バイト）
pub const FIND_1MB_BYTES: u64 = 1_000_000;
/// `find_1mb.txt` の `needle` を含む行：1,000 行ごと（1 始まりの行番号が 1,000 の倍数の行）
pub const FIND_1MB_NEEDLE_EVERY: usize = 1000;
/// `find_1mb.txt` の `needle` の件数（1 行 80 バイト × 12,500 行 → 1,000・2,000・…・12,000 行目の 12 件）
#[cfg(test)]
pub const FIND_1MB_NEEDLES: usize = 12;
/// `find_10mb.txt` の大きさ（バイト）
pub const FIND_10MB_BYTES: u64 = S3_BYTES;
/// `find_lines.txt` の行数
pub const FIND_LINES_COUNT: usize = 1000;
/// `find_lines.txt` で `mark` を含む行（1 始まりの行番号：契約の「10・500・990 行目」と同じ）。他の行には `mark` が無い
pub const FIND_LINES_MARKS: [usize; 3] = [10, 500, 990];

/// `find_1mb.txt`：ちょうど 1,000,000 バイトの ASCII の行（`ascii_lines`）。1 始まりで 1,000 の倍数の行は、行の途中の
/// `x` の 6 文字を `needle` に置き換える（大きさは変わらない）。他の行には `needle` が無い
pub fn find_1mb() -> Vec<u8> {
    let mut v = ascii_lines(FIND_1MB_BYTES);
    let mut start = 0usize;
    let mut line = 0usize;
    while start < v.len() {
        line += 1;
        let end = v[start..]
            .iter()
            .position(|&b| b == b'\n')
            .map_or(v.len(), |i| start + i);
        // `line 000000001 ` の後ろ（15 バイト目）から。行が 25 バイト未満の端数の行には置かない
        if line.is_multiple_of(FIND_1MB_NEEDLE_EVERY) && end - start >= 25 {
            v[start + 15..start + 21].copy_from_slice(b"needle");
        }
        start = end + 1;
    }
    v
}

/// `find_lines.txt`：1,000 行（LF）。`FIND_LINES_MARKS` の行（1 始まり）だけ `line NNNN mark`、他は `line NNNN`
pub fn find_lines() -> String {
    (1..=FIND_LINES_COUNT)
        .map(|n| {
            if FIND_LINES_MARKS.contains(&n) {
                format!("line {n:04} mark\n")
            } else {
                format!("line {n:04}\n")
            }
        })
        .collect()
}

/// 単位 #7 の準備ファイル一式をデータフォルダに作り（小さいものは毎回、大きいものは内容が違うときだけ書く）、
/// そのフォルダを返す。`find_10mb.txt` は `s3_10mb.txt`（単位 #3 の S3）と同じバイト列の別ファイル。
/// `ro_find.txt` は前回の異常終了で読み取り専用が残っていても書けるよう、先に属性を外す
pub fn ensure_find_files() -> Result<PathBuf, String> {
    let dir = absolute(data_dir());
    fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let w = |name: &str, bytes: &[u8]| -> Result<(), String> {
        let p = dir.join(name);
        if p.exists() {
            let _ = set_readonly(&p, false);
        }
        fs::write(&p, bytes).map_err(|e| format!("{}: {e}", p.display()))
    };
    w("ac036.txt", AC036.as_bytes())?;
    w("ac037.txt", AC037.as_bytes())?;
    w("ro_find.txt", AC037.as_bytes())?;
    w("find_ja.txt", FIND_JA.as_bytes())?;
    w("find_lines.txt", find_lines().as_bytes())?;
    w("find_tab2.txt", FIND_TAB2.as_bytes())?;
    ensure_exact(&dir.join("find_1mb.txt"), &find_1mb())?;
    ensure_exact(&dir.join("find_10mb.txt"), &s3_bytes(FIND_10MB_BYTES))?;
    Ok(dir)
}

// ---------------------------------------------------------------------------------------------
// 単位 #8（ワークスペース・ファイルツリー・ファイル名検索）の準備フォルダ
// （specs/008-workspace-file-tree/contracts/perf-cli.md §1）

/// `bidi\` の中のファイル名（U+202E を含む：S-13）
pub const BIDI_NAME: &str = "a\u{202E}b.txt";
/// 隠し属性を付けるファイル（`ws_a` の直下）
pub const WS_A_HIDDEN: &str = ".hidden.txt";
/// `ws_a\many\` のファイル数（`f000.txt`〜`f299.txt`）
pub const WS_A_MANY: usize = 300;

/// `ws_a`：（`/` 区切りの相対パス、内容）。`.git` を含む（ツリーには出ない：FR-010）
pub fn ws_a_files() -> Vec<(String, String)> {
    let mut v: Vec<(String, String)> = [
        (".git/HEAD", "ref: refs/heads/main\n"),
        (".git/objects/x", "x\n"),
        ("target/debug.txt", "debug\n"),
        ("src/main.rs", BUILD_RS),
        ("src/lib.rs", "pub fn lib() {}\n"),
        ("src/model/domain.rs", "pub struct Domain;\n"),
        ("docs/MAIN_notes.txt", "notes\n"),
        ("README.md", "# ws_a\n"),
        ("readme2.txt", "readme2\n"),
        ("Cargo.toml", "[package]\n"),
        ("b2.txt", "b2\n"),
        ("b10.txt", "b10\n"),
        (WS_A_HIDDEN, "hidden\n"),
        ("Zeta/alpha.txt", "alpha\n"),
    ]
    .iter()
    .map(|&(p, c)| (p.to_string(), c.to_string()))
    .collect();
    v.extend((0..WS_A_MANY).map(|i| (format!("many/f{i:03}.txt"), format!("f{i:03}\n"))));
    v.push((format!("bidi/{BIDI_NAME}"), "bidi\n".to_string()));
    v
}

/// `ws_b`
pub fn ws_b_files() -> Vec<(String, String)> {
    owned(&[("other.txt", "other\n"), ("sub/inner.txt", "inner\n")])
}

/// `ws_deny`（実行中だけ `locked` に `DenyGuard(R)` を付ける）
pub fn ws_deny_files() -> Vec<(String, String)> {
    owned(&[
        ("open/x.txt", "x\n"),
        ("locked/secret_main.rs", "fn secret() {}\n"),
    ])
}

/// `ws_noaccess`（実行中だけルートに `DenyGuard(R)` を付ける）
pub fn ws_noaccess_files() -> Vec<(String, String)> {
    owned(&[("a.txt", "a\n")])
}

/// `ws_link`（`loop` は `ws_link` を指すジャンクション。別に作る）
pub fn ws_link_files() -> Vec<(String, String)> {
    owned(&[("a.txt", "a\n"), ("sub/b.txt", "b\n")])
}

fn owned(v: &[(&str, &str)]) -> Vec<(String, String)> {
    v.iter()
        .map(|&(p, c)| (p.to_string(), c.to_string()))
        .collect()
}

/// `ws_100k` の構成：`flat\` は 20,000 ファイル、`d00\`〜`d79\` は各 1,000 ファイル（計 100,000）
pub const WS_100K_FLAT: usize = 20_000;
pub const WS_100K_DIRS: usize = 80;
pub const WS_100K_PER_DIR: usize = 1_000;
pub const WS_100K_TOTAL: usize = WS_100K_FLAT + WS_100K_DIRS * WS_100K_PER_DIR;

/// `ws_100k` の 1 つのフォルダの i 番目のファイル名：偶数は `f{連番 5 桁}.txt`、奇数は `n{8 桁}.rs`（8 桁はフォルダごとに
/// 決まった式で散らす。`48271` は 10^8 と互いに素なので、同じフォルダの中で重ならない）
pub fn ws_100k_name(dir_seed: u64, i: usize) -> String {
    if i.is_multiple_of(2) {
        format!("f{i:05}.txt")
    } else {
        let n = (i as u64 * 48_271 + dir_seed * 7_919 + 12_345) % 100_000_000;
        format!("n{n:08}.rs")
    }
}

/// `ws_100k` のフォルダ名と、そのファイル数の一覧（作る順）
pub fn ws_100k_dirs() -> Vec<(String, usize)> {
    let mut v: Vec<(String, usize)> = (0..WS_100K_DIRS)
        .map(|d| (format!("d{d:02}"), WS_100K_PER_DIR))
        .collect();
    v.push(("flat".to_string(), WS_100K_FLAT));
    v
}

/// `ws_100k` の内容のハッシュ（フォルダ名とファイル名を順に FNV-1a にかけたもの）。再利用の判定に使う
pub fn ws_100k_hash() -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    let mut feed = |b: &[u8]| {
        for &x in b {
            h ^= u64::from(x);
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
        h ^= 0xFF;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    };
    for (seed, (dir, n)) in ws_100k_dirs().iter().enumerate() {
        feed(dir.as_bytes());
        for i in 0..*n {
            feed(ws_100k_name(seed as u64, i).as_bytes());
        }
    }
    h
}

/// S2（M-037 §4.5）の乱数の種
pub const S2_SEED: u32 = 0x5EED_0001;
/// S2 の `.rs` の数・大きなファイル（`src\big.rs`）の行数・ほかのファイルの行数
pub const S2_FILES: usize = 100;
pub const S2_BIG_LINES: usize = 1000;
pub const S2_SMALL_LINES: usize = 90;
/// S2 の生成物のハッシュ（`s2_hash`）。生成の規則を変えたらこの値と `s2_matches_the_recorded_hash` を更新する
pub const S2_HASH: u64 = 0x35f8_76a7_5780_166d;

/// S2：3 階層（`src`・`lib`・`tests` ＋ それぞれの `app`・`core`・`util`）の `.rs` が 99 個（各 90 行）と、`src\big.rs`（1,000 行）。
/// （相対パス、内容）。順番は固定（種 `S2_SEED` の乱数列をこの順に使う）
pub fn s2_files() -> Vec<(String, String)> {
    let mut rng = S2_SEED;
    let mut out = Vec::with_capacity(S2_FILES);
    let mut block = String::with_capacity(8192);
    for top in ["src", "lib", "tests"] {
        for sub in ["app", "core", "util"] {
            for n in 0..11 {
                block.clear();
                syn_block(&mut rng, &mut block);
                let text: String = block
                    .lines()
                    .take(S2_SMALL_LINES)
                    .flat_map(|l| [l, "\n"])
                    .collect();
                out.push((format!("{top}/{sub}/m{n:02}.rs"), text));
            }
        }
    }
    let mut big = String::with_capacity(S2_BIG_LINES * 45);
    for _ in 0..S2_BIG_LINES / 100 {
        syn_block(&mut rng, &mut big);
    }
    out.push(("src/big.rs".to_string(), big));
    out
}

/// `s2_files` のハッシュ（パスと内容を順に FNV-1a にかけたもの）
pub fn s2_hash(files: &[(String, String)]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for (p, c) in files {
        for &b in p
            .as_bytes()
            .iter()
            .chain(&[0])
            .chain(c.as_bytes())
            .chain(&[0])
        {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    h
}

/// `FILE_ATTRIBUTE_HIDDEN`
const ATTR_HIDDEN: u32 = 0x2;

/// `root` の下へ `files` を書く（途中のフォルダも作る）。`hidden` のパスには隠し属性を付けて作る
fn write_files(root: &Path, files: &[(String, String)], hidden: &[&str]) -> Result<(), String> {
    for (rel, text) in files {
        let p = root.join(rel.replace('/', "\\"));
        if let Some(d) = p.parent() {
            fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
        }
        let mut o = OpenOptions::new();
        o.write(true).create(true).truncate(true);
        if hidden.contains(&rel.as_str()) {
            o.attributes(ATTR_HIDDEN);
        }
        let mut f = o.open(&p).map_err(|e| format!("{}: {e}", p.display()))?;
        std::io::Write::write_all(&mut f, text.as_bytes())
            .map_err(|e| format!("{}: {e}", p.display()))?;
    }
    Ok(())
}

/// ジャンクション（`mklink /J`。管理者権限は要らない）
fn make_junction(link: &Path, target: &Path) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    let out = Command::new("cmd")
        .raw_arg(format!(
            "/c mklink /J \"{}\" \"{}\"",
            link.display(),
            target.display()
        ))
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("cmd /c mklink: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!(
            "mklink /J {} failed: {}",
            link.display(),
            String::from_utf8_lossy(&out.stdout).trim()
        ))
    }
}

/// フォルダを消す。ジャンクション `loop` が入っていても、先にジャンクションだけを外す（指す先は消さない）。無ければ何もしない
fn remove_tree(p: &Path) -> Result<(), String> {
    if !p.exists() {
        return Ok(());
    }
    let _ = fs::remove_dir(p.join("loop"));
    fs::remove_dir_all(p).map_err(|e| format!("remove {}: {e}", p.display()))
}

/// 単位 #8 の準備フォルダの場所（`target\ulide-perf\data\<name>`、絶対パス）
pub fn tree_dir(name: &str) -> PathBuf {
    absolute(data_dir()).join(name)
}

/// ファイルの数（フォルダの直下だけ）
fn count_entries(dir: &Path) -> usize {
    fs::read_dir(dir).map_or(0, |rd| rd.filter_map(Result::ok).count())
}

/// `ws_100k` を作る（初回だけ。数十秒）。`data\ws_100k.manifest` のハッシュと中身（`flat` と最後のフォルダのファイル数）が
/// 合えば作り直さない
pub fn ensure_ws_100k() -> Result<PathBuf, String> {
    let root = tree_dir("ws_100k");
    let manifest = absolute(data_dir()).join("ws_100k.manifest");
    let want = format!("{:016x} {WS_100K_TOTAL}", ws_100k_hash());
    let ok = fs::read_to_string(&manifest).is_ok_and(|m| m.trim() == want)
        && count_entries(&root.join("flat")) == WS_100K_FLAT
        && count_entries(&root.join(format!("d{:02}", WS_100K_DIRS - 1))) == WS_100K_PER_DIR;
    if ok {
        return Ok(root);
    }
    eprintln!("fixtures: creating ws_100k ({WS_100K_TOTAL} files; the first time only) ...");
    let _ = fs::remove_file(&manifest);
    remove_tree(&root)?;
    for (seed, (dir, n)) in ws_100k_dirs().iter().enumerate() {
        let d = root.join(dir);
        fs::create_dir_all(&d).map_err(|e| format!("{}: {e}", d.display()))?;
        for i in 0..*n {
            let p = d.join(ws_100k_name(seed as u64, i));
            File::create(&p).map_err(|e| format!("{}: {e}", p.display()))?;
        }
    }
    fs::write(&manifest, &want).map_err(|e| format!("{}: {e}", manifest.display()))?;
    Ok(root)
}

/// S2 を `target\ulide-perf\data\s2\` に作り直す（小さいので毎回）。生成物のハッシュが記録（`S2_HASH`）と違えば Err。
/// 書いたあとの読み戻しでもハッシュを確かめる。フォルダを返す
pub fn ensure_s2() -> Result<PathBuf, String> {
    let files = s2_files();
    let h = s2_hash(&files);
    if h != S2_HASH {
        return Err(format!(
            "the generated S2 changed: hash {h:016x}, recorded {S2_HASH:016x}"
        ));
    }
    let root = tree_dir("s2");
    remove_tree(&root)?;
    write_files(&root, &files, &[])?;
    let back: Vec<(String, String)> = files
        .iter()
        .map(|(p, _)| {
            let t = fs::read_to_string(root.join(p.replace('/', "\\"))).unwrap_or_default();
            (p.clone(), t)
        })
        .collect();
    if s2_hash(&back) != h {
        return Err("the S2 files on disk differ from the generated content".into());
    }
    Ok(root)
}

/// `ws_a`・`ws_b`・`ws_deny`・`ws_noaccess`・`ws_link`・`s2`（小さいので毎回作り直す：E2E が書き換える）と `ws_100k`
/// （初回だけ）を `target\ulide-perf\data\` に用意する。前回の異常終了で残った deny を先に外す
pub fn ensure_tree_files() -> Result<PathBuf, String> {
    let dir = absolute(data_dir());
    fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    reset_path(&dir.join("ws_deny").join("locked"));
    reset_path(&dir.join("ws_noaccess"));
    type Entry<'a> = (&'a str, Vec<(String, String)>, &'a [&'a str]);
    let small: [Entry; 5] = [
        ("ws_a", ws_a_files(), &[WS_A_HIDDEN]),
        ("ws_b", ws_b_files(), &[]),
        ("ws_deny", ws_deny_files(), &[]),
        ("ws_noaccess", ws_noaccess_files(), &[]),
        ("ws_link", ws_link_files(), &[]),
    ];
    for (name, files, hidden) in small {
        let root = dir.join(name);
        remove_tree(&root)?;
        write_files(&root, &files, hidden)?;
    }
    let link = dir.join("ws_link");
    make_junction(&link.join("loop"), &link)?;
    ensure_s2()?;
    ensure_ws_100k()?;
    Ok(dir)
}

/// `savekill` 用：`one_mb.txt` を作り直す（保存前の内容）。`savekill` のデータフォルダのパスと内容を返す
pub fn rebuild_one_mb() -> Result<(PathBuf, Vec<u8>), String> {
    let dir = absolute(data_dir());
    fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let p = dir.join("one_mb.txt");
    let bytes = ascii_lines(ONE_MB_BYTES);
    fs::write(&p, &bytes).map_err(|e| format!("{}: {e}", p.display()))?;
    Ok((p, bytes))
}

/// フォルダ内の `*.tmp-*`・`*.bak-*`（保存の途中で残りうるファイル：IF-009 §5）
pub fn leftovers(dir: &Path) -> Vec<PathBuf> {
    let Ok(rd) = fs::read_dir(dir) else {
        return Vec::new();
    };
    rd.filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(is_leftover_name)
        })
        .collect()
}

pub fn is_leftover_name(name: &str) -> bool {
    name.contains(".tmp-") || name.contains(".bak-")
}

// ---------------------------------------------------------------------------------------------
// 単位 #9（ツリーのファイル操作）の準備フォルダ（specs/009-tree-file-ops/contracts/perf-cli.md §1、R-12、A-029）

/// `ops-<乱数 8 桁>` の接頭辞
pub const OPS_PREFIX: &str = "ops-";
/// `ops\a.rs` の内容
pub const OPS_A_RS: &str = "fn a() {}\n";
/// `ops\many\` のファイル数（`f000.txt`〜`f029.txt`）
pub const OPS_MANY: usize = 30;
/// `ops_big\big20k\`・`del10k\`・`del1k\` のファイル数
pub const OPS_BIG20K: usize = 20_000;
pub const OPS_DEL10K: usize = 10_000;
pub const OPS_DEL1K: usize = 1_000;

/// `ops-<n の下 8 桁>`
pub fn ops_dir_name(n: u64) -> String {
    format!("{OPS_PREFIX}{:08}", n % 100_000_000)
}

/// `ops-` ＋ 数字 8 桁か（前回の異常終了の残りの掃除・ごみ箱の安全の判定に使う）
pub fn is_ops_dir_name(name: &str) -> bool {
    name.strip_prefix(OPS_PREFIX)
        .is_some_and(|d| d.len() == 8 && d.bytes().all(|b| b.is_ascii_digit()))
}

/// `ops`：（`/` 区切りの相対パス、内容）。空のフォルダ `nowrite` は別に作る
pub fn ops_files() -> Vec<(String, String)> {
    let mut v = owned(&[
        ("src/main.rs", BUILD_RS),
        ("src/lib.rs", "pub fn lib() {}\n"),
        ("a.rs", OPS_A_RS),
        ("b.txt", "b\n"),
        ("ro/r.txt", RO_TXT),
        ("ro/x.txt", "x\n"),
        ("locked.txt", LOCKED_TXT),
    ]);
    v.extend((0..OPS_MANY).map(|i| (format!("many/f{i:03}.txt"), format!("f{i:03}\n"))));
    v
}

/// `ops_big` の各フォルダの i 番目のファイル名（`f00000.txt`〜）
pub fn ops_big_name(i: usize) -> String {
    format!("f{i:05}.txt")
}

/// 実行ごとの乱数（QPC と PID から。暗号用ではない）
fn random_u64() -> u64 {
    let mut x =
        (crate::proc::qpc() as u64) ^ (u64::from(std::process::id()) << 32) ^ 0x9E37_79B9_7F4A_7C15;
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    x
}

/// 前回の異常終了で残った `ops-<乱数>` を消す（読み取り専用・deny を先に外す）
fn remove_stale_ops(data: &Path) {
    let Ok(rd) = fs::read_dir(data) else {
        return;
    };
    for e in rd.filter_map(Result::ok) {
        let name = e.file_name();
        if !name.to_str().is_some_and(is_ops_dir_name) {
            continue;
        }
        let root = e.path();
        reset_path(&root.join("nowrite"));
        reset_path(&root.join("ro").join("r.txt"));
        let _ = remove_tree(&root);
    }
}

/// 後始末の確認用。ACL を変更した一時ワークスペースが残っていないか数える。
pub fn leftover_ops_workspaces() -> Result<usize, String> {
    let dir = data_dir();
    let entries = fs::read_dir(&dir).map_err(|e| format!("ops fixture directory: {e}"))?;
    let mut count = 0;
    for entry in entries {
        let entry = entry.map_err(|e| format!("ops fixture directory entry: {e}"))?;
        if entry.file_name().to_str().is_some_and(is_ops_dir_name) {
            count += 1;
        }
    }
    Ok(count)
}

/// `ops-<乱数>`：実行のたびに作り直す試験用のワークスペース。`ro\r.txt` は読み取り専用、`nowrite\` は `DenyGuard(W)`、
/// `locked.txt` は `LockGuard`（共有なし）。`Drop` で必ず戻してフォルダを消す（合否・パニックに関わらず）
pub struct OpsWs {
    /// フォルダ（絶対パス）
    pub root: PathBuf,
    /// フォルダの名前（`ops-12345678`。ツリーのルートの表示名）
    #[allow(dead_code)] // E2E（T051〜T058）が使う
    pub name: String,
    lock: Option<LockGuard>,
    guards: Vec<Box<dyn std::any::Any>>,
}

/// 外部変更の試験用ワークスペースと、そこから独立した10個のフォルダ（単位 #10）。
pub struct WatchFixture {
    base: PathBuf,
    pub workspace: PathBuf,
    pub outside: PathBuf,
}

impl WatchFixture {
    pub fn create() -> Result<Self, String> {
        let data = absolute(data_dir());
        fs::create_dir_all(&data).map_err(|error| error.to_string())?;
        let suffix = random_u64() as u32;
        let base = data.join(format!("watch-{suffix:08x}"));
        fs::create_dir(&base).map_err(|error| error.to_string())?;
        let fixture = Self {
            workspace: base.join(format!("xw-{suffix:08x}")),
            outside: base.join("outside"),
            base,
        };
        let mut ordinary = vec![
            (
                "src/a.rs".into(),
                (1..=20)
                    .map(|n| format!("let start_{n:02} = {n};\n"))
                    .collect(),
            ),
            ("src/b.rs".into(), "fn original_b() {}\n".into()),
            ("src/lib.rs".into(), "pub fn library() {}\n".into()),
            ("docs/README.md".into(), "A document\n".into()),
            ("target/gen.rs".into(), "fn generated() {}\n".into()),
            (".git/index".into(), "fake index\n".into()),
            (
                "big.txt".into(),
                "original long line original long line\n".repeat(54_100),
            ),
        ];
        write_files(&fixture.workspace, &ordinary, &[])?;
        fs::create_dir(fixture.workspace.join("burst")).map_err(|error| error.to_string())?;
        ordinary.clear();
        for n in 1..=10 {
            ordinary.push((format!("o{n}/x.txt"), format!("Outside {n}\n")));
        }
        write_files(&fixture.outside, &ordinary, &[])?;
        Ok(fixture)
    }
}

impl Drop for WatchFixture {
    fn drop(&mut self) {
        if let Err(error) = remove_tree(&self.base) {
            eprintln!("fixtures: could not remove the watch fixture: {error}");
        }
    }
}

impl OpsWs {
    /// `target\ulide-perf\data\ops-<乱数>\` を作る（前回の残りの `ops-*` は消す）
    pub fn create() -> Result<OpsWs, String> {
        let data = absolute(data_dir());
        fs::create_dir_all(&data).map_err(|e| format!("{}: {e}", data.display()))?;
        remove_stale_ops(&data);
        let name = ops_dir_name(random_u64());
        let root = data.join(&name);
        remove_tree(&root)?;
        write_files(&root, &ops_files(), &[])?;
        let nowrite = root.join("nowrite");
        fs::create_dir_all(&nowrite).map_err(|e| format!("{}: {e}", nowrite.display()))?;
        // ガードは作った後に付ける（途中で失敗しても `Drop` が戻す）
        let mut ws = OpsWs {
            root,
            name,
            lock: None,
            guards: Vec::new(),
        };
        ws.guards
            .push(Box::new(ReadOnlyGuard::new(&ws.path("ro/r.txt"))?));
        ws.guards.push(Box::new(DenyGuard::new(&nowrite, "(W)")?));
        ws.lock()?;
        Ok(ws)
    }

    /// `/` 区切りの相対パス → 絶対パス
    pub fn path(&self, rel: &str) -> PathBuf {
        self.root.join(rel.replace('/', "\\"))
    }

    /// `locked.txt` を共有なしで開いたままにする（`create` の後は保持中）
    pub fn lock(&mut self) -> Result<(), String> {
        if self.lock.is_none() {
            self.lock = Some(LockGuard::new(&self.path("locked.txt"))?);
        }
        Ok(())
    }

    #[allow(dead_code)] // E2E（T051〜T058）が使う
    pub fn unlock(&mut self) {
        self.lock = None;
    }

    pub fn is_locked(&self) -> bool {
        self.lock.is_some()
    }
}

impl Drop for OpsWs {
    fn drop(&mut self) {
        self.lock = None;
        self.guards.clear(); // ReadOnlyGuard／DenyGuard の Drop が元に戻す
        // 試験が足した読み取り専用・deny の残りも外してから消す
        reset_path(&self.root.join("nowrite"));
        if let Err(e) = remove_tree(&self.root) {
            eprintln!("fixtures: could not remove the ops folder: {e}");
        }
    }
}

/// `dir` の直下をちょうど `ops_big_name(0..n)` の空ファイルにする（足りなければ作り、余分は消す）。数え直しは 1 回の列挙
pub fn sync_files(dir: &Path, n: usize) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut want: std::collections::HashSet<String> = (0..n).map(ops_big_name).collect();
    let rd = fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    for e in rd.filter_map(Result::ok) {
        let name = e.file_name().to_string_lossy().into_owned();
        let is_file = e.file_type().is_ok_and(|t| t.is_file());
        if is_file && want.remove(&name) {
            continue;
        }
        let p = e.path();
        reset_path(&p);
        let r = if is_file {
            fs::remove_file(&p).map_err(|e| format!("remove {}: {e}", p.display()))
        } else {
            remove_tree(&p)
        };
        r?;
    }
    for name in want {
        let p = dir.join(name);
        File::create(&p).map_err(|e| format!("{}: {e}", p.display()))?;
    }
    Ok(())
}

/// `dir` を消して `ops_big_name(0..n)` の空ファイルで作り直す
pub fn fresh_files(dir: &Path, n: usize) -> Result<(), String> {
    remove_tree(dir)?;
    sync_files(dir, n)
}

/// `ops_big\`（`big20k\` 20,000 件は再利用して数を合わせる、`del10k\`・`del1k\` は作り直す）を用意してフォルダを返す。
/// 単位 #8 の `ws_100k\flat` は再利用しない（作成の試験で中身が変わると `ws_100k` の作り直しの判定に当たるため）
pub fn ensure_ops_big(with_recycle_warmup: bool) -> Result<PathBuf, String> {
    let root = tree_dir("ops_big");
    sync_files(&root.join("big20k"), OPS_BIG20K)?;
    fresh_files(&root.join("del10k"), OPS_DEL10K)?;
    fresh_files(&root.join("del1k"), OPS_DEL1K)?;
    if with_recycle_warmup {
        fresh_files(&root.join("del10k_warm"), OPS_DEL10K)?;
    }
    // 直下の余分（前回の作成の残り）を消す
    if let Ok(rd) = fs::read_dir(&root) {
        for e in rd.filter_map(Result::ok) {
            let n = e.file_name().to_string_lossy().into_owned();
            if !(matches!(n.as_str(), "big20k" | "del10k" | "del1k")
                || with_recycle_warmup && n == "del10k_warm")
            {
                let p = e.path();
                reset_path(&p);
                let _ = if p.is_dir() {
                    remove_tree(&p)
                } else {
                    fs::remove_file(&p).map_err(|e| e.to_string())
                };
            }
        }
    }
    Ok(root)
}

// ----- subst（ごみ箱を使えないドライブ：R-12）

/// `subst` の一覧（`Z:\: => C:\path`）を読む：（ドライブ文字（大文字）、指す先）
pub fn parse_subst_list(out: &str) -> Vec<(char, String)> {
    out.lines()
        .filter_map(|l| {
            let l = l.trim();
            let mut cs = l.chars();
            let d = cs.next()?.to_ascii_uppercase();
            let rest = cs.as_str().strip_prefix(":\\: => ")?;
            d.is_ascii_alphabetic()
                .then(|| (d, rest.trim().to_string()))
        })
        .collect()
}

/// 現在の `subst` の一覧
pub fn subst_list() -> Vec<(char, String)> {
    Command::new("subst")
        .stdin(Stdio::null())
        .output()
        .map(|o| parse_subst_list(&String::from_utf8_lossy(&o.stdout)))
        .unwrap_or_default()
}

fn subst_run(args: &[&str]) -> Result<(), String> {
    let out = Command::new("subst")
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("subst: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!(
            "subst {} failed: {}",
            args.first().copied().unwrap_or(""),
            String::from_utf8_lossy(&out.stdout).trim()
        ))
    }
}

/// 試す順のドライブ文字（Z から H へ。A〜G は避ける）
pub fn subst_candidates() -> impl Iterator<Item = char> {
    ('H'..='Z').rev()
}

/// `subst X: <dir>` で空きドライブに割り当て、`Drop` で `subst X: /d` する（管理者権限は要らない）
pub struct SubstGuard {
    letter: char,
}

impl SubstGuard {
    pub fn new(target: &Path) -> Result<SubstGuard, String> {
        let used: Vec<char> = subst_list().into_iter().map(|(d, _)| d).collect();
        let t = target.to_string_lossy().into_owned();
        let mut last = String::from("no free drive letter");
        for d in subst_candidates() {
            if used.contains(&d) || Path::new(&format!("{d}:\\")).exists() {
                continue;
            }
            match subst_run(&[&format!("{d}:"), &t]) {
                Ok(()) => return Ok(SubstGuard { letter: d }),
                Err(e) => last = e,
            }
        }
        Err(format!("subst: {last}"))
    }

    pub fn letter(&self) -> char {
        self.letter
    }

    /// `X:\`
    pub fn root(&self) -> PathBuf {
        PathBuf::from(format!("{}:\\", self.letter))
    }

    /// まだ `subst` の一覧にあるか
    #[allow(dead_code)] // E2E（T051〜T058）が使う
    pub fn active(&self) -> bool {
        subst_list().iter().any(|(d, _)| *d == self.letter)
    }
}

impl Drop for SubstGuard {
    fn drop(&mut self) {
        if let Err(e) = subst_run(&[&format!("{}:", self.letter), "/d"]) {
            eprintln!(
                "fixtures: could not remove the subst drive {}: {e}",
                self.letter
            );
        }
    }
}

/// `norecycle`：`target\ulide-perf\data\norecycle\`（`build.log`・読み取り専用の `ro\r.txt`・`del1k\` 1,000 件）を作り直し、
/// 空きドライブに `subst` する。`Drop` で読み取り専用を外し `subst /d`（フォルダは次の準備で作り直す）
pub struct NoRecycle {
    /// 本当の場所（絶対パス）
    #[allow(dead_code)] // E2E（T051〜T058）が使う
    pub dir: PathBuf,
    guards: Vec<Box<dyn std::any::Any>>,
    // `guards` の後に落とす（宣言の順）：読み取り専用を外してからドライブを外す
    subst: SubstGuard,
}

/// `norecycle` の目印（隠し属性。ツリーには出ない）。前回の異常終了で残った試験用の `subst` を見分ける
pub const NORECYCLE_MARK: &str = ".ulide-perf-norecycle";

/// 試験用の `subst` ドライブ（ルートに `NORECYCLE_MARK` があるもの）の一覧。実行の後に空であることを記録する（§4）
pub fn test_subst_drives() -> Vec<char> {
    subst_list()
        .into_iter()
        .map(|(d, _)| d)
        .filter(|d| Path::new(&format!("{d}:\\{NORECYCLE_MARK}")).exists())
        .collect()
}

impl NoRecycle {
    pub fn prepare() -> Result<NoRecycle, String> {
        // 前回の異常終了で残った試験用のドライブを外す
        for d in test_subst_drives() {
            let _ = subst_run(&[&format!("{d}:"), "/d"]);
        }
        let dir = tree_dir("norecycle");
        reset_path(&dir.join("ro").join("r.txt"));
        remove_tree(&dir)?;
        write_files(
            &dir,
            &owned(&[
                ("build.log", "build\n"),
                ("ro/r.txt", RO_TXT),
                (NORECYCLE_MARK, ""),
            ]),
            &[NORECYCLE_MARK],
        )?;
        sync_files(&dir.join("del1k"), OPS_DEL1K)?;
        let ro = ReadOnlyGuard::new(&dir.join("ro").join("r.txt"))?;
        let subst = SubstGuard::new(&dir)?;
        Ok(NoRecycle {
            dir,
            guards: vec![Box::new(ro)],
            subst,
        })
    }

    /// ワークスペースとして開くドライブのルート（`X:\`）
    pub fn root(&self) -> PathBuf {
        self.subst.root()
    }

    /// `/` 区切りの相対パス → ドライブ上のパス
    #[allow(dead_code)] // E2E（T051〜T058）が使う
    pub fn path(&self, rel: &str) -> PathBuf {
        self.root().join(rel.replace('/', "\\"))
    }

    pub fn subst(&self) -> &SubstGuard {
        &self.subst
    }
}

impl Drop for NoRecycle {
    fn drop(&mut self) {
        self.guards.clear();
    }
}

// ---------------------------------------------------------------------------------------------
// 単位 #11：退避・復元・エラーログの準備（specs/011-recovery-errlog/contracts/perf-cli.md §1）

/// `rc\secret.txt` に入れる固有の文字列の前置き（`logs\` に漏れていないかの判定に使う：A-009）
pub const RC_SECRET_PREFIX: &str = "ZQX-SECRET-";
/// `rc\big10.txt` の大きさ（10 MB）
pub const RC_BIG_BYTES: u64 = 10 * 1024 * 1024;
/// `rc-<乱数 8 桁>` の前置き（実行の始めに残りを消すときの目印）
const RC_PREFIX: &str = "rc-";

/// `rc\a.rs`：20 行・LF
pub fn rc_a_rs() -> String {
    (1..=20)
        .map(|i| format!("fn rc_line_{i:02}() {{}}\n"))
        .collect()
}

/// `rc\crlf.txt`：BOM 付き・CRLF（3 行）
pub fn rc_crlf_bytes() -> Vec<u8> {
    lines3(true, "\r\n")
}

/// `rc\secret.txt`：固有の文字列を 3 行に含む
pub fn rc_secret_text(secret: &str) -> String {
    format!("first {secret}\nsecond {secret}\nthird {secret}\n")
}

/// `ZQX-SECRET-<乱数 8 桁>`
fn new_secret() -> String {
    static SEQ: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0x5000);
    let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    format!("{RC_SECRET_PREFIX}{:08}", rand8(n))
}

/// `rc-<乱数 8 桁>\`：実行のたびに作り直す復元の試験用のフォルダ（`a.rs`・`crlf.txt`・`ro.txt`＝読み取り専用・
/// `secret.txt`・`big10.txt`・`one.txt`）。`Drop` で属性を戻してフォルダを消す
#[allow(dead_code)] // E2E・測定（011 の後続タスク）が使う
pub struct RcDir {
    pub root: PathBuf,
    /// `secret.txt` に入れた `ZQX-SECRET-<8 桁>`
    pub secret: String,
    ro: Option<ReadOnlyGuard>,
}

#[allow(dead_code)] // 同上
impl RcDir {
    pub fn create() -> Result<RcDir, String> {
        static SEQ: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0x4000);
        let base = absolute(data_dir());
        fs::create_dir_all(&base).map_err(|e| format!("create {}: {e}", base.display()))?;
        let mut root = None;
        for _ in 0..16 {
            let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let path = base.join(format!("{RC_PREFIX}{:08}", rand8(n)));
            match fs::create_dir(&path) {
                Ok(()) => {
                    root = Some(path);
                    break;
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(format!("create {}: {e}", path.display())),
            }
        }
        let root = root.ok_or("could not create a unique rc folder")?;
        let mut rc = RcDir {
            root,
            secret: new_secret(),
            ro: None,
        };
        rc.fill()?; // 失敗しても `rc` の `Drop` が消す
        Ok(rc)
    }

    fn fill(&mut self) -> Result<(), String> {
        let put = |name: &str, bytes: &[u8]| {
            let p = self.root.join(name);
            fs::write(&p, bytes).map_err(|e| format!("write {}: {e}", p.display()))
        };
        put("a.rs", rc_a_rs().as_bytes())?;
        put("crlf.txt", &rc_crlf_bytes())?;
        put("ro.txt", RO_TXT.as_bytes())?;
        put("secret.txt", rc_secret_text(&self.secret).as_bytes())?;
        put("big10.txt", &ascii_lines(RC_BIG_BYTES))?;
        put("one.txt", &ascii_lines(ONE_MB_BYTES))?;
        self.ro = Some(ReadOnlyGuard::new(&self.root.join("ro.txt"))?);
        Ok(())
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.root.join(name)
    }
}

impl Drop for RcDir {
    fn drop(&mut self) {
        self.ro = None; // 読み取り専用を先に外す
        let _ = remove_tree(&self.root);
    }
}

/// 前回の異常終了で残った `data\rc-*` を消す（実行の始めに呼ぶ）
#[allow(dead_code)] // main の始めの後始末が使う
pub fn cleanup_stale_rc() {
    let Ok(rd) = fs::read_dir(absolute(data_dir())) else {
        return;
    };
    for e in rd.flatten() {
        if e.file_name().to_string_lossy().starts_with(RC_PREFIX) && e.path().is_dir() {
            reset_path(&e.path().join("ro.txt"));
            let _ = fs::remove_dir_all(e.path());
        }
    }
}

/// `crashed` が作った異常終了したウィンドウのフォルダ
#[derive(Debug)]
#[allow(dead_code)] // E2E・測定（011 の後続タスク）が使う
pub struct Crashed {
    /// インスタンス ID（フォルダ名）
    pub id: String,
    /// `<area>\UltraLightIDE\recovery\<id>`
    pub dir: PathBuf,
    /// タブの内容（`tab-1.bin`〜。`size` バイトずつ）
    pub tabs: Vec<Vec<u8>>,
}

#[allow(dead_code)] // 同上
impl Crashed {
    /// `tab-<i>.bin`（`i` は 1 始まり）
    pub fn bin(&self, i: usize) -> PathBuf {
        self.dir.join(format!("tab-{i}.bin"))
    }

    pub fn manifest(&self) -> PathBuf {
        self.dir.join("manifest.toml")
    }
}

/// `crashed` のタブ `i`（1 始まり）の内容：ちょうど `size` バイトの ASCII（LF）。先頭を `T<i> ` にして互いに違う内容にする
pub fn crashed_content(i: usize, size: usize) -> Vec<u8> {
    let mut v = ascii_lines(size as u64);
    let tag = format!("T{i:03} ");
    if v.len() >= tag.len() {
        v[..tag.len()].copy_from_slice(tag.as_bytes());
    }
    v
}

/// UNIX エポックからのミリ秒 → `yyyyMMddTHHmmssZ`（インスタンス ID の先頭：00_Data_Common §3.4）
pub fn utc_stamp(ms: u64) -> String {
    let secs = ms / 1000;
    let (days, rem) = ((secs / 86_400) as i64, secs % 86_400);
    // 1970-01-01 からの日数 → 年月日（civil_from_days）
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}{m:02}{d:02}T{:02}{:02}{:02}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

/// 現在の UNIX ミリ秒
fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// データ領域 `area`（子プロセスの `LOCALAPPDATA`）に、異常終了したウィンドウのフォルダを作る：
/// `UltraLightIDE\recovery\<id>\`（ロックなし＝開ける）に `manifest.toml`（core の `write_manifest`）と
/// `tab-1.bin`〜`tab-<n>.bin`（各 `size` バイト）。エントリの `saved_at` は番号の順に 1 秒ずつ新しい
#[allow(dead_code)] // E2E・測定（011 の後続タスク）が使う
pub fn crashed(area: &Path, n: usize, size: usize) -> Result<Crashed, String> {
    use ulide_core::buffer::{Eol, fnv1a};
    use ulide_core::recovery::manifest::{Manifest, SnapshotEntry, write_manifest};
    static SEQ: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0x6000);
    let now = now_ms();
    let id = format!(
        "{}-{}-{:08x}",
        utc_stamp(now.saturating_sub(120_000)),
        std::process::id(),
        rand8(SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
    );
    let dir = area.join("UltraLightIDE").join("recovery").join(&id);
    fs::create_dir_all(&dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    let mut tabs = Vec::with_capacity(n);
    let mut entries = Vec::with_capacity(n);
    for i in 1..=n {
        let bytes = crashed_content(i, size);
        let p = dir.join(format!("tab-{i}.bin"));
        fs::write(&p, &bytes).map_err(|e| format!("write {}: {e}", p.display()))?;
        entries.push(SnapshotEntry {
            tab_id: i as u32,
            byte_len: bytes.len() as u64,
            fnv1a64: fnv1a(&bytes),
            original_path: None,
            display_name: format!("無題-{i}"),
            bom: false,
            lf_count: bytes.iter().filter(|&&b| b == b'\n').count() as u64,
            crlf_count: 0,
            new_eol: Some(Eol::Lf),
            new_file: true,
            read_only: false,
            disk_mtime: None,
            disk_size: None,
            saved_at_ms: now.saturating_sub(60_000) + i as u64 * 1000,
        });
        tabs.push(bytes);
    }
    let m = Manifest {
        instance_id: id.clone(),
        app_version: "0.1.0".into(),
        written_at_ms: now.saturating_sub(60_000) + n as u64 * 1000,
        entries,
    };
    let mp = dir.join("manifest.toml");
    fs::write(&mp, write_manifest(&m)).map_err(|e| format!("write {}: {e}", mp.display()))?;
    Ok(Crashed { id, dir, tabs })
}

/// `dir` に書けなくする（単位 #9 の `DenyGuard(W)`：`icacls /deny`。`Drop` で必ず戻す）
#[allow(dead_code)] // E2E・測定（011 の後続タスク）が使う
pub fn nowrite(dir: &Path) -> Result<DenyGuard, String> {
    DenyGuard::new(dir, "(W)")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_area_is_unique_and_removed_on_drop() {
        let a = DataArea::new().unwrap();
        let b = DataArea::new().unwrap();
        assert_ne!(a.path(), b.path());
        let name = a.path().file_name().unwrap().to_string_lossy().into_owned();
        assert!(name.starts_with("appdata-") && name.len() == "appdata-".len() + 8);
        assert!(name["appdata-".len()..].bytes().all(|c| c.is_ascii_digit()));
        assert_eq!(a.env(), ("LOCALAPPDATA", a.path_str()));
        fs::write(a.path().join("x.txt"), "x").unwrap();
        let (pa, pb) = (a.path().to_path_buf(), b.path().to_path_buf());
        drop(a);
        assert!(!pa.exists());
        assert!(pb.exists());
        drop(b);
        assert!(!pb.exists());
    }

    #[test]
    fn ascii_lines_has_exact_size_and_lf_only() {
        for size in [0u64, 1, 2, 79, 80, 81, 160, 1000, ONE_MB_BYTES] {
            let v = ascii_lines(size);
            assert_eq!(v.len() as u64, size, "size {size}");
            assert!(
                v.iter()
                    .all(|&b| b == b'\n' || b.is_ascii_graphic() || b == b' ')
            );
            if size > 0 {
                assert_eq!(*v.last().unwrap(), b'\n');
            }
            assert!(!v.contains(&b'\r'));
        }
        // 1 行 80 バイト
        let v = ascii_lines(400);
        assert_eq!(v.iter().filter(|&&b| b == b'\n').count(), 5);
    }

    #[test]
    fn s3_matches_phase0_rule() {
        let v = s3_bytes(S3_BYTES);
        assert_eq!(v.len() as u64, S3_BYTES);
        let s = std::str::from_utf8(&v).expect("utf-8");
        assert!(s.ends_with('\n') && !s.contains('\r') && !s.starts_with('\u{FEFF}'));
        let mut lines = s.lines();
        assert_eq!(
            lines.next(),
            Some("0000001 fn line_1(x: u32) -> u32 { x + 1 }")
        );
        assert_eq!(
            lines.next(),
            Some("0000002 let v = f(2); // 日本語のテスト")
        );
        // 偶数行だけ日本語（最後の 'x' の行を除く）
        let body: Vec<&str> = s.lines().collect();
        for (i, l) in body[..body.len() - 1].iter().enumerate().take(1000) {
            assert_eq!(!l.is_ascii(), (i + 1) % 2 == 0, "line {}", i + 1);
        }
        // 1 行は約 50 バイト
        let avg = S3_BYTES as f64 / (body.len() as f64);
        assert!((35.0..60.0).contains(&avg), "avg {avg}");
        // 小さい大きさでもちょうど
        for size in [200u64, 1000, 12345] {
            assert_eq!(s3_bytes(size).len() as u64, size);
        }
    }

    #[test]
    fn small_fixture_contents() {
        assert_eq!(UTF8_JA.as_bytes()[..3], [0xE6, 0x97, 0xA5]); // 日
        assert_eq!(UTF8_JA.len(), 24 + 1 + 12); // 8 文字×3 バイト ＋ LF ＋ "Second line\n"
        assert_eq!(SJIS.len(), 8);
        assert_eq!(&SJIS[..2], &[0x93, 0xFA]);
        assert_eq!(&SJIS[6..], b"\r\n");
        // sjis は UTF-8 として不正（E-101 になる）
        assert!(String::from_utf8(SJIS.to_vec()).is_err());
        let b = lines3(true, "\n");
        assert_eq!(&b[..3], &BOM);
        assert_eq!(b.iter().filter(|&&c| c == b'\n').count(), 3);
        assert_eq!(lines3(false, "\n").len() + 3, b.len());
        let c = lines3(false, "\r\n");
        assert_eq!(c.windows(2).filter(|w| w == b"\r\n").count(), 3);
        assert_eq!(c.iter().filter(|&&x| x == b'\n').count(), 3);
        let m = mixed31();
        assert_eq!(m.iter().filter(|&&x| x == b'\n').count(), 4);
        assert_eq!(m.windows(2).filter(|w| w == b"\r\n").count(), 1);
        let m = mixed11();
        assert_eq!(m.iter().filter(|&&x| x == b'\n').count(), 2);
        assert_eq!(m.windows(2).filter(|w| w == b"\r\n").count(), 1);
        assert_eq!(RUN_BAT, "@echo off\r\necho hi\r\n");
        assert_eq!(BUILD_RS, "fn main() {}\n");
    }

    #[test]
    fn tab_fixture_contents() {
        let (a, b, c) = (tab_text('a'), tab_text('b'), tab_text('c'));
        assert!(a != b && b != c && a != c);
        for t in [&a, &b, &c] {
            assert!(t.is_ascii() && !t.contains('\r'));
            assert_eq!(t.lines().count(), 3);
        }
        let l = lines100();
        assert!(l.starts_with("line 001\nline 002\n") && l.ends_with("line 099\nline 100\n"));
        assert_eq!(l.lines().count(), 100);
        let (x1, x2) = (lines1000(1), lines1000(2));
        assert_eq!(x1.lines().count(), 1000);
        assert!(x1.starts_with("fn f0001() { let x = 1; }\n"));
        assert!(x2.starts_with("fn f0001() { let x = 2; }\n"));
        assert_eq!(x1.len(), x2.len());
        assert_ne!(DUP_A, DUP_B);
    }

    #[test]
    fn leftover_names() {
        assert!(is_leftover_name("one_mb.txt.tmp-1a2b"));
        assert!(is_leftover_name("one_mb.txt.bak-0"));
        assert!(!is_leftover_name("one_mb.txt"));
        assert!(!is_leftover_name("tmp-file"));
    }

    #[test]
    fn readonly_and_lock_guards_restore() {
        let dir = std::env::temp_dir().join(format!("ulide-perf-fx-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let p = dir.join("g.txt");
        fs::write(&p, b"x").unwrap();
        {
            let _g = ReadOnlyGuard::new(&p).unwrap();
            assert!(fs::metadata(&p).unwrap().permissions().readonly());
            assert!(OpenOptions::new().write(true).open(&p).is_err());
        }
        assert!(!fs::metadata(&p).unwrap().permissions().readonly());
        {
            let _l = LockGuard::new(&p).unwrap();
            assert!(fs::read(&p).is_err(), "share 0 blocks other opens");
            assert!(LockGuard::new(&p).is_err());
        }
        assert_eq!(fs::read(&p).unwrap(), b"x");
        let _ = fs::remove_dir_all(&dir);
    }

    /// icacls の deny（読み取り・作成）を付け、Drop で必ず戻ることを確かめる（icacls が使えない環境では何もしない）
    #[test]
    fn deny_guard_blocks_and_restores() {
        let dir = std::env::temp_dir().join(format!("ulide-perf-acl-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let f = dir.join("noread.txt");
        fs::write(&f, b"x").unwrap();
        let sub = dir.join("nocreate");
        fs::create_dir_all(&sub).unwrap();
        fs::write(sub.join("t.txt"), b"t").unwrap();
        match DenyGuard::new(&f, "(R)") {
            Ok(g) => {
                assert!(fs::read(&f).is_err());
                drop(g);
                assert_eq!(fs::read(&f).unwrap(), b"x");
            }
            Err(e) => eprintln!("skipped: {e}"),
        }
        match DenyGuard::new(&sub, "(WD,AD)") {
            Ok(g) => {
                assert!(fs::write(sub.join("new.txt"), b"n").is_err());
                assert_eq!(
                    fs::read(sub.join("t.txt")).unwrap(),
                    b"t",
                    "reads still work"
                );
                drop(g);
                assert!(fs::write(sub.join("new.txt"), b"n").is_ok());
            }
            Err(e) => eprintln!("skipped: {e}"),
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn ac035_layout_matches_the_contract() {
        let lines: Vec<&str> = AC035.split('\n').collect();
        assert_eq!(lines.len(), 9);
        assert_eq!(lines[0], "fn main() {");
        assert_eq!(lines[1], "    let s = \"abc\";");
        assert_eq!(lines[2], "    let c = 'x';");
        assert_eq!(lines[3], "    // comment");
        assert_eq!(lines[4], "    let n = 12345;");
        assert_eq!(lines[5], "}");
        assert_eq!(lines[6], "");
        assert_eq!(lines[7], "/* a");
        assert_eq!(lines[8], "b */");
        assert!(AC035.is_ascii() && !AC035.contains('\r'));
    }

    #[test]
    fn edit_base_has_40_lines_of_the_expected_shape() {
        let b = edit_base();
        let lines: Vec<&str> = b.split('\n').collect();
        assert_eq!(lines.len(), EDIT_BASE_LINES);
        assert_eq!(lines[0], "let v01 = 01; // c01");
        assert_eq!(lines[9], "let v10 = 10; // c10");
        assert_eq!(lines[39], "let v40 = 40; // c40");
        assert!(lines.iter().all(|l| l.len() == 20));
        assert_eq!(b, edit_base());
    }

    #[test]
    fn long_line_first_line_is_20001_bytes() {
        let s = long_line();
        let mut it = s.split('\n');
        let first = it.next().unwrap();
        assert_eq!(first.len(), 9 + 19_990 + 2);
        assert!(first.starts_with("let a = \"x") && first.ends_with("x\";"));
        assert_eq!(it.next(), Some("fn x() {}"));
    }

    #[test]
    fn s2_is_1000_deterministic_lines_of_about_40_bytes() {
        let s = s2_1000();
        assert_eq!(s.lines().count(), 1000);
        assert_eq!(s, s2_1000());
        assert!(s.is_ascii() && !s.contains('\r') && s.ends_with('\n'));
        let avg = s.len() as f64 / 1000.0;
        assert!((32.0..=48.0).contains(&avg), "avg {avg}");
        // 関数・文字列・コメント・数値・文字・ブロックコメント・複数行の文字列が周期的に出る
        assert_eq!(s.matches("fn func_").count(), 80); // 1 ブロックに 8 本（21・61 行目は別の行）
        assert_eq!(s.matches("/*").count(), 10);
        assert_eq!(s.matches("*/").count(), 10);
        assert_eq!(s.matches('"').count() % 2, 0);
        assert!(s.contains("// note ") && s.contains("let ch = 'x';") && s.contains(" + "));
        // 21〜23 行目（1 ブロック目）がブロックコメント
        let l: Vec<&str> = s.lines().collect();
        assert!(l[20].starts_with("/* ") && l[22] == " */");
        assert!(l[60].contains("= \"first line") && l[62].ends_with("\"; // end"));
    }

    #[test]
    fn syn_bytes_has_exact_size_and_neutral_tail() {
        for size in [1000u64, 5000, 12_345, 100_000, 100_001, 100_002, 100_003] {
            let v = syn_bytes(size);
            assert_eq!(v.len() as u64, size, "size {size}");
            let s = std::str::from_utf8(&v).unwrap();
            assert!(s.ends_with('\n') && !s.contains('\r'));
            // 最後の行はコメント（E113 が `//` の色を見る）で、ブロックは閉じている
            let last = s.lines().last().unwrap();
            assert!(last.starts_with("// "), "last line {last:?}");
            assert_eq!(s.matches("/*").count(), s.matches("*/").count());
            assert_eq!(s.matches('"').count() % 2, 0);
        }
        assert_eq!(syn_bytes(100_000), syn_bytes(100_000));
    }

    #[test]
    fn find_small_fixture_contents() {
        // AC-036：区別なし 3 件・区別あり 1 件、`bar` は無い
        assert_eq!(AC036.to_lowercase().matches("foo").count(), 3);
        assert_eq!(AC036.matches("foo").count(), 1);
        assert!(!AC036.contains("bar"));
        // AC-037・ro_find：`foo` が 3 件（3 行）
        assert_eq!(AC037.matches("foo").count(), 3);
        assert_eq!(AC037.lines().count(), 3);
        // 「日本」は 2 件（「日本語」の先頭と「日本の本」の先頭）
        assert_eq!(FIND_JA.matches("日本").count(), 2);
        assert_eq!(FIND_TAB2.matches("foo").count(), 5);
        assert_ne!(FIND_TAB2, AC037);
        for t in [AC036, AC037, FIND_TAB2] {
            assert!(t.is_ascii() && !t.contains('\r') && t.ends_with('\n'));
        }
    }

    #[test]
    fn find_1mb_is_exact_with_needle_every_1000_lines() {
        let v = find_1mb();
        assert_eq!(v.len() as u64, FIND_1MB_BYTES);
        let s = std::str::from_utf8(&v).unwrap();
        assert!(s.is_ascii() && !s.contains('\r') && s.ends_with('\n'));
        assert_eq!(s.matches("needle").count(), FIND_1MB_NEEDLES);
        let lines: Vec<&str> = s.lines().collect();
        assert_eq!(lines.len(), 12_500);
        for (i, l) in lines.iter().enumerate() {
            let n = i + 1;
            assert_eq!(l.len(), 79, "line {n}");
            assert_eq!(
                l.contains("needle"),
                n % FIND_1MB_NEEDLE_EVERY == 0,
                "line {n}"
            );
        }
        assert_eq!(find_1mb(), v);
    }

    #[test]
    fn find_10mb_is_exact_and_has_many_e() {
        let v = s3_bytes(FIND_10MB_BYTES);
        assert_eq!(v.len() as u64, FIND_10MB_BYTES);
        // 打ち切り（100,000 件）の確認に足りる数
        let e = v.iter().filter(|&&b| b == b'e').count();
        assert!(e >= 100_000, "e count {e}");
    }

    #[test]
    fn find_lines_marks_only_the_contract_lines() {
        let s = find_lines();
        let lines: Vec<&str> = s.lines().collect();
        assert_eq!(lines.len(), FIND_LINES_COUNT);
        assert_eq!(s.matches("mark").count(), 3);
        for (i, l) in lines.iter().enumerate() {
            assert_eq!(
                l.contains("mark"),
                FIND_LINES_MARKS.contains(&(i + 1)),
                "line {}",
                i + 1
            );
        }
        assert_eq!(lines[9], "line 0010 mark");
        assert_eq!(lines[499], "line 0500 mark");
        assert_eq!(lines[989], "line 0990 mark");
        assert_eq!(lines[0], "line 0001");
        assert!(s.is_ascii() && s.ends_with('\n'));
    }

    // ----- 単位 #8

    #[test]
    fn ws_a_has_the_contract_entries() {
        let f = ws_a_files();
        let has = |p: &str| f.iter().any(|(q, _)| q == p);
        for p in [
            ".git/HEAD",
            ".git/objects/x",
            "target/debug.txt",
            "src/main.rs",
            "src/lib.rs",
            "src/model/domain.rs",
            "docs/MAIN_notes.txt",
            "README.md",
            "readme2.txt",
            "Cargo.toml",
            "b2.txt",
            "b10.txt",
            ".hidden.txt",
            "Zeta/alpha.txt",
            "many/f000.txt",
            "many/f299.txt",
        ] {
            assert!(has(p), "{p}");
        }
        assert!(has(&format!("bidi/{BIDI_NAME}")));
        assert!(BIDI_NAME.contains('\u{202E}'));
        assert_eq!(
            f.iter().filter(|(p, _)| p.starts_with("many/")).count(),
            300
        );
        assert!(!has("many/f300.txt"));
        // `src/main.rs` は `fn main() {}\n`（E138 が FNV-1a を確かめる）
        let main = f.iter().find(|(p, _)| p == "src/main.rs").unwrap();
        assert_eq!(main.1, "fn main() {}\n");
        // 相対パスは重ならない
        let mut names: Vec<&str> = f.iter().map(|(p, _)| p.as_str()).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), f.len());
        assert_eq!(ws_b_files().len(), 2);
        assert!(
            ws_deny_files()
                .iter()
                .any(|(p, _)| p == "locked/secret_main.rs")
        );
        assert!(ws_deny_files().iter().any(|(p, _)| p == "open/x.txt"));
        assert!(ws_link_files().iter().any(|(p, _)| p == "sub/b.txt"));
    }

    #[test]
    fn write_files_makes_the_tree_with_a_hidden_attribute() {
        use std::os::windows::fs::MetadataExt;
        let dir = std::env::temp_dir().join(format!("ulide-perf-ws-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        write_files(&dir, &ws_a_files(), &[WS_A_HIDDEN]).unwrap();
        assert_eq!(
            fs::read_to_string(dir.join("src").join("main.rs")).unwrap(),
            BUILD_RS
        );
        assert_eq!(fs::read_dir(dir.join("many")).unwrap().count(), 300);
        assert!(dir.join("bidi").join(BIDI_NAME).is_file());
        assert!(dir.join(".git").join("objects").join("x").is_file());
        let hidden = fs::metadata(dir.join(WS_A_HIDDEN))
            .unwrap()
            .file_attributes();
        assert_ne!(hidden & ATTR_HIDDEN, 0);
        let plain = fs::metadata(dir.join("b2.txt")).unwrap().file_attributes();
        assert_eq!(plain & ATTR_HIDDEN, 0);
        // 作り直し（`remove_tree`）で空に戻る
        remove_tree(&dir).unwrap();
        assert!(!dir.exists());
    }

    #[test]
    fn ws_100k_has_100000_distinct_names_in_81_folders() {
        let dirs = ws_100k_dirs();
        assert_eq!(dirs.len(), 81);
        assert_eq!(dirs[0], ("d00".to_string(), 1000));
        assert_eq!(dirs[79], ("d79".to_string(), 1000));
        assert_eq!(dirs[80], ("flat".to_string(), 20_000));
        assert_eq!(dirs.iter().map(|d| d.1).sum::<usize>(), WS_100K_TOTAL);
        assert_eq!(WS_100K_TOTAL, 100_000);
        let (mut f_names, mut n_names) = (0usize, 0usize);
        for (seed, (_, n)) in dirs.iter().enumerate() {
            let mut set = std::collections::HashSet::new();
            for i in 0..*n {
                let name = ws_100k_name(seed as u64, i);
                assert!(set.insert(name.clone()), "duplicate {name} in dir {seed}");
                if name.starts_with('f') {
                    assert!(name.ends_with(".txt"));
                    f_names += 1;
                } else {
                    assert!(name.starts_with('n') && name.ends_with(".rs") && name.len() == 12);
                    n_names += 1;
                }
            }
        }
        assert_eq!(f_names, n_names);
        assert_eq!(ws_100k_name(0, 0), "f00000.txt");
        assert_eq!(ws_100k_hash(), ws_100k_hash());
        // `n1` で当たる名前が十分ある（E156）
        let n1 = (0..20_000)
            .filter(|&i| ws_100k_name(80, i).starts_with("n1"))
            .count();
        assert!(n1 > 500, "n1 {n1}");
    }

    #[test]
    fn s2_has_100_rs_files_in_3_levels_and_about_10000_lines() {
        let f = s2_files();
        assert_eq!(f.len(), S2_FILES);
        assert_eq!(f, s2_files());
        assert!(f.iter().all(|(p, _)| p.ends_with(".rs")));
        // 3 階層：`<top>/<sub>/<file>`（`src/big.rs` だけ 2 階層）
        let depth = |p: &str| p.split('/').count();
        assert_eq!(f.iter().filter(|(p, _)| depth(p) == 3).count(), 99);
        assert_eq!(f.iter().filter(|(p, _)| depth(p) == 2).count(), 1);
        let big = f.iter().find(|(p, _)| p == "src/big.rs").unwrap();
        assert_eq!(big.1.lines().count(), S2_BIG_LINES);
        let total: usize = f.iter().map(|(_, c)| c.lines().count()).sum();
        assert_eq!(total, 99 * S2_SMALL_LINES + S2_BIG_LINES);
        assert!((9_000..=11_000).contains(&total), "lines {total}");
        // どのフォルダも 50 項目以下（TP1：小さなフォルダ）
        let mut kids: std::collections::HashMap<String, std::collections::HashSet<String>> =
            Default::default();
        for (p, _) in &f {
            let parts: Vec<&str> = p.split('/').collect();
            for i in 0..parts.len() {
                kids.entry(parts[..i].join("/"))
                    .or_default()
                    .insert(parts[i].to_string());
            }
        }
        assert!(kids.values().all(|k| k.len() <= 50));
        assert_eq!(kids[""].len(), 3);
        assert!(f.iter().all(|(_, c)| c.is_ascii() && c.ends_with('\n')));
        // 小さなファイルの複数行のコメント・文字列は 90 行の中で閉じている
        for (p, c) in f.iter().filter(|(p, _)| p != "src/big.rs") {
            assert_eq!(c.matches("/*").count(), c.matches("*/").count(), "{p}");
            assert_eq!(c.matches('"').count() % 2, 0, "{p}");
        }
    }

    #[test]
    fn s2_matches_the_recorded_hash() {
        let h = s2_hash(&s2_files());
        assert_eq!(h, S2_HASH, "S2 changed: hash is now {h:#018x}");
        // ハッシュは内容と順番に敏感
        let mut f = s2_files();
        f[0].1.push('x');
        assert_ne!(s2_hash(&f), h);
        let mut g = s2_files();
        g.swap(0, 1);
        assert_ne!(s2_hash(&g), h);
    }

    #[test]
    fn s3_is_exactly_10_mb_with_about_200k_lines() {
        let v = syn_bytes(S3_BYTES);
        assert_eq!(v.len() as u64, S3_BYTES);
        let s = std::str::from_utf8(&v).unwrap();
        let lines = s.lines().count();
        assert!((150_000..=350_000).contains(&lines), "lines {lines}");
        // 100 行ごとに複数行のブロックコメントと複数行の文字列がある
        let blocks = s.matches("/* block comment").count();
        assert!(blocks >= lines / 110, "blocks {blocks}");
        assert_eq!(s.matches("/*").count(), s.matches("*/").count());
        // 先頭は s2_1000.rs と同じ規則・同じ種（最初の 1,000 行は一致する）
        let head: String = s.lines().take(1000).map(|l| format!("{l}\n")).collect();
        assert_eq!(head, s2_1000());
    }

    // ----- 単位 #9

    #[test]
    fn ops_dir_names_are_ops_and_8_digits() {
        assert_eq!(ops_dir_name(0), "ops-00000000");
        assert_eq!(ops_dir_name(12_345_678), "ops-12345678");
        // 下 8 桁だけ
        assert_eq!(ops_dir_name(1_234_567_890), "ops-34567890");
        for n in [0u64, 7, 99_999_999, u64::MAX] {
            assert!(is_ops_dir_name(&ops_dir_name(n)));
        }
        for bad in [
            "ops-1234567",
            "ops-123456789",
            "ops-1234567x",
            "ops_12345678",
            "Ops-12345678",
            "ops-",
            "ops_big",
            "norecycle",
            "",
        ] {
            assert!(!is_ops_dir_name(bad), "{bad}");
        }
        // 実行ごとに変わる（同じ QPC にならない程度に）
        let a = random_u64();
        std::thread::sleep(std::time::Duration::from_millis(2));
        assert_ne!(a, random_u64());
    }

    #[test]
    fn ops_has_the_contract_layout() {
        let f = ops_files();
        let paths: Vec<&str> = f.iter().map(|(p, _)| p.as_str()).collect();
        for p in [
            "src/main.rs",
            "src/lib.rs",
            "a.rs",
            "b.txt",
            "ro/r.txt",
            "ro/x.txt",
            "locked.txt",
            "many/f000.txt",
            "many/f029.txt",
        ] {
            assert!(paths.contains(&p), "{p}");
        }
        assert!(!paths.contains(&"many/f030.txt"));
        assert_eq!(
            paths.iter().filter(|p| p.starts_with("many/")).count(),
            OPS_MANY
        );
        let a = f.iter().find(|(p, _)| p == "a.rs").unwrap();
        assert_eq!(a.1, "fn a() {}\n");
        // パスの重複なし
        let set: std::collections::HashSet<&&str> = paths.iter().collect();
        assert_eq!(set.len(), paths.len());
        assert_eq!(ops_big_name(0), "f00000.txt");
        assert_eq!(ops_big_name(19_999), "f19999.txt");
        assert_eq!((OPS_BIG20K, OPS_DEL10K, OPS_DEL1K), (20_000, 10_000, 1_000));
    }

    #[test]
    fn sync_files_makes_exactly_n_files() {
        let dir = std::env::temp_dir().join(format!("ulide-perf-sync-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        sync_files(&dir, 5).unwrap();
        let names = |d: &Path| {
            let mut v: Vec<String> = fs::read_dir(d)
                .unwrap()
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            v.sort();
            v
        };
        assert_eq!(names(&dir), (0..5).map(ops_big_name).collect::<Vec<_>>());
        // 余分なファイル・フォルダは消え、欠けたものは作られる
        fs::write(dir.join("extra.txt"), "x").unwrap();
        fs::create_dir_all(dir.join("sub").join("deep")).unwrap();
        fs::remove_file(dir.join(ops_big_name(2))).unwrap();
        sync_files(&dir, 5).unwrap();
        assert_eq!(names(&dir), (0..5).map(ops_big_name).collect::<Vec<_>>());
        // 作り直し・数を減らす
        fresh_files(&dir, 3).unwrap();
        assert_eq!(names(&dir), (0..3).map(ops_big_name).collect::<Vec<_>>());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn subst_list_is_parsed() {
        let out = "Z:\\: => C:\\work\\target\\ulide-perf\\data\\norecycle\r\nq:\\: => D:\\x y\r\n\r\nnoise\r\n";
        assert_eq!(
            parse_subst_list(out),
            [
                (
                    'Z',
                    "C:\\work\\target\\ulide-perf\\data\\norecycle".to_string()
                ),
                ('Q', "D:\\x y".to_string())
            ]
        );
        assert!(parse_subst_list("").is_empty());
        assert!(parse_subst_list("1:\\: => C:\\x").is_empty());
        let c: Vec<char> = subst_candidates().collect();
        assert_eq!(c.first(), Some(&'Z'));
        assert_eq!(c.last(), Some(&'H'));
        assert!(!c.contains(&'C') && !c.contains(&'A'));
    }

    #[test]
    fn utc_stamp_matches_known_instants() {
        assert_eq!(utc_stamp(0), "19700101T000000Z");
        assert_eq!(utc_stamp(1_700_000_000_000), "20231114T221320Z");
        assert_eq!(utc_stamp(951_782_400_000), "20000229T000000Z"); // うるう日
        assert_eq!(utc_stamp(4_102_444_799_000), "20991231T235959Z");
    }

    #[test]
    fn rc_contents_follow_the_contract() {
        let a = rc_a_rs();
        assert_eq!(a.lines().count(), 20);
        assert!(!a.contains('\r') && a.ends_with('\n'));
        let c = rc_crlf_bytes();
        assert_eq!(&c[..3], &BOM);
        assert!(c[3..].windows(2).filter(|w| w == b"\r\n").count() == 3);
        assert!(
            !c[3..]
                .iter()
                .enumerate()
                .any(|(i, &b)| b == b'\n' && c[3 + i - 1] != b'\r')
        );
        let s = rc_secret_text("ZQX-SECRET-12345678");
        assert_eq!(s.lines().count(), 3);
        assert!(s.lines().all(|l| l.contains("ZQX-SECRET-12345678")));
    }

    #[test]
    fn rc_dir_is_created_fresh_and_removed() {
        let a = RcDir::create().unwrap();
        let b = RcDir::create().unwrap();
        assert_ne!(a.root, b.root);
        let name = a.root.file_name().unwrap().to_string_lossy().into_owned();
        assert!(name.starts_with("rc-") && name.len() == 3 + 8);
        assert!(name[3..].bytes().all(|c| c.is_ascii_digit()));
        assert_ne!(a.secret, b.secret);
        let sec = a.secret.strip_prefix(RC_SECRET_PREFIX).unwrap();
        assert!(sec.len() == 8 && sec.bytes().all(|c| c.is_ascii_digit()));
        assert_eq!(fs::read(a.path("a.rs")).unwrap(), rc_a_rs().as_bytes());
        assert_eq!(fs::read(a.path("crlf.txt")).unwrap(), rc_crlf_bytes());
        let text = fs::read_to_string(a.path("secret.txt")).unwrap();
        assert_eq!(text.matches(&a.secret).count(), 3);
        assert_eq!(
            fs::metadata(a.path("big10.txt")).unwrap().len(),
            RC_BIG_BYTES
        );
        assert_eq!(fs::metadata(a.path("one.txt")).unwrap().len(), ONE_MB_BYTES);
        let big = fs::read(a.path("big10.txt")).unwrap();
        assert!(!big.contains(&b'\r') && std::str::from_utf8(&big).is_ok());
        assert!(
            fs::metadata(a.path("ro.txt"))
                .unwrap()
                .permissions()
                .readonly()
        );
        assert!(fs::write(a.path("ro.txt"), b"x").is_err());
        assert!(
            !fs::metadata(a.path("a.rs"))
                .unwrap()
                .permissions()
                .readonly()
        );
        let (ra, rb) = (a.root.clone(), b.root.clone());
        drop(a);
        assert!(!ra.exists());
        assert!(rb.exists());
        drop(b);
        assert!(!rb.exists());
    }

    #[test]
    fn crashed_makes_a_parseable_manifest_without_a_lock() {
        use ulide_core::buffer::fnv1a;
        use ulide_core::recovery::manifest::parse_manifest;
        let area = DataArea::new().unwrap();
        let c = crashed(area.path(), 3, 1024).unwrap();
        assert_eq!(
            c.dir,
            area.path()
                .join("UltraLightIDE")
                .join("recovery")
                .join(&c.id)
        );
        // インスタンス ID の形：yyyyMMddTHHmmssZ-<PID>-<8 桁 16 進>
        let parts: Vec<&str> = c.id.split('-').collect();
        assert_eq!(parts.len(), 3);
        assert!(parts[0].len() == 16 && parts[0].ends_with('Z') && parts[0].as_bytes()[8] == b'T');
        assert_eq!(parts[1], std::process::id().to_string());
        assert!(parts[2].len() == 8 && parts[2].bytes().all(|b| b.is_ascii_hexdigit()));
        // ロックなし・tab-<i>.bin が 3 つ・manifest.toml
        assert!(!c.dir.join("lock").exists());
        let mut names: Vec<String> = fs::read_dir(&c.dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(
            names,
            ["manifest.toml", "tab-1.bin", "tab-2.bin", "tab-3.bin"]
        );
        let (m, invalid) = parse_manifest(&fs::read(c.manifest()).unwrap(), &c.id).unwrap();
        assert_eq!(invalid, 0);
        assert_eq!(m.instance_id, c.id);
        assert_eq!(m.entries.len(), 3);
        for (k, e) in m.entries.iter().enumerate() {
            let i = k + 1;
            let bin = fs::read(c.bin(i)).unwrap();
            assert_eq!(bin.len(), 1024);
            assert_eq!(bin, c.tabs[k]);
            assert_eq!((e.tab_id as usize, e.byte_len), (i, 1024));
            assert_eq!(e.fnv1a64, fnv1a(&bin));
            assert!(e.new_file && e.original_path.is_none() && !e.bom);
            if k > 0 {
                assert!(e.saved_at_ms > m.entries[k - 1].saved_at_ms); // 古い順
            }
        }
        assert_ne!(c.tabs[0], c.tabs[1]);
        // 2 つ目の異常終了のフォルダは別の ID
        let d = crashed(area.path(), 1, 10).unwrap();
        assert_ne!(c.id, d.id);
        assert_eq!(fs::metadata(d.bin(1)).unwrap().len(), 10);
    }

    #[test]
    fn nowrite_denies_writes_and_restores_on_drop() {
        let area = DataArea::new().unwrap();
        let dir = area.path().join("nw");
        fs::create_dir(&dir).unwrap();
        {
            let _g = match nowrite(&dir) {
                Ok(g) => g,
                Err(e) => {
                    eprintln!("skipped: icacls unavailable: {e}");
                    return;
                }
            };
            assert!(fs::write(dir.join("x.txt"), b"x").is_err());
        }
        fs::write(dir.join("x.txt"), b"x").unwrap();
    }
}
