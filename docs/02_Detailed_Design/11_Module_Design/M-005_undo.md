# M-005 undo

← FNC-018、FR-024、FR-029、BRL-008、BRL-012、EX-016、ASM-041 ／ → [M-004 buffer](M-004_buffer.md)、[M-006 editor](M-006_editor.md)、[M-007 search](M-007_search.md)

## 1. 概要
1 タブの Undo／Redo 履歴。編集（`Edit`：M-004）を「1 操作」単位にまとめて保持し、1 タブあたり 10,000 操作を超えたら最も古い操作から捨てる（BRL-008、EX-016）。まとめ方は仮置き M-07 のとおり。「すべて置換」は 1 操作（FR-029）。

## 2. パッケージ/配置
- **Package**：`ulide-core`
- **File**：`crates/core/src/undo.rs`

## 3. 依存関係 (Dependencies)
- `buffer::{Buffer, Edit}`（M-004）

## 4. 公開メソッド/関数定義
### 4.1 UndoHistory::record
#### 概要
編集 1 件を履歴に加える。直前の操作にまとめられるなら、その操作に追加する。
#### 引数 (Arguments)
| 引数名 | 型 | 必須 | 説明 |
| -- | -- | -- | -- |
| edit | `Edit` | 〇 | M-004 が返した変更 |
| kind | `EditKind` | 〇 | `Type`（文字入力）／`DeleteBack`／`DeleteForward`／`Other`（改行・貼り付け・切り取り・IME 確定・置換など） |
| now | `Instant` | 〇 | 入力時刻 |
| cursor_before | `Selection` | 〇 | Undo 後に戻すカーソル・選択 |
#### 返り値 (Return Values)
| 型 | 説明 |
| -- | -- |
| `()` | |
#### 処理フロー/ロジック（仮置き M-07）
1. Redo 側の履歴を捨てる。
2. 次のすべてを満たせば直前の操作にまとめる：`kind` が直前と同じ `Type` または同じ方向の削除、`edit.at` が直前の編集の終端（入力）または始端（BackSpace）と連続、直前から 1 秒以内、`open` フラグが立っている（カーソル移動・他のコマンドで `seal()` されていない）、挿入文字列に改行を含まない。
3. まとめられなければ新しい操作を積む。
   - 実装の注記（単位 #2、A-027）：選択範囲の置き換え・改行のグループは `Other` として記録する（直後の入力は新しい操作）。まとめた入力・削除は、操作内で 1 つの `Edit` に畳む（操作数が 10,000 でもメモリは入力量に比例するだけ）。
4. 操作数が 10,000 を超えたら先頭（最も古い）を捨てる（EX-016）。

### 4.2 UndoHistory::seal
#### 概要
直前の操作を閉じ、次の編集を必ず新しい操作にする。カーソル移動・マウスクリック・コマンド実行・タブ切り替え・保存のときに M-006 が呼ぶ。

### 4.3 UndoHistory::begin_group / end_group
#### 概要
複数の編集を 1 操作にする（すべて置換、自動インデント付きの改行、選択範囲の置き換え入力）。`begin_group` から `end_group` までの `record` を 1 つの操作に入れる。

### 4.4 UndoHistory::undo / redo
#### 引数 (Arguments)
| 引数名 | 型 | 必須 | 説明 |
| -- | -- | -- | -- |
| buffer | `&mut Buffer` | 〇 | 適用先 |
#### 返り値 (Return Values)
| 型 | 説明 |
| -- | -- |
| `Option<Selection>` | 適用後のカーソル・選択。履歴が無ければ `None`（何もしない） |
#### 処理フロー/ロジック
1. `undo`：最新の操作の各 `Edit` を逆順に逆適用（`inserted` を削除して `removed` を挿入）。操作を Redo 側へ移す。`cursor_before` を返す。
2. `redo`：Redo 側の最新の操作を順に適用し、Undo 側へ戻す。適用後のカーソルは最後の `Edit` の終端。
3. Undo・Redo もバッファの `revision` を進める。開いた時点の内容に戻っても未保存のまま（02 §7.3 の補足）。

### 4.5 UndoHistory::clear
再読み込み（BRL-005 C1、SCR-010 の再読み込み）で呼ぶ。履歴をすべて捨てる。

## 5. 内部構造 (Struct/Member)
```rust
pub struct UndoHistory {
    undo: VecDeque<Op>,     // 最大 10,000（BRL-008）
    redo: Vec<Op>,
    open: bool,             // 直前の Op にまとめてよいか
    group_depth: u32,
}

struct Op {
    edits: Vec<Edit>,       // 適用順
    kind: EditKind,
    cursor_before: Selection,
    last_at: Instant,
}

pub enum EditKind { Type, DeleteBack, DeleteForward, Other }

pub const UNDO_LIMIT: usize = 10_000;
pub const MERGE_WINDOW: Duration = Duration::from_secs(1);   // 仮置き M-07
```

- メモリ：`Edit` は変更された文字列だけを持つ（全体の複製を持たない）。「すべて置換」で巨大な差分になっても上限は操作数で数える（バイト数の上限は設けない：BRL-008 は操作数で定義）。
- 実装の注記（単位 #3）：`Op` に `id`、`UndoHistory` に `base_id`（履歴の先頭より前の状態）を持ち、現在の状態を `state_id` で表す。未保存かどうかは、保存時の `state_id` と現在の `state_id` の比較で判定する（R-10）。

## 6. エラーハンドリング
- 失敗する処理は無い。Undo の適用でバッファと履歴が食い違った場合（不具合）は `debug_assert` で検出し、リリースでは履歴を `clear` して編集内容を守る（内容は失わない）。

## 改訂履歴
| バージョン | 日付 | 変更内容 | 承認者 |
| -- | -- | -- | -- |
| 1.1 | 2026-11-28 | 単位 #2 の実装に合わせた注記（`Other` の記録、まとめた編集を 1 つの `Edit` に畳む A-027） | — |
| 1.2 | 2026-11-28 | 単位 #3（003-file-open-save）の実装に合わせて注記（`state_id`：Op.id／base_id、未保存の判定 R-10） | — |
