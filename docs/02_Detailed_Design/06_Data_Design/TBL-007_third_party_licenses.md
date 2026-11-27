# third_party_licenses（第三者ライセンス一覧）

← [RPT-004](../../01_Project_Design/05_Feature_List.md#RPT-004)、[FNC-039](../../01_Project_Design/05_Feature_List.md#FNC-039)、[FNC-040](../../01_Project_Design/05_Feature_List.md#FNC-040)、[BAT-004](../../01_Project_Design/05_Feature_List.md#BAT-004)、NFR-016、CON-012、ADR-014

## 1. 概要
配布物（zip）に同梱する、IDE 本体が依存する全 crate（間接依存を含む）のライセンス表示。リリースごとに `Cargo.lock` から生成する。開発専用の crate（`perf`、`xtask` とその依存、dev-dependencies）は含めない（配布物に入らないため）。

- 配布物内のパス：`THIRD_PARTY_LICENSES.txt`（zip のルート）
- 生成：BAT-004 の中で cargo-about（仮置き D-15）を使い、テンプレートからテキストを出力する
- 文字コード：UTF-8（BOM 付き）、改行 CRLF（仮置き: 利用者がメモ帳で開くことを想定した配布物の文書のため、IDE データ領域の規則（BOM なし・LF）の例外とする）

## 2. テーブル定義
### 2.1 一覧部（crate ごとに 1 行）
| カラム名 | 論理名 | 型 | 長さ/精度 | NULL | PK | FK | Default | 備考 |
| -- | -- | -- | -- | -- | -- | -- | -- | -- |
| name | crate 名 | 文字列 | ≤ 64 | No | Yes | - | - | 昇順 |
| version | 版 | 文字列 | SemVer | No | Yes | - | - | 同名で複数版あれば両方 |
| license | ライセンス | SPDX 式 | ≤ 128 | No | - | - | - | 例：`MIT OR Apache-2.0` |
| license_ref | 本文への参照 | 文字列 | `[L<n>]` | No | - | Yes | - | §2.2 の見出し番号 |
| repository | 出典 | URL 文字列 | ≤ 256 | Yes | - | - | - | Cargo.toml の repository |

### 2.2 本文部（ライセンス本文ごとに 1 回）
| カラム名 | 論理名 | 型 | 備考 |
| -- | -- | -- | -- |
| ref | 見出し番号 | `[L<n>]` | |
| spdx_id | ライセンス ID | SPDX | |
| text | 本文（著作権表示を含む） | テキスト | 同一本文は 1 回だけ記載（仮置き D-15） |

### 2.3 出力例
```text
Ultra Lightweight IDE - Third Party Licenses
Generated: 2026-11-27 (Cargo.lock sha256: 3f2a…)

ropey 1.6.1                MIT                         [L1]
toml 0.8.19                MIT OR Apache-2.0           [L1][L2]
unicode-segmentation 1.12  MIT OR Apache-2.0           [L1][L2]
vte 0.13.0                 Apache-2.0 OR MIT           [L1][L2]
windows 0.58.0             MIT OR Apache-2.0           [L1][L2]
...

==== [L1] MIT ====
Copyright (c) ...
Permission is hereby granted, ...
```

## 3. インデックス定義
該当なし（生成物）。

## 4. 制約・トリガー
- 許可ライセンス（ADR-014）：MIT / Apache-2.0 / BSD-2-Clause / BSD-3-Clause / Zlib / ISC / Unicode-3.0。これ以外を含む場合、生成前の cargo-deny（BAT-004）で失敗させる。
- 生成物と `Cargo.lock` の不一致を防ぐため、zip の作成（FNC-040）時に毎回生成し直す。

## 5. 備考
- サイズ：数十〜百数十 KiB を想定（NFR-006 の 20 MB に対し十分小さい）。
