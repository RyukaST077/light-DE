# Contract: ulide-core の追加（名前の検証・削除の計画・タブの追従・ツリーと名前一覧の更新）

OS に依存しない（`FakeFs`・偽の `Paths` でテスト）。下の表が表駆動テストの正（憲章 原則 IV、NFR-019：BRL-009 は対象、spec FR-031・SC-007）。

## 1. 名前の検証 `workspace::name::validate`（BRL-009、M-011 §4.4、M-24、R-05）

兄弟：`main.rs`、`src`、`Ｒｅａｄｍｅ.md`。`parent_path_utf16 = 10`（特記以外）。

| ID | name | renaming_from | 期待 |
| -- | -- | -- | -- |
| NV01 | `""` | — | `Empty`（AC-055） |
| NV02 | `a:b` | — | `InvalidChar`（AC-055） |
| NV03 | `a\b`・`a/b`・`a*b`・`a?b`・`a"b`・`a<b`・`a>b`・`a|b` | — | すべて `InvalidChar` |
| NV04 | `a\u{1}b`・`a\u{1F}`・`a\u{7F}` | — | `InvalidChar`（制御文字） |
| NV05 | `CON` | — | `Reserved`（AC-055） |
| NV06 | `con.txt` | — | `Reserved`（拡張子付き：AC-055） |
| NV07 | `Lpt9.tar.gz`・`com1`・`AUX`・`nul`・`PRN` | — | `Reserved` |
| NV08 | ` CON .txt` | — | `Reserved`（最初の `.` より前を前後の空白を除いて比べる） |
| NV09 | `COM0`・`LPT10`・`CONSOLE`・`ACON` | — | `Ok`（一覧に無い） |
| NV10 | `abc.` | — | `Trailing`（AC-055） |
| NV11 | `abc ` | — | `Trailing` |
| NV12 | ` abc` | — | `Ok`（先頭の空白は許す：A-016） |
| NV13 | `Main.rs` | — | `Duplicate`（AC-055） |
| NV14 | `Main.rs` | `main.rs` | `Ok`（大文字小文字だけの名前変更：AC-055 後半） |
| NV15 | `SRC` | — | `Duplicate`（フォルダとも重複） |
| NV16 | `readme.md` | — | `Duplicate`（全角の単純な大文字小文字変換） |
| NV17 | `src` | `main.rs` | `Duplicate`（他の兄弟と重複） |
| NV18 | `a` × 255（UTF-16 255） | — | `Ok` |
| NV19 | `a` × 256 | — | `TooLong` |
| NV20 | `𠮷` × 128（UTF-16 256） | — | `TooLong`（サロゲートは 2 単位） |
| NV21 | `a` × 10、`parent_path_utf16 = 32_757` | — | `TooLong`（32,757＋1＋10＝32,768） |
| NV22 | `a` × 10、`parent_path_utf16 = 32_756` | — | `Ok`（32,767） |
| NV23 | `:` を含み末尾が `.` | — | `InvalidChar`（順序：2 が 4 より先） |
| NV24 | `CON.` | — | `Reserved`（順序：3 が 4 より先） |
| NV25 | `main.rs.`（兄弟に `main.rs`） | — | `Trailing`（順序：4 が 5 より先） |
| NV26 | `日本語.txt`・`.gitignore`・`a b.rs` | — | `Ok` |

## 2. 削除の計画 `workspace::delete::{plan, decide}`（BRL-010、R-06）

タブ：`C:\ws\src\a.rs`（未保存）、`C:\ws\src\sub\b.rs`（保存済み）、`C:\ws\src2\c.rs`（未保存）、`C:\ws\d.rs`（未保存）、無題（未保存）。

