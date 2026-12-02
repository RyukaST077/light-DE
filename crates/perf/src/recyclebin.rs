//! ごみ箱の試験用の項目の確認・「元に戻す」・完全な削除（specs/009-tree-file-ops/research.md R-12、contracts/perf-cli.md §1・§4）。
//!
//! T002 の試作（prototype/tree-ops/RESULTS.md (4)）で確かめた方式：ごみ箱の実体のフォルダ
//! `<ドライブ>:\$Recycle.Bin\<SID>\` の `$I*`（元の完全なパスを持つ情報ファイル）を読み、同じ接尾辞の `$R*` が本体。
//! - 列挙：`$I` の版 2（0：版 i64、8：大きさ、16：削除の時刻 FILETIME、24：文字数 u32、28：UTF-16 の元のパス）と
//!   版 1（24 から MAX_PATH 文字の UTF-16）を読む。シェルの一覧と 42/42 一致（試作）。
//! - 「元に戻す」：`$R` を元のパスへ移し（`MoveFileExW` 相当。上書きしない）、`$I` を消す（シェルの一覧からも消える）。
//!   シェルの `undelete` の動詞は画面を出す恐れがあるので使わない。
//! - 完全な削除：`$R`（フォルダなら中身ごと）と `$I` を消す。
//!
//! COM・シェルの API は使わない（`windows` の feature を足さない）。`<SID>` は読めるフォルダ（自分のもの）を全部見る。
//!
//! 安全：元のパスが根（`root`）の配下でない項目には決して触らない（`is_under`）。根は試験用のデータフォルダの中か、
//! この実行が作った `subst` のドライブだけ（`allowed_root`）。パス・名前は出力しない（件数だけ。原則 V）。
//! 利用者のごみ箱に対して実行するので、単体テストは純粋な判定と情報ファイルの読み取りだけ。

use std::fs;
use std::path::{Path, PathBuf};

use crate::fixtures::{self, SubstGuard};

// ---------------------------------------------------------------------------------------------
// 判定（純粋関数）

/// 比べるための形：`/` を `\` に、小文字に、`\\?\` と末尾の `\` を除く（`C:\` は `c:`）
pub fn norm(p: &str) -> String {
    let s = p.replace('/', "\\").to_lowercase();
    let s = s.strip_prefix("\\\\?\\").unwrap_or(&s).to_string();
    s.trim_end_matches('\\').to_string()
}

/// パス `p` が `root` そのものか、その配下か（どちらも `norm` で比べる。`root` が空なら false）
pub fn is_under(p: &str, root: &str) -> bool {
    let (d, r) = (norm(p), norm(root));
    !r.is_empty()
        && (d == r
            || d.strip_prefix(&r)
                .is_some_and(|rest| rest.starts_with('\\')))
}

/// `RecycleGuard` の根にしてよいか：試験用のデータフォルダ（`data`）そのものか、その配下の絶対パス
pub fn allowed_root(root: &str, data: &str) -> bool {
    Path::new(root).is_absolute() && is_under(root, data)
}

/// `$I` の情報ファイルを読む：（元の完全なパス、削除の時刻 FILETIME）。版 1・2 以外・壊れたものは None
pub fn parse_info(b: &[u8]) -> Option<(String, i64)> {
    let i64_at = |o: usize| Some(i64::from_le_bytes(b.get(o..o + 8)?.try_into().ok()?));
    let utf16 = |bytes: &[u8]| -> String {
        let w: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .take_while(|&c| c != 0)
            .collect();
        String::from_utf16_lossy(&w)
    };
    let time = i64_at(16)?;
    let path = match i64_at(0)? {
        1 => utf16(b.get(24..24 + 520)?),
        2 => {
            let n = u32::from_le_bytes(b.get(24..28)?.try_into().ok()?) as usize;
            utf16(b.get(28..28 + n.checked_mul(2)?)?)
        }
        _ => return None,
    };
    (!path.is_empty()).then_some((path, time))
}

/// `$I` の名前 → 本体（`$R`）の名前。`$I` で始まらなければ None
pub fn data_name(info_name: &str) -> Option<String> {
    info_name.strip_prefix("$I").map(|rest| format!("$R{rest}"))
}

