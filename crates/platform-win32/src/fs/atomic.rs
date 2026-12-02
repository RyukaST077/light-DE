//! 原子的保存の手順（OS 非依存）。M-028 §4.3、IF-009 §3.3・§5、BRL-003、research R-05。
//!
//! 手順の論理（一時ファイル → 書き込み → `FlushFileBuffers` → 属性の引き継ぎ → 単一のリネームで置換、
//! 失敗時の後始末）をここに置き、
//! OS 呼び出しは [`AtomicSteps`] の実装（`win32_steps.rs`）に分ける。テストは `ScriptedSteps` で
//! 各段階の失敗・打ち切りを注入して contracts/core-fileio.md §4（S01〜S17）を網羅する。

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use ulide_platform::fs::{Baseline, FileStat, SaveOutcome};
use ulide_platform::{ErrorKind, PlatformError};

use crate::error::ERROR_ALREADY_EXISTS;

/// 一時ファイルの名前が衝突したときに乱数を変えてやり直す回数（M-028 §4.3 の 3）。
const TEMP_ATTEMPTS: usize = 3;

/// `atomic_save` が使う OS 操作の一式。実装は状態（開いている一時ファイル）を持ってよい。
///
/// エラーは `map_error` 済みの `PlatformError`。`code` は Win32 のコード（HRESULT でない）にそろえる。
pub(crate) trait AtomicSteps {
    /// 保存先が存在すれば最終的なパス（シンボリックリンク・ジャンクションを解決：I-17）。
    /// 存在しない（ファイルまたはフォルダが無い）なら `None`。
    fn resolve_final(&mut self, p: &Path) -> Result<Option<PathBuf>, PlatformError>;
    /// 属性・更新日時・サイズ。無ければ `exists=false`。
    fn stat(&mut self, p: &Path) -> Result<FileStat, PlatformError>;
    /// 一時ファイルを `CREATE_NEW` で作って開く。既にあれば `AlreadyExists`。
    fn create_temp(&mut self, temp: &Path) -> Result<(), PlatformError>;
    /// 開いている一時ファイルへ全量を書く（短い書き込みは続きを書く）。
    fn write_all(&mut self, bytes: &[u8]) -> Result<(), PlatformError>;
    /// `FlushFileBuffers`。
    fn flush(&mut self) -> Result<(), PlatformError>;
    /// 一時ファイルを閉じる。成功・失敗にかかわらず閉じた扱いにする（閉じていなければ何もしない）。
    fn close(&mut self) -> Result<(), PlatformError>;
    /// 元のファイル（`target`）の作成日時・属性・明示的な ACL を、閉じた一時ファイル（`temp`）へ写す。
    /// ベストエフォート：失敗しても保存は止めない（エラーは返さない）。
    fn copy_metadata(&mut self, target: &Path, temp: &Path);
    /// `MoveFileExW(temp, target, MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH)`。
    /// 単一のリネームなので、どの時点で止まっても `target` の名前は保存前か保存後のファイルを指す。
    fn replace(&mut self, target: &Path, temp: &Path) -> Result<(), PlatformError>;
    /// `MoveFileExW(from, to, MOVEFILE_WRITE_THROUGH)`（置き換えない）。
    fn move_new(&mut self, from: &Path, to: &Path) -> Result<(), PlatformError>;
    /// `DeleteFileW`。
    fn delete(&mut self, p: &Path) -> Result<(), PlatformError>;
    /// 乱数 4 バイトの 16 進 8 桁（`BCryptGenRandom`）。
    fn random8(&mut self) -> Result<String, PlatformError>;
}

/// `<名前>.tmp-<8 桁>`（同じフォルダ）。
fn sibling_name(target: &Path, hex: &str) -> PathBuf {
    let mut name = target.file_name().map(OsString::from).unwrap_or_default();
    name.push(ulide_platform::fs::ATOMIC_TEMP_INFIX);
    name.push(hex);
    target.with_file_name(name)
}

/// 一時ファイルを閉じて削除する。失敗しても何も返さない（元のエラーを優先：IF-009 §5）。
fn discard_temp<S: AtomicSteps + ?Sized>(steps: &mut S, temp: &Path) {
    let _ = steps.close();
    let _ = steps.delete(temp);
}

