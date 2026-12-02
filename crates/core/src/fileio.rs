//! M-009 fileio（単位 #3）：ファイルを開く判定（BRL-001）・改行と BOM の維持（BRL-002）・保存の手順の判断。
//!
//! OS 呼び出しは `ulide_platform::fs::FsOps` の背後にあり、このモジュールは判定と手順だけを持つ
//! （`FakeFs` で全分岐をテストできる）。**ファイルの内容はエラーにもログにも入れない**（憲章 原則 V）。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use ulide_platform::ErrorKind;
use ulide_platform::fs::{Baseline, FileRead, FsOps, SaveOutcome};

use crate::buffer::{self, Buffer, BufferSnapshot, Eol};
use crate::error::CoreError;
use crate::tabs::Tab;

/// 開けるファイルの上限（バイト）。BRL-008（10 進）。超えると E-102。
pub const OPEN_SIZE_LIMIT: u64 = 50_000_000;

/// UTF-8 の BOM。
const BOM: [u8; 3] = [0xEF, 0xBB, 0xBF];

/// `load` の結果（data-model §5.1）。
#[derive(Debug)]
pub struct Loaded {
    pub buffer: Buffer,
    /// 読み取り専用で開くか（BRL-001 C4：属性、または書き込みで開けない）
    pub read_only: bool,
    /// 外部変更の判定の基準値（読み込み時）
    pub baseline: Baseline,
    /// シンボリックリンクを解決した最終パス
    pub final_path: PathBuf,
}

/// LF・CRLF の行数を数える（R-04）。戻り値は (CR を伴わない LF, CRLF)。単独の CR は数えない（BRL-002）。
/// 1 回の走査で `\n` を数え、直前が `\r` なら CRLF とする。
pub fn count_eols(bytes: &[u8]) -> (usize, usize) {
    buffer::count_eols(&[bytes])
}

/// ファイルを読んで `Loaded` にする（M-009 §4.1、BRL-001／BRL-002、FR-002・FR-006〜FR-009）。ワーカー上で呼ぶ。
///
/// 判定の順序（BRL-001）：読めない（C1：`Platform`）→ 50,000,000 バイト超（C2：`TooLarge`、サイズは `stat` で取る）
/// → NUL を含む・BOM を除いて UTF-8 でない（C3：`InvalidEncoding`）→ 読み取り専用（C4）／編集可能（C5）。
/// `cancel` は読み込みの後と検証の後（rope の構築前）に確かめ、立っていれば `Cancelled`。
/// `new_file_eol` は LF と CRLF が同数（0 を含む）のときの新しい改行（設定値）。
pub fn load(
    fs: &dyn FsOps,
    path: &Path,
    new_file_eol: Eol,
    progress: &dyn Fn(u64, u64),
    cancel: &AtomicBool,
) -> Result<Loaded, CoreError> {
    let read = match fs.read_file(path, OPEN_SIZE_LIMIT, progress) {
        Ok(r) => r,
        Err(e) if e.kind == ErrorKind::TooLarge => {
            // 読めないファイルは先に C1 で返る。サイズは TooLarge のときだけ取る（E-102 の表示用）。
            let size = fs.stat(path)?.size;
            return Err(CoreError::TooLarge { size });
        }
        Err(e) => return Err(e.into()),
    };
    if cancel.load(Ordering::Relaxed) {
        return Err(CoreError::Cancelled);
    }
    let FileRead {
        mut bytes,
        read_only,
        baseline,
        final_path,
    } = read;

    // NUL は UTF-8 としては正しいが、テキストではないとみなす（ASM-035）。
    if bytes.contains(&0) {
        return Err(CoreError::InvalidEncoding);
    }
    let bom = bytes.starts_with(&BOM);
    if bom {
        bytes.drain(..BOM.len());
    }
    // 検証はこの 1 回だけ。コピーせず所有権ごと `String` にする。
    let text = String::from_utf8(bytes).map_err(|_| CoreError::InvalidEncoding)?;
    if cancel.load(Ordering::Relaxed) {
        return Err(CoreError::Cancelled);
    }
    let (lf, crlf) = count_eols(text.as_bytes());
    // rope を作った後に `text` は解放される。
    let buffer = Buffer::from_loaded(text, bom, lf, crlf, new_file_eol);
    Ok(Loaded {
        buffer,
        read_only,
        baseline,
        final_path,
    })
}

