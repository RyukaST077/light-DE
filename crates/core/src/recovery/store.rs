//! 退避内容の書き込み・走査・復元（ワーカー側、data-model §2.3）。
//!
//! 書き込み側：`Store::new`・`snapshot_batch`・`remove`・`finish`。復元側：`scan`・`read_entry`・`discard`・
//! `release`（R-09・R-11）。`Store` は `Lane::Io` のワーカーだけが触る（`Arc<Mutex<Store>>`、R-02）。
//!
//! - 自分のフォルダ・ロック・`instance_id` は最初の `snapshot_batch` で作る（A-002、R-03）。作る前の
//!   `new`・`finish` はファイルシステムを呼ばない。
//! - 内容は `BufferSnapshot` のチャンクを連結せずに `write_atomic_parts` へ渡し、ハッシュは同じ順の
//!   増分で計算する（A-021、R-07）。
//! - 目録の正本は `Store` が持つ（A-028）。内容 → 目録（1 回）の順に書く。
//! - 走査（`scan`）は他のフォルダのロックを確保して `claimed` に持つ（他のウィンドウから二重に復元
//!   されない）。ハッシュの確認は走査ではなく `read_entry`（A-007）。core は記録しない：件数・結果を返す。

use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ulide_platform::clock::{iso8601_utc, utc_parts};
use ulide_platform::fs::{Baseline, FsOps, LockClaim, LockHandle};
use ulide_platform::{ErrorKind, PlatformError};

use super::manifest::{MANIFEST_LIMIT, Manifest, SnapshotEntry, parse_manifest, write_manifest};
use crate::buffer::{BufferSnapshot, Eol, FNV_OFFSET, fnv1a, fnv1a_update};

/// 退避フォルダの親（`<データ領域>\recovery`）。
const RECOVERY_DIR: &str = "recovery";
const LOCK_NAME: &str = "lock";
const MANIFEST_NAME: &str = "manifest.toml";

/// 自分のフォルダ（最初の退避で作る）。`lock` を drop すると閉じる。
struct Own {
    id: String,
    dir: PathBuf,
    lock: LockHandle,
}

/// 走査で確保した他のフォルダ（`release` かこの `Store` の drop でロックを閉じる）。
struct Claimed {
    id: String,
    dir: PathBuf,
    lock: Option<LockHandle>,
    app_version: String,
    written_at_ms: u64,
    /// 目録にいま残っているエントリ（内容が合わないものを含む。`discard` で減る）
    entries: Vec<SnapshotEntry>,
    /// まだ処理していない有効な候補の数
    left: usize,
    /// 読めなかったエントリの数（目録の書き直しで失われるので、フォルダは消さない）
    unparsed: u32,
}

/// 復元の候補 1 件（`folder` は `Store` の確保したフォルダの番号）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    pub folder: usize,
    pub entry: SnapshotEntry,
}

/// `scan` の結果。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScanResult {
    /// `saved_at` の古い順
    pub candidates: Vec<Candidate>,
    /// 無効なエントリの数（目録が壊れていれば 1。W-103）
    pub invalid: u32,
    /// 無効なものがあった最初のフォルダ
    pub invalid_dir: Option<PathBuf>,
}

/// `read_entry` の結果（BOM は含まない内容）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Restored {
    pub text: String,
    pub entry: SnapshotEntry,
}

/// `read_entry` の失敗。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RestoreError {
    /// 大きさ・ハッシュ・UTF-8 のどれかが合わない、または内容が無い（W-103。ファイルは残す）
    Invalid,
    Io(PlatformError),
}

/// 退避するタブ 1 つ（UI が O(1) で取った版）。
#[derive(Clone, Debug)]
pub struct SnapItem {
    pub tab_id: u32,
    /// 取得時点の `Buffer::revision`（`Written` で返し、`Schedule::on_written` に渡す）
    pub rev: u64,
    pub snapshot: BufferSnapshot,
    pub meta: EntryMeta,
}

/// 目録に書くタブの属性（data-model §3.4）。
#[derive(Clone, Debug)]
pub struct EntryMeta {
    pub original_path: Option<String>,
    pub display_name: String,
    pub lf_count: u64,
    pub crlf_count: u64,
    pub new_eol: Eol,
    pub new_file: bool,
    pub read_only: bool,
    pub baseline: Option<Baseline>,
}

/// タブ 1 つの書き込みの結果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SnapOutcome {
    Written { tab_id: u32, rev: u64 },
    Failed { tab_id: u32, err: PlatformError },
}

/// `snapshot_batch` の結果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BatchResult {
    /// タブごとの結果（入力の順）と、書き終えた後の目録のエントリ数
    Done(Vec<SnapOutcome>, usize),
    /// 自分のフォルダ・ロックを作れない（W-101。次の機会に再試行する：A-008）
    DirFailed(PlatformError),
}

/// 退避の書き込み側（ワーカー）。
pub struct Store {
    fs: Arc<dyn FsOps>,
    data_dir: Option<PathBuf>,
    app_version: &'static str,
    me: Option<Own>,
    /// 目録の正本
    manifest: Vec<SnapshotEntry>,
    /// 直近の `snapshot_batch` の時刻（`remove` が目録の `written_at` に使う）
    last_ms: u64,
    /// 走査で確保した他のフォルダ（`Candidate::folder` の番号）
    claimed: Vec<Claimed>,
    /// タブごとの書けた最新の revision（revision はタブの中で増えるだけ）。キューに残った古い退避が、
    /// シャットダウンの同期の退避（`session_ending`）の後に新しい内容を上書きしないように、これより古い
    /// 項目は書かない。エントリを消したタブ・フォルダを手放したときは忘れる
    written_rev: Vec<(u32, u64)>,
}

impl Store {
    /// 何も作らない（ファイルシステムを呼ばない）。`data_dir` が `None` なら退避は `DirFailed`。
    pub fn new(fs: Arc<dyn FsOps>, data_dir: Option<PathBuf>, app_version: &'static str) -> Store {
        Store {
            fs,
            data_dir,
            app_version,
            me: None,
            manifest: Vec::new(),
            last_ms: 0,
            claimed: Vec::new(),
            written_rev: Vec::new(),
        }
    }

    /// 自分の `instance_id`（最初の `snapshot_batch` が成功するまで `None`）。
    pub fn instance_id(&self) -> Option<&str> {
        self.me.as_ref().map(|o| o.id.as_str())
    }

    /// 目録のエントリ数。
    pub fn entry_count(&self) -> usize {
        self.manifest.len()
    }

