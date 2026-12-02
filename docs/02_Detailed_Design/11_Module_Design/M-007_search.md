# M-007 search

← FNC-021、FR-028、FR-029、BRL-012、ASM-044、SCR-003、NFR-005、NFR-009 ／ 仮置き S-18、S-19、S-33〜S-37 ／ → [M-004 buffer](M-004_buffer.md)、[M-005 undo](M-005_undo.md)、[M-006 editor](M-006_editor.md)、[M-003 workers](M-003_workers.md)、[M-033 ui_overlays](M-033_ui_overlays.md)

## 1. 概要
現在のタブのファイル全体を対象に、検索語の完全一致を探し（大文字小文字の区別は切り替え、既定は区別しない）、1 件ずつ／すべての置換を行う（BRL-012）。単語単位・正規表現は対象外（ASM-044）。1 MB 以下は UI スレッドで、超える場合はワーカーで検索する（仮置き S-18）。

## 2. パッケージ/配置
- **Package**：`ulide-core`
- **File**：`crates/core/src/search.rs`

## 3. 依存関係 (Dependencies)
- `buffer::{Buffer, BufferSnapshot}`（M-004）
- `undo::UndoHistory`（M-005）：すべて置換の 1 操作化
- `editor::EditorState`（M-006）：読み取り専用の判定、選択の移動

## 4. 公開メソッド/関数定義
### 4.1 find_all
#### 概要
一致範囲をすべて求める。UI スレッド（1 MB 以下）とワーカー（1 MB 超）の両方から呼ぶ純粋関数。
#### 引数 (Arguments)
| 引数名 | 型 | 必須 | 説明 |
| -- | -- | -- | -- |
| text | `&ropey::Rope` | 〇 | 検索対象（ワーカーでは `BufferSnapshot` の rope） |
| query | `&Query` | 〇 | 検索語（1〜1,000 文字、改行なし：仮置き S-35）と区別の有無 |
| cancel | `&AtomicBool` | - | ワーカーでの中断（1 MiB ごとに確認） |
#### 返り値 (Return Values)
| 型 | 説明 |
| -- | -- |
| `Matches` | 一致範囲（バイト位置）の昇順の列。100,000 件で打ち切り `truncated=true`（仮置き S-37） |
#### 処理フロー/ロジック
1. 検索語が空なら空の結果。
2. 区別する場合：rope のチャンク列に対し、検索語のバイト列で部分一致を探す（チャンクの境界をまたぐ一致は、境界の前後 `len-1` バイトをつないで確認）。
3. 区別しない場合：検索語と本文の各文字を単純大文字小文字変換（`char::to_lowercase` が 1 文字になるものだけ変換し、複数文字になるものは変換しない：仮置き S-36）で比べる。比較は文字単位で行い、変換で長さが変わらないため一致範囲のバイト位置は元の本文の位置になる。
4. 一致した次の検索位置は一致の終端（重なる一致は数えない）。
5. 一致の境界が書記素の途中になる場合も一致として扱う（完全一致の定義どおり。BRL-012 は書記素の扱いを定めていない）（仮置き M-18: 結合文字の一部だけの検索でも見つかる方が利用者に分かりやすい）。

- 単位 #7 の注記（specs/007-find-replace、R-01、R-02、A-012）：`find_all` は rope ではなくチャンク（`&str`）の列を受け取り、手順 2 の「境界の前後をつなぐ」の代わりに KMP の状態をチャンクの境界をまたいで持ち越す（区別しない場合は 1 文字ずつ `fold` してから文字単位の KMP）。一致は `Range<usize>` ではなく `MatchRange { start: u32, end: u32 }`（8 バイト、元の本文のバイト位置）。

### 4.2 FindState::update / next / prev
#### 概要
検索バーの状態（SCR-003）。`update(query, matches)` で結果を置き換え、現在の一致を「カーソル位置以降で最初の一致」にする。`next`／`prev` は端で折り返す。選択範囲を現在の一致に合わせ、`EditorState` のカーソルを移す（Undo は `seal`）。

