#![forbid(unsafe_code)]
//! ulide-platform：OS 抽象（M-020）。std のみに依存する。

use std::fmt;
use std::path::PathBuf;

pub mod clock;
#[cfg(feature = "fake")]
pub mod fake;
pub mod fs;
pub mod git;
pub mod launch;
pub mod pty;
pub mod ui;
pub mod watch;

/// エラーの種類（TBL-004 §2.1、M-020 §5）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorKind {
    NotFound,
    PermissionDenied,
    Locked,
    DiskFull,
    InvalidName,
    AlreadyExists,
    TooLarge,
    InvalidEncoding,
    Format,
    Spawn,
    Io,
    Internal,
}

impl ErrorKind {
    /// 種類の名前（E-xxx の詳細欄「種別」・測定用の probe の `dialog_kind`）。
    pub const fn name(self) -> &'static str {
        match self {
            ErrorKind::NotFound => "NotFound",
            ErrorKind::PermissionDenied => "PermissionDenied",
            ErrorKind::Locked => "Locked",
            ErrorKind::DiskFull => "DiskFull",
            ErrorKind::InvalidName => "InvalidName",
            ErrorKind::AlreadyExists => "AlreadyExists",
            ErrorKind::TooLarge => "TooLarge",
            ErrorKind::InvalidEncoding => "InvalidEncoding",
            ErrorKind::Format => "Format",
            ErrorKind::Spawn => "Spawn",
            ErrorKind::Io => "Io",
            ErrorKind::Internal => "Internal",
        }
    }
}

/// OS 抽象が返すエラー。`code` は OS のエラーコード（HRESULT は 32 ビット値のまま）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlatformError {
    pub kind: ErrorKind,
    pub code: u32,
    pub path: Option<PathBuf>,
    /// 保存の失敗で元のファイルが別名のバックアップに残ったときのそのパス（E-104 の補足）。
    /// PO 判断 2026-11-29 で置換を `MoveFileExW` の単一の名前変更にしてからは、バックアップを作らないため
    /// 常に None（型は M-020 §5 のまま残す）。
    pub backup: Option<PathBuf>,
}

impl PlatformError {
    /// `backup` なしのエラー。
    pub fn new(kind: ErrorKind, code: u32, path: Option<PathBuf>) -> Self {
        Self {
            kind,
            code,
            path,
            backup: None,
        }
    }
}

impl fmt::Display for PlatformError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?} (code {:#x})", self.kind, self.code)?;
        if let Some(p) = &self.path {
            write!(f, ": {}", p.display())?;
        }
        Ok(())
    }
}

impl std::error::Error for PlatformError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_with_and_without_path() {
        let e = PlatformError {
            kind: ErrorKind::NotFound,
            code: 2,
            path: None,
            backup: None,
        };
        assert_eq!(e.to_string(), "NotFound (code 0x2)");
        let e = PlatformError {
            kind: ErrorKind::Io,
            code: 5,
            path: Some(PathBuf::from("a.txt")),
            backup: None,
        };
        assert_eq!(e.to_string(), "Io (code 0x5): a.txt");
        let _: &dyn std::error::Error = &e;
    }
}