/// ドライブ（`C:`）。パスの先頭がドライブ文字でなければ None
pub fn drive_of(p: &str) -> Option<String> {
    let n = norm(p);
    let mut cs = n.chars();
    let d = cs.next()?;
    (d.is_ascii_alphabetic() && cs.next() == Some(':'))
        .then(|| format!("{}:", d.to_ascii_uppercase()))
}

// ---------------------------------------------------------------------------------------------
// ごみ箱の実体

/// ごみ箱の 1 項目
struct Entry {
    /// `$I`（情報）
    info: PathBuf,
    /// `$R`（本体）
    data: PathBuf,
    original: String,
    deleted: i64,
}

/// ドライブ `drive`（`C:`）のごみ箱の、読める `<SID>` のフォルダ
fn bin_dirs(drive: &str) -> Vec<PathBuf> {
    let base = PathBuf::from(format!("{drive}\\$Recycle.Bin"));
    let Ok(rd) = fs::read_dir(&base) else {
        return Vec::new();
    };
    rd.filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().starts_with("S-"))
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.path())
        .filter(|p| fs::read_dir(p).is_ok())
        .collect()
}

/// `drives` のごみ箱の項目のうち、元のパスが `root` の配下のもの
fn entries(drives: &[String], root: &str) -> Vec<Entry> {
    let mut out = Vec::new();
    for d in drives {
        for dir in bin_dirs(d) {
            let Ok(rd) = fs::read_dir(&dir) else { continue };
            for e in rd.filter_map(Result::ok) {
                let name = e.file_name().to_string_lossy().into_owned();
                let Some(data) = data_name(&name) else {
                    continue;
                };
                let Some((original, deleted)) =
                    fs::read(e.path()).ok().and_then(|b| parse_info(&b))
                else {
                    continue;
                };
                if is_under(&original, root) {
                    out.push(Entry {
                        info: e.path(),
                        data: dir.join(data),
                        original,
                        deleted,
                    });
                }
            }
        }
    }
    out
}

/// 読み取り専用を外す（フォルダなら中身も）。消せなかったときのやり直し用
fn clear_readonly(p: &Path) {
    if let Ok(m) = fs::symlink_metadata(p) {
        let mut perm = m.permissions();
        if perm.readonly() {
            #[allow(clippy::permissions_set_readonly_false)]
            perm.set_readonly(false);
            let _ = fs::set_permissions(p, perm);
        }
        if m.is_dir()
            && let Ok(rd) = fs::read_dir(p)
        {
            for e in rd.filter_map(Result::ok) {
                clear_readonly(&e.path());
            }
        }
    }
}

fn remove_any(p: &Path) -> std::io::Result<()> {
    match fs::symlink_metadata(p) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
        Ok(m) if m.is_dir() => fs::remove_dir_all(p),
        Ok(_) => fs::remove_file(p),
    }
}

/// 項目を完全に消す（`$R` → `$I` の順）
fn purge_entry(e: &Entry) -> std::io::Result<()> {
    if remove_any(&e.data).is_err() {
        clear_readonly(&e.data);
        remove_any(&e.data)?;
    }
    remove_any(&e.info)
}

fn data_root() -> PathBuf {
    std::path::absolute(fixtures::data_dir()).unwrap_or_else(|_| fixtures::data_dir())
}

// ---------------------------------------------------------------------------------------------
// ガード

/// 元のパスが `root` の配下のごみ箱の項目を扱う。`Drop` で（合否・パニックに関わらず）それらを完全に消す
pub struct RecycleGuard {
    root: PathBuf,
    /// 見るドライブ（`C:` など）
    drives: Vec<String>,
}

impl RecycleGuard {
    /// `root`（`ops-<乱数>` など。試験用のデータフォルダの中の絶対パスだけ）の配下の項目を扱う
    pub fn new(root: &Path) -> Result<RecycleGuard, String> {
        let r = root.to_string_lossy();
        if !allowed_root(&r, &data_root().to_string_lossy()) {
            return Err("RecycleGuard: the root must be inside target\\ulide-perf\\data".into());
        }
        let drive = drive_of(&r).ok_or("RecycleGuard: the root has no drive letter")?;
        Ok(RecycleGuard {
            root: root.to_path_buf(),
            drives: vec![drive],
        })
    }

