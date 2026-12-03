//! ファイルの読み書きの OS 抽象（M-020 §5 の部分集合：単位 #3 の research R-03）。
//!
//! この単位で使う 3 メソッド（`read_file`・`stat`・`write_atomic`）と、パスの正規化・比較だけを持つ。
//! 実装は `ulide-platform-win32::fs`（M-028、IF-009）、テストは `fake::FakeFs`。

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use crate::PlatformError;

/// 原子的な保存が作るファイル名の末尾（IF-009 §3.3、R-10）。
pub const ATOMIC_TEMP_INFIX: &str = ".tmp-";

/// 原子的な保存の一時ファイル名か（IF-002）。元の名前は非 UTF-8 でもよい。
pub fn is_atomic_temp_name(name: &OsStr) -> bool {
    let bytes = name.as_encoded_bytes();
    let tail_len = ATOMIC_TEMP_INFIX.len() + 8;
    bytes.len() > tail_len
        && bytes[bytes.len() - tail_len..bytes.len() - 8]
            .eq_ignore_ascii_case(ATOMIC_TEMP_INFIX.as_bytes())
        && bytes[bytes.len() - 8..].iter().all(u8::is_ascii_hexdigit)
}

/// 外部変更の判定に使う基準値（IF-009 §3.3 手順 2）。等しいかだけを比べる。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Baseline {
    /// 最終更新時刻（FILETIME の 100 ns 単位）
    pub mtime: u64,
    /// バイト数
    pub size: u64,
}

/// `stat` の結果。無いファイルはエラーにせず `exists=false`。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FileStat {
    pub exists: bool,
    pub is_dir: bool,
    pub readonly_attr: bool,
    pub mtime: u64,
    pub size: u64,
}

impl FileStat {
    /// 比較用の基準値。
    pub fn baseline(&self) -> Baseline {
        Baseline {
            mtime: self.mtime,
            size: self.size,
        }
    }
}

/// `read_file` の結果（IF-009 §3.2）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileRead {
    /// BOM を含む生のバイト列
    pub bytes: Vec<u8>,
    /// 読み取り専用属性、または書き込みで開けない（共有違反は含めない：I-19）
    pub read_only: bool,
    pub baseline: Baseline,
    /// `GetFinalPathNameByHandleW` の結果（シンボリックリンクを解決したパス）
    pub final_path: PathBuf,
}

/// `write_atomic` の結果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveOutcome {
    /// 保存した。新しい基準値
    Saved(Baseline),
    /// `expected` と現在の値が違う。何も書いていない（ASM-109、A-004）
    ExternallyModified(FileStat),
}

/// フォルダの 1 項目（M-020 §5、単位 #8 の R-02）。`.`・`..` は含まない。
///
/// M-020 §5 の `unreadable` は持たない（子フォルダの読み取り不可は、そのフォルダを展開したときの
/// `list_dir` の `PermissionDenied` で分かる：M-028 §4.4）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirEntry {
    pub name: OsString,
    /// `FILE_ATTRIBUTE_DIRECTORY`
    pub is_dir: bool,
    /// `FILE_ATTRIBUTE_REPARSE_POINT`（ジャンクション・シンボリックリンク）
    pub is_reparse: bool,
}

/// `list_dir` が `chunk` に渡す 1 回の最大件数（M-028 §4.4）。
pub const LIST_CHUNK: usize = 5_000;

