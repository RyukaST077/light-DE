//! 設定ファイル `%LOCALAPPDATA%\UltraLightIDE\settings.toml` の退避と、E2E 用の操作
//! （specs/014-settings-theme-font/contracts/perf-cli.md §0、A-007・A-016）。
//!
//! `SettingsGuard` は作られたとき、前回の中断で退避先（`settings.toml.ulide-perf-backup`）が残っていれば先に元へ戻し、
//! そのあと `settings.toml` があれば退避先へ名前を変える。`Drop`（パニックの巻き戻しを含む）で、実行中に書かれた
//! `settings.toml` を消し（読み取り専用なら先に外す）、退避したファイルを元へ戻す。開発者の本物の設定を失わない。
//! `SettingsFile` は任意の場所の `settings.toml` を読み書き・ハッシュ・読み取り専用の切り替えをする小さな道具
//! （E2E 設定の群は使い捨てのデータ領域の中のファイルを操作する）。

use std::fs;
use std::path::{Path, PathBuf};

use crate::probe::fnv1a;

/// 設定ファイル名
pub const FILE_NAME: &str = "settings.toml";
/// 退避先の名前の末尾
pub const BACKUP_SUFFIX: &str = ".ulide-perf-backup";
/// データ領域の下のフォルダ名
pub const APP_DIR: &str = "UltraLightIDE";

/// 本物の設定フォルダ（`%LOCALAPPDATA%\UltraLightIDE`）。`LOCALAPPDATA` が無ければ None
pub fn real_dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|p| PathBuf::from(p).join(APP_DIR))
}

/// 1 つの `settings.toml` への操作
#[derive(Debug, Clone)]
pub struct SettingsFile {
    path: PathBuf,
}

impl SettingsFile {
    /// `dir`（`UltraLightIDE` のフォルダ）の `settings.toml`
    pub fn in_dir(dir: &Path) -> SettingsFile {
        SettingsFile {
            path: dir.join(FILE_NAME),
        }
    }

    #[allow(dead_code)] // 単体テストが使う
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn exists(&self) -> bool {
        self.path.exists()
    }

    /// 書く（フォルダが無ければ作る）。読み取り専用が付いていれば先に外す
    pub fn write(&self, bytes: &[u8]) -> Result<(), String> {
        if let Some(d) = self.path.parent() {
            fs::create_dir_all(d).map_err(|e| format!("create {}: {e}", d.display()))?;
        }
        self.set_readonly(false)?;
        fs::write(&self.path, bytes).map_err(|e| format!("write {}: {e}", self.path.display()))
    }

    /// 読む（無ければ None）
    pub fn read(&self) -> Option<Vec<u8>> {
        fs::read(&self.path).ok()
    }

    /// 内容の FNV-1a（無ければ None）
    pub fn hash(&self) -> Option<u64> {
        self.read().map(|b| fnv1a(&b))
    }

    /// 読み取り専用の属性を付ける／外す（ファイルが無ければ何もしない）
    pub fn set_readonly(&self, on: bool) -> Result<(), String> {
        let Ok(meta) = fs::metadata(&self.path) else {
            return Ok(());
        };
        let mut perm = meta.permissions();
        if perm.readonly() == on {
            return Ok(());
        }
        #[allow(clippy::permissions_set_readonly_false)]
        // Windows の属性を外すだけ（POSIX の許可ではない）
        perm.set_readonly(on);
        fs::set_permissions(&self.path, perm)
            .map_err(|e| format!("set read-only={on} on {}: {e}", self.path.display()))
    }

    /// 消す（読み取り専用は先に外す。無ければ何もしない）
    pub fn remove(&self) -> Result<(), String> {
        if !self.path.exists() {
            return Ok(());
        }
        self.set_readonly(false)?;
        fs::remove_file(&self.path).map_err(|e| format!("remove {}: {e}", self.path.display()))
    }
}

/// 退避の番人。`Drop` で元へ戻す
#[derive(Debug)]
pub struct SettingsGuard {
    file: PathBuf,
    backup: PathBuf,
    /// この番人が退避したか（退避していなければ `Drop` で何もしない。入れ子・並行の実行で、他の番人が戻した
    /// 本物の設定を消さないため）
    backed_up: bool,
}

impl SettingsGuard {
    /// 本物の `%LOCALAPPDATA%\UltraLightIDE` を対象にする
    pub fn new() -> Result<SettingsGuard, String> {
        let dir = real_dir().ok_or("LOCALAPPDATA is not set")?;
        SettingsGuard::for_dir(&dir)
    }

    /// `dir` の `settings.toml` を対象にする（単体テスト用に場所を渡せる）
    pub fn for_dir(dir: &Path) -> Result<SettingsGuard, String> {
        let file = dir.join(FILE_NAME);
        let backup = dir.join(format!("{FILE_NAME}{BACKUP_SUFFIX}"));
        let mut g = SettingsGuard {
            file,
            backup,
            backed_up: false,
        };
        // 前回の中断：退避先が残っていれば先に元へ戻す（上書き）
        if g.backup.exists() {
            g.restore()?;
        }
        if g.file.exists() {
            clear_readonly(&g.file);
            fs::rename(&g.file, &g.backup)
                .map_err(|e| format!("back up {}: {e}", g.file.display()))?;
            g.backed_up = true;
        }
        Ok(g)
    }

