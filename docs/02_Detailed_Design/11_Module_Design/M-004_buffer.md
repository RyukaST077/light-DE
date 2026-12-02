# M-004 buffer

← FNC-015、FNC-016、FNC-019、FNC-024、FR-021、FR-022、FR-036、FR-037、FR-040、BRL-002、ADR-006、ASM-063、NFR-005、NFR-007、TBL-003 ／ → [M-005 undo](M-005_undo.md)、[M-006 editor](M-006_editor.md)、[M-007 search](M-007_search.md)、[M-008 syntax](M-008_syntax.md)、[M-009 fileio](M-009_fileio.md)、[M-014 recovery](M-014_recovery.md)

## 1. 概要
1 タブの内容を保持するテキストバッファ。`ropey` の rope で UTF-8 テキストを持ち、行の分割・改行コードの判定（LF／CRLF のみ）・書記素（見た目の 1 文字）単位の境界・位置の変換を提供する。BOM の有無と「新しく入力する改行コード」（BRL-002）もここで保持し、保存用のバイト列を作る。複製は O(1)（ADR-006）で、ワーカーへの受け渡し（保存・退避・検索）に使う。

## 2. パッケージ/配置
- **Package**：`ulide-core`
- **File**：`crates/core/src/buffer.rs`
- **依存 crate**：`ropey`（`default-features = false`：Unicode の改行（CR 単独・NEL・LS・PS）を行区切りとして扱わず、LF だけを行区切りにする）、`unicode-segmentation`

## 3. 依存関係 (Dependencies)
- なし（`core` 内で最下層。OS に依存しない）

## 4. 公開メソッド/関数定義
### 4.1 Buffer::from_loaded
#### 概要
読み込んだバイト列からバッファを作る（M-009 の `load` の最後、ワーカー上）。
#### 引数 (Arguments)
| 引数名 | 型 | 必須 | 説明 |
| -- | -- | -- | -- |
| text | `String` | 〇 | BOM を除いた UTF-8（検証済み） |
| bom | `bool` | 〇 | BOM の有無 |
| lf / crlf | `usize` | 〇 | 開いた時点の LF・CRLF の行数（M-009 が数える） |
| new_file_eol | `Eol` | 〇 | 設定の「新規ファイルの改行コード」 |
#### 返り値 (Return Values)
| 型 | 説明 |
| -- | -- |
| `Buffer` | `new_eol` は BRL-002 の決定表で決める（LF ＞ CRLF → LF、LF ＜ CRLF → CRLF、同数 → 設定値） |

### 4.2 Buffer::new_untitled
新規タブ用の空バッファ。`bom=false`、`new_eol=設定値`（BRL-002 4、FR-037）。

### 4.3 Buffer::insert / Buffer::remove
#### 概要
編集の基本操作。位置はバイトオフセット（UTF-8 の文字境界）。
#### 引数 (Arguments)
| 引数名 | 型 | 必須 | 説明 |
| -- | -- | -- | -- |
| at / range | `usize` / `Range<usize>` | 〇 | 書記素境界であること（呼び出し側 M-006 が保証。違えば `debug_assert`） |
| text | `&str` | 〇（insert） | 挿入する文字列。改行は呼び出し側で `new_eol` に変換済み |
#### 返り値 (Return Values)
| 型 | 説明 |
| -- | -- |
| `Edit` | 変更内容（位置・削除した文字列・挿入した文字列）。Undo（M-005）と構文ハイライトの無効化（M-008）に渡す |
#### 処理フロー/ロジック
1. バイト位置 → ropey の文字位置へ変換（`byte_to_char`）。
2. `remove` の前に削除される文字列を取り出して `Edit` に入れる。
3. `revision += 1`（00_Module_Common §1.4 の古い結果の判定に使う）。
- 単位 #7 の注記（specs/007-find-replace、R-04）：`Buffer::replace(range, text) -> Edit` を足す。削除と挿入を 1 つの `Edit`（`removed`・`inserted` の両方）で返し、置換 1 件を Undo の 1 要素にする。`revision` は削除と挿入の両方をしたとき 2 増える（片方だけなら 1）。`Edit.revision` は処理後の最終値。

### 4.4 行と改行
| 関数 | 説明 |
| -- | -- |
| `line_count() -> usize` | 行数（最後の改行の後も 1 行と数える） |
| `line_text(i) -> RopeSlice` | i 行目の本文（改行を含まない。CRLF の CR も除く） |
| `line_eol(i) -> Option<Eol>` | i 行目の改行（`Lf`／`CrLf`／最終行は `None`）。行末が `\r\n` なら CrLf |
| `eol_summary() -> EolSummary` | ステータスバー表示用（`Lf`／`CrLf`／`Mixed(new_eol)`）。編集のたびに全体を数えず、`Edit` ごとに LF・CRLF の個数を増減して保持する |
| `new_eol() -> Eol` | 新しく入力する改行（BRL-002） |