/// 原子的に保存する（IF-009 §3.3・§5）。1 部分の `atomic_save_parts`。
pub(crate) fn atomic_save<S: AtomicSteps + ?Sized>(
    steps: &mut S,
    p: &Path,
    bytes: &[u8],
    expected: Option<Baseline>,
) -> Result<SaveOutcome, PlatformError> {
    atomic_save_parts(steps, p, &[bytes], expected)
}

/// 部分の列を連結した内容を原子的に保存する（IF-009 §3.3・§5、単位 #11 の R-07）。
/// 連結はせず、`write_all` を部分ごとに呼ぶ（空の部分も 1 回）。
///
/// どの段階で失敗しても保存先は保存前か保存後の完全な内容のまま（BRL-003）。
/// 一時ファイルを作れなくても直接上書きにはフォールバックしない。
pub(crate) fn atomic_save_parts<S: AtomicSteps + ?Sized>(
    steps: &mut S,
    p: &Path,
    parts: &[&[u8]],
    expected: Option<Baseline>,
) -> Result<SaveOutcome, PlatformError> {
    // 1. 保存先の解決（存在すればリンク先のフォルダで置換する）
    let resolved = steps.resolve_final(p)?;
    let mut existing = resolved.is_some();
    let target = resolved.unwrap_or_else(|| p.to_path_buf());

    // 2. 外部変更の確認（保存先が存在するときだけ）
    if existing {
        let st = steps.stat(&target)?;
        if st.exists && st.is_dir {
            return Err(PlatformError::new(
                ErrorKind::AlreadyExists,
                ERROR_ALREADY_EXISTS,
                Some(target),
            ));
        }
        if st.exists {
            if let Some(exp) = expected
                && st.baseline() != exp
            {
                return Ok(SaveOutcome::ExternallyModified(st));
            }
        } else {
            existing = false; // 解決から確認の間に消えた：新規として作る
        }
    }

    // 3. 一時ファイル（衝突は乱数を変えて 3 回まで。作れなければそのエラーで失敗する）
    let mut temp = None;
    let mut last = None;
    for _ in 0..TEMP_ATTEMPTS {
        let cand = sibling_name(&target, &steps.random8()?);
        match steps.create_temp(&cand) {
            Ok(()) => {
                temp = Some(cand);
                break;
            }
            Err(e) if e.kind == ErrorKind::AlreadyExists => last = Some(e),
            Err(e) => return Err(e),
        }
    }
    let Some(temp) = temp else {
        return Err(last.unwrap_or_else(|| {
            PlatformError::new(ErrorKind::AlreadyExists, ERROR_ALREADY_EXISTS, Some(target))
        }));
    };

    // 4. 全量を書いて、フラッシュして、閉じる
    let written = parts
        .iter()
        .try_for_each(|part| steps.write_all(part))
        .and_then(|()| steps.flush())
        .and_then(|()| steps.close());
    if let Err(e) = written {
        discard_temp(steps, &temp);
        return Err(e);
    }

    // 5. 置換（既存：作成日時・属性・ACL を写してから単一のリネーム。バックアップは作らない）
    if existing {
        steps.copy_metadata(&target, &temp);
        if let Err(e) = steps.replace(&target, &temp) {
            discard_temp(steps, &temp);
            return Err(PlatformError::new(
                e.kind,
                e.code,
                e.path.or(Some(target.clone())),
            ));
        }
    } else if let Err(e) = steps.move_new(&temp, &target) {
        discard_temp(steps, &temp);
        return Err(e);
    }

    // 6. 保存後の基準値
    let after = steps.stat(&target)?;
    if !after.exists {
        return Err(PlatformError::new(ErrorKind::Io, 0, Some(target)));
    }
    Ok(SaveOutcome::Saved(after.baseline()))
}