/// 保存の対象（M-009 §4.2）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SaveTarget {
    /// 今のパスへ上書き
    Overwrite,
    /// 別名で保存
    SaveAs(PathBuf),
}

/// `plan_save` の結果。
#[derive(Debug)]
pub enum SaveDecision {
    /// 保存先を選ばせる（新規、または読み取り専用：M-21）
    NeedPath,
    /// 競合したファイルに書く前に C-006 で確認する（M-009 §4.2）。
    NeedConfirmExternal,
    /// ワーカーへ渡せる
    Ready(SaveJob),
}

/// ワーカーへ渡す保存の依頼（data-model §5.3）。
#[derive(Clone, Debug)]
pub struct SaveJob {
    pub path: PathBuf,
    /// 保存する内容（O(1) の写し。`to_bytes` はワーカー上で）
    pub snapshot: BufferSnapshot,
    /// 保存結果の反映で `Tab::saved_state` にする値（FR-023）
    pub state_id: u64,
    /// 外部変更の確認用の基準値。`None` なら確認しない（別名保存・C-006 の「上書きする」）
    pub expected: Option<Baseline>,
}

/// 保存の手順の判断（M-009 §4.2、data-model §5.3、BRL-003）。
///
/// - `Overwrite` かつ読み取り専用、または `path` なし → `NeedPath`
/// - `Overwrite` → `expected` は `check_external` なら `tab.baseline`、でなければ `None`
/// - `SaveAs(p)` → `expected` は `None`
///
/// `Ready` を返す前に `undo.seal()` する（保存後の入力が保存時の操作にまとめられないように：R-10）。
pub fn plan_save(tab: &mut Tab, target: SaveTarget, check_external: bool) -> SaveDecision {
    let (path, expected) = match target {
        SaveTarget::Overwrite => {
            if tab.editor.read_only {
                return SaveDecision::NeedPath;
            }
            let Some(path) = tab.path.clone() else {
                return SaveDecision::NeedPath;
            };
            if check_external && (tab.conflict || tab.confirm_on_next_save) {
                return SaveDecision::NeedConfirmExternal;
            }
            (path, if check_external { tab.baseline } else { None })
        }
        SaveTarget::SaveAs(path) => (path, None),
    };
    tab.editor.undo.seal();
    SaveDecision::Ready(SaveJob {
        path,
        snapshot: tab.editor.buffer.snapshot(),
        state_id: tab.editor.undo.state_id(),
        expected,
    })
}

