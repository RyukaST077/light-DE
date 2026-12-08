#![forbid(unsafe_code)]
//! ulide-term：ターミナルの画面のモデル（単位 #12、M-017〜M-019）。
//!
//! OS・GUI に依存しない（03 §3.3、原則 IV）。依存は `ulide-platform` のトレイトと型、`vte`（no_std）、`unicode-width`（no_std）だけ。
//! スレッド・ConPTY は `ulide-platform-win32` が持ち、ここは `PtySink` の実装（`session::TermSink`）でモデルを更新する。

pub mod attr;
pub mod grid;
pub mod keys;
pub mod list;
pub mod model;
pub mod paste;
pub mod scrollback;
pub mod session;
pub mod width;