| ID | 対象・操作 | 期待 |
| -- | -- | -- |
| DL01 | `decide(false, _)` | `DoNothing`（C1） |
| DL02 | `decide(true, None)` | `Recycle`（承認後はまず移動を試す） |
| DL03 | `decide(true, Some(true))` | 完了（C2） |
| DL04 | `decide(true, Some(false))` | `AskPermanent`（C3） |
| DL05 | `plan(C:\ws\src, dir)` | `is_dir`、`unsaved_tabs = 1`（`src2` を含まない、保存済みの `b.rs` を数えない） |
| DL06 | `plan(C:\WS\SRC, dir)` | DL05 と同じ（区別なし） |
| DL07 | `plan(C:\ws\d.rs, file)` | `unsaved_tabs = 1` |
| DL08 | `plan(C:\ws\src\sub, dir)` | `unsaved_tabs = 0` |
| DL09 | `messages::c007`：ファイル・未保存 0 | 主文とパスだけ |
| DL10 | `c007`：フォルダ・未保存 2 | 主文 ＋「フォルダ内のすべての項目も移動します。」＋「保存されていない変更のあるタブが 2 個あります。タブの内容は残ります。」＋パス |
| DL11 | `c008`：フォルダ | 主文（C-008）＋「この操作は元に戻せません。」＋「フォルダ内のすべての項目も削除します。」＋パス |
| DL12 | 名前に U+202E | 文言の名前は `\u{202E}` の形（S-13） |

## 3. タブ `tabs`（R-08、M-010 §4.9、M-22）

| ID | 準備 | 操作 | 期待 |
| -- | -- | -- | -- |
| TT01 | `C:\ws\a.rs`（未保存） | `on_path_renamed(a.rs, b.rs)` | `path`・`final_path`＝`b.rs`、表示名 `b.rs`、`is_dirty` のまま、`saved_state`・`baseline` 不変（AC-054） |
| TT02 | `C:\ws\src\x.rs`、`C:\ws\src\sub\y.rs`、`C:\ws\src2\z.rs` | `on_path_renamed(src, source)` | 前 2 つが `source\…`、`src2` は不変 |
| TT03 | `C:\WS\SRC\x.rs` | `on_path_renamed(C:\ws\src, …)` | 置き換わる（区別なし） |
| TT04 | TT01 | ツールチップ・タイトル | 新しいパス・名前 |
| TT05 | 無題のタブ | `on_path_renamed` | 影響なし |
| TT06 | `a.rs` | `mark_missing` → `display()` | `missing = true` |
| TT07 | TT06 で未編集 | `needs_close_confirm` | true（M-22） |
| TT08 | TT06 | `on_saved(…)` | `missing = false` |
| TT09 | TT06 | 編集 | 編集できる（読み取り専用にしない） |
| TT10 | `tabs_under(C:\ws\src)` | — | `src` と配下だけ（`src2` を含まない） |
| TT11 | `clear_missing` | — | `missing = false`（A-013） |
| TT12 | 既存の t24 | — | 「無し」でない保存済みのタブは確認不要のまま |

## 4. ツリー `Tree` の追加（R-04。単位 #8 の W01〜W16 に続ける）

| ID | 準備 | 操作 | 期待 |
| -- | -- | -- | -- |
| W17 | `src` 展開済み・子 3（`model` も展開済み） | 親の `reload_begin` → 同じ一覧 → 完了 | `src`・`model` の項目 ID・展開状態・子が同じ |
| W18 | W17 | `rename_node(src, "source")` → 親の読み込み直し（ディスクは `source`） | `source` が展開済みで子 3、並びは自然順、`path_of(子)` が `…\source\…` |
| W19 | 兄弟 `a, b, c` で `b` | `sibling_after_removal(b)` | `c`。`c` なら `b`、1 つだけなら親 |
| W20 | `set_deleting(x, true)` | — | 表示の印が立ち、`false` で外れる |

## 5. 名前一覧 `NameIndex` の追加（R-07。単位 #8 の Q01〜Q22 に続ける。ワークスペースは Q01 と同じ）

| ID | 操作 | 期待 |
| -- | -- | -- |
| Q23 | `rename_dir("src", "source")` | `query("main")` の `main.rs` の相対フォルダが `source`。`src/model/domain.rs` は `source/model` |
| Q24 | `rename_dir("src", "source")` | `docs`・`src2`（あれば）の項目は不変 |
| Q25 | `remove_dir("src")` | `query("main")` は `MAIN_notes.txt` だけ、`query("domain")` は 0 件 |
| Q26 | `remove_dir("sr")` | 何も消えない（前方一致は区切りまで） |
| Q27 | Q23 の後 `query_chunks`（ワーカー用） | `query` と同じ結果 |