    /// 内容 → 目録（1 回）の順に書く。最初の呼び出しで自分のフォルダ・ロックを作る。
    /// 1 つのタブの失敗は他を止めない。目録は成功したタブだけを更新して 1 回書き、その書き込みが
    /// 失敗したらその回に書いたタブすべてを `Failed` にする（前の目録が残る）。
    /// `items` は読むだけ（`Vec` でも `&Vec`・`&[_]` でもよい：呼び出し側が持ち続けて複製を作らずに済む）。
    pub fn snapshot_batch(&mut self, items: impl AsRef<[SnapItem]>, now_ms: u64) -> BatchResult {
        let all = items.as_ref();
        self.last_ms = now_ms;
        // 既に新しい revision を書いたタブは書かず、書いたものとして返す（古い退避で新しい内容を上書き
        // しない。`Schedule` は書き込み中の revision と違う結果では何もしない）。同じ revision は書き直す
        // （フォルダの作り直しの後など）
        let fresh: Vec<bool> = all
            .iter()
            .map(|it| {
                !self
                    .written_rev
                    .iter()
                    .any(|&(t, r)| t == it.tab_id && r > it.rev)
            })
            .collect();
        let items: Vec<&SnapItem> = all
            .iter()
            .zip(&fresh)
            .filter(|(_, f)| **f)
            .map(|(it, _)| it)
            .collect();
        if items.is_empty() {
            let outcomes = all
                .iter()
                .map(|it| SnapOutcome::Written {
                    tab_id: it.tab_id,
                    rev: it.rev,
                })
                .collect();
            return BatchResult::Done(outcomes, self.manifest.len());
        }
        if let Err(e) = self.ensure_own(now_ms) {
            return BatchResult::DirFailed(e);
        }
        let mut results = self.write_items(&items, now_ms);
        // 自分のフォルダが消えていたら（NotFound）1 回だけ作り直して書き直す（R-03）。
        let vanished = results
            .iter()
            .any(|r| matches!(r, Err(e) if e.kind == ErrorKind::NotFound));
        if vanished {
            self.drop_own();
            if let Err(e) = self.ensure_own(now_ms) {
                return BatchResult::DirFailed(e);
            }
            results = self.write_items(&items, now_ms);
        }

        let mut next = self.manifest.clone();
        for e in results.iter().flatten() {
            match next.iter_mut().find(|x| x.tab_id == e.tab_id) {
                Some(slot) => *slot = e.clone(),
                None => next.push(e.clone()),
            }
        }
        let manifest_err = if results.iter().any(Result::is_ok) {
            match self.write_manifest(&next, now_ms) {
                Ok(()) => {
                    self.manifest = next;
                    None
                }
                Err(e) => Some(e),
            }
        } else {
            None
        };

        if manifest_err.is_none() {
            for (it, r) in items.iter().zip(&results) {
                if r.is_ok() {
                    match self.written_rev.iter_mut().find(|e| e.0 == it.tab_id) {
                        Some(e) => e.1 = e.1.max(it.rev),
                        None => self.written_rev.push((it.tab_id, it.rev)),
                    }
                }
            }
        }
        let mut results = results.into_iter();
        let outcomes = all
            .iter()
            .zip(&fresh)
            .map(
                |(it, f)| match (f.then(|| results.next()).flatten(), &manifest_err) {
                    (None, _) => SnapOutcome::Written {
                        tab_id: it.tab_id,
                        rev: it.rev,
                    },
                    (Some(Ok(_)), None) => SnapOutcome::Written {
                        tab_id: it.tab_id,
                        rev: it.rev,
                    },
                    (Some(Ok(_)), Some(e)) => SnapOutcome::Failed {
                        tab_id: it.tab_id,
                        err: e.clone(),
                    },
                    (Some(Err(err)), _) => SnapOutcome::Failed {
                        tab_id: it.tab_id,
                        err,
                    },
                },
            )
            .collect();
        BatchResult::Done(outcomes, self.manifest.len())
    }

    /// 目録（`tabs` を除く）→ 内容の削除の順。失敗は止めずに数えて返す（記録は呼び出し側：core は
    /// 記録しない）。目録を書けなかったときは内容を消さず（目録が指す内容を残す）、失敗 1 と数える
    /// （メモリの目録は更新済みなので、次の `snapshot_batch` の目録で揃う）。
    /// 返す値は失敗の数（0 なら全部成功）。フォルダを作る前は何もしない。
    pub fn remove(&mut self, tabs: &[u32]) -> usize {
        let Some(dir) = self.me.as_ref().map(|o| o.dir.clone()) else {
            return 0;
        };
        self.written_rev.retain(|e| !tabs.contains(&e.0));
        let before = self.manifest.len();
        self.manifest.retain(|e| !tabs.contains(&e.tab_id));
        if self.manifest.len() != before
            && self.write_manifest(&self.manifest, self.last_ms).is_err()
        {
            return 1;
        }
        let mut failed = 0;
        for t in tabs {
            match self.fs.delete_file(&dir.join(tab_file(*t))) {
                Ok(()) => {}
                Err(e) if e.kind == ErrorKind::NotFound => {}
                Err(_) => failed += 1,
            }
        }
        failed
    }

    /// 終了。`keep=false`：ロックを閉じ、自分のフォルダと空の `recovery\` を消す（失敗は無視）。
    /// `keep=true`：ロックを閉じるだけ（内容・目録は次の起動で復元する）。作っていなければ何もしない。
    pub fn finish(&mut self, keep: bool) {
        self.claimed.clear();
        let Some(own) = self.me.take() else {
            return;
        };
        let Own { dir, lock, .. } = own;
        drop(lock);
        if !keep {
            let _ = self.fs.delete_permanent(&dir);
            if let Some(parent) = dir.parent() {
                let _ = self.fs.remove_dir(parent);
            }
        }
        self.manifest.clear();
    }

    /// `recovery\` の自分以外のフォルダを調べ、異常終了したものを確保して候補を返す
    /// （data-model §2.3.1）。実行中のウィンドウのフォルダには触らない（AC-011）。以前の確保は閉じる。
    pub fn scan(&mut self) -> ScanResult {
        self.claimed.clear();
        let mut res = ScanResult::default();
        let Some(data) = self.data_dir.clone() else {
            return res;
        };
        let recovery = data.join(RECOVERY_DIR);
        let mut names: Vec<String> = Vec::new();
        let _ = self.fs.list_dir(&recovery, &mut |chunk| {
            for e in chunk {
                if e.is_dir
                    && !e.is_reparse
                    && let Ok(n) = e.name.into_string()
                {
                    names.push(n);
                }
            }
        });
        let own_id = self.me.as_ref().map(|o| o.id.clone());
        for name in names {
            if own_id.as_deref() == Some(name.as_str()) {
                continue;
            }
            self.scan_folder(&recovery.join(&name), name, &mut res);
        }
        sort_candidates(&mut res.candidates);
        res
    }

    fn scan_folder(&mut self, dir: &Path, id: String, res: &mut ScanResult) {
        let lock_path = dir.join(LOCK_NAME);
        let lock = match self.fs.try_claim_lock(&lock_path) {
            Ok(LockClaim::Claimed(h)) => h,
            Ok(LockClaim::InUse) | Err(_) => return,
            Ok(LockClaim::Missing) => {
                match self.fs.stat(&dir.join(MANIFEST_NAME)) {
                    Ok(st) if !st.exists => {
                        // 作成途中か空：消すだけ（ロックは作らない：R-03）
                        let _ = self.fs.delete_permanent(dir);
                        return;
                    }
                    Ok(_) => {}
                    Err(_) => return,
                }
                match self.fs.create_lock(&lock_path, b"claimed") {
                    Ok(h) => h,
                    // 他のウィンドウが確保した、または作れない：対象外
                    Err(_) => return,
                }
            }
        };
        let bytes =
            match self
                .fs
                .read_file(&dir.join(MANIFEST_NAME), MANIFEST_LIMIT as u64, &|_, _| {})
            {
                Ok(r) => r.bytes,
                Err(e) if e.kind == ErrorKind::NotFound => {
                    // 目録が無い：空のフォルダ
                    drop(lock);
                    let _ = self.fs.delete_permanent(dir);
                    return;
                }
                Err(_) => {
                    note_invalid(res, dir, 1);
                    return;
                }
            };
        let Ok((manifest, parse_invalid)) = parse_manifest(&bytes, &id) else {
            note_invalid(res, dir, 1);
            return;
        };
        let folder = self.claimed.len();
        let mut valid = Vec::new();
        let mut bad = parse_invalid;
        for e in &manifest.entries {
            match self.fs.stat(&dir.join(tab_file(e.tab_id))) {
                Ok(st) if st.exists && !st.is_dir && st.size == e.byte_len => valid.push(e.clone()),
                _ => bad += 1,
            }
        }
        note_invalid(res, dir, bad);
        if valid.is_empty() {
            if bad == 0 {
                drop(lock);
                let _ = self.fs.delete_permanent(dir);
            }
            return; // 復元できるものが無い。内容は残し、確保は解く
        }
        res.candidates.extend(valid.iter().map(|e| Candidate {
            folder,
            entry: e.clone(),
        }));
        self.claimed.push(Claimed {
            id,
            dir: dir.to_path_buf(),
            lock: Some(lock),
            app_version: manifest.app_version,
            written_at_ms: manifest.written_at_ms,
            left: valid.len(),
            entries: manifest.entries,
            unparsed: parse_invalid,
        });
    }

    /// 候補の内容を読む：`read_file(limit = byte_len)`、大きさ・ハッシュ・UTF-8 の確認（A-007）。
    pub fn read_entry(&mut self, c: &Candidate) -> Result<Restored, RestoreError> {
        let Some(f) = self.claimed.get(c.folder) else {
            return Err(RestoreError::Invalid);
        };
        let path = f.dir.join(tab_file(c.entry.tab_id));
        let read = match self.fs.read_file(&path, c.entry.byte_len, &|_, _| {}) {
            Ok(r) => r,
            Err(e) if matches!(e.kind, ErrorKind::NotFound | ErrorKind::TooLarge) => {
                return Err(RestoreError::Invalid);
            }
            Err(e) => return Err(RestoreError::Io(e)),
        };
        if read.bytes.len() as u64 != c.entry.byte_len || fnv1a(&read.bytes) != c.entry.fnv1a64 {
            return Err(RestoreError::Invalid);
        }
        match String::from_utf8(read.bytes) {
            Ok(text) => Ok(Restored {
                text,
                entry: c.entry.clone(),
            }),
            Err(_) => Err(RestoreError::Invalid),
        }
    }