/// ファイルの読み書き（M-020 §5、M-028）。ワーカースレッドから呼ぶ。
pub trait FsOps: Send + Sync {
    /// ファイル全体を読む。`limit` 超過は読む前に `TooLarge`（code 0）。1 MB を超えるファイルは
    /// 1 MiB ごとに `progress(done, total)`。フォルダ・デバイスは `InvalidName`。
    fn read_file(
        &self,
        p: &Path,
        limit: u64,
        progress: &dyn Fn(u64, u64),
    ) -> Result<FileRead, PlatformError>;
    /// 属性・時刻・大きさ。無ければ `exists=false`（エラーにしない）。
    fn stat(&self, p: &Path) -> Result<FileStat, PlatformError>;
    /// 原子的に保存する（IF-009 §3.3）。`expected` があり、保存先が存在し、現在の値と違えば
    /// `ExternallyModified` を返して何も書かない。
    fn write_atomic(
        &self,
        p: &Path,
        bytes: &[u8],
        expected: Option<Baseline>,
    ) -> Result<SaveOutcome, PlatformError>;
    /// フォルダの直下を列挙する（M-020 §5、IF-009 §3.4：単位 #8）。順序は OS のまま。
    /// [`LIST_CHUNK`] 件たまるごとに `chunk`、最後に残りを渡す（0 件なら呼ばない）。失敗は
    /// `PermissionDenied`／`NotFound`（ファイルを渡したときを含む）／`Io`。途中で失敗したら、それまでの
    /// `chunk` は届いたまま `Err`。UI スレッドで呼んではならない。
    fn list_dir(&self, p: &Path, chunk: &mut dyn FnMut(Vec<DirEntry>))
    -> Result<(), PlatformError>;

    // ---- 単位 #9 の追加（M-020 §5、M-028 §4.5、IF-009 §3.5、contracts/platform-fileops-recycle.md §1） ----
    // パスは呼び出し側が `Paths::normalize` 済み。ワーカーから呼ぶ。既定の実装は未対応（`Io`、
    // ERROR_NOT_SUPPORTED）で、既存のテスト用の実装を変えずに済むようにしている。

    /// 空のファイルを新しく作る。既にあれば `AlreadyExists`（中身は変えない）。
    fn create_file(&self, p: &Path) -> Result<(), PlatformError> {
        Err(unsupported(p))
    }
    /// フォルダを作る。既にあれば `AlreadyExists`。
    fn create_dir(&self, p: &Path) -> Result<(), PlatformError> {
        Err(unsupported(p))
    }
    /// 名前を変える。`to` が既にあれば置き換えずに `AlreadyExists`。大文字小文字だけの変更は成功する。
    fn rename(&self, from: &Path, to: &Path) -> Result<(), PlatformError> {
        let _ = to;
        Err(unsupported(from))
    }
    /// ごみ箱を通さずに消す（I-13）。フォルダは深さ優先で中から消し、再解析ポイントは中へ進まずリンク
    /// 自体を消す。読み取り専用の属性は外さない。最初の失敗でそのエラーを返す（先に消した項目は消えたまま）。
    fn delete_permanent(&self, p: &Path) -> Result<(), PlatformError> {
        Err(unsupported(p))
    }

    // ---- 単位 #11 の追加（M-020 §5、M-028 §4.5〜4.7、specs/011-recovery-errlog/data-model.md §1.1） ----
    // 既定の実装は未対応（`Io`、ERROR_NOT_SUPPORTED）で、`write_atomic_parts` だけ `write_atomic` に落とす。

