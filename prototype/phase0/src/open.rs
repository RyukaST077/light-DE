//! 第 5 回：大きいファイルを開く（NFR-007。M-009 fileio の load と M-004 buffer の from_loaded の試作）
//!
//! ワーカースレッドで「サイズ確認 → 1 MiB ずつ読み込み → UTF-8 検証・NUL 検査 → 改行の集計 → rope 構築」
//! を行い（03 §6.2 ファイル読み込み）、各段階の終了時刻（QPC）を記録する。

use std::fs::File;
use std::io::Read;

/// BRL-001 C2 の上限（10 進）
const LIMIT: u64 = 50_000_000;
const CHUNK: usize = 1 << 20;

pub struct Loaded {
    pub rope: ropey::Rope,
    pub bytes: u64,
    pub bom: bool,
    pub lf: usize,
    pub crlf: usize,
    /// [スレッド開始, 読み込み, UTF-8 検証と NUL 検査, 改行の集計, rope 構築] の終了時刻（QPC）
    pub t: [i64; 5],
}

pub fn load(path: &str) -> Result<Loaded, String> {
    let t_start = crate::qpc();
    let mut f = File::open(path).map_err(|e| format!("open: {e}"))?;
    let size = f.metadata().map_err(|e| format!("metadata: {e}"))?.len();
    if size > LIMIT {
        return Err(format!("TooLarge: {size}"));
    }
    // 1 MiB ずつ読む（製品は 1 MiB ごとに進み具合を表示する：M-009 §4.1）
    let mut data = Vec::with_capacity(size as usize);
    loop {
        let filled = data.len();
        data.resize(filled + CHUNK, 0);
        let n = f.read(&mut data[filled..]).map_err(|e| format!("read: {e}"))?;
        data.truncate(filled + n);
        if n == 0 {
            break;
        }
    }
    let t_read = crate::qpc();

    let bom = data.starts_with(&[0xEF, 0xBB, 0xBF]);
    let body = if bom { &data[3..] } else { &data[..] };
    let text = std::str::from_utf8(body).map_err(|_| "InvalidEncoding: utf-8".to_string())?;
    if memchr::memchr(0, body).is_some() {
        return Err("InvalidEncoding: NUL".into());
    }
    let t_valid = crate::qpc();

    let (mut lf, mut crlf) = (0, 0);
    for i in memchr::memchr_iter(b'\n', body) {
        if i > 0 && body[i - 1] == b'\r' {
            crlf += 1;
        } else {
            lf += 1;
        }
    }
    let t_eol = crate::qpc();

    let rope = ropey::Rope::from_str(text);
    let t_rope = crate::qpc();
    let bytes = data.len() as u64;
    drop(data); // 読み込みに使った領域は rope を作ったら手放す
    Ok(Loaded {
        rope,
        bytes,
        bom,
        lf,
        crlf,
        t: [t_start, t_read, t_valid, t_eol, t_rope],
    })
}