    /// 候補を破棄する：そのフォルダの目録（エントリを除く）→ 内容の削除の順。
    /// 目録を書けなければ何も変えずに `Err`。内容の削除の失敗は `Err`（目録からは除かれている）。
    pub fn discard(&mut self, c: &Candidate) -> Result<(), PlatformError> {
        let Some(f) = self.claimed.get_mut(c.folder) else {
            return Err(PlatformError::new(ErrorKind::NotFound, 0, None));
        };
        let tab = c.entry.tab_id;
        if f.entries.iter().any(|e| e.tab_id == tab) {
            let text = write_manifest(&Manifest {
                instance_id: f.id.clone(),
                app_version: f.app_version.clone(),
                written_at_ms: f.written_at_ms,
                entries: f
                    .entries
                    .iter()
                    .filter(|e| e.tab_id != tab)
                    .cloned()
                    .collect(),
            });
            self.fs
                .write_atomic_parts(&f.dir.join(MANIFEST_NAME), &[text.as_bytes()])?;
            f.entries.retain(|e| e.tab_id != tab);
            f.left = f.left.saturating_sub(1);
        }
        match self.fs.delete_file(&f.dir.join(tab_file(tab))) {
            Err(e) if e.kind != ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }

    /// 確保したフォルダを手放す：目録が空になったフォルダは削除（失敗は無視。次の起動で再試行）、
    /// ロックを閉じる。何も処理していないフォルダは消さない。
    pub fn release(&mut self) {
        for mut f in std::mem::take(&mut self.claimed) {
            drop(f.lock.take());
            if f.entries.is_empty() && f.left == 0 && f.unparsed == 0 {
                let _ = self.fs.delete_permanent(&f.dir);
            }
        }
    }

    // ------------------------------------------------------------ 内部

    /// 自分のフォルダ・ロックを作る。失敗したら作りかけを消して 1 回だけ作り直す（R-03）。
    fn ensure_own(&mut self, now_ms: u64) -> Result<(), PlatformError> {
        if self.me.is_some() {
            return Ok(());
        }
        let Some(data) = self.data_dir.clone() else {
            return Err(PlatformError::new(ErrorKind::NotFound, 0, None));
        };
        let mut last = None;
        for _ in 0..2 {
            match self.create_own(&data, now_ms) {
                Ok(own) => {
                    self.me = Some(own);
                    self.manifest.clear();
                    return Ok(());
                }
                Err(e) => last = Some(e),
            }
        }
        Err(last.unwrap_or_else(|| PlatformError::new(ErrorKind::Internal, 0, None)))
    }

    fn create_own(&self, data: &Path, now_ms: u64) -> Result<Own, PlatformError> {
        let id = new_instance_id(now_ms);
        let recovery = data.join(RECOVERY_DIR);
        let dir = recovery.join(&id);
        match self.fs.create_dir(&dir) {
            Err(e) if e.kind == ErrorKind::NotFound => {
                // `recovery\`・データ領域が無ければ先に作る（既にあれば良い）。
                match self.fs.create_dir(&recovery) {
                    Err(e) if e.kind == ErrorKind::NotFound => {
                        exists_ok(self.fs.create_dir(data))?;
                        exists_ok(self.fs.create_dir(&recovery))?;
                    }
                    r => exists_ok(r)?,
                }
                self.fs.create_dir(&dir)?;
            }
            r => r?,
        }
        let content = format!("pid={} started={}", std::process::id(), iso8601_utc(now_ms));
        match self
            .fs
            .create_lock(&dir.join(LOCK_NAME), content.as_bytes())
        {
            Ok(lock) => Ok(Own { id, dir, lock }),
            Err(e) => {
                let _ = self.fs.delete_permanent(&dir);
                Err(e)
            }
        }
    }

    /// 自分のフォルダを手放して消す（消えていた場合の作り直し用。失敗は無視）。
    fn drop_own(&mut self) {
        if let Some(own) = self.me.take() {
            let Own { dir, lock, .. } = own;
            drop(lock);
            let _ = self.fs.delete_permanent(&dir);
        }
        self.manifest.clear();
        self.written_rev.clear();
    }

    /// 各タブの内容を書く。入力と同じ順。
    fn write_items(
        &self,
        items: &[&SnapItem],
        now_ms: u64,
    ) -> Vec<Result<SnapshotEntry, PlatformError>> {
        let Some(dir) = self.me.as_ref().map(|o| &o.dir) else {
            return Vec::new();
        };
        items
            .iter()
            .map(|it| {
                // チャンクを配列に集めず、書きながら同じ順でハッシュ・長さを数える（RP6）
                let mut hash = FNV_OFFSET;
                let mut len = 0u64;
                {
                    let mut parts = it.snapshot.chunks().map(str::as_bytes).inspect(|p| {
                        hash = fnv1a_update(hash, p);
                        len += p.len() as u64;
                    });
                    self.fs
                        .write_atomic_stream(&dir.join(tab_file(it.tab_id)), &mut parts)?;
                }
                let m = &it.meta;
                Ok(SnapshotEntry {
                    tab_id: it.tab_id,
                    byte_len: len,
                    fnv1a64: hash,
                    original_path: m.original_path.clone(),
                    display_name: m.display_name.clone(),
                    bom: it.snapshot.bom(),
                    lf_count: m.lf_count,
                    crlf_count: m.crlf_count,
                    new_eol: Some(m.new_eol),
                    new_file: m.new_file,
                    read_only: m.read_only,
                    disk_mtime: m.baseline.map(|b| b.mtime),
                    disk_size: m.baseline.map(|b| b.size),
                    saved_at_ms: now_ms,
                })
            })
            .collect()
    }

    fn write_manifest(&self, entries: &[SnapshotEntry], now_ms: u64) -> Result<(), PlatformError> {
        let Some(own) = &self.me else {
            return Err(PlatformError::new(ErrorKind::Internal, 0, None));
        };
        let text = write_manifest(&Manifest {
            instance_id: own.id.clone(),
            app_version: self.app_version.to_owned(),
            written_at_ms: now_ms,
            entries: entries.to_vec(),
        });
        self.fs
            .write_atomic_parts(&own.dir.join(MANIFEST_NAME), &[text.as_bytes()])
    }
}

/// 無効のエントリを数え、最初のフォルダを覚える。
fn note_invalid(res: &mut ScanResult, dir: &Path, n: u32) {
    res.invalid += n;
    if n > 0 && res.invalid_dir.is_none() {
        res.invalid_dir = Some(dir.to_path_buf());
    }
}

/// 候補を（退避の時刻、フォルダ、タブ）の順に並べる（安定）。候補は多くても数十件なので挿入ソート
/// （標準の安定ソートの型ごとの展開 約 7 KB を exe に足さない：SC-015）。
fn sort_candidates(v: &mut [Candidate]) {
    let key = |c: &Candidate| (c.entry.saved_at_ms, c.folder, c.entry.tab_id);
    for i in 1..v.len() {
        let mut j = i;
        while j > 0 && key(&v[j - 1]) > key(&v[j]) {
            v.swap(j - 1, j);
            j -= 1;
        }
    }
}

fn tab_file(tab_id: u32) -> String {
    format!("tab-{tab_id}.bin")
}

/// `AlreadyExists` は成功とみなす（親フォルダ用）。
fn exists_ok(r: Result<(), PlatformError>) -> Result<(), PlatformError> {
    match r {
        Err(e) if e.kind == ErrorKind::AlreadyExists => Ok(()),
        r => r,
    }
}

/// `<起動時刻 UTC yyyyMMddTHHmmssZ>-<PID>-<乱数 8 桁 16 進>`（00_Data_Common §3.4、A-022）。
/// 乱数は std の `RandomState`（OS の乱数で種を作る）に PID と時刻を入れた下位 32 ビット。
fn new_instance_id(now_ms: u64) -> String {
    let p = utc_parts(now_ms);
    let pid = std::process::id();
    let mut h = RandomState::new().build_hasher();
    h.write_u32(pid);
    h.write_u64(now_ms);
    let rnd = h.finish() as u32;
    format!(
        "{:04}{:02}{:02}T{:02}{:02}{:02}Z-{pid}-{rnd:08x}",
        p.year, p.month, p.day, p.hour, p.minute, p.second
    )
}

#[cfg(test)]
mod tests {
    //! ST01〜ST34（書き込み側・走査・復元・破棄、contracts/core-recovery-errlog.md §3）。
    use std::sync::Mutex;