/// 退避内容・目録の原子的な書き込み（`FsOps::write_atomic_parts`、単位 #11 R-07）。
///
/// 利用者のファイルの保存（`atomic_save_parts`）と同じく「一時ファイルに全量 → フラッシュ → 単一の
/// リネーム（`MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH`）」で、名前は常に前か後の完全な内容を指す。
/// 書き先は IDE のデータ領域の中だけなので、保存の前後の手順（リンクの解決・外部の変更の確認・作成日時・
/// 属性・ACL の複写・保存後の基準値）は行わない（既定の ACL のまま：plan 原則 V。100 KB の退避で
/// 固定の費用がワーカーの時間の大半を占めていた：RP5）。
pub(crate) fn atomic_replace_parts<S: AtomicSteps + ?Sized>(
    steps: &mut S,
    p: &Path,
    parts: &mut dyn Iterator<Item = &[u8]>,
) -> Result<(), PlatformError> {
    let mut temp = None;
    let mut last = None;
    for _ in 0..TEMP_ATTEMPTS {
        let cand = sibling_name(p, &steps.random8()?);
        match steps.create_temp(&cand) {
            Ok(()) => {
                temp = Some(cand);
                break;
            }
            Err(e) if e.kind == ErrorKind::AlreadyExists => last = Some(e),
            Err(e) => return Err(e),
        }
    }
    let Some(temp) = temp else {
        return Err(last.unwrap_or_else(|| {
            PlatformError::new(
                ErrorKind::AlreadyExists,
                ERROR_ALREADY_EXISTS,
                Some(p.to_path_buf()),
            )
        }));
    };
    let written = (|| {
        for part in parts {
            steps.write_all(part)?;
        }
        steps.flush()?;
        steps.close()
    })();
    if let Err(e) = written {
        discard_temp(steps, &temp);
        return Err(e);
    }
    if let Err(e) = steps.replace(p, &temp) {
        discard_temp(steps, &temp);
        return Err(PlatformError::new(
            e.kind,
            e.code,
            e.path.or(Some(p.to_path_buf())),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::map_error;
    use std::collections::BTreeMap;

    // ---- ScriptedSteps：メモリ上の 1 フォルダ ------------------------------------------

    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    enum Step {
        ResolveFinal,
        Stat,
        CreateTemp,
        Write,
        Flush,
        Close,
        CopyMetadata,
        Replace,
        MoveNew,
        Delete,
    }

    struct File {
        content: Vec<u8>,
        attrs: u32,
        mtime: u64,
        created: u64,
    }

    const DEAD: u32 = 0xDEAD_0000;
    const ARCHIVE: u32 = 0x20;
    const HIDDEN: u32 = 0x2;
    const DIRECTORY: u32 = 0x10;
    const NORMAL: u32 = 0x80;
    const READONLY: u32 = 0x1;
    /// `copy_metadata` が写す属性（READONLY は含めない：元が読み取り専用なら置換が失敗するため）。
    const COPIED_ATTRS: u32 = 0x2 | 0x4 | 0x20 | 0x1000 | 0x2000;

    struct ScriptedSteps {
        dir: PathBuf,
        folder_exists: bool,
        files: BTreeMap<String, File>,
        links: BTreeMap<String, String>,
        open_temp: Option<String>,
        /// (段階, その段階の n 回目の呼び出し（1 始まり）, エラーコード)
        fail: Vec<(Step, usize, u32)>,
        log: Vec<Step>,
        created: Vec<String>,
        rng: u32,
        clock: u64,
        /// 「打ち切り」：この数だけ変更が済んだらプロセスが止まる
        limit: Option<usize>,
        effects: usize,
        dead: bool,
    }

    impl ScriptedSteps {
        fn new() -> Self {
            Self {
                dir: PathBuf::from(r"C:\work"),
                folder_exists: true,
                files: BTreeMap::new(),
                links: BTreeMap::new(),
                open_temp: None,
                fail: Vec::new(),
                log: Vec::new(),
                created: Vec::new(),
                rng: 0,
                clock: 100,
                limit: None,
                effects: 0,
                dead: false,
            }
        }

        fn with_file(mut self, name: &str, content: &[u8], attrs: u32) -> Self {
            self.clock += 1;
            self.files.insert(
                name.into(),
                File {
                    content: content.to_vec(),
                    attrs,
                    mtime: self.clock,
                    created: self.clock,
                },
            );
            self
        }

        fn failing(mut self, step: Step, nth: usize, code: u32) -> Self {
            self.fail.push((step, nth, code));
            self
        }

        fn abort_after(mut self, effects: usize) -> Self {
            self.limit = Some(effects);
            self.dead = effects == 0;
            self
        }

        fn path(&self, name: &str) -> PathBuf {
            self.dir.join(name)
        }

        fn name_of(p: &Path) -> String {
            p.file_name().unwrap().to_string_lossy().into_owned()
        }

        fn names(&self) -> Vec<String> {
            self.files.keys().cloned().collect()
        }

        fn names_with(&self, marker: &str) -> Vec<String> {
            self.files
                .keys()
                .filter(|n| n.contains(marker))
                .cloned()
                .collect()
        }

        fn content(&self, name: &str) -> Option<&[u8]> {
            self.files.get(name).map(|f| f.content.as_slice())
        }

        fn baseline_of(&self, name: &str) -> Baseline {
            let f = &self.files[name];
            Baseline {
                mtime: f.mtime,
                size: f.content.len() as u64,
            }
        }

        fn count(&self, step: Step) -> usize {
            self.log.iter().filter(|s| **s == step).count()
        }

        /// 段階の入口：打ち切り済みならエラー、注入があればそのエラー。
        fn enter(&mut self, step: Step) -> Result<(), PlatformError> {
            if self.dead {
                return Err(map_error(DEAD, None));
            }
            self.log.push(step);
            let n = self.log.iter().filter(|s| **s == step).count();
            if let Some(&(_, _, code)) = self.fail.iter().find(|(s, k, _)| *s == step && *k == n) {
                return Err(map_error(code, None));
            }
            Ok(())
        }

        /// 変更が 1 つ済んだ。上限に達したらここでプロセスが止まる。
        fn effect_done(&mut self) {
            self.effects += 1;
            if self.limit == Some(self.effects) {
                self.dead = true;
            }
        }

        fn tick(&mut self) -> u64 {
            self.clock += 1;
            self.clock
        }

        fn stat_of(&self, name: &str) -> FileStat {
            match self.files.get(name) {
                Some(f) if self.folder_exists => FileStat {
                    exists: true,
                    is_dir: f.attrs & DIRECTORY != 0,
                    readonly_attr: false,
                    mtime: f.mtime,
                    size: f.content.len() as u64,
                },
                _ => FileStat::default(),
            }
        }
    }

    impl AtomicSteps for ScriptedSteps {
        fn resolve_final(&mut self, p: &Path) -> Result<Option<PathBuf>, PlatformError> {
            self.enter(Step::ResolveFinal)?;
            let mut name = Self::name_of(p);
            if let Some(t) = self.links.get(&name) {
                name = t.clone();
            }
            if self.folder_exists && self.files.contains_key(&name) {
                Ok(Some(self.path(&name)))
            } else {
                Ok(None)
            }
        }

        fn stat(&mut self, p: &Path) -> Result<FileStat, PlatformError> {
            self.enter(Step::Stat)?;
            Ok(self.stat_of(&Self::name_of(p)))
        }

        fn create_temp(&mut self, temp: &Path) -> Result<(), PlatformError> {
            self.enter(Step::CreateTemp)?;
            if !self.folder_exists {
                return Err(map_error(3, Some(temp)));
            }
            let name = Self::name_of(temp);
            if self.files.contains_key(&name) {
                return Err(map_error(80, Some(temp)));
            }
            let mtime = self.tick();
            self.files.insert(
                name.clone(),
                File {
                    content: Vec::new(),
                    attrs: NORMAL,
                    mtime,
                    created: mtime,
                },
            );
            self.created.push(name.clone());
            self.open_temp = Some(name);
            self.effect_done();
            Ok(())
        }

        fn write_all(&mut self, bytes: &[u8]) -> Result<(), PlatformError> {
            if let Err(e) = self.enter(Step::Write) {
                if !self.dead {
                    // 失敗の前に半分だけ書けていた
                    let name = self.open_temp.clone().unwrap();
                    self.files
                        .get_mut(&name)
                        .unwrap()
                        .content
                        .extend_from_slice(&bytes[..bytes.len() / 2]);
                }
                return Err(e);
            }
            let name = self.open_temp.clone().unwrap();
            let mtime = self.tick();
            let f = self.files.get_mut(&name).unwrap();
            // `WriteFile` と同じく続けて書く（部分の列：`write_atomic_parts`）
            f.content.extend_from_slice(bytes);
            f.mtime = mtime;
            self.effect_done();
            Ok(())
        }

        fn flush(&mut self) -> Result<(), PlatformError> {
            self.enter(Step::Flush)?;
            self.effect_done();
            Ok(())
        }

        fn close(&mut self) -> Result<(), PlatformError> {
            if self.open_temp.is_none() {
                return Ok(());
            }
            let r = self.enter(Step::Close);
            self.open_temp = None;
            r?;
            self.effect_done();
            Ok(())
        }

        fn copy_metadata(&mut self, target: &Path, temp: &Path) {
            // ベストエフォート：失敗（打ち切り・注入）したら何も写さず、エラーも返さない
            if self.enter(Step::CopyMetadata).is_err() {
                return;
            }
            let (t, tmp) = (Self::name_of(target), Self::name_of(temp));
            let Some((attrs, created)) = self.files.get(&t).map(|f| (f.attrs, f.created)) else {
                return;
            };
            if let Some(f) = self.files.get_mut(&tmp) {
                let masked = attrs & COPIED_ATTRS;
                f.attrs = if masked == 0 { NORMAL } else { masked };
                f.created = created;
                self.effect_done();
            }
        }

        fn replace(&mut self, target: &Path, temp: &Path) -> Result<(), PlatformError> {
            let (t, tmp) = (Self::name_of(target), Self::name_of(temp));
            self.enter(Step::Replace)?;
            // 読み取り専用の保存先へのリネームは ERROR_ACCESS_DENIED
            if self.files.get(&t).is_some_and(|f| f.attrs & READONLY != 0) {
                return Err(map_error(5, Some(target)));
            }
            // 単一のリネーム：元の名前は常に保存前か保存後のファイルを指す
            let new = self.files.remove(&tmp).expect("temp exists");
            self.files.insert(t, new);
            self.effect_done();
            Ok(())
        }

        fn move_new(&mut self, from: &Path, to: &Path) -> Result<(), PlatformError> {
            self.enter(Step::MoveNew)?;
            let (f, t) = (Self::name_of(from), Self::name_of(to));
            if !self.folder_exists {
                return Err(map_error(3, Some(to)));
            }
            if self.files.contains_key(&t) {
                return Err(map_error(183, Some(to)));
            }
            let file = self
                .files
                .remove(&f)
                .ok_or_else(|| map_error(2, Some(from)))?;
            self.files.insert(t, file);
            self.effect_done();
            Ok(())
        }

        fn delete(&mut self, p: &Path) -> Result<(), PlatformError> {
            self.enter(Step::Delete)?;
            let name = Self::name_of(p);
            if self.open_temp.as_deref() == Some(name.as_str()) {
                return Err(map_error(32, Some(p)));
            }
            if self.files.remove(&name).is_none() {
                return Err(map_error(2, Some(p)));
            }
            self.effect_done();
            Ok(())
        }

        fn random8(&mut self) -> Result<String, PlatformError> {
            self.rng += 1;
            Ok(format!("{:08x}", self.rng))
        }
    }

    // ---- ヘルパー --------------------------------------------------------------------

    const BEFORE: &[u8] = b"before: \xE6\x97\xA5\xE6\x9C\xAC\xE8\xAA\x9E\n";
    const AFTER: &[u8] = b"after: updated content that is longer\n";

    fn existing() -> ScriptedSteps {
        ScriptedSteps::new().with_file("a.txt", BEFORE, ARCHIVE | HIDDEN)
    }

    fn save(
        s: &mut ScriptedSteps,
        expected: Option<Baseline>,
    ) -> Result<SaveOutcome, PlatformError> {
        let p = s.path("a.txt");
        atomic_save(s, &p, AFTER, expected)
    }

    /// 不変条件：保存先は保存前か保存後の完全な内容。既存の保存先の名前が消える瞬間は無い。
    /// バックアップ（`.bak-*`）は作られない。
    fn assert_invariant(s: &ScriptedSteps, before: Option<&[u8]>) {
        match s.content("a.txt") {
            Some(c) => assert!(
                c == AFTER || Some(c) == before,
                "target must be before or after, got {:?}",
                String::from_utf8_lossy(c)
            ),
            None => assert!(before.is_none(), "existing target must never be missing"),
        }
        assert!(s.names_with(".bak-").is_empty(), "no backup file");
    }

    // ---- atomic_replace_parts（単位 #11 の退避）-------------------------------------------

    #[test]
    fn replace_parts_writes_all_parts_and_skips_the_save_only_steps() {
        for mut s in [existing(), ScriptedSteps::new()] {
            let p = s.path("a.txt");
            atomic_replace_parts(&mut s, &p, &mut [&b"AF"[..], b"T", b"ER"].into_iter()).unwrap();
            assert_eq!(s.content("a.txt"), Some(&b"AFTER"[..]));
            assert_eq!(s.names(), vec!["a.txt"], "no temp file left");
            assert_eq!(s.count(Step::Flush), 1);
            assert_eq!(s.count(Step::Replace), 1);
            for skipped in [
                Step::ResolveFinal,
                Step::Stat,
                Step::CopyMetadata,
                Step::MoveNew,
            ] {
                assert_eq!(s.count(skipped), 0, "{skipped:?}");
            }
        }
    }

    #[test]
    fn replace_parts_failure_keeps_the_old_content_and_removes_the_temp() {
        for step in [Step::Write, Step::Flush, Step::Replace] {
            let mut s = existing();
            s.fail.push((step, 1, 112)); // ERROR_DISK_FULL
            let p = s.path("a.txt");
            let e = atomic_replace_parts(&mut s, &p, &mut std::iter::once(AFTER)).unwrap_err();
            assert_eq!(e.kind, ErrorKind::DiskFull, "{step:?}");
            assert_eq!(s.content("a.txt"), Some(BEFORE), "{step:?}");
            assert_eq!(s.names(), vec!["a.txt"], "{step:?}: temp removed");
        }
    }

    // ---- S01〜S17 ---------------------------------------------------------------------

    #[test]
    fn s01_existing_all_succeed() {
        let mut s = existing();
        let exp = s.baseline_of("a.txt");
        let out = save(&mut s, Some(exp)).unwrap();
        let SaveOutcome::Saved(b) = out else {
            panic!("{out:?}")
        };
        assert_eq!(s.content("a.txt"), Some(AFTER));
        assert_eq!(b, s.baseline_of("a.txt"));
        assert_eq!(b.size, AFTER.len() as u64);
        assert_ne!(b, exp);
        assert_eq!(s.names(), vec!["a.txt"], "no .tmp-* / .bak-* left");
        assert_eq!(s.files["a.txt"].attrs, ARCHIVE | HIDDEN, "attributes kept");
        assert_eq!(s.files["a.txt"].created, 101, "creation time kept");
        assert_eq!(s.count(Step::CopyMetadata), 1);
        assert_eq!(s.count(Step::Replace), 1);
        assert_eq!(s.count(Step::MoveNew), 0);
    }

    #[test]
    fn s02_new_file_uses_move() {
        let mut s = ScriptedSteps::new();
        let out = save(&mut s, None).unwrap();
        assert!(matches!(out, SaveOutcome::Saved(_)));
        assert_eq!(s.content("a.txt"), Some(AFTER));
        assert_eq!(s.names(), vec!["a.txt"]);
        assert_eq!((s.count(Step::MoveNew), s.count(Step::Replace)), (1, 0));
    }

    #[test]
    fn s03_stale_expected_writes_nothing() {
        for stale in [
            Baseline {
                mtime: 1,
                size: BEFORE.len() as u64,
            },
            Baseline {
                mtime: 101,
                size: 1,
            },
        ] {
            let mut s = existing();
            let out = save(&mut s, Some(stale)).unwrap();
            let SaveOutcome::ExternallyModified(st) = out else {
                panic!("{out:?}")
            };
            assert!(st.exists);
            assert_eq!(st.baseline(), s.baseline_of("a.txt"));
            assert_eq!(s.content("a.txt"), Some(BEFORE));
            assert_eq!(s.names(), vec!["a.txt"]);
            assert_eq!(s.count(Step::CreateTemp), 0, "no temp file is created");
        }
    }

    #[test]
    fn s04_expected_but_target_missing_creates() {
        let mut s = ScriptedSteps::new();
        let stale = Baseline { mtime: 5, size: 5 };
        let out = save(&mut s, Some(stale)).unwrap();
        assert!(matches!(out, SaveOutcome::Saved(_)));
        assert_eq!(s.content("a.txt"), Some(AFTER));
        assert_eq!(s.count(Step::Replace), 0);
    }

    #[test]
    fn s05_temp_create_denied_never_overwrites() {
        let mut s = existing().failing(Step::CreateTemp, 1, 5);
        let e = save(&mut s, None).unwrap_err();
        assert_eq!(e.kind, ErrorKind::PermissionDenied);
        assert_eq!(s.content("a.txt"), Some(BEFORE));
        assert_eq!(s.names(), vec!["a.txt"]);
        assert_eq!(s.count(Step::Write), 0, "no direct overwrite fallback");
        assert_eq!(s.count(Step::Replace), 0);
    }

    #[test]
    fn s06_two_collisions_then_success() {
        let mut s = existing()
            .with_file("a.txt.tmp-00000001", b"x", NORMAL)
            .with_file("a.txt.tmp-00000002", b"y", NORMAL);
        let out = save(&mut s, None).unwrap();
        assert!(matches!(out, SaveOutcome::Saved(_)));
        assert_eq!(s.content("a.txt"), Some(AFTER));
        assert_eq!(s.count(Step::CreateTemp), 3);
        // 他人の同名ファイルは触らない
        assert_eq!(s.content("a.txt.tmp-00000001"), Some(&b"x"[..]));
        assert_eq!(s.content("a.txt.tmp-00000002"), Some(&b"y"[..]));
    }

    #[test]
    fn s07_three_collisions_fail() {
        let mut s = existing()
            .with_file("a.txt.tmp-00000001", b"x", NORMAL)
            .with_file("a.txt.tmp-00000002", b"y", NORMAL)
            .with_file("a.txt.tmp-00000003", b"z", NORMAL);
        let e = save(&mut s, None).unwrap_err();
        assert_eq!(e.kind, ErrorKind::AlreadyExists);
        assert_eq!(s.content("a.txt"), Some(BEFORE));
        assert_eq!(s.count(Step::CreateTemp), 3);
        assert_eq!(s.count(Step::Write), 0);
        assert_eq!(
            s.names_with(".tmp-").len(),
            3,
            "foreign files are untouched"
        );
    }

    #[test]
    fn s08_disk_full_on_write() {
        let mut s = existing().failing(Step::Write, 1, 112);
        let e = save(&mut s, None).unwrap_err();
        assert_eq!(e.kind, ErrorKind::DiskFull);
        assert_eq!(s.content("a.txt"), Some(BEFORE));
        assert_eq!(s.names(), vec!["a.txt"], "temp file deleted");
        assert_eq!(s.count(Step::Replace), 0);
    }

    #[test]
    fn s09_flush_failure() {
        let mut s = existing().failing(Step::Flush, 1, 1117);
        let e = save(&mut s, None).unwrap_err();
        assert_eq!(e.kind, ErrorKind::Io);
        assert_eq!(e.code, 1117);
        assert_eq!(s.content("a.txt"), Some(BEFORE));
        assert_eq!(s.names(), vec!["a.txt"]);
        assert_eq!(s.count(Step::Replace), 0);
    }

    #[test]
    fn s09b_close_failure() {
        let mut s = existing().failing(Step::Close, 1, 1117);
        let e = save(&mut s, None).unwrap_err();
        assert_eq!(e.kind, ErrorKind::Io);
        assert_eq!(s.content("a.txt"), Some(BEFORE));
        assert_eq!(s.names(), vec!["a.txt"]);
    }

    #[test]
    fn s10_replace_sharing_violation_locked() {
        let mut s = existing().failing(Step::Replace, 1, 32);
        let e = save(&mut s, None).unwrap_err();
        assert_eq!(e.kind, ErrorKind::Locked);
        assert_eq!(e.code, 32);
        assert!(e.backup.is_none());
        assert_eq!(s.content("a.txt"), Some(BEFORE));
        assert_eq!(s.names(), vec!["a.txt"], "temp deleted");
    }

    #[test]
    fn s11_replace_access_denied() {
        let mut s = existing().failing(Step::Replace, 1, 5);
        let e = save(&mut s, None).unwrap_err();
        assert_eq!(e.kind, ErrorKind::PermissionDenied);
        assert_eq!(s.content("a.txt"), Some(BEFORE));
        assert_eq!(s.names(), vec!["a.txt"], "temp deleted");
    }

    #[test]
    fn s12_metadata_copy_failure_still_saves() {
        let mut s = existing().failing(Step::CopyMetadata, 1, 5);
        let out = save(&mut s, None).unwrap();
        assert!(matches!(out, SaveOutcome::Saved(_)));
        assert_eq!(s.content("a.txt"), Some(AFTER));
        assert_eq!(s.files["a.txt"].attrs, NORMAL, "nothing was copied");
        assert_eq!(s.names(), vec!["a.txt"]);
        assert_eq!(s.count(Step::Replace), 1);
    }

    #[test]
    fn s13_readonly_target_permission_denied() {
        let mut s = ScriptedSteps::new().with_file("a.txt", BEFORE, ARCHIVE | READONLY);
        let e = save(&mut s, None).unwrap_err();
        assert_eq!(e.kind, ErrorKind::PermissionDenied);
        assert_eq!(s.content("a.txt"), Some(BEFORE));
        assert_eq!(s.files["a.txt"].attrs, ARCHIVE | READONLY);
        assert_eq!(s.names(), vec!["a.txt"], "temp deleted");
    }

    #[test]
    fn s14_no_backup_file_after_success() {
        let mut s = existing();
        save(&mut s, None).unwrap();
        assert!(s.names_with(".bak-").is_empty());
        assert!(s.names_with(".tmp-").is_empty());
        assert_eq!(s.count(Step::Delete), 0, "nothing to delete after replace");
        assert!(s.created.iter().all(|n| !n.contains(".bak-")));
    }

    #[test]
    fn s15_temp_delete_failure_keeps_original_error() {
        let mut s = existing()
            .failing(Step::Write, 1, 112)
            .failing(Step::Delete, 1, 5);
        let e = save(&mut s, None).unwrap_err();
        assert_eq!(
            e.kind,
            ErrorKind::DiskFull,
            "original error, not the delete's"
        );
        assert_eq!(s.content("a.txt"), Some(BEFORE));
        assert_eq!(s.names_with(".tmp-").len(), 1, "temp remains");
    }

    #[test]
    fn s16_missing_folder_not_found() {
        let mut s = ScriptedSteps::new();
        s.folder_exists = false;
        let e = save(&mut s, None).unwrap_err();
        assert_eq!(e.kind, ErrorKind::NotFound);
        assert!(!s.folder_exists, "folder is never created");
        assert!(s.files.is_empty());
        assert_eq!(s.count(Step::Write), 0);
    }

    /// 打ち切り点ごとの不変条件（成功する 1 回の実行の変更の数だけ繰り返す）。
    fn abort_everywhere(make: fn() -> ScriptedSteps, before: Option<&[u8]>) {
        let mut probe = make();
        save(&mut probe, None).unwrap();
        let total = probe.effects;
        assert!(total >= 5, "effects counted: {total}");
        for k in 0..=total {
            let mut s = make().abort_after(k);
            let _ = save(&mut s, None);
            assert_invariant(&s, before);
            if k == 0 {
                assert_eq!(s.content("a.txt"), before, "nothing happened yet");
            }
            if k == total {
                assert_eq!(s.content("a.txt"), Some(AFTER), "all effects are done");
            }
        }
    }

    #[test]
    fn s17_abort_at_every_step_existing_target() {
        abort_everywhere(existing, Some(BEFORE));
    }

    #[test]
    fn s17_abort_at_every_step_new_target() {
        abort_everywhere(ScriptedSteps::new, None);
    }

    // ---- 追加の確認 -------------------------------------------------------------------

    #[test]
    fn symlink_target_is_replaced_and_link_is_kept() {
        let mut s = ScriptedSteps::new().with_file("real.txt", BEFORE, NORMAL);
        s.links.insert("link.txt".into(), "real.txt".into());
        let p = s.path("link.txt");
        let out = atomic_save(&mut s, &p, AFTER, None).unwrap();
        assert!(matches!(out, SaveOutcome::Saved(_)));
        assert_eq!(s.content("real.txt"), Some(AFTER));
        assert!(s.links.contains_key("link.txt"), "link is not touched");
        assert!(s.created[0].starts_with("real.txt.tmp-"));
        assert_eq!(s.names(), vec!["real.txt"]);
    }

    #[test]
    fn directory_target_is_rejected() {
        let mut s = ScriptedSteps::new().with_file("a.txt", b"", DIRECTORY);
        let e = save(&mut s, None).unwrap_err();
        assert_eq!(e.kind, ErrorKind::AlreadyExists);
        assert_eq!(s.count(Step::CreateTemp), 0);
    }

    #[test]
    fn unknown_replace_error_cleans_up() {
        let mut s = existing().failing(Step::Replace, 1, 1117);
        let e = save(&mut s, None).unwrap_err();
        assert_eq!(e.kind, ErrorKind::Io);
        assert_eq!(s.content("a.txt"), Some(BEFORE));
        assert_eq!(s.names(), vec!["a.txt"]);
    }

    #[test]
    fn move_new_failure_cleans_up_temp() {
        let mut s = ScriptedSteps::new().failing(Step::MoveNew, 1, 5);
        let e = save(&mut s, None).unwrap_err();
        assert_eq!(e.kind, ErrorKind::PermissionDenied);
        assert!(s.files.is_empty());
    }
}
