//! model：VT の解釈（`vte` の `Perform`）と画面のモデル（M-017 §4.2、data-model §2.4、R-07）。
//!
//! BRL-014 の範囲（色 16／256／RGB、太字、下線、反転、カーソル移動、行・画面の消去、復帰）だけを実装し、
//! それ以外（代替画面・スクロール領域・マウス報告・OSC・DCS など）は表示せずに捨てる（03 §3.4）。
//! 端末への問い合わせ（`ESC[6n`・`ESC[5n`・`ESC[c`）には最小限の応答を `reply` へ積む（I-08）。
//! 解釈は失敗しない（不明なものは捨てる）。

use vte::{Params, Parser, Perform};

use crate::attr::{Attr, Color};
use crate::grid::Grid;
use crate::width;

/// 解釈で変わるモード（キーの符号化・貼り付けが参照する）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Modes {
    /// `?1h`／`?1l`：矢印キーを `ESC O A`〜 にする。
    pub app_cursor: bool,
    /// `?2004h`／`?2004l`：貼り付けを `ESC[200~`〜`ESC[201~` で囲む。
    pub bracketed_paste: bool,
}

pub struct Model {
    grid: Grid,
    parser: Parser,
    modes: Modes,
}

impl Model {
    pub fn new(cols: u16, rows: u16) -> Model {
        Model {
            grid: Grid::new(cols, rows),
            parser: Parser::new(),
            modes: Modes::default(),
        }
    }

    pub fn grid(&self) -> &Grid {
        &self.grid
    }

    pub fn grid_mut(&mut self) -> &mut Grid {
        &mut self.grid
    }

    pub fn modes(&self) -> Modes {
        self.modes
    }

    /// シェルの出力を解釈して画面を更新する。問い合わせへの応答は `reply` の末尾に足す。
    /// 1 回の呼び出しで渡すのは 16 KiB 程度まで（呼び出し側が分ける：R-03）。分割された UTF-8・エスケープ列は続きから解釈する。
    pub fn feed(&mut self, bytes: &[u8], reply: &mut Vec<u8>) {
        let mut p = Performer {
            grid: &mut self.grid,
            modes: &mut self.modes,
            reply,
        };
        self.parser.advance(&mut p, bytes);
    }

    /// 通知の 1 行（I-301 のプロセス終了など）を、シェルの出力と同じ画面の最後に追記する。
    /// 桁が 0 でなければ先に改行し、属性は既定にして書く（折り返し・スクロールは通常どおり）。
    pub fn append_notice(&mut self, text: &str) {
        self.grid.set_attr(Attr::default());
        if self.grid.cursor().col != 0 || self.grid.cursor().pending_wrap {
            self.grid.carriage_return();
            self.grid.newline();
        }
        for c in text.chars() {
            let w = width::cells(c);
            if !c.is_control() {
                self.grid.put_char(c, w);
            }
        }
    }
}

struct Performer<'a> {
    grid: &'a mut Grid,
    modes: &'a mut Modes,
    reply: &'a mut Vec<u8>,
}

/// CSI の引数（各引数の先頭の値）。引数なし・省略は 0。
struct Args {
    v: [u16; 32],
    n: usize,
}

impl Args {
    fn new(params: &Params) -> Args {
        let mut a = Args { v: [0; 32], n: 0 };
        for g in params.iter() {
            if a.n < a.v.len() {
                a.v[a.n] = g.first().copied().unwrap_or(0);
                a.n += 1;
            }
        }
        a
    }

    /// `i` 番目。無い・0 なら `default`。
    fn get(&self, i: usize, default: u16) -> u16 {
        match self.v.get(i) {
            Some(&v) if i < self.n && v != 0 => v,
            _ => default,
        }
    }

    /// 先頭の引数そのもの（無ければ 0）。
    fn first(&self) -> u16 {
        if self.n > 0 { self.v[0] } else { 0 }
    }
}

