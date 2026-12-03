# 依存の判定記録（BP-102）：`vte` と `unicode-width`（単位 #12 ターミナル）

- 日付：2026-12-03
- 対象の単位：#12 ターミナル（`specs/013-integrated-terminal`）。使う crate：新しい `ulide-term` だけ
- 根拠：ADR-008（ConPTY 直接＋vte＋Job Object）、03 §7（採用候補）、research.md R-07・R-08、憲章 原則 II

## 1. 追加するもの

| crate | 版 | 機能 | ライセンス | 推移的な依存 |
| -- | -- | -- | -- | -- |
| `vte` | 0.15.0 | `default-features = false`（`std`・`ansi` を切る） | Apache-2.0 OR MIT | `arrayvec` 0.7（MIT OR Apache-2.0）、`memchr` 2（Unlicense OR MIT） |
| `unicode-width` | 0.2.3 | `default-features = false`（`cjk` を切る：曖昧幅は狭い＝conhost と同じ） | MIT OR Apache-2.0 | なし |

いずれも許可のライセンス（原則 II）。非同期ランタイム・GUI・ネットワーク系の依存は無い。

## 2. OS・自前で足りない理由

- **VT の解釈**：Windows に VT のバイト列を解釈して画面の格子を返す API は無い（ConPTY は VT を出力するだけ）。自前の状態機械は数百行で、CSI・OSC・DCS・UTF-8 の境界の扱いのテストの負担が大きい。`vte` は Alacritty 等で使われ実績がある。
- **文字の幅**：`GetStringTypeW` は East Asian Width を返さない。手書きの表（Phase 0 の試作）は絵文字・記号を落とし結合文字を扱えず、conhost の格子と食い違って表示が崩れた。

## 3. `std` を切る理由（安全）

`vte` の `std` 版は OSC の内部のバッファが上限の無い `Vec` で、終端の無い `ESC ] 52;…` を流されると際限なく伸びる。
`no_std` 版は 1,024 バイトの `ArrayVec` で切り詰める（03 §3.4 信頼境界 2、VT23 で確かめる）。OSC はすべて捨てるので 1 KiB で十分。

## 4. 大きさ

見積もり：`vte` +10 KB、`unicode-width` +9 KB（LTO・strip の試作の計測）。実測は e2e-report.md の exe の項（SC-013：単位全体で ≤ 200 KiB）。

## 5. 代案

- 依存なし（自前の VT の状態機械＋手書きの幅の表）：A-019・A-020。正確さとテストの負担で不採用。
- `alacritty_terminal`：大きい（ADR-008 で不採用）。
- `vte` の `ansi` 機能：`bitflags`・`log`・`cursor-icon` が増える。不要。