    use ulide_platform::fake::{FailOp, FakeFs, FakeOp};
    use ulide_platform::fs::{DirEntry, FileRead, FileStat, SaveOutcome};

    use super::*;
    use crate::buffer::{Buffer, fnv1a};
    use crate::recovery::manifest::parse_manifest;

    const DATA: &str = "C:/d/UltraLightIDE";

    /// `FakeFs` を包み、`FsOps` の呼び出し（操作名, 末尾の名前）を順に記録する。`create_dir` は
    /// 指定回数だけ失敗させられる（`FakeFs` に 1 回だけ失敗させる口が無いため）。
    struct Spy {
        inner: Arc<FakeFs>,
        log: Mutex<Vec<(&'static str, String)>>,
        fail_dir: Mutex<(u32, ErrorKind)>,
    }

    impl Spy {
        fn new() -> (Arc<Spy>, Arc<FakeFs>) {
            let fake = Arc::new(FakeFs::new());
            fake.put_dir("C:/d");
            let spy = Arc::new(Spy {
                inner: Arc::clone(&fake),
                log: Mutex::new(Vec::new()),
                fail_dir: Mutex::new((0, ErrorKind::Io)),
            });
            (spy, fake)
        }
        fn rec(&self, op: &'static str, p: &Path) {
            let name = p
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            self.log.lock().unwrap().push((op, name));
        }
        /// 呼び出しの記録（`create_dir` は 1 つにまとめる）。
        fn calls(&self) -> Vec<String> {
            let mut out: Vec<String> = Vec::new();
            for (op, name) in self.log.lock().unwrap().iter() {
                let s = if *op == "create_dir" {
                    "create_dir".to_owned()
                } else {
                    format!("{op} {name}")
                };
                if out.last() != Some(&s) {
                    out.push(s);
                }
            }
            out
        }
        fn clear(&self) {
            self.log.lock().unwrap().clear();
        }
        fn fail_create_dir(&self, times: u32, kind: ErrorKind) {
            *self.fail_dir.lock().unwrap() = (times, kind);
        }
    }

    impl FsOps for Spy {
        fn read_file(
            &self,
            p: &Path,
            limit: u64,
            progress: &dyn Fn(u64, u64),
        ) -> Result<FileRead, PlatformError> {
            self.inner.read_file(p, limit, progress)
        }
        fn stat(&self, p: &Path) -> Result<FileStat, PlatformError> {
            self.inner.stat(p)
        }
        fn write_atomic(
            &self,
            p: &Path,
            bytes: &[u8],
            expected: Option<Baseline>,
        ) -> Result<SaveOutcome, PlatformError> {
            self.inner.write_atomic(p, bytes, expected)
        }
        fn list_dir(
            &self,
            p: &Path,
            chunk: &mut dyn FnMut(Vec<DirEntry>),
        ) -> Result<(), PlatformError> {
            self.inner.list_dir(p, chunk)
        }
        fn create_dir(&self, p: &Path) -> Result<(), PlatformError> {
            self.rec("create_dir", p);
            {
                let mut f = self.fail_dir.lock().unwrap();
                if f.0 > 0 {
                    f.0 -= 1;
                    return Err(PlatformError::new(f.1, 0, Some(p.to_path_buf())));
                }
            }
            self.inner.create_dir(p)
        }
        fn delete_permanent(&self, p: &Path) -> Result<(), PlatformError> {
            self.rec("delete_permanent", p);
            self.inner.delete_permanent(p)
        }
        fn delete_file(&self, p: &Path) -> Result<(), PlatformError> {
            self.rec("delete_file", p);
            self.inner.delete_file(p)
        }
        fn remove_dir(&self, p: &Path) -> Result<(), PlatformError> {
            self.rec("remove_dir", p);
            self.inner.remove_dir(p)
        }
        fn write_atomic_stream(
            &self,
            p: &Path,
            parts: &mut dyn Iterator<Item = &[u8]>,
        ) -> Result<(), PlatformError> {
            self.rec("write", p);
            self.inner.write_atomic_stream(p, parts)
        }
        fn create_lock(&self, p: &Path, content: &[u8]) -> Result<LockHandle, PlatformError> {
            self.rec("create_lock", p);
            self.inner.create_lock(p, content)
        }
        fn try_claim_lock(&self, p: &Path) -> Result<LockClaim, PlatformError> {
            self.rec("try_claim_lock", p);
            self.inner.try_claim_lock(p)
        }
    }

    fn setup() -> (Arc<Spy>, Arc<FakeFs>, Store) {
        let (spy, fake) = Spy::new();
        let store = Store::new(
            Arc::clone(&spy) as Arc<dyn FsOps>,
            Some(PathBuf::from(DATA)),
            "0.1.0",
        );
        (spy, fake, store)
    }

    fn meta() -> EntryMeta {
        EntryMeta {
            original_path: Some("C:/w/a.txt".to_owned()),
            display_name: "a.txt".to_owned(),
            lf_count: 0,
            crlf_count: 0,
            new_eol: Eol::Lf,
            new_file: false,
            read_only: false,
            baseline: Some(Baseline { mtime: 5, size: 7 }),
        }
    }

    fn snap(tab: u32, text: &str) -> SnapItem {
        SnapItem {
            tab_id: tab,
            rev: u64::from(tab) * 10,
            snapshot: Buffer::from_text(text, Eol::Lf).snapshot(),
            meta: meta(),
        }
    }

    fn done(r: BatchResult) -> (Vec<SnapOutcome>, usize) {
        match r {
            BatchResult::Done(o, n) => (o, n),
            BatchResult::DirFailed(e) => panic!("DirFailed: {e:?}"),
        }
    }

    fn own_dir(store: &Store) -> PathBuf {
        PathBuf::from(DATA)
            .join("recovery")
            .join(store.instance_id().expect("instance_id"))
    }

    fn read_manifest(fake: &FakeFs, store: &Store) -> Manifest {
        let bytes = fake
            .get(&own_dir(store).join("manifest.toml"))
            .expect("manifest.toml");
        parse_manifest(&bytes, store.instance_id().unwrap())
            .unwrap()
            .0
    }

    fn written(tab_id: u32) -> SnapOutcome {
        SnapOutcome::Written {
            tab_id,
            rev: u64::from(tab_id) * 10,
        }
    }

    #[test]
    fn st01_new_makes_no_calls() {
        let (spy, fake, store) = setup();
        assert!(spy.calls().is_empty());
        assert!(!fake.exists(Path::new(DATA)));
        assert!(store.instance_id().is_none());
    }

    #[test]
    fn st02_first_batch_creates_folder_lock_content_manifest() {
        let (spy, fake, mut store) = setup();
        let (out, n) = done(store.snapshot_batch(vec![snap(1, "abc")], 1_000));
        assert_eq!(out, vec![written(1)]);
        assert_eq!(n, 1);
        let dir = own_dir(&store);
        assert_eq!(fake.get(&dir.join("tab-1.bin")).unwrap(), b"abc");
        assert!(fake.is_locked(&dir.join("lock")), "ロックは開いたまま");
        assert_eq!(
            spy.calls(),
            [
                "create_dir",
                "create_lock lock",
                "write tab-1.bin",
                "write manifest.toml"
            ]
        );
        let m = read_manifest(&fake, &store);
        assert_eq!(m.entries.len(), 1);
        let e = &m.entries[0];
        assert_eq!((e.tab_id, e.byte_len, e.fnv1a64), (1, 3, fnv1a(b"abc")));
        assert_eq!(e.disk_mtime, Some(5));
        assert_eq!(e.disk_size, Some(7));
        assert_eq!(e.saved_at_ms, 1_000);
        assert_eq!(e.new_eol, Some(Eol::Lf));
        assert_eq!(m.written_at_ms, 1_000);
    }