impl Performer<'_> {
    fn set_private_mode(&mut self, params: &Params, on: bool) {
        for g in params.iter() {
            match g.first().copied().unwrap_or(0) {
                1 => self.modes.app_cursor = on,
                25 => self.grid.set_cursor_visible(on),
                2004 => self.modes.bracketed_paste = on,
                // 代替画面（?47・?1047・?1049）・マウス報告（?1000 など）・その他は捨てる（BRL-014 の対象外）
                _ => {}
            }
        }
    }

    fn sgr(&mut self, params: &Params) {
        let mut a = self.grid.attr();
        // 引数を（値, サブパラメータの列）に分けて走査する。`38;5;n` のように後続の引数を使うものがあるので添字で進める
        let groups: Vec<&[u16]> = params.iter().collect();
        if groups.is_empty() {
            a = Attr::default();
        }
        let mut i = 0;
        while i < groups.len() {
            let g = groups[i];
            i += 1;
            let code = g.first().copied().unwrap_or(0);
            match code {
                0 => a = Attr::default(),
                1 => a.bold = true,
                4 => a.underline = g.get(1) != Some(&0),
                7 => a.inverse = true,
                22 => a.bold = false,
                24 => a.underline = false,
                27 => a.inverse = false,
                30..=37 => a.fg = Color::Indexed((code - 30) as u8),
                39 => a.fg = Color::Default,
                40..=47 => a.bg = Color::Indexed((code - 40) as u8),
                49 => a.bg = Color::Default,
                90..=97 => a.fg = Color::Indexed((code - 90 + 8) as u8),
                100..=107 => a.bg = Color::Indexed((code - 100 + 8) as u8),
                38 | 48 => {
                    let color = if g.len() > 1 {
                        // コロン形式：38:5:n、38:2:r:g:b、38:2::r:g:b（色空間の番号が入る）
                        parse_colon_color(g)
                    } else {
                        // セミコロン形式：38;5;n、38;2;r;g;b（後続の引数を読む）
                        let kind = groups.get(i).map(|g| g[0]);
                        match kind {
                            Some(5) => {
                                let c = groups.get(i + 1).map(|g| g[0]);
                                i += 2;
                                c.and_then(|n| u8::try_from(n).ok()).map(Color::Indexed)
                            }
                            Some(2) => {
                                let rgb = (1..=3)
                                    .map(|k| groups.get(i + k).map(|g| g[0]))
                                    .collect::<Vec<_>>();
                                i += 4;
                                match rgb[..] {
                                    [Some(r), Some(g), Some(b)] => {
                                        Some(Color::Rgb(clamp8(r), clamp8(g), clamp8(b)))
                                    }
                                    _ => None,
                                }
                            }
                            _ => {
                                // 種類が不明・引数が足りない：残りは解釈できないので捨てる
                                i = groups.len();
                                None
                            }
                        }
                    };
                    if let Some(c) = color {
                        if code == 38 {
                            a.fg = c;
                        } else {
                            a.bg = c;
                        }
                    }
                }
                // 2（淡色）・3（斜体）・5（点滅）・その他は無視
                _ => {}
            }
        }
        self.grid.set_attr(a);
    }
}

fn clamp8(v: u16) -> u8 {
    v.min(255) as u8
}

/// コロン形式の色（`g` は 38／48 から始まるサブパラメータ付きの 1 引数）。
fn parse_colon_color(g: &[u16]) -> Option<Color> {
    match g.get(1).copied() {
        Some(5) => g
            .get(2)
            .and_then(|&n| u8::try_from(n).ok())
            .map(Color::Indexed),
        Some(2) => {
            // 38:2:r:g:b（5 要素）か 38:2:<色空間>:r:g:b（6 要素以上）
            let rgb = if g.len() >= 6 {
                &g[3..6]
            } else if g.len() == 5 {
                &g[2..5]
            } else {
                return None;
            };
            Some(Color::Rgb(clamp8(rgb[0]), clamp8(rgb[1]), clamp8(rgb[2])))
        }
        _ => None,
    }
}