    /// ファイルを 1 つ消す（`DeleteFileW`）。無ければ `NotFound`。
    fn delete_file(&self, p: &Path) -> Result<(), PlatformError> {
        Err(unsupported(p))
    }
    /// 空のフォルダを消す（`RemoveDirectoryW`）。空でなければ `Io`（ERROR_DIR_NOT_EMPTY）で残す。
    fn remove_dir(&self, p: &Path) -> Result<(), PlatformError> {
        Err(unsupported(p))
    }
    /// 部分の列を連結した内容を原子的に保存する（`expected` なし。R-07）。`write_atomic_stream` に渡すだけ
    /// （実装は `write_atomic_stream` の側で行う）。
    fn write_atomic_parts(&self, p: &Path, parts: &[&[u8]]) -> Result<(), PlatformError> {
        self.write_atomic_stream(p, &mut parts.iter().copied())
    }
    /// `write_atomic_parts` の本体：部分を順に 1 回だけ取り出して書く。退避では rope のチャンクを
    /// 配列に集めずに渡す（10 MB で約 1 万個。配列の確保がヒープに残り PWS を押し上げていた：RP6）。
    /// 既定は連結して `write_atomic(p, &all, None)`。
    fn write_atomic_stream(
        &self,
        p: &Path,
        parts: &mut dyn Iterator<Item = &[u8]>,
    ) -> Result<(), PlatformError> {
        let mut all = Vec::new();
        for s in parts {
            all.extend_from_slice(s);
        }
        self.write_atomic(p, &all, None).map(|_| ())
    }
    /// 名前付きミューテックス `mutex` を `wait_ms` まで待って取り、`p` の大きさで `rotate(size)` が真なら
    /// `rotated` へ名前を変えてから、`line` を 1 回の書き込みで追記する（R-14）。取れなければ `Locked`。
    fn append_locked(
        &self,
        p: &Path,
        rotate: &dyn Fn(u64) -> bool,
        rotated: &Path,
        line: &[u8],
        mutex: &str,
        wait_ms: u32,
    ) -> Result<(), PlatformError> {
        let _ = (rotate, rotated, line, mutex, wait_ms);
        Err(unsupported(p))
    }
    /// 共有なしで新しく作り、`content` を書いて開いたままにする（`CREATE_NEW`）。既にあれば `AlreadyExists`。
    /// 返した [`LockHandle`] を drop すると閉じる。
    fn create_lock(&self, p: &Path, content: &[u8]) -> Result<LockHandle, PlatformError> {
        let _ = content;
        Err(unsupported(p))
    }
    /// 既にあるロックを共有なしで開いて確保する。無ければ作らずに `Missing`（作るかは呼び出し側が決める）。
    fn try_claim_lock(&self, p: &Path) -> Result<LockClaim, PlatformError> {
        Err(unsupported(p))
    }
}

/// 開いたままのロックファイル（共有なし）。drop で閉じる（Win32 は `CloseHandle`、フェイクは登録の解除）。
pub struct LockHandle(#[allow(dead_code)] Box<dyn Send + Sync>); // 持つだけ。drop が閉じる

impl LockHandle {
    /// `guard` の drop が「ロックを閉じる」ことになる値を包む。
    pub fn new<T: Send + Sync + 'static>(guard: T) -> Self {
        Self(Box::new(guard))
    }
}

impl std::fmt::Debug for LockHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LockHandle")
    }
}

/// `try_claim_lock` の結果。
#[derive(Debug)]
pub enum LockClaim {
    /// 確保した（保持している間、他は `InUse` になる）
    Claimed(LockHandle),
    /// 他が開いている（共有違反）
    InUse,
    /// ロックのファイルが無い（作っていない）
    Missing,
}

/// `FsOps` の追加メソッドの既定の結果（ERROR_NOT_SUPPORTED＝50）。
fn unsupported(p: &Path) -> PlatformError {
    PlatformError::new(crate::ErrorKind::Io, 50, Some(p.to_path_buf()))
}

/// `Recycle::move_to_recycle` の結果（IF-004、単位 #9）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecycleOutcome {
    /// ごみ箱へ移した
    Recycled,
    /// このドライブ・項目はごみ箱へ移せない。何も削除していない（IF-004 §5）
    CannotRecycle,
}

/// ごみ箱への移動（M-020 §4.1・§5、IF-004）。ワーカーから呼ぶ。
pub trait Recycle: Send + Sync {
    fn move_to_recycle(&self, p: &Path) -> Result<RecycleOutcome, PlatformError>;
}

/// パスの正規化と比較（M-028 §4.1）。
pub trait Paths: Send + Sync {
    /// 絶対パスにし、予約名・デバイス名を `InvalidName` にし、長いパスに `\\?\` を付ける。
    fn normalize(&self, p: &Path) -> Result<PathBuf, PlatformError>;
    /// 大文字小文字を区別しない比較（`CompareStringOrdinal(…, TRUE)`）。
    fn same_path(&self, a: &Path, b: &Path) -> bool;
    /// データ領域（`%LOCALAPPDATA%\UltraLightIDE`）。作成はしない（単位 #11：R-05）。既定は `None`。
    fn data_dir(&self) -> Option<PathBuf> {
        None
    }
    /// ユーザーのホームフォルダ（`%USERPROFILE%`。単位 #12：ターミナルの作業フォルダの代わり）。存在の確認はしない。既定は `None`。
    fn home_dir(&self) -> Option<PathBuf> {
        None
    }
}