    #[test]
    fn st03_bom_is_not_in_content() {
        let (_spy, fake, mut store) = setup();
        let item = SnapItem {
            tab_id: 1,
            rev: 10,
            snapshot: Buffer::from_restored("abc".to_owned(), true, Eol::Lf).snapshot(),
            meta: meta(),
        };
        done(store.snapshot_batch(vec![item], 1));
        assert_eq!(
            fake.get(&own_dir(&store).join("tab-1.bin")).unwrap(),
            b"abc"
        );
        let e = &read_manifest(&fake, &store).entries[0];
        assert!(e.bom);
        assert_eq!(e.byte_len, 3);
    }

    #[test]
    fn st04_two_tabs_contents_then_one_manifest() {
        let (spy, fake, mut store) = setup();
        let (out, n) = done(store.snapshot_batch(vec![snap(1, "a"), snap(2, "bb")], 1));
        assert_eq!(out, vec![written(1), written(2)]);
        assert_eq!(n, 2);
        let tail: Vec<String> = spy.calls().into_iter().skip(2).collect();
        assert_eq!(
            tail,
            ["write tab-1.bin", "write tab-2.bin", "write manifest.toml"]
        );
        assert_eq!(read_manifest(&fake, &store).entries.len(), 2);
    }

    #[test]
    fn st05_second_batch_reuses_folder() {
        let (spy, fake, mut store) = setup();
        done(store.snapshot_batch(vec![snap(1, "abc")], 1));
        let id = store.instance_id().unwrap().to_owned();
        spy.clear();
        let (out, n) = done(store.snapshot_batch(vec![snap(1, "abcd")], 2));
        assert_eq!(out, vec![written(1)]);
        assert_eq!(n, 1, "同じタブは置き換える");
        assert_eq!(spy.calls(), ["write tab-1.bin", "write manifest.toml"]);
        assert_eq!(store.instance_id(), Some(id.as_str()));
        assert_eq!(
            fake.get(&own_dir(&store).join("tab-1.bin")).unwrap(),
            b"abcd"
        );
        let m = read_manifest(&fake, &store);
        assert_eq!((m.entries.len(), m.entries[0].byte_len), (1, 4));
    }

    #[test]
    fn st05b_older_revision_queued_behind_a_newer_write_is_skipped() {
        // シャットダウンの同期の退避（rev 12）の後に、キューに残っていた古い退避（rev 10）が来る
        let (spy, fake, mut store) = setup();
        let mut new = snap(1, "new");
        new.rev = 12;
        done(store.snapshot_batch(vec![new], 2));
        spy.clear();
        let mut old = snap(1, "old");
        old.rev = 10;
        let (out, n) = done(store.snapshot_batch(vec![old, snap(2, "b")], 3));
        assert_eq!(
            out,
            vec![SnapOutcome::Written { tab_id: 1, rev: 10 }, written(2)],
            "古い項目は書いたものとして返す"
        );
        assert_eq!(n, 2);
        assert_eq!(spy.calls(), ["write tab-2.bin", "write manifest.toml"]);
        let dir = own_dir(&store);
        assert_eq!(fake.get(&dir.join("tab-1.bin")).unwrap(), b"new");
        let e1 = read_manifest(&fake, &store)
            .entries
            .into_iter()
            .find(|e| e.tab_id == 1)
            .unwrap();
        assert_eq!((e1.byte_len, e1.fnv1a64), (3, fnv1a(b"new")));
        // 古い項目だけのまとまりは何も書かない
        spy.clear();
        let mut old = snap(1, "old");
        old.rev = 11;
        let (out, _) = done(store.snapshot_batch(vec![old], 4));
        assert_eq!(out, vec![SnapOutcome::Written { tab_id: 1, rev: 11 }]);
        assert!(spy.calls().is_empty());
        // エントリを消したら忘れる（その後の項目は書く）
        store.remove(&[1]);
        let mut again = snap(1, "again");
        again.rev = 5;
        done(store.snapshot_batch(vec![again], 5));
        assert_eq!(fake.get(&dir.join("tab-1.bin")).unwrap(), b"again");
    }

    #[test]
    fn st06_instance_id_shape_and_lock_content() {
        let (_spy, fake, mut store) = setup();
        // 任意の時刻
        let now = 1_795_742_625_000;
        done(store.snapshot_batch(vec![snap(1, "x")], now));
        let id = store.instance_id().unwrap();
        let (stamp, rest) = id.split_once('-').unwrap();
        let (pid, rnd) = rest.split_once('-').unwrap();
        assert!(stamp.len() == 16 && stamp.ends_with('Z') && stamp.as_bytes()[8] == b'T');
        assert!(stamp[..8].bytes().all(|b| b.is_ascii_digit()));
        assert!(stamp[9..15].bytes().all(|b| b.is_ascii_digit()));
        assert_eq!(pid, std::process::id().to_string());
        assert!(
            rnd.len() == 8
                && rnd
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        );
        let lock = fake.get(&own_dir(&store).join("lock")).unwrap();
        let lock = String::from_utf8(lock).unwrap();
        assert_eq!(
            lock,
            format!("pid={} started={}", std::process::id(), iso8601_utc(now))
        );
        // 別の `Store` は別の ID
        let (_s2, _f2, mut other) = setup();
        done(other.snapshot_batch(vec![snap(1, "x")], now));
        assert_ne!(other.instance_id(), Some(id));
    }

    #[test]
    fn st07_large_tab_is_not_concatenated() {
        let (_spy, fake, mut store) = setup();
        let mut text = String::with_capacity(10 << 20);
        let mut i = 0u32;
        while text.len() < (10 << 20) {
            text.push_str(&format!("line {i} あいうえお\n"));
            i += 1;
        }
        let item = snap(1, &text);
        let chunks = item.snapshot.chunks().count();
        assert!(chunks > 1);
        done(store.snapshot_batch(vec![item], 1));
        let tab = own_dir(&store).join("tab-1.bin");
        let counts = fake.part_counts();
        let (_, parts) = counts.iter().find(|(p, _)| *p == tab).unwrap();
        assert_eq!(*parts, chunks);
        let e = &read_manifest(&fake, &store).entries[0];
        assert_eq!(e.fnv1a64, fnv1a(text.as_bytes()));
        assert_eq!(e.byte_len, text.len() as u64);
    }

    #[test]
    fn st08_create_dir_fails_once_then_recreates() {
        let (spy, fake, mut store) = setup();
        spy.fail_create_dir(1, ErrorKind::Io);
        let (out, _) = done(store.snapshot_batch(vec![snap(1, "abc")], 1));
        assert_eq!(out, vec![written(1)]);
        assert_eq!(
            fake.get(&own_dir(&store).join("tab-1.bin")).unwrap(),
            b"abc"
        );
    }

    #[test]
    fn st08b_lock_fails_once_cleans_and_recreates() {
        let (_spy, fake, mut store) = setup();
        fake.fail_next(FailOp::CreateLock, ErrorKind::Io);
        let (out, _) = done(store.snapshot_batch(vec![snap(1, "abc")], 1));
        assert_eq!(out, vec![written(1)]);
        let recovery = PathBuf::from(DATA).join("recovery");
        // 作りかけのフォルダは残らず、自分のフォルダだけがある
        let mut names = Vec::new();
        fake.list_dir(&recovery, &mut |c| {
            names.extend(c.into_iter().map(|e| e.name.to_string_lossy().into_owned()));
        })
        .unwrap();
        assert_eq!(names, [store.instance_id().unwrap()]);
    }

    #[test]
    fn st09_create_dir_keeps_failing() {
        let (spy, fake, mut store) = setup();
        spy.fail_create_dir(u32::MAX, ErrorKind::PermissionDenied);
        match store.snapshot_batch(vec![snap(1, "abc")], 1) {
            BatchResult::DirFailed(e) => assert_eq!(e.kind, ErrorKind::PermissionDenied),
            other => panic!("{other:?}"),
        }
        assert!(!fake.exists(Path::new(DATA)), "ディスクに何も残らない");
        assert!(store.instance_id().is_none());
        // 次の機会に再試行して作れる（A-008）
        spy.fail_create_dir(0, ErrorKind::Io);
        let (out, _) = done(store.snapshot_batch(vec![snap(1, "abc")], 2));
        assert_eq!(out, vec![written(1)]);
    }