impl Perform for Performer<'_> {
    fn print(&mut self, c: char) {
        let w = if (' '..='~').contains(&c) {
            1
        } else if c.is_control() {
            return;
        } else {
            width::cells(c)
        };
        self.grid.put_char(c, w);
    }

    fn execute(&mut self, byte: u8) {
        match byte {
            0x08 => self.grid.backspace(),
            0x09 => self.grid.tab(),
            0x0A..=0x0C => self.grid.newline(),
            0x0D => self.grid.carriage_return(),
            // 0x07（ベル）とその他の制御文字は何もしない
            _ => {}
        }
    }

    fn csi_dispatch(&mut self, params: &Params, intermediates: &[u8], ignore: bool, action: char) {
        if ignore {
            return;
        }
        match intermediates {
            [] => {}
            [b'?'] => {
                match action {
                    'h' => self.set_private_mode(params, true),
                    'l' => self.set_private_mode(params, false),
                    _ => {}
                }
                return;
            }
            // `ESC[>c`（2 次の DA）・`ESC[2 q`（カーソルの形）など：捨てる
            _ => return,
        }
        let a = Args::new(params);
        let n = i32::from(a.get(0, 1));
        match action {
            'A' => self.grid.move_rel(-n, 0),
            'B' => self.grid.move_rel(n, 0),
            'C' => self.grid.move_rel(0, n),
            'D' => self.grid.move_rel(0, -n),
            'E' => {
                self.grid.move_rel(n, 0);
                self.grid.carriage_return();
            }
            'F' => {
                self.grid.move_rel(-n, 0);
                self.grid.carriage_return();
            }
            'G' => {
                let row = self.grid.cursor().row;
                self.grid.move_to(row, a.get(0, 1) - 1);
            }
            'd' => {
                let col = self.grid.cursor().col;
                self.grid.move_to(a.get(0, 1) - 1, col);
            }
            'H' | 'f' => self.grid.move_to(a.get(0, 1) - 1, a.get(1, 1) - 1),
            'J' => self.grid.erase_display(a.first()),
            'K' => self.grid.erase_line(a.first()),
            '@' => self.grid.insert_chars(a.get(0, 1)),
            'P' => self.grid.delete_chars(a.get(0, 1)),
            'X' => self.grid.erase_chars(a.get(0, 1)),
            'L' => self.grid.insert_lines(a.get(0, 1)),
            'M' => self.grid.delete_lines(a.get(0, 1)),
            'm' => self.sgr(params),
            's' => self.grid.save_cursor(),
            'u' => self.grid.restore_cursor(),
            'n' => match a.first() {
                6 => {
                    let c = self.grid.cursor();
                    self.reply
                        .extend_from_slice(format!("\x1b[{};{}R", c.row + 1, c.col + 1).as_bytes());
                }
                5 => self.reply.extend_from_slice(b"\x1b[0n"),
                _ => {}
            },
            'c' if a.first() == 0 => self.reply.extend_from_slice(b"\x1b[?1;0c"),
            // スクロール領域（r）・その他は捨てる
            _ => {}
        }
    }

    fn esc_dispatch(&mut self, intermediates: &[u8], ignore: bool, byte: u8) {
        if ignore || !intermediates.is_empty() {
            // `ESC ( B`（文字集合の指定）など
            return;
        }
        match byte {
            b'7' => self.grid.save_cursor(),
            b'8' => self.grid.restore_cursor(),
            b'c' => {
                self.grid.reset();
                *self.modes = Modes::default();
            }
            b'D' => self.grid.newline(),
            b'E' => {
                self.grid.carriage_return();
                self.grid.newline();
            }
            b'M' => self.grid.reverse_index(),
            _ => {}
        }
    }

    // OSC・DCS（hook／put／unhook）は何もしない（03 §3.4 信頼境界 2）。OSC の内部のバッファは vte（no_std）が 1 KiB で切り詰める。
    fn osc_dispatch(&mut self, _params: &[&[u8]], _bell_terminated: bool) {}
    fn hook(&mut self, _params: &Params, _intermediates: &[u8], _ignore: bool, _action: char) {}
    fn put(&mut self, _byte: u8) {}
    fn unhook(&mut self) {}
}
