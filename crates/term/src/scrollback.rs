//! scrollback：スクロールバックの行の置き場（M-018 §5、data-model §2.3）。
//!
//! 1 行の中身は 1 つのバイト列に詰める：
//! `[text（UTF-8）][runs：n × (開始の文字の位置 u16, 属性 u64)（LE）][cells：文字ごとのセル数（全部 1 なら無し）]`。
//! 行ごとにヒープを確保せず、大きな塊（最初は [`FIRST_CHUNK`]、以降 [`CHUNK`]）に続けて詰める。
//! 行は古い順に捨てるので塊は先頭から順に空になり、空いた塊はまるごと解放する。
//! 小さな確保を 1 万個並べると、解放してもヒープが作業領域に残る（閉じた後に戻らない：SC-007・TM6）。

use std::collections::VecDeque;

use crate::attr::PackedAttr;

/// 最初の塊（プロンプトだけの使い方で大きく取らない）。
const FIRST_CHUNK: usize = 64 * 1024;
/// 2 つ目以降の塊。1 MiB 以上の確保はヒープを通らず OS から直接取られ、解放すればすぐ戻る。
const CHUNK: usize = 1024 * 1024;
const RUN_BYTES: usize = 10;
/// 中身の無い行（空行）の塊の番号。
const NO_CHUNK: u32 = u32::MAX;

/// 1 行の位置と形（32 バイト）。
#[derive(Clone, Copy, Debug)]
struct Meta {
    id: u64,
    /// 塊の通し番号（[`NO_CHUNK`] なら中身なし）
    chunk: u32,
    off: u32,
    len: u32,
    text_len: u16,
    n_runs: u8,
    wrapped: bool,
    has_cells: bool,
}

struct Chunk {
    /// 容量を超えて伸ばさない（伸ばすと移動して前の場所がヒープに残る）
    data: Vec<u8>,
    /// この塊に中身がある、まだ捨てていない行の数
    live: u32,
}

/// スクロールバックの 1 行の読み取り用の参照。
#[derive(Clone, Copy, Debug)]
pub struct PackedRef<'a> {
    pub id: u64,
    pub wrapped: bool,
    text: &'a [u8],
    runs: &'a [u8],
    cells: &'a [u8],
}

impl<'a> PackedRef<'a> {
    /// 行末の空白（目に見えない属性のもの）を除いた文字列。全角の右半分は含まない。結合文字は基底の直後。
    pub fn text(&self) -> &'a str {
        std::str::from_utf8(self.text).unwrap_or("")
    }

    /// （開始の文字の位置［text の chars の添字］, 属性）。空なら「全体が既定の属性」。
    pub fn runs(&self) -> impl Iterator<Item = (u16, PackedAttr)> + 'a {
        self.runs.as_chunks::<RUN_BYTES>().0.iter().map(|c| {
            let pos = u16::from_le_bytes([c[0], c[1]]);
            let bits = u64::from_le_bytes([c[2], c[3], c[4], c[5], c[6], c[7], c[8], c[9]]);
            (pos, PackedAttr::from_bits(bits))
        })
    }

    /// 文字ごとのセル数（0＝結合、1、2＝全角）。全部 1 なら空。
    pub fn cells(&self) -> &'a [u8] {
        self.cells
    }
}

/// スクロールバック（最大 `max` 行の輪）。
pub struct Scrollback {
    lines: VecDeque<Meta>,
    chunks: VecDeque<Chunk>,
    /// `chunks[0]` の通し番号
    first_chunk: u32,
    max: usize,
}

impl Scrollback {
    pub fn new(max: usize) -> Scrollback {
        Scrollback {
            lines: VecDeque::new(),
            chunks: VecDeque::new(),
            first_chunk: 0,
            max: max.max(1),
        }
    }