    #[test]
    fn st09b_lock_denied_leaves_nothing_in_own_folder() {
        let (_spy, fake, mut store) = setup();
        fake.deny_write(DATA);
        match store.snapshot_batch(vec![snap(1, "abc")], 1) {
            BatchResult::DirFailed(e) => assert_eq!(e.kind, ErrorKind::PermissionDenied),
            other => panic!("{other:?}"),
        }
        let recovery = PathBuf::from(DATA).join("recovery");
        let mut n = 0;
        fake.list_dir(&recovery, &mut |c| n += c.len()).unwrap();
        assert_eq!(n, 0, "作りかけのフォルダは消す");
        fake.allow_write(Path::new(DATA));
        let (out, _) = done(store.snapshot_batch(vec![snap(1, "abc")], 2));
        assert_eq!(out, vec![written(1)]);
    }

    #[test]
    fn st09c_no_data_dir_is_dir_failed() {
        let (spy, _fake) = Spy::new();
        let mut store = Store::new(spy as Arc<dyn FsOps>, None, "0.1.0");
        assert!(matches!(
            store.snapshot_batch(vec![snap(1, "a")], 1),
            BatchResult::DirFailed(_)
        ));
    }

    #[test]
    fn st10_one_content_failure_does_not_stop_others() {
        let (_spy, fake, mut store) = setup();
        // 先にタブ 9 を退避しておく
        done(store.snapshot_batch(vec![snap(9, "z")], 1));
        fake.fail_next(FailOp::WriteParts, ErrorKind::Io); // 先頭の書き込み（tab-2）だけ失敗させる
        let (out, n) = done(store.snapshot_batch(vec![snap(2, "bb"), snap(1, "a")], 2));
        assert!(
            matches!(&out[0], SnapOutcome::Failed { tab_id: 2, err } if err.kind == ErrorKind::Io)
        );
        assert_eq!(out[1], written(1));
        assert_eq!(n, 2, "9 と 1 だけ。失敗した 2 は目録に入らない");
        let ids: Vec<u32> = read_manifest(&fake, &store)
            .entries
            .iter()
            .map(|e| e.tab_id)
            .collect();
        assert_eq!(ids, [9, 1]);
    }

    #[test]
    fn st10b_disk_full_on_second_tab() {
        let (_spy, fake, mut store) = setup();
        let dir_probe = {
            done(store.snapshot_batch(vec![snap(7, "q")], 1));
            own_dir(&store)
        };
        fake.inject_write_error(dir_probe.join("tab-2.bin"), Some(ErrorKind::DiskFull));
        let (out, _) = done(store.snapshot_batch(vec![snap(1, "a"), snap(2, "b")], 2));
        assert_eq!(out[0], written(1));
        assert!(
            matches!(&out[1], SnapOutcome::Failed { tab_id: 2, err } if err.kind == ErrorKind::DiskFull)
        );
        let ids: Vec<u32> = read_manifest(&fake, &store)
            .entries
            .iter()
            .map(|e| e.tab_id)
            .collect();
        assert_eq!(ids, [7, 1]);
    }

    #[test]
    fn st11_manifest_failure_fails_all_and_keeps_old_manifest() {
        let (_spy, fake, mut store) = setup();
        done(store.snapshot_batch(vec![snap(1, "a")], 1));
        let before = fake.get(&own_dir(&store).join("manifest.toml")).unwrap();
        // 内容 2 回の後の 3 回目（目録）の書き込みを失敗させる
        fake.inject_write_error(
            own_dir(&store).join("manifest.toml"),
            Some(ErrorKind::DiskFull),
        );
        let (out, n) = done(store.snapshot_batch(vec![snap(1, "aa"), snap(2, "b")], 2));
        assert!(out.iter().all(
            |o| matches!(o, SnapOutcome::Failed { err, .. } if err.kind == ErrorKind::DiskFull)
        ));
        assert_eq!(out.len(), 2);
        assert_eq!(n, 1, "メモリの目録は前のまま");
        assert_eq!(
            fake.get(&own_dir(&store).join("manifest.toml")).unwrap(),
            before
        );
        // 次の成功で揃う
        fake.inject_write_error(own_dir(&store).join("manifest.toml"), None);
        let (out, n) = done(store.snapshot_batch(vec![snap(1, "aa"), snap(2, "b")], 3));
        assert_eq!(out, vec![written(1), written(2)]);
        assert_eq!(n, 2);
    }

    #[test]
    fn st11b_vanished_folder_is_recreated_once() {
        let (_spy, fake, mut store) = setup();
        done(store.snapshot_batch(vec![snap(1, "a")], 1));
        let old = store.instance_id().unwrap().to_owned();
        fake.fail_next(FailOp::WriteParts, ErrorKind::NotFound);
        let (out, n) = done(store.snapshot_batch(vec![snap(1, "aa")], 2));
        assert_eq!(out, vec![written(1)]);
        assert_eq!(n, 1);
        assert_ne!(store.instance_id(), Some(old.as_str()));
        assert_eq!(fake.get(&own_dir(&store).join("tab-1.bin")).unwrap(), b"aa");
    }

    #[test]
    fn st12_remove_manifest_first_then_content() {
        let (spy, fake, mut store) = setup();
        done(store.snapshot_batch(vec![snap(1, "a"), snap(2, "b")], 1));
        spy.clear();
        assert_eq!(store.remove(&[1]), 0);
        assert_eq!(
            spy.calls(),
            ["write manifest.toml", "delete_file tab-1.bin"]
        );
        let dir = own_dir(&store);
        assert!(fake.get(&dir.join("tab-1.bin")).is_none());
        assert!(fake.get(&dir.join("tab-2.bin")).is_some());
        let ids: Vec<u32> = read_manifest(&fake, &store)
            .entries
            .iter()
            .map(|e| e.tab_id)
            .collect();
        assert_eq!(ids, [2]);
        assert_eq!(store.entry_count(), 1);
    }

    #[test]
    fn st12b_remove_failures_are_counted_not_fatal() {
        let (_spy, fake, mut store) = setup();
        done(store.snapshot_batch(vec![snap(1, "a"), snap(2, "b")], 1));
        fake.fail_next(FailOp::DeleteFile, ErrorKind::PermissionDenied);
        assert_eq!(store.remove(&[1, 2]), 1);
        // 無い内容は失敗に数えない
        assert_eq!(store.remove(&[1, 3]), 0);
    }

    #[test]
    fn st13_empty_manifest_is_written_and_folder_stays() {
        let (_spy, fake, mut store) = setup();
        done(store.snapshot_batch(vec![snap(1, "a")], 1));
        assert_eq!(store.remove(&[1]), 0);
        let m = read_manifest(&fake, &store);
        assert!(m.entries.is_empty());
        assert!(fake.is_locked(&own_dir(&store).join("lock")));
    }

    #[test]
    fn st14_finish_false_deletes_folder_and_empty_recovery() {
        let (_spy, fake, mut store) = setup();
        done(store.snapshot_batch(vec![snap(1, "a")], 1));
        let dir = own_dir(&store);
        store.finish(false);
        assert!(!fake.exists(&dir));
        assert!(!fake.exists(&PathBuf::from(DATA).join("recovery")));
        assert!(store.instance_id().is_none());
    }

    #[test]
    fn st15_finish_false_keeps_other_folders() {
        let (_spy, fake, mut store) = setup();
        done(store.snapshot_batch(vec![snap(1, "a")], 1));
        let other = PathBuf::from(DATA).join("recovery").join("OTHER");
        fake.put(other.join("manifest.toml"), "x");
        let dir = own_dir(&store);
        store.finish(false);
        assert!(!fake.exists(&dir));
        assert!(fake.exists(&other.join("manifest.toml")));
    }

    #[test]
    fn st16_finish_true_closes_lock_only() {
        let (_spy, fake, mut store) = setup();
        done(store.snapshot_batch(vec![snap(1, "a")], 1));
        let dir = own_dir(&store);
        store.finish(true);
        assert!(!fake.is_locked(&dir.join("lock")));
        assert!(fake.get(&dir.join("lock")).is_some());
        assert!(fake.get(&dir.join("tab-1.bin")).is_some());
        assert!(fake.get(&dir.join("manifest.toml")).is_some());
    }