    /// この実行が作った `subst` のドライブ（`X:\`）の配下の項目を扱う（ごみ箱が使えてしまった環境の後始末）。
    /// そのドライブと、実体のフォルダのドライブのごみ箱を見る。`SubstGuard` より先に落とすこと
    pub fn for_subst(subst: &SubstGuard) -> RecycleGuard {
        let mut drives = vec![format!("{}:", subst.letter())];
        if let Some(d) = drive_of(&data_root().to_string_lossy()) {
            drives.push(d);
        }
        RecycleGuard {
            root: subst.root(),
            drives,
        }
    }

    #[allow(dead_code)] // E170（T054）が使う
    pub fn root(&self) -> &Path {
        &self.root
    }

    fn mine(&self) -> Vec<Entry> {
        entries(&self.drives, &self.root.to_string_lossy())
    }

    /// 試験用の項目の数
    pub fn count(&self) -> usize {
        self.mine().len()
    }

    /// 元のパスが `original`（ファイル・フォルダのフルパス）の項目があるか
    pub fn contains(&self, original: &Path) -> bool {
        let o = original.to_string_lossy();
        self.mine().iter().any(|e| norm(&e.original) == norm(&o))
    }

    /// ごみ箱から `original`（元のフルパス）を元に戻す（同じパスが複数あれば最後に削除したもの）。元の場所に何かあれば Err
    pub fn restore(&self, original: &Path) -> Result<(), String> {
        let o = original.to_string_lossy();
        if !is_under(&o, &self.root.to_string_lossy()) {
            return Err("restore: the path is outside the test folder".into());
        }
        let e = self
            .mine()
            .into_iter()
            .filter(|e| norm(&e.original) == norm(&o))
            .max_by_key(|e| e.deleted)
            .ok_or("restore: no matching item in the recycle bin")?;
        if fs::symlink_metadata(original).is_ok() {
            return Err("restore: something already exists at the original location".into());
        }
        fs::rename(&e.data, original).map_err(|err| format!("restore: move back: {err}"))?;
        fs::remove_file(&e.info).map_err(|err| format!("restore: remove the info file: {err}"))
    }

    /// 試験用の項目を完全に消す。消した数（消せなかったものがあれば Err）
    pub fn purge(&self) -> Result<usize, String> {
        let items = self.mine();
        let failed = items.iter().filter(|e| purge_entry(e).is_err()).count();
        if failed > 0 {
            return Err(format!(
                "purge: {failed} of {} item(s) could not be removed",
                items.len()
            ));
        }
        Ok(items.len())
    }
}

impl Drop for RecycleGuard {
    fn drop(&mut self) {
        match self.purge() {
            Ok(0) => {}
            Ok(n) => eprintln!("recyclebin: removed {n} test item(s) from the recycle bin"),
            Err(e) => eprintln!("recyclebin: cleanup failed: {e}"),
        }
        let left = self.count();
        if left > 0 {
            eprintln!("recyclebin: {left} test item(s) still in the recycle bin");
        }
    }
}

/// 実行の後の記録（§4）：元のパスが試験用のデータフォルダの配下のごみ箱の項目の数（0 であること）
pub fn leftovers() -> usize {
    let d = data_root().to_string_lossy().into_owned();
    let drives: Vec<String> = drive_of(&d).into_iter().collect();
    entries(&drives, &d).len()
}