    /// 退避があれば、実行中に書かれた設定を消して退避を戻す。退避が無ければ何も消さない（本物の設定を消す
    /// おそれがあるため。実行中の書き込みは使い捨てのデータ領域へ向ける）。失敗しても続け、最初のエラーを返す
    fn restore(&self) -> Result<(), String> {
        let mut first_err = None;
        if self.backup.exists() {
            // 戻す前に、実行中に書かれた設定（読み取り専用を含む）を消す
            clear_readonly(&self.file);
            if self.file.exists()
                && let Err(e) = fs::remove_file(&self.file)
            {
                first_err = Some(format!("remove {}: {e}", self.file.display()));
            }
            clear_readonly(&self.backup);
            if let Err(e) = fs::rename(&self.backup, &self.file) {
                first_err.get_or_insert(format!("restore {}: {e}", self.backup.display()));
            }
        }
        first_err.map_or(Ok(()), Err)
    }
}

impl Drop for SettingsGuard {
    fn drop(&mut self) {
        if !self.backed_up {
            return;
        }
        if let Err(e) = self.restore() {
            eprintln!("settings_guard: {e}");
        }
    }
}

fn clear_readonly(p: &Path) {
    if let Ok(meta) = fs::metadata(p) {
        let mut perm = meta.permissions();
        if perm.readonly() {
            #[allow(clippy::permissions_set_readonly_false)]
            perm.set_readonly(false);
            let _ = fs::set_permissions(p, perm);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ulide-guard-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn backs_up_and_restores_original() {
        let d = tmp("a");
        fs::write(d.join(FILE_NAME), b"orig").unwrap();
        {
            let _g = SettingsGuard::for_dir(&d).unwrap();
            assert!(!d.join(FILE_NAME).exists());
            let f = SettingsFile::in_dir(&d);
            f.write(b"run").unwrap();
            f.set_readonly(true).unwrap();
        }
        assert_eq!(fs::read(d.join(FILE_NAME)).unwrap(), b"orig");
        assert!(!d.join(format!("{FILE_NAME}{BACKUP_SUFFIX}")).exists());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn aborted_previous_run_is_restored_first() {
        let d = tmp("b");
        // 中断：退避先に本物、元の場所に実行中の設定が残っている
        fs::write(d.join(format!("{FILE_NAME}{BACKUP_SUFFIX}")), b"real").unwrap();
        fs::write(d.join(FILE_NAME), b"junk").unwrap();
        {
            let _g = SettingsGuard::for_dir(&d).unwrap();
            // 本物が一度元へ戻り、改めて退避される
            assert!(!d.join(FILE_NAME).exists());
            assert_eq!(
                fs::read(d.join(format!("{FILE_NAME}{BACKUP_SUFFIX}"))).unwrap(),
                b"real"
            );
        }
        assert_eq!(fs::read(d.join(FILE_NAME)).unwrap(), b"real");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn without_a_backup_nothing_is_deleted() {
        // 退避していない番人は、後から現れた設定を消さない（本物の可能性がある）
        let d = tmp("c");
        {
            let _g = SettingsGuard::for_dir(&d).unwrap();
            SettingsFile::in_dir(&d).write(b"x").unwrap();
        }
        assert_eq!(fs::read(d.join(FILE_NAME)).unwrap(), b"x");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn nested_guards_keep_the_real_settings() {
        let d = tmp("f");
        fs::write(d.join(FILE_NAME), b"real").unwrap();
        {
            let _outer = SettingsGuard::for_dir(&d).unwrap();
            {
                let _inner = SettingsGuard::for_dir(&d).unwrap();
                assert!(!d.join(FILE_NAME).exists());
            }
        }
        assert_eq!(fs::read(d.join(FILE_NAME)).unwrap(), b"real");
        assert!(!d.join(format!("{FILE_NAME}{BACKUP_SUFFIX}")).exists());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn restores_on_panic() {
        let d = tmp("d");
        fs::write(d.join(FILE_NAME), b"orig").unwrap();
        let d2 = d.clone();
        let r = std::panic::catch_unwind(move || {
            let _g = SettingsGuard::for_dir(&d2).unwrap();
            panic!("boom");
        });
        assert!(r.is_err());
        assert_eq!(fs::read(d.join(FILE_NAME)).unwrap(), b"orig");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn file_helpers() {
        let d = tmp("e");
        let f = SettingsFile::in_dir(&d);
        assert!(f.hash().is_none());
        f.write(b"a").unwrap();
        assert_eq!(f.hash(), Some(0xaf63_dc4c_8601_ec8c));
        f.set_readonly(true).unwrap();
        assert!(fs::write(f.path(), b"b").is_err());
        f.set_readonly(false).unwrap();
        f.remove().unwrap();
        assert!(!f.exists());
        let _ = fs::remove_dir_all(&d);
    }
}