    #[test]
    fn st17_finish_without_folder_makes_no_calls() {
        let (spy, _fake, mut store) = setup();
        store.finish(false);
        store.finish(true);
        assert!(spy.calls().is_empty());
        assert_eq!(store.remove(&[1]), 0);
        assert!(spy.calls().is_empty());
    }

    // ------------------------------------------------ ST18〜ST34（走査・読み込み・破棄・解放）

    fn recovery() -> PathBuf {
        PathBuf::from(DATA).join("recovery")
    }

    /// 内容 `bytes`（タブ `tab`、退避時刻 `saved`）の目録のエントリ。
    fn entry(tab: u32, bytes: &[u8], saved: u64) -> SnapshotEntry {
        SnapshotEntry {
            tab_id: tab,
            byte_len: bytes.len() as u64,
            fnv1a64: fnv1a(bytes),
            original_path: Some(format!("C:/w/{tab}.txt")),
            display_name: format!("{tab}.txt"),
            bom: false,
            lf_count: 0,
            crlf_count: 0,
            new_eol: Some(Eol::Lf),
            new_file: false,
            read_only: false,
            disk_mtime: Some(5),
            disk_size: Some(7),
            saved_at_ms: saved,
        }
    }

    /// 異常終了したフォルダを直接置く（`lock`・目録・各内容）。ロックは開いていない。
    fn plant(fake: &FakeFs, id: &str, files: &[(u32, &[u8], u64)]) -> PathBuf {
        let dir = recovery().join(id);
        fake.put(dir.join("lock"), "pid=1");
        let entries = files
            .iter()
            .map(|(t, b, s)| {
                fake.put(dir.join(format!("tab-{t}.bin")), *b);
                entry(*t, b, *s)
            })
            .collect();
        let text = write_manifest(&Manifest {
            instance_id: id.to_owned(),
            app_version: "0.1.0".to_owned(),
            written_at_ms: 9,
            entries,
        });
        fake.put(dir.join("manifest.toml"), text);
        dir
    }

    fn scanner(fake: &Arc<FakeFs>) -> Store {
        Store::new(
            Arc::clone(fake) as Arc<dyn FsOps>,
            Some(PathBuf::from(DATA)),
            "0.1.0",
        )
    }

    fn tabs(r: &ScanResult) -> Vec<u32> {
        r.candidates.iter().map(|c| c.entry.tab_id).collect()
    }

    #[test]
    fn st18_scan_skips_running_and_own_takes_crashed() {
        let (_spy, fake, mut store) = setup();
        done(store.snapshot_batch(vec![snap(1, "own")], 1));
        let a = plant(&fake, "A", &[(1, b"a", 10)]);
        fake.set_locked(&a.join("lock"), true); // 実行中のウィンドウ
        let b = plant(&fake, "B", &[(1, b"b1", 20), (2, b"b2", 30)]);
        let manifest_a = fake.get(&a.join("manifest.toml")).unwrap();
        let r = store.scan();
        assert_eq!(tabs(&r), [1, 2]);
        assert_eq!((r.invalid, r.invalid_dir), (0, None));
        assert!(fake.is_locked(&a.join("lock")), "A のロックはそのまま");
        assert_eq!(fake.get(&a.join("manifest.toml")).unwrap(), manifest_a);
        assert!(fake.get(&a.join("tab-1.bin")).is_some());
        assert!(fake.is_locked(&b.join("lock")), "B は確保したまま");
        assert!(fake.is_locked(&own_dir(&store).join("lock")));
        assert!(fake.get(&own_dir(&store).join("tab-1.bin")).is_some());
    }

    #[test]
    fn st19_second_store_sees_claimed_folder_as_in_use() {
        let (_spy, fake, mut s1) = setup();
        let b = plant(&fake, "B", &[(1, b"x", 1)]);
        assert_eq!(s1.scan().candidates.len(), 1);
        let mut s2 = scanner(&fake);
        let r = s2.scan();
        assert!(r.candidates.is_empty());
        assert_eq!(r.invalid, 0);
        assert!(fake.is_locked(&b.join("lock")));
        // 手放せば次は取れる
        s1.release();
        assert_eq!(s2.scan().candidates.len(), 1);
    }

    #[test]
    fn st20_missing_lock_with_manifest_is_created_and_claimed() {
        let (spy, fake, mut store) = setup();
        let b = plant(&fake, "B", &[(1, b"x", 1)]);
        fake.remove(&b.join("lock"));
        let r = store.scan();
        assert_eq!(tabs(&r), [1]);
        assert!(fake.is_locked(&b.join("lock")));
        assert!(spy.calls().contains(&"create_lock lock".to_owned()));
    }

    #[test]
    fn st20b_missing_lock_already_created_by_another_is_skipped() {
        let (_spy, fake, mut store) = setup();
        let b = plant(&fake, "B", &[(1, b"x", 1)]);
        fake.remove(&b.join("lock"));
        // `try_claim_lock` と `create_lock` の間に他のウィンドウが作ったことにする
        fake.fail_next(FailOp::CreateLock, ErrorKind::AlreadyExists);
        let r = store.scan();
        assert!(r.candidates.is_empty());
        assert_eq!(r.invalid, 0);
        assert!(fake.get(&b.join("manifest.toml")).is_some());
    }

    #[test]
    fn st21_no_lock_no_manifest_is_deleted() {
        let (spy, fake, mut store) = setup();
        let x = recovery().join("X");
        fake.put_dir(&x);
        let r = store.scan();
        assert!(r.candidates.is_empty());
        assert!(!fake.exists(&x));
        assert!(spy.calls().contains(&"delete_permanent X".to_owned()));
        assert!(!spy.calls().contains(&"create_lock lock".to_owned()));
    }

    #[test]
    fn st22_claimed_without_manifest_is_deleted() {
        let (_spy, fake, mut store) = setup();
        let b = plant(&fake, "B", &[(1, b"x", 1)]);
        fake.remove(&b.join("manifest.toml"));
        let r = store.scan();
        assert!(r.candidates.is_empty());
        assert!(!fake.exists(&b));
    }

    #[test]
    fn st23_broken_manifest_is_invalid_and_kept() {
        let (_spy, fake, mut store) = setup();
        let b = plant(&fake, "B", &[(1, b"x", 1)]);
        fake.put(b.join("manifest.toml"), "instance_id = \"B");
        let r = store.scan();
        assert!(r.candidates.is_empty());
        assert_eq!((r.invalid, r.invalid_dir), (1, Some(b.clone())));
        assert!(fake.get(&b.join("tab-1.bin")).is_some());
        assert!(fake.get(&b.join("manifest.toml")).is_some());
        assert!(!fake.is_locked(&b.join("lock")), "確保を解く");
        // 目録の `instance_id` がフォルダ名と違うのも同じ
        let c = plant(&fake, "C", &[(1, b"x", 1)]);
        let text = fake.get(&c.join("manifest.toml")).unwrap();
        fake.put(
            c.join("manifest.toml"),
            String::from_utf8(text).unwrap().replace("\"C\"", "\"Z\""),
        );
        fake.put(b.join("manifest.toml"), "");
        let r = store.scan();
        assert_eq!(r.invalid, 2);
        assert!(!fake.is_locked(&c.join("lock")));
    }

    #[test]
    fn st24_wrong_size_or_missing_content_is_invalid_others_remain() {
        let (_spy, fake, mut store) = setup();
        let b = plant(
            &fake,
            "B",
            &[(1, b"aaa", 1), (2, b"bbb", 2), (3, b"ccc", 3)],
        );
        fake.put(b.join("tab-1.bin"), "aaaa"); // 大きさが違う
        fake.remove(&b.join("tab-2.bin")); // 無い
        let r = store.scan();
        assert_eq!(tabs(&r), [3]);
        assert_eq!((r.invalid, r.invalid_dir), (2, Some(b.clone())));
        assert!(fake.is_locked(&b.join("lock")));
        assert!(fake.get(&b.join("tab-1.bin")).is_some(), "消さない");
        // 有効が 0 で無効だけのフォルダは確保を解き、内容は残す
        let c = plant(&fake, "C", &[(1, b"x", 1)]);
        fake.remove(&c.join("tab-1.bin"));
        let mut other = scanner(&fake);
        let r = other.scan();
        assert_eq!((r.candidates.len(), r.invalid), (0, 1));
        assert_eq!(r.invalid_dir, Some(c.clone()));
        assert!(!fake.is_locked(&c.join("lock")));
        assert!(fake.get(&c.join("manifest.toml")).is_some());
    }