/// 試験用のデータフォルダの配下の項目を全部消すガード（前回の異常終了の残りの掃除と、実行の最後の後始末）
pub fn data_guard() -> Result<RecycleGuard, String> {
    RecycleGuard::new(&data_root())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn norm_unifies_case_separators_and_trailing_backslash() {
        assert_eq!(norm("C:\\Work\\Ops-1\\"), "c:\\work\\ops-1");
        assert_eq!(norm("c:/work/ops-1"), "c:\\work\\ops-1");
        assert_eq!(norm("X:\\"), "x:");
        assert_eq!(norm("\\\\?\\C:\\a"), "c:\\a");
    }

    #[test]
    fn only_items_under_the_root_are_ours() {
        let root = "C:\\w\\target\\ulide-perf\\data\\ops-12345678";
        assert!(is_under(root, root));
        assert!(is_under(
            "C:\\W\\target\\ulide-perf\\data\\OPS-12345678\\source",
            root
        ));
        assert!(is_under(
            "c:/w/target/ulide-perf/data/ops-12345678/a/b/",
            root
        ));
        // 名前の前方一致は配下ではない
        assert!(!is_under(
            "C:\\w\\target\\ulide-perf\\data\\ops-123456789",
            root
        ));
        assert!(!is_under(
            "C:\\w\\target\\ulide-perf\\data\\ops-12345678x\\a",
            root
        ));
        assert!(!is_under("C:\\w\\target\\ulide-perf\\data", root));
        assert!(!is_under("C:\\Users\\me\\Documents\\a.txt", root));
        assert!(!is_under("", root));
        // 根が空なら何も当たらない（全部を消す事故を防ぐ）
        assert!(!is_under("C:\\anything", ""));
        assert!(!is_under("C:\\anything", "\\"));
        // subst のドライブ
        assert!(is_under("X:\\", "X:\\"));
        assert!(is_under("x:\\del1k", "X:\\"));
        assert!(!is_under("Y:\\del1k", "X:\\"));
    }

    #[test]
    fn roots_must_be_inside_the_test_data_folder() {
        let data = "C:\\w\\target\\ulide-perf\\data";
        assert!(allowed_root(
            "C:\\w\\target\\ulide-perf\\data\\ops-12345678",
            data
        ));
        assert!(allowed_root(
            "C:\\w\\target\\ulide-perf\\data\\ops_big\\del10k",
            data
        ));
        assert!(allowed_root(data, data));
        assert!(!allowed_root("C:\\w\\target\\ulide-perf", data));
        assert!(!allowed_root("C:\\Users\\me", data));
        assert!(!allowed_root("C:\\", data));
        assert!(!allowed_root("ops-12345678", data));
        assert!(!allowed_root("", data));
        // 実際のデータフォルダの配下だけが通る（ガードを作るだけ。ごみ箱には触れない）
        assert!(RecycleGuard::new(Path::new("C:\\Users")).is_err());
        assert!(RecycleGuard::new(Path::new("relative\\ops-12345678")).is_err());
    }

    fn info_v2(path: &str, time: i64) -> Vec<u8> {
        let w: Vec<u16> = path.encode_utf16().chain([0]).collect();
        let mut b = Vec::new();
        b.extend(2i64.to_le_bytes());
        b.extend(1234i64.to_le_bytes());
        b.extend(time.to_le_bytes());
        b.extend((w.len() as u32).to_le_bytes());
        b.extend(w.iter().flat_map(|c| c.to_le_bytes()));
        b
    }

    #[test]
    fn info_files_of_version_1_and_2_are_read() {
        let p = "C:\\w\\データ\\ops-12345678\\source";
        assert_eq!(parse_info(&info_v2(p, 77)), Some((p.to_string(), 77)));
        // 版 1：24 から 260 文字（520 バイト）
        let mut v1 = Vec::new();
        v1.extend(1i64.to_le_bytes());
        v1.extend(5i64.to_le_bytes());
        v1.extend(99i64.to_le_bytes());
        let mut w: Vec<u16> = "C:\\a\\b.txt".encode_utf16().collect();
        w.resize(260, 0);
        v1.extend(w.iter().flat_map(|c| c.to_le_bytes()));
        assert_eq!(parse_info(&v1), Some(("C:\\a\\b.txt".to_string(), 99)));
        // 壊れたもの・未知の版・空のパス
        let good = info_v2(p, 1);
        assert_eq!(parse_info(&good[..good.len() - 4]), None);
        assert_eq!(parse_info(&good[..20]), None);
        let mut v3 = good.clone();
        v3[0] = 3;
        assert_eq!(parse_info(&v3), None);
        assert_eq!(parse_info(&info_v2("", 1)), None);
        assert_eq!(parse_info(&[]), None);
        assert_eq!(parse_info(&v1[..100]), None);
    }

    #[test]
    fn info_and_data_names_and_drives() {
        assert_eq!(data_name("$IAB12CD.txt").as_deref(), Some("$RAB12CD.txt"));
        assert_eq!(data_name("$I7QX0Z1").as_deref(), Some("$R7QX0Z1"));
        assert_eq!(data_name("$RAB12CD.txt"), None);
        assert_eq!(data_name("desktop.ini"), None);
        assert_eq!(drive_of("c:\\w\\x").as_deref(), Some("C:"));
        assert_eq!(drive_of("X:\\").as_deref(), Some("X:"));
        assert_eq!(drive_of("\\\\?\\D:\\a").as_deref(), Some("D:"));
        assert_eq!(drive_of("relative\\x"), None);
        assert_eq!(drive_of("\\\\server\\share"), None);
    }
}