    pub fn len(&self) -> usize {
        self.lines.len()
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    /// 最も古い行の番号。
    pub fn front_id(&self) -> Option<u64> {
        self.lines.front().map(|m| m.id)
    }

    /// 番号から位置（番号は単調増加なので二分探索）。
    pub fn index_of(&self, id: u64) -> Option<usize> {
        self.lines.binary_search_by_key(&id, |m| m.id).ok()
    }

    /// 古い順の `i` 番目の行。
    pub fn get(&self, i: usize) -> Option<PackedRef<'_>> {
        let m = self.lines.get(i)?;
        let data: &[u8] = if m.chunk == NO_CHUNK {
            &[]
        } else {
            let c = &self.chunks[m.chunk.wrapping_sub(self.first_chunk) as usize];
            &c.data[m.off as usize..(m.off + m.len) as usize]
        };
        let t = usize::from(m.text_len);
        let r = t + usize::from(m.n_runs) * RUN_BYTES;
        Some(PackedRef {
            id: m.id,
            wrapped: m.wrapped,
            text: &data[..t],
            runs: &data[t..r],
            cells: if m.has_cells { &data[r..] } else { &[] },
        })
    }

    /// 新しい行を足す。満杯なら先に最も古い行を捨てる（足してから捨てると一時的に上限 + 1 行になり、輪が倍に伸びる）。
    /// 捨てた行があれば true。
    pub fn push(
        &mut self,
        id: u64,
        wrapped: bool,
        text: &str,
        runs: &[(u16, PackedAttr)],
        cells: Option<&[u8]>,
    ) -> bool {
        let dropped = self.lines.len() >= self.max;
        if dropped {
            self.pop_front();
        } else if self.lines.len() == self.lines.capacity() {
            // 倍々で伸ばすが上限で止める（上限を超える容量の輪は、回るうちに使わない分まで触る）
            let len = self.lines.len();
            let want = (len * 2).max(64).min(self.max);
            self.lines.reserve_exact(want - len);
        }
        let text = &text.as_bytes()[..text.len().min(usize::from(u16::MAX))];
        let runs = &runs[..runs.len().min(usize::from(u8::MAX))];
        let cells = cells.unwrap_or(&[]);
        let need = text.len() + runs.len() * RUN_BYTES + cells.len();
        let (chunk, off) = if need == 0 {
            (NO_CHUNK, 0)
        } else {
            if self
                .chunks
                .back()
                .is_none_or(|c| c.data.capacity() - c.data.len() < need)
            {
                let size = if self.chunks.is_empty() {
                    FIRST_CHUNK
                } else {
                    CHUNK
                };
                if self.chunks.is_empty() {
                    self.first_chunk = 0;
                }
                self.chunks.push_back(Chunk {
                    data: Vec::with_capacity(size.max(need)),
                    live: 0,
                });
            }
            let seq = self
                .first_chunk
                .wrapping_add((self.chunks.len() - 1) as u32);
            let c = self.chunks.back_mut().expect("pushed above");
            let off = c.data.len() as u32;
            c.data.extend_from_slice(text);
            for &(pos, a) in runs {
                c.data.extend_from_slice(&pos.to_le_bytes());
                c.data.extend_from_slice(&a.bits().to_le_bytes());
            }
            c.data.extend_from_slice(cells);
            c.live += 1;
            (seq, off)
        };
        self.lines.push_back(Meta {
            id,
            chunk,
            off,
            len: need as u32,
            text_len: text.len() as u16,
            n_runs: runs.len() as u8,
            wrapped,
            has_cells: !cells.is_empty(),
        });
        dropped
    }

    fn pop_front(&mut self) {
        let Some(m) = self.lines.pop_front() else {
            return;
        };
        if m.chunk == NO_CHUNK {
            return;
        }
        let i = m.chunk.wrapping_sub(self.first_chunk) as usize;
        if let Some(c) = self.chunks.get_mut(i) {
            c.live -= 1;
        }
        // 先頭から空いた塊を解放する（最後の塊は書き込み中なので残す）
        while self.chunks.len() > 1 && self.chunks.front().is_some_and(|c| c.live == 0) {
            self.chunks.pop_front();
            self.first_chunk = self.first_chunk.wrapping_add(1);
        }
    }