    #[test]
    fn st25_candidates_are_oldest_first_across_folders() {
        let (_spy, fake, mut store) = setup();
        plant(&fake, "A", &[(1, b"a", 2_000), (2, b"b", 3_000)]);
        plant(&fake, "B", &[(1, b"c", 1_000), (2, b"d", 2_500)]);
        let r = store.scan();
        let order: Vec<u64> = r.candidates.iter().map(|c| c.entry.saved_at_ms).collect();
        assert_eq!(order, [1_000, 2_000, 2_500, 3_000]);
        assert_ne!(r.candidates[0].folder, r.candidates[1].folder);
    }

    #[test]
    fn st26_no_valid_no_invalid_deletes_folder_and_closes_lock() {
        let (_spy, fake, mut store) = setup();
        let b = plant(&fake, "B", &[]);
        let r = store.scan();
        assert_eq!(r, ScanResult::default());
        assert!(!fake.exists(&b));
    }

    #[test]
    fn st26b_scan_without_recovery_dir_is_empty() {
        let (_spy, _fake, mut store) = setup();
        assert_eq!(store.scan(), ScanResult::default());
        let mut none = Store::new(Arc::new(FakeFs::new()), None, "0.1.0");
        assert_eq!(none.scan(), ScanResult::default());
    }

    #[test]
    fn st27_read_entry_returns_text_and_entry() {
        let (_spy, fake, mut store) = setup();
        plant(&fake, "B", &[(1, "あいう\nabc".as_bytes(), 1)]);
        let r = store.scan();
        let got = store.read_entry(&r.candidates[0]).unwrap();
        assert_eq!(got.text, "あいう\nabc");
        assert_eq!(got.entry, r.candidates[0].entry);
    }

    #[test]
    fn st28_read_entry_hash_mismatch_is_invalid_and_file_stays() {
        let (_spy, fake, mut store) = setup();
        let b = plant(&fake, "B", &[(1, b"abc", 1)]);
        let r = store.scan(); // 大きさだけ見るので走査は通る（A-007）
        assert_eq!(r.candidates.len(), 1);
        fake.put(b.join("tab-1.bin"), "abd");
        assert_eq!(
            store.read_entry(&r.candidates[0]),
            Err(RestoreError::Invalid)
        );
        assert_eq!(fake.get(&b.join("tab-1.bin")).unwrap(), b"abd");
    }

    #[test]
    fn st28b_read_entry_size_changed_or_vanished_is_invalid_io_is_io() {
        let (_spy, fake, mut store) = setup();
        let b = plant(&fake, "B", &[(1, b"abc", 1)]);
        let r = store.scan();
        let c = &r.candidates[0];
        fake.put(b.join("tab-1.bin"), "abcdef"); // 走査の後に大きくなった
        assert_eq!(store.read_entry(c), Err(RestoreError::Invalid));
        fake.put(b.join("tab-1.bin"), "ab"); // 小さくなった
        assert_eq!(store.read_entry(c), Err(RestoreError::Invalid));
        fake.remove(&b.join("tab-1.bin"));
        assert_eq!(store.read_entry(c), Err(RestoreError::Invalid));
        fake.put(b.join("tab-1.bin"), "abc");
        fake.inject_read_error(b.join("tab-1.bin"), Some(ErrorKind::PermissionDenied));
        assert!(matches!(
            store.read_entry(c),
            Err(RestoreError::Io(e)) if e.kind == ErrorKind::PermissionDenied
        ));
    }

    #[test]
    fn st29_read_entry_non_utf8_is_invalid() {
        let (_spy, fake, mut store) = setup();
        plant(&fake, "B", &[(1, &[0xff, 0xfe, b'A'], 1)]);
        let r = store.scan();
        assert_eq!(r.candidates.len(), 1);
        assert_eq!(
            store.read_entry(&r.candidates[0]),
            Err(RestoreError::Invalid)
        );
    }

    #[test]
    fn st30_read_entry_over_50mb_is_readable() {
        let (_spy, fake, mut store) = setup();
        let big = vec![b'a'; (50 << 20) + 17];
        plant(&fake, "B", &[(1, &big, 1)]);
        let r = store.scan();
        let got = store.read_entry(&r.candidates[0]).unwrap();
        assert_eq!(got.text.len(), big.len());
    }

    #[test]
    fn st31_discard_rewrites_manifest_then_deletes_content() {
        let (spy, fake, mut store) = setup();
        let b = plant(&fake, "B", &[(1, b"a", 1), (2, b"b", 2)]);
        let r = store.scan();
        spy.clear();
        assert!(store.discard(&r.candidates[0]).is_ok());
        assert_eq!(
            spy.calls(),
            ["write manifest.toml", "delete_file tab-1.bin"]
        );
        assert!(fake.get(&b.join("tab-1.bin")).is_none());
        assert!(fake.get(&b.join("tab-2.bin")).is_some());
        let m = parse_manifest(&fake.get(&b.join("manifest.toml")).unwrap(), "B")
            .unwrap()
            .0;
        assert_eq!(m.instance_id, "B");
        assert_eq!(m.entries.len(), 1);
        assert_eq!(m.entries[0], r.candidates[1].entry);
    }

    #[test]
    fn st31b_discard_manifest_failure_changes_nothing() {
        let (_spy, fake, mut store) = setup();
        let b = plant(&fake, "B", &[(1, b"a", 1)]);
        let r = store.scan();
        fake.inject_write_error(b.join("manifest.toml"), Some(ErrorKind::DiskFull));
        let err = store.discard(&r.candidates[0]).unwrap_err();
        assert_eq!(err.kind, ErrorKind::DiskFull);
        assert!(fake.get(&b.join("tab-1.bin")).is_some(), "元を残す");
        store.release();
        assert!(fake.exists(&b), "処理できなかったフォルダは消さない");
    }

    #[test]
    fn st32_discard_all_then_release_deletes_folder_and_closes_lock() {
        let (_spy, fake, mut store) = setup();
        let b = plant(&fake, "B", &[(1, b"a", 1), (2, b"b", 2)]);
        let r = store.scan();
        for c in &r.candidates {
            store.discard(c).unwrap();
        }
        assert!(fake.is_locked(&b.join("lock")), "release まで確保したまま");
        store.release();
        assert!(!fake.exists(&b));
    }

    #[test]
    fn st33_partial_then_release_keeps_everything_and_rescan_finds_rest() {
        let (spy, fake, mut store) = setup();
        let b = plant(&fake, "B", &[(1, b"a", 1), (2, b"b", 2)]);
        let r = store.scan();
        store.discard(&r.candidates[0]).unwrap();
        spy.clear();
        store.release();
        assert!(spy.calls().is_empty(), "何も削除しない：{:?}", spy.calls());
        assert!(!fake.is_locked(&b.join("lock")));
        let r2 = store.scan();
        assert_eq!(tabs(&r2), [2]);
        // 何も処理せずに release しても消さない（Esc）
        store.release();
        assert!(fake.get(&b.join("tab-2.bin")).is_some());
    }

    #[test]
    fn st34_failure_to_delete_other_folders_is_ignored() {
        let (_spy, fake, mut store) = setup();
        let x = recovery().join("X");
        fake.put_dir(&x);
        fake.fail_op(
            &x,
            FakeOp::DeletePermanent,
            Some(ErrorKind::PermissionDenied),
        );
        let b = plant(&fake, "B", &[(1, b"a", 1)]);
        let r = store.scan();
        assert_eq!(tabs(&r), [1]);
        assert!(fake.exists(&x), "消せなくても続ける");
        store.discard(&r.candidates[0]).unwrap();
        fake.fail_op(
            b.join("manifest.toml"),
            FakeOp::DeletePermanent,
            Some(ErrorKind::PermissionDenied),
        );
        store.release(); // パニックも失敗も返さない
        assert!(fake.exists(&b));
        assert!(!fake.is_locked(&b.join("lock")));
    }

    #[test]
    fn finish_closes_claimed_locks() {
        let (_spy, fake, mut store) = setup();
        let b = plant(&fake, "B", &[(1, b"a", 1)]);
        store.scan();
        assert!(fake.is_locked(&b.join("lock")));
        store.finish(true);
        assert!(!fake.is_locked(&b.join("lock")));
    }
}