/// 保存する（`to_bytes` → `write_atomic`）。ワーカー上で呼ぶ。BOM・改行は rope の表記のまま（BRL-002）。
pub fn save(fs: &dyn FsOps, job: &SaveJob) -> Result<SaveOutcome, CoreError> {
    let bytes = job.snapshot.to_bytes();
    Ok(fs.write_atomic(&job.path, &bytes, job.expected)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::{EditCmd, Selection, ViewMetrics};
    use std::cell::Cell;
    use std::time::Instant;
    use ulide_platform::fake::{FakeFile, FakeFs};

    fn p() -> &'static Path {
        Path::new("C:/t/a.txt")
    }

    fn no_progress(_: u64, _: u64) {}

    fn not_cancelled() -> AtomicBool {
        AtomicBool::new(false)
    }

    fn load_with(fs: &FakeFs, eol: Eol) -> Result<Loaded, CoreError> {
        load(fs, p(), eol, &no_progress, &not_cancelled())
    }

    fn load_bytes(bytes: &[u8], eol: Eol) -> Result<Loaded, CoreError> {
        let fs = FakeFs::new();
        fs.put(p(), bytes.to_vec());
        load_with(&fs, eol)
    }

    fn kind_of(r: Result<Loaded, CoreError>) -> CoreError {
        r.expect_err("expected an error")
    }

    fn platform_kind(r: Result<Loaded, CoreError>) -> ErrorKind {
        match kind_of(r) {
            CoreError::Platform(e) => e.kind,
            other => panic!("expected Platform, got {other:?}"),
        }
    }

    fn text_of(b: &Buffer) -> String {
        b.text_range(0..b.len())
    }

    fn open(fs: &FakeFs, bytes: &[u8]) -> Tab {
        fs.put(p(), bytes.to_vec());
        let l = load_with(fs, Eol::Lf).expect("loads");
        Tab::from_loaded(crate::tabs::TabId(1), p().to_path_buf(), l)
    }

    fn edit(t: &mut Tab, cmd: EditCmd) {
        let xf = |_l: usize, _p: usize| 0.0f32;
        let pf = |_l: usize, _x: f32| 0usize;
        let v = ViewMetrics {
            page_lines: 10,
            x_of: &xf,
            pos_at_x: &pf,
        };
        t.editor.apply(cmd, &v, Instant::now()).expect("editable");
    }

    fn ready(d: SaveDecision) -> SaveJob {
        match d {
            SaveDecision::Ready(j) => j,
            SaveDecision::NeedPath | SaveDecision::NeedConfirmExternal => panic!("expected Ready"),
        }
    }

    #[test]
    fn tr14_overwrite_with_pending_confirmation_requires_approval() {
        let fs = FakeFs::new();
        let mut tab = open(&fs, b"before");
        assert!(matches!(
            plan_save(&mut tab, SaveTarget::Overwrite, true),
            SaveDecision::Ready(_)
        ));
        tab.confirm_on_next_save = true;
        assert!(matches!(
            plan_save(&mut tab, SaveTarget::Overwrite, true),
            SaveDecision::NeedConfirmExternal
        ));
        let approved = ready(plan_save(&mut tab, SaveTarget::Overwrite, false));
        assert_eq!(approved.expected, None);
    }

    // ---- BRL-001：開く可否（L01〜L20） ----

    #[test]
    fn l01_not_found() {
        let fs = FakeFs::new();
        assert_eq!(platform_kind(load_with(&fs, Eol::Lf)), ErrorKind::NotFound);
    }

    #[test]
    fn l02_permission_denied() {
        let fs = FakeFs::new();
        fs.put(p(), b"x".to_vec());
        fs.set_deny_read(p(), true);
        assert_eq!(
            platform_kind(load_with(&fs, Eol::Lf)),
            ErrorKind::PermissionDenied
        );
    }

    #[test]
    fn l03_locked() {
        let fs = FakeFs::new();
        fs.put(p(), b"x".to_vec());
        fs.set_locked(p(), true);
        assert_eq!(platform_kind(load_with(&fs, Eol::Lf)), ErrorKind::Locked);
    }

    #[test]
    fn l04_directory() {
        let fs = FakeFs::new();
        fs.put_dir(p());
        assert_eq!(
            platform_kind(load_with(&fs, Eol::Lf)),
            ErrorKind::InvalidName
        );
    }

    #[test]
    fn l05_unreadable_wins_over_size() {
        let fs = FakeFs::new();
        fs.put(p(), vec![b'a'; 60_000_000]);
        fs.set_deny_read(p(), true);
        assert_eq!(
            platform_kind(load_with(&fs, Eol::Lf)),
            ErrorKind::PermissionDenied
        );
    }

    #[test]
    fn l06_too_large_reports_size_from_stat() {
        let fs = FakeFs::new();
        fs.put(p(), vec![b'a'; 50_000_001]);
        assert_eq!(
            kind_of(load_with(&fs, Eol::Lf)),
            CoreError::TooLarge { size: 50_000_001 }
        );
    }

    #[test]
    fn l07_limit_boundary_opens() {
        let fs = FakeFs::new();
        fs.put(p(), vec![b'a'; 50_000_000]);
        let l = load_with(&fs, Eol::Lf).expect("exactly the limit opens");
        assert_eq!(l.buffer.len(), 50_000_000);
    }

    #[test]
    fn l08_shift_jis_is_invalid_encoding() {
        let r = load_bytes(&[0x93, 0xFA, 0x96, 0x7B, 0x8C, 0xEA], Eol::Lf);
        assert_eq!(kind_of(r), CoreError::InvalidEncoding);
    }

    #[test]
    fn l09_binary_with_nul() {
        let r = load_bytes(b"MZ\x90\x00\x03\x00\x00\x00", Eol::Lf);
        assert_eq!(kind_of(r), CoreError::InvalidEncoding);
    }

    #[test]
    fn l10_valid_utf8_with_nul() {
        let r = load_bytes(b"ab\x00cd", Eol::Lf);
        assert_eq!(kind_of(r), CoreError::InvalidEncoding);
    }

    #[test]
    fn l11_truncated_utf8() {
        let r = load_bytes(&[b'a', 0xE3, 0x81], Eol::Lf);
        assert_eq!(kind_of(r), CoreError::InvalidEncoding);
    }

    #[test]
    fn l12_overlong_and_surrogate() {
        assert_eq!(
            kind_of(load_bytes(&[0xC0, 0xAF], Eol::Lf)),
            CoreError::InvalidEncoding
        );
        assert_eq!(
            kind_of(load_bytes(&[0xED, 0xA0, 0x80], Eol::Lf)),
            CoreError::InvalidEncoding
        );
    }

    #[test]
    fn l13_empty_file() {
        for eol in [Eol::Lf, Eol::CrLf] {
            let l = load_bytes(&[], eol).expect("opens");
            assert!(l.buffer.is_empty());
            assert!(!l.buffer.bom());
            assert_eq!(l.buffer.new_eol(), eol);
        }
    }

    #[test]
    fn l14_bom_only() {
        let l = load_bytes(&BOM, Eol::Lf).expect("opens");
        assert!(l.buffer.bom());
        assert!(l.buffer.is_empty());
    }

    #[test]
    fn l15_bom_and_text() {
        let l = load_bytes(&[0xEF, 0xBB, 0xBF, 0xE3, 0x81, 0x82, b'\n'], Eol::Lf).expect("opens");
        assert!(l.buffer.bom());
        assert_eq!(text_of(&l.buffer), "あ\n");
    }

    #[test]
    fn l16_readonly_attribute() {
        let fs = FakeFs::new();
        fs.put(p(), b"x".to_vec());
        fs.set_readonly(p(), true);
        assert!(load_with(&fs, Eol::Lf).unwrap().read_only);
    }

    #[test]
    fn l17_cannot_open_for_write() {
        let fs = FakeFs::new();
        fs.put(p(), b"x".to_vec());
        fs.set_deny_write(p(), true);
        assert!(load_with(&fs, Eol::Lf).unwrap().read_only);
    }

    #[test]
    fn l18_normal_file_values_come_from_fs() {
        let fs = FakeFs::new();
        fs.put_file(
            p(),
            FakeFile {
                bytes: b"hello".to_vec(),
                mtime: 12345,
                final_path: Some(PathBuf::from("D:/real/a.txt")),
                ..FakeFile::default()
            },
        );
        let l = load_with(&fs, Eol::Lf).unwrap();
        assert!(!l.read_only);
        assert_eq!(
            l.baseline,
            Baseline {
                mtime: 12345,
                size: 5
            }
        );
        assert_eq!(l.final_path, Path::new("D:/real/a.txt"));
        assert_eq!(text_of(&l.buffer), "hello");
    }

    #[test]
    fn l19_cancel_flag() {
        let fs = FakeFs::new();
        fs.put(p(), b"x".to_vec());
        let cancel = AtomicBool::new(true);
        let r = load(&fs, p(), Eol::Lf, &no_progress, &cancel);
        assert_eq!(r.unwrap_err(), CoreError::Cancelled);
    }

    #[test]
    fn l20_progress_every_mib_above_one_million_bytes() {
        let calls = Cell::new(0u32);
        let last = Cell::new((0u64, 0u64));
        let rec = |d: u64, t: u64| {
            calls.set(calls.get() + 1);
            last.set((d, t));
        };
        let fs = FakeFs::new();
        fs.put(p(), vec![b'a'; 1_500_000]);
        load(&fs, p(), Eol::Lf, &rec, &not_cancelled()).unwrap();
        assert!(calls.get() >= 1);
        assert_eq!(last.get(), (1_048_576, 1_500_000));

        calls.set(0);
        fs.put(p(), vec![b'a'; 1_000_000]);
        load(&fs, p(), Eol::Lf, &rec, &not_cancelled()).unwrap();
        assert_eq!(calls.get(), 0);
    }

    #[test]
    fn stat_failure_on_too_large_surfaces_as_platform_error() {
        let fs = FakeFs::new();
        fs.put(p(), vec![b'a'; 50_000_001]);
        fs.inject_stat_error(p(), Some(ErrorKind::Io));
        assert_eq!(platform_kind(load_with(&fs, Eol::Lf)), ErrorKind::Io);
    }

    // ---- BRL-002：改行・BOM の維持（N01〜N12） ----

    #[test]
    fn n01_lf_majority_gives_lf() {
        let l = load_bytes(b"a\nb\nc\nd\r\n", Eol::CrLf).unwrap();
        assert_eq!(l.buffer.new_eol(), Eol::Lf);
    }

    #[test]
    fn n02_crlf_majority_gives_crlf() {
        let l = load_bytes(b"a\r\nb\r\nc\n", Eol::Lf).unwrap();
        assert_eq!(l.buffer.new_eol(), Eol::CrLf);
    }

    #[test]
    fn n03_tie_uses_setting() {
        for eol in [Eol::Lf, Eol::CrLf] {
            let l = load_bytes(b"a\nb\r\n", eol).unwrap();
            assert_eq!(l.buffer.new_eol(), eol);
        }
    }

    #[test]
    fn n04_no_newline_uses_setting() {
        let l = load_bytes(b"abc", Eol::CrLf).unwrap();
        assert_eq!(l.buffer.new_eol(), Eol::CrLf);
    }

    #[test]
    fn n05_new_file_uses_setting() {
        for eol in [Eol::Lf, Eol::CrLf] {
            let t = Tab::new_untitled(crate::tabs::TabId(1), 1, eol);
            assert_eq!(t.editor.buffer.new_eol(), eol);
            assert!(!t.editor.buffer.bom());
        }
    }

    #[test]
    fn n06_lone_cr_not_counted() {
        assert_eq!(count_eols(b"a\rb\n"), (1, 0));
    }

    #[test]
    fn n07_boundaries() {
        assert_eq!(count_eols(b"\r\nabc"), (0, 1));
        assert_eq!(count_eols(b"abc\r"), (0, 0));
        assert_eq!(count_eols(b""), (0, 0));
        assert_eq!(count_eols(b"\n\r\n\n"), (2, 1));
    }

    #[test]
    fn n08_bom_crlf_edit_first_line() {
        let fs = FakeFs::new();
        let mut t = open(&fs, b"\xEF\xBB\xBFx\r\ny\r\n");
        t.editor.sel = Selection { anchor: 0, head: 1 };
        edit(&mut t, EditCmd::Insert("z".into()));
        assert_eq!(
            t.editor.buffer.snapshot().to_bytes(),
            b"\xEF\xBB\xBFz\r\ny\r\n"
        );
    }

    #[test]
    fn n09_no_bom_lf_edit_first_line() {
        let fs = FakeFs::new();
        let mut t = open(&fs, b"x\ny\n");
        t.editor.sel = Selection { anchor: 0, head: 1 };
        edit(&mut t, EditCmd::Insert("z".into()));
        assert_eq!(t.editor.buffer.snapshot().to_bytes(), b"z\ny\n");
    }

    #[test]
    fn n10_appended_newline_uses_majority_and_keeps_existing() {
        let fs = FakeFs::new();
        let mut t = open(&fs, b"a\nb\nc\nd\r\n");
        let end = t.editor.buffer.len();
        t.editor.sel = Selection::caret(end);
        edit(&mut t, EditCmd::Newline);
        edit(&mut t, EditCmd::Insert("e".into()));
        // 既存の行の改行（LF ×3、CRLF ×1）はそのまま。新しい改行は多数派の LF
        assert_eq!(t.editor.buffer.snapshot().to_bytes(), b"a\nb\nc\nd\r\n\ne");
    }

    /// 決まった種から同じ列を作る小さな乱数（xorshift64）。
    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            let mut x = self.0;
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            self.0 = x;
            x
        }
        fn below(&mut self, n: usize) -> usize {
            (self.next() % n as u64) as usize
        }
    }

    #[test]
    fn n11_unedited_roundtrip_is_byte_identical() {
        const PIECES: [&str; 14] = [
            "a",
            "Hello",
            "日本語",
            "😀",
            "👨\u{200D}👩",
            "\n",
            "\r\n",
            "\r",
            "\t",
            "\u{1}",
            "\u{7f}",
            "\u{1b}[0m",
            " ",
            "\u{FEFF}",
        ];
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
        let fs = FakeFs::new();
        for case in 0..100 {
            let mut bytes: Vec<u8> = Vec::new();
            if rng.below(2) == 0 {
                bytes.extend_from_slice(&BOM);
            }
            for _ in 0..rng.below(40) {
                bytes.extend_from_slice(PIECES[rng.below(PIECES.len())].as_bytes());
            }
            fs.put(p(), bytes.clone());
            let l = load_with(&fs, Eol::Lf).unwrap_or_else(|e| panic!("case {case}: {e}"));
            assert_eq!(l.buffer.snapshot().to_bytes(), bytes, "case {case} differs");
            let (lf, crlf) = count_eols(&bytes);
            let s = l.buffer.eol_summary();
            assert_eq!((s.lf, s.crlf), (lf, crlf), "case {case} eol counts");
        }
    }

    #[test]
    fn n12_new_file_two_lines() {
        for (eol, want) in [(Eol::Lf, &b"a\nb"[..]), (Eol::CrLf, &b"a\r\nb"[..])] {
            let mut t = Tab::new_untitled(crate::tabs::TabId(1), 1, eol);
            edit(&mut t, EditCmd::Insert("a".into()));
            edit(&mut t, EditCmd::Newline);
            edit(&mut t, EditCmd::Insert("b".into()));
            assert_eq!(t.editor.buffer.snapshot().to_bytes(), want);
        }
    }

    // ---- plan_save（P01〜P05）と save ----

    #[test]
    fn p01_untitled_overwrite_needs_path() {
        let mut t = Tab::new_untitled(crate::tabs::TabId(1), 1, Eol::Lf);
        assert!(matches!(
            plan_save(&mut t, SaveTarget::Overwrite, true),
            SaveDecision::NeedPath
        ));
    }

    #[test]
    fn p02_read_only_overwrite_needs_path() {
        let fs = FakeFs::new();
        fs.put(p(), b"x".to_vec());
        fs.set_readonly(p(), true);
        let l = load_with(&fs, Eol::Lf).unwrap();
        let mut t = Tab::from_loaded(crate::tabs::TabId(1), p().to_path_buf(), l);
        assert!(matches!(
            plan_save(&mut t, SaveTarget::Overwrite, true),
            SaveDecision::NeedPath
        ));
        // 別名なら保存できる
        let j = ready(plan_save(
            &mut t,
            SaveTarget::SaveAs(PathBuf::from("C:/t/b.txt")),
            true,
        ));
        assert_eq!(j.expected, None);
    }

    #[test]
    fn p03_overwrite_with_path_is_ready_and_sealed() {
        let fs = FakeFs::new();
        let mut t = open(&fs, b"abc");
        let baseline = t.baseline;
        assert!(baseline.is_some());
        edit(&mut t, EditCmd::Insert("a".into()));
        let j = ready(plan_save(&mut t, SaveTarget::Overwrite, true));
        assert_eq!(j.path, p());
        assert_eq!(j.expected, baseline);
        assert_eq!(j.state_id, t.editor.undo.state_id());
        // seal 済み：直後の連続入力は保存時の操作にまとまらず、Undo で保存時の状態に戻る
        edit(&mut t, EditCmd::Insert("b".into()));
        assert_ne!(t.editor.undo.state_id(), j.state_id);
        edit(&mut t, EditCmd::Undo);
        assert_eq!(t.editor.undo.state_id(), j.state_id);
        assert_eq!(text_of(&t.editor.buffer), "aabc");
    }

    #[test]
    fn p04_save_as_has_no_expected() {
        let fs = FakeFs::new();
        let mut t = open(&fs, b"abc");
        let j = ready(plan_save(
            &mut t,
            SaveTarget::SaveAs(PathBuf::from("C:/t/new.txt")),
            true,
        ));
        assert_eq!(j.path, Path::new("C:/t/new.txt"));
        assert_eq!(j.expected, None);
        let mut u = Tab::new_untitled(crate::tabs::TabId(1), 1, Eol::Lf);
        let j = ready(plan_save(
            &mut u,
            SaveTarget::SaveAs(PathBuf::from("n.txt")),
            true,
        ));
        assert_eq!(j.expected, None);
    }

    #[test]
    fn p05_overwrite_without_external_check() {
        let fs = FakeFs::new();
        let mut t = open(&fs, b"abc");
        let j = ready(plan_save(&mut t, SaveTarget::Overwrite, false));
        assert_eq!(j.expected, None);
        assert_eq!(j.path, p());
    }

    #[test]
    fn save_writes_bytes_and_returns_new_baseline() {
        let fs = FakeFs::new();
        let mut t = open(&fs, b"\xEF\xBB\xBFx\r\n");
        edit(&mut t, EditCmd::Insert("y".into()));
        let j = ready(plan_save(&mut t, SaveTarget::Overwrite, true));
        let SaveOutcome::Saved(b) = save(&fs, &j).unwrap() else {
            panic!("expected Saved");
        };
        let got = fs.get(p()).unwrap();
        assert_eq!(got, j.snapshot.to_bytes());
        assert_eq!(b.size, got.len() as u64);
        t.on_saved(j.path.clone(), b, j.state_id, false);
        assert!(!t.is_dirty());
        assert_eq!(t.baseline, Some(b));
        // 保存後に同じ内容で再保存しても外部変更にならない
        let j2 = ready(plan_save(&mut t, SaveTarget::Overwrite, true));
        assert!(matches!(save(&fs, &j2).unwrap(), SaveOutcome::Saved(_)));
    }

    #[test]
    fn save_detects_external_modification_and_writes_nothing() {
        let fs = FakeFs::new();
        let mut t = open(&fs, b"abc");
        edit(&mut t, EditCmd::Insert("z".into()));
        fs.put(p(), b"changed elsewhere".to_vec());
        let j = ready(plan_save(&mut t, SaveTarget::Overwrite, true));
        assert!(matches!(
            save(&fs, &j).unwrap(),
            SaveOutcome::ExternallyModified(_)
        ));
        assert_eq!(fs.get(p()).unwrap(), b"changed elsewhere");
        // C-006 で上書きする：expected なし
        let j = ready(plan_save(&mut t, SaveTarget::Overwrite, false));
        assert!(matches!(save(&fs, &j).unwrap(), SaveOutcome::Saved(_)));
        assert_eq!(fs.get(p()).unwrap(), b"zabc");
    }

    #[test]
    fn save_maps_platform_errors() {
        let fs = FakeFs::new();
        let mut t = open(&fs, b"abc");
        fs.inject_write_error(p(), Some(ErrorKind::DiskFull));
        let j = ready(plan_save(&mut t, SaveTarget::Overwrite, true));
        match save(&fs, &j) {
            Err(CoreError::Platform(e)) => assert_eq!(e.kind, ErrorKind::DiskFull),
            other => panic!("expected Platform(DiskFull), got {other:?}"),
        }
        assert_eq!(fs.get(p()).unwrap(), b"abc");
    }
}
