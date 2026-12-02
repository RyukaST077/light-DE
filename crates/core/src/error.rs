//! core のエラー（00_Module_Common §1.3 の部分集合。`Display` は手書き：M-02、research R-11）。

use std::fmt;

use ulide_platform::{ErrorKind, PlatformError};

/// core の処理（読み込み・保存の判定）が返すエラー。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CoreError {
    /// OS の失敗（E-103／E-104 など）
    Platform(PlatformError),
    /// 50,000,000 バイトを超える（E-102、BRL-001 C2）
    TooLarge { size: u64 },
    /// UTF-8 として不正、または NUL を含む（E-101、BRL-001 C3）
    InvalidEncoding,
    /// 保存直前の外部変更（C-006）
    Conflict,
    /// 取り消された（表示しない）
    Cancelled,
    /// 内部エラー（ワーカーのパニックなど：E-901）
    Internal,
}

impl CoreError {
    /// エラーの種類（E-xxx の詳細欄・probe の `dialog_kind`）。
    pub fn kind(&self) -> ErrorKind {
        match self {
            CoreError::Platform(e) => e.kind,
            CoreError::TooLarge { .. } => ErrorKind::TooLarge,
            CoreError::InvalidEncoding => ErrorKind::InvalidEncoding,
            CoreError::Conflict => ErrorKind::Io,
            CoreError::Cancelled | CoreError::Internal => ErrorKind::Internal,
        }
    }

    /// OS のエラーコード（無ければ 0）。
    pub fn code(&self) -> u32 {
        match self {
            CoreError::Platform(e) => e.code,
            _ => 0,
        }
    }
}

impl From<PlatformError> for CoreError {
    fn from(e: PlatformError) -> Self {
        CoreError::Platform(e)
    }
}

impl fmt::Display for CoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CoreError::Platform(e) => write!(f, "{e}"),
            CoreError::TooLarge { size } => write!(f, "TooLarge ({size} bytes)"),
            CoreError::InvalidEncoding => f.write_str("InvalidEncoding"),
            CoreError::Conflict => f.write_str("Conflict"),
            CoreError::Cancelled => f.write_str("Cancelled"),
            CoreError::Internal => f.write_str("Internal"),
        }
    }
}

impl std::error::Error for CoreError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn from_platform_and_display() {
        let pe = PlatformError::new(ErrorKind::Locked, 32, None);
        let e: CoreError = pe.clone().into();
        assert_eq!(e, CoreError::Platform(pe));
        assert_eq!(e.kind(), ErrorKind::Locked);
        assert_eq!(e.code(), 32);
        assert_eq!(e.to_string(), "Locked (code 0x20)");
        assert_eq!(
            CoreError::TooLarge { size: 5 }.to_string(),
            "TooLarge (5 bytes)"
        );
        assert_eq!(CoreError::TooLarge { size: 5 }.kind(), ErrorKind::TooLarge);
        assert_eq!(
            CoreError::InvalidEncoding.kind(),
            ErrorKind::InvalidEncoding
        );
        assert_eq!(CoreError::Internal.code(), 0);
    }
}