### 4.3 replace_one
#### 引数 (Arguments)
| 引数名 | 型 | 必須 | 説明 |
| -- | -- | -- | -- |
| ed | `&mut EditorState` | 〇 | 対象のタブ |
| state | `&mut FindState` | 〇 | 現在の一致 |
| replacement | `&str` | 〇 | 置換語（0〜1,000 文字、改行なし） |
#### 返り値 (Return Values)
| 型 | 説明 |
| -- | -- |
| `Result<bool, EditRejected>` | 置換したら `true`。現在の一致が選択されていなければ次の一致を選ぶだけで `false`（SCR-003 §3）。読み取り専用は `ReadOnly`（BRL-012 5） |
#### 処理フロー/ロジック
1. 選択範囲が現在の一致と同じなら置換（Undo 1 操作、`EditKind::Other`）。
2. 置換後の位置から再検索（1 MB 以下は同期、超えるならワーカー）し、次の一致を選ぶ。

### 4.4 replace_all
#### 返り値 (Return Values)
| 型 | 説明 |
| -- | -- |
| `Result<usize, EditRejected>` | 置換した件数（I-008 に表示） |
#### 処理フロー/ロジック
1. 読み取り専用なら `ReadOnly`。
2. `find_all`（`truncated` でも全件を対象にするため、打ち切りなしで UI スレッド上で求める）（仮置き M-19: すべて置換は利用者が明示した一括操作で、件数表示の打ち切りとは目的が違う。大きなファイルでは数百 ms かかりうるが、操作の完了を待つ意図が明確）。
3. `undo.begin_group()` → 末尾の一致から先頭へ向かって置き換え（前の位置がずれないように）→ `end_group()`（1 回の Undo で戻る：FR-029）。
4. 一致の強調を消し、件数を返す。

- 単位 #7 の注記（R-04、R-06、A-011、A-018）：`replace_one`／`replace_all` は `EditorState` を直接変えず、置換・選択の移動を `EditCmd::ReplaceRanges`／`EditCmd::Select` として `EditorState::apply` に通す（M-006 §4.1）。`search` は計画（`plan_replace_one`、`next`／`prev`）と一致の算出だけを持つ。1 MB 超の 1 件置換の後は、手元の一覧の後ろの一致を長さの差だけずらした仮の一覧から次の一致を選び、すぐにワーカーで再検索する。

## 5. 内部構造 (Struct/Member)
```rust
pub struct Query { pub text: String, pub case_sensitive: bool }

pub struct Matches { pub ranges: Vec<Range<usize>>, pub truncated: bool, pub revision: u64 }

pub struct FindState {
    pub query: Query,
    pub replacement: String,
    pub matches: Matches,
    pub current: Option<usize>,     // matches.ranges の添字
    pub pending: bool,              // ワーカーで検索中（「検索中…」表示）
}

pub const MATCH_LIMIT: usize = 100_000;              // 仮置き S-37
pub const SYNC_SEARCH_LIMIT: usize = 1_000_000;      // 1 MB（仮置き S-18）
pub const DEBOUNCE: Duration = Duration::from_millis(150);
```
- 単位 #7 の注記（R-02、R-03、A-012）：`Matches.ranges` は `Vec<MatchRange>`、`Matches.revision` の代わりに `FindState.key = (TabId, revision)` を持ち、ワーカーの結果は `req` と `key` の両方が一致したときだけ反映する。`count_label()` は `CountLabel` の列挙を返し、判定の順は 検索語が空 → 検索中（`pending`）→ 一致なし（I-004）→ `{i}/{n}`（打ち切りは `{i}/100,000+`）。

## 6. エラーハンドリング
- 読み取り専用での置換：`EditRejected::ReadOnly`（置換ボタンは M-033 で無効化しておく）。
- ワーカーの結果の `revision` が現在のバッファと違う：捨てて再検索（M-002 §4.3）。
- 検索語の長さ超過：入力欄（M-033）で 1,000 文字までに制限するため発生しない。