    /// すべて捨てて、確保した領域も返す。
    pub fn clear(&mut self) {
        self.lines = VecDeque::new();
        self.chunks = VecDeque::new();
        self.first_chunk = 0;
    }

    /// 使用量の見積もり（バイト）：行の表＋塊の容量（ブロックごとの管理領域 16 バイト）。
    pub fn approx_bytes(&self) -> usize {
        self.lines.capacity() * std::mem::size_of::<Meta>()
            + self
                .chunks
                .iter()
                .map(|c| c.data.capacity() + 16)
                .sum::<usize>()
            + self.chunks.capacity() * std::mem::size_of::<Chunk>()
    }

    #[cfg(test)]
    fn chunk_count(&self) -> usize {
        self.chunks.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::attr::Attr;

    fn attr(n: u8) -> PackedAttr {
        PackedAttr::pack(&Attr {
            bold: n % 2 == 1,
            ..Attr::default()
        })
    }

    #[test]
    fn lines_round_trip() {
        let mut s = Scrollback::new(10);
        s.push(1, false, "", &[], None);
        s.push(
            2,
            true,
            "aあb",
            &[(0, attr(1)), (2, attr(0))],
            Some(&[1, 2, 1]),
        );
        s.push(3, false, "xyz", &[], None);
        assert_eq!(s.len(), 3);
        let a = s.get(0).unwrap();
        assert_eq!(
            (a.id, a.text(), a.runs().count(), a.cells()),
            (1, "", 0, &[][..])
        );
        let b = s.get(1).unwrap();
        assert!(b.wrapped);
        assert_eq!(b.text(), "aあb");
        assert_eq!(
            b.runs().collect::<Vec<_>>(),
            vec![(0, attr(1)), (2, attr(0))]
        );
        assert_eq!(b.cells(), &[1, 2, 1]);
        let c = s.get(2).unwrap();
        assert_eq!((c.text(), c.cells()), ("xyz", &[][..]));
        assert!(s.get(3).is_none());
        assert_eq!(s.index_of(2), Some(1));
        assert_eq!(s.index_of(9), None);
        assert_eq!(s.front_id(), Some(1));
    }

    #[test]
    fn full_ring_drops_the_oldest_and_keeps_its_capacity() {
        let mut s = Scrollback::new(100);
        for id in 0..100 {
            assert!(!s.push(id, false, "line", &[], None));
        }
        assert!(s.push(100, false, "line", &[], None));
        assert_eq!(s.len(), 100);
        assert_eq!(s.front_id(), Some(1));
        assert_eq!(s.lines.capacity(), 100);
        for id in 101..1000 {
            s.push(id, false, "line", &[], None);
        }
        assert_eq!(s.lines.capacity(), 100);
    }

    #[test]
    fn empty_chunks_are_released_from_the_front() {
        // 1 行 ≈ 1,000 バイト × 上限 1,000 行 ≈ 1 MB：塊は数個で、古い塊は捨てられていく
        let text = "x".repeat(1000);
        let mut s = Scrollback::new(1000);
        for id in 0..20_000 {
            s.push(id, false, &text, &[], None);
        }
        assert_eq!(s.len(), 1000);
        assert!(s.chunk_count() <= 3, "{}", s.chunk_count());
        assert_eq!(s.get(999).unwrap().id, 19_999);
        assert_eq!(s.get(0).unwrap().text().len(), 1000);
        s.clear();
        assert_eq!((s.len(), s.chunk_count(), s.approx_bytes()), (0, 0, 0));
        // 最初の塊は小さい。入らない行は次の塊へ
        s.push(1, false, "again", &[], None);
        let big = "y".repeat(65_535);
        s.push(2, false, &big, &[], None);
        assert_eq!(s.chunk_count(), 2);
        assert_eq!(s.get(0).unwrap().text(), "again");
        assert_eq!(s.get(1).unwrap().text().len(), 65_535);
    }
}