- CR 単独（`\r` の後が `\n` でない）は普通の文字として扱い、行を分けない（07 SCR-001 §2.3 No.2）。

### 4.5 位置の変換と境界
| 関数 | 説明 |
| -- | -- |
| `pos_to_line_col(byte) -> (line, col)` | col は行頭からの書記素の数（0 始まり。表示は 1 始まり：07 共通 §3.3） |
| `line_col_to_pos(line, col) -> byte` | 行の書記素数を超える col は行末に丸める |
| `next_grapheme(byte) / prev_grapheme(byte)` | 書記素の境界（`unicode-segmentation` の拡張書記素クラスタ：ASM-063）。CRLF は 1 つの境界として扱う |
| `next_word(byte) / prev_word(byte)` | Unicode の単語境界（Ctrl+←→、Ctrl+BackSpace、ダブルクリック：仮置き S-25） |

- 書記素の判定は、該当行の周辺だけを取り出して行う（rope 全体を走査しない：NFR-005）。
- 実装の注記（単位 #2、R-03）：単語の移動先は次のとおり。Ctrl+→＝次の「空白以外の区間」の先頭（行末なら次の行の先頭）、Ctrl+←＝前の「空白以外の区間」の先頭（行頭なら前の行の末尾）。区間の切れ目は UAX #29 のまま（A-007）。行の残りが空白だけなら Ctrl+→ は行末、前が空白だけなら Ctrl+← は行頭（A-030）。
- 実装の注記（単位 #2、A-027）：`insert`／`remove` の位置が要求するのは文字境界だけ。書記素境界は editor（M-006）が保証する（Undo で CRLF の CR だけを戻すなど、書記素の内側の位置が正当に生じるため）。

### 4.6 Buffer::snapshot / Buffer::to_bytes
| 関数 | 説明 |
| -- | -- |
| `snapshot() -> BufferSnapshot` | rope の O(1) 複製と `bom`・`revision` |
| `BufferSnapshot::to_bytes(&self) -> Vec<u8>` | 保存用：BOM ありなら `EF BB BF` を先頭に付け、rope のバイト列を続ける（既存の改行は rope にそのまま入っているため変更されない：BRL-002 2）。ワーカー上で呼ぶ |
| `BufferSnapshot::raw_bytes()` | 退避用：BOM なしのバイト列（TBL-003） |

- 単位 #7 の注記（specs/007-find-replace、R-01）：`Buffer::chunks` と `BufferSnapshot::chunks` を足す（rope のチャンク `&str` の列。検索 `find_all` が rope ではなくチャンクの列を受け取るため。M-007 §4.1）。

## 5. 内部構造 (Struct/Member)
```rust
pub struct Buffer {
    rope: ropey::Rope,
    bom: bool,
    new_eol: Eol,
    lf_count: usize,     // 現在の LF 行数（eol_summary 用）
    crlf_count: usize,   // 現在の CRLF 行数
    revision: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Eol { Lf, CrLf }

pub enum EolSummary { Lf, CrLf, Mixed(Eol), None }

pub struct Edit {
    pub at: usize,          // バイト位置
    pub removed: String,
    pub inserted: String,
    pub revision: u64,
}

#[derive(Clone)]
pub struct BufferSnapshot { pub rope: ropey::Rope, pub bom: bool, pub revision: u64 }
```

## 6. エラーハンドリング
- 位置が範囲外・文字境界でない：呼び出し側の不具合として `debug_assert!`。リリースビルドでは最も近い有効な位置に丸める（パニックさせない）。
- バッファのサイズ制限は持たない（開く時の上限は M-009 の BRL-001。編集で 50 MB を超えても受け付ける：TBL-003 §4）。

## 改訂履歴
| バージョン | 日付 | 変更内容 | 承認者 |
| -- | -- | -- | -- |
| 1.1 | 2026-11-28 | 単位 #2 の実装に合わせた注記（単語の移動先 R-03・A-030、insert／remove の位置の不変条件 A-027） | — |
| 1.2 | 2026-11-30 | 単位 #7（specs/007-find-replace）の実装に合わせた注記（`Buffer::chunks`、`Buffer::replace` と revision の増え方 R-01・R-04） | — |
