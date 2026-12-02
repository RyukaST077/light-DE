# Contract: core（外部変更の判定・タブ・監視の対象・echo・ツリー／一覧の計画）

`cargo test -p ulide-core`。OS なし（`FakePaths` の大文字小文字を区別しない比較）。各行が 1 テスト。BRL-005 の行はテスト名に条件列 ID を入れる（NFR-019）。

## 1. `external_change::decide`（BRL-005、R-05）— EC01〜EC18

表記：d=dirty、c=conflict、m=missing、r=reloading、B=baseline の値、A=ack の値、X=別の値。

| ID | facts | stat | 期待 | 条件列 |
| -- | -- | -- | -- | -- |
| EC01 | 保存済み、B | exists, X | `Reload` | C1 `brl005_c1_saved_modified_reloads` |
| EC02 | 読み取り専用（保存済み）、B | exists, X | `Reload` | C1（M-012 §4.1 の 3） |
| EC03 | d、B | exists, X | `Conflict` | C2 `brl005_c2_unsaved_modified_becomes_conflict` |
| EC04 | d c、B | exists, X | `Nothing` | C2 継続（バーは 1 つ） |
| EC05 | 保存済み、B | exists=false | `MarkMissing` | C3 |
| EC06 | d、B | exists=false | `MarkMissing` | C3 |
| EC07 | d c、B | exists=false | `MarkMissing` | C3（競合を解く：SCR-010 §4） |
| EC08 | 保存済み、B | exists, is_dir | `MarkMissing` | C3（場所がフォルダ） |
| EC09 | m、B | exists=false | `Nothing` | C3 継続 |
| EC10 | m、B | exists, B | `ClearMissing` | 復帰（ごみ箱からの復元） |
| EC11 | m（未編集）、B | exists, X | `Reload` | 復帰 M-26（保存済み） |
| EC12 | m d、B | exists, X | `Conflict` | 復帰 M-26（未保存） |
| EC13 | 保存済み、B | exists, B | `Nothing` | 変更なし（自分の保存の echo） |
| EC14 | d、B | exists, B | `Nothing` | 変更なし |
| EC15 | d（保持の後）、B、A | exists, A | `Nothing` | A-013 |
| EC16 | d（保持の後）、B、A | exists, X | `Conflict` | A-013（新しい変更） |
| EC17 | r、B | exists, X | `Defer` | A-015 |
| EC18 | 保存済み、B | `Err(PermissionDenied)` | `Nothing` | M-012 §6 |

## 2. `Tabs`（R-11）— TR01〜TR14

| ID | 操作 | 期待 |
| -- | -- | -- |
| TR01 | 10 行の文書、カーソル (7, 3)、`reload`（20 行） | カーソル (7, 3)、選択なし、Undo 空、`is_dirty()=false`、`baseline` 新 |
| TR02 | カーソル (7, 9)、`reload`（3 行、各 2 文字） | カーソル (2, 2)（最終行・行の長さ） |
| TR03 | `top_line=50`、`reload`（10 行） | `top_line` ≤ 9 |
| TR04 | 競合＋保持の印、`reload` | `conflict=false`、`confirm_on_next_save=false`、`ack=None`、`missing=false` |
| TR05 | 読み取り専用で開いたファイル、`reload`（書き込み可に変わった） | `read_only=false` |
| TR06 | `.rs`、`reload` | `Highlighter` が新しい（版が 0 から） |
| TR07 | 未保存、`mark_conflict` | `conflict=true`、`is_dirty()=true`、`display().dirty=true` |
| TR08 | 競合、`keep_mine(ack)` | `conflict=false`、`confirm_on_next_save=true`、`ack=Some` |
| TR09 | 競合、`mark_missing` | `conflict=false`、`missing=true`、内容・未保存は同じ |
| TR10 | 競合で編集を元に戻して未保存でなくなった | `conflict=true` のまま、`needs_close_confirm()=true`（A-014） |
| TR11 | 保持の印、`on_saved` | 印・`ack`・`conflict`・`missing` がすべて解ける |
| TR12 | `set_baseline_only` | 内容・Undo・状態が同じ、`baseline` だけ新 |
| TR13 | `needs_close_confirm`：保存済み／未保存／競合／未編集の無し | false／true／true／true（M-22） |
| TR14 | `fileio::plan_save(Overwrite)`：`confirm_on_next_save=true`／false | `NeedConfirmExternal`／`Ready` |

## 3. `wanted_folders`・`diff`（R-06）— WT01〜WT12

| ID | 条件 | 期待 |
| -- | -- | -- |
| WT01 | ワークスペースなし、`C:\a\x.txt`・`C:\a\y.txt`・`D:\b\z.txt` | `[C:\a, D:\b]`（同じフォルダは 1 つ） |
| WT02 | ルート `C:\ws`、`C:\ws\src\m.rs` | `[]`（ルートの監視で足りる） |
| WT03 | ルート `C:\ws`、`C:\WS\SRC\m.rs`（大文字） | `[]`（same_path） |
| WT04 | ルート `C:\ws`、`C:\ws2\m.rs` | `[C:\ws2]`（前方一致は区切り文字まで） |
| WT05 | ルート `C:\ws`（除外 `target`）、`C:\ws\target\gen.rs` | `[C:\ws\target]`（A-003） |
| WT06 | ルート `C:\ws`、`C:\ws\.git\COMMIT_EDITMSG` | `[C:\ws\.git]` |
| WT07 | 無題のタブだけ | `[]` |
| WT08 | `C:\a\x.txt` を閉じた（`C:\a` の最後のタブ） | `diff` が `C:\a` の id を外す |
| WT09 | `C:\a\x.txt` を `D:\b\x.txt` へ別名保存 | `diff` が `D:\b` を足し `C:\a` を外す |
| WT10 | ワークスペースを `C:\ws` に開いた、`C:\ws\a.rs` のタブ（前は外のタブ） | `diff` が `C:\ws` のフォルダの監視を外す |
| WT11 | ワークスペースを `C:\ws` から `C:\other` に置き換えた、`C:\ws\a.rs` のタブ | `[C:\ws]`（外のタブとして続ける） |
| WT12 | `\\?\` 付きの長いパス | 同じ規則（`normalize` 済みのパスで比べる） |

## 4. `SelfChanges`（R-10）— SE01〜SE08

| ID | 条件 | 期待 |
| -- | -- | -- |
| SE01 | `Created(C:\ws\src\n.rs)` を記録、`Added src\n.rs` | `take_matching=true`、2 回目は false（1 回だけ） |
| SE02 | `Removed(C:\ws\a.rs)`、`Removed a.rs` | true |
| SE03 | `Renamed(a.rs→b.rs)`、`RenamedFrom a.rs`・`RenamedTo b.rs` | 両方 true |
| SE04 | `Created(n.rs)`、`Removed n.rs`（種類が違う） | false |
| SE05 | 記録から 2.1 秒後の照合 | false、記録は掃除される |
| SE06 | 257 件の記録 | 最も古いものが消え、件数 256 |
| SE07 | 大文字小文字の違い `SRC\N.RS` | true |
| SE08 | `Modified`（内容の変更）は記録と照合しない | false（タブの判定は stat に任せる） |

## 5. `plan_tree`・`DirReloadState`（R-07）— TP01〜TP14

| ID | ツリー | 変更 | 期待 |
| -- | -- | -- | -- |
| TP01 | `src`（Loaded、子 `a.rs`） | `Added src\b.rs` | `reload=[src]` |
| TP02 | 同上 | `Added src\a.rs`（既にある） | `reload=[]`（冪等） |
| TP03 | 同上 | `Removed src\zz.rs`（無い） | `reload=[]` |
| TP04 | 同上 | `Removed src\a.rs` | `reload=[src]` |
| TP05 | 同上 | `RenamedFrom src\a.rs`・`RenamedTo src\c.rs` | `reload=[src]`（1 つ） |
| TP06 | `docs`（NotLoaded） | `Added docs\x.md` | `reload=[]`（A-004） |
| TP07 | `docs`（Loaded、折りたたみ） | `Added docs\x.md` | `reload=[docs]` |
| TP08 | `src` | `Modified src\a.rs` | `reload=[]` |
| TP09 | `src`・`src\deep`（Loaded） | `Added src\deep\x\y.rs`（`x` は未読み込み） | `reload=[]`（親 `x` が無い／未読み込み） |
| TP10 | ルート | `Added new.txt` | `reload=[root]` |
| TP11 | 任意 | overflow | `reload` = Loaded のフォルダすべて |
| TP12 | 任意 | `WatchEvent::Gone(root)` 相当 | `root_gone=true` |
| TP13 | `DirReloadState`：`src` 実行中に依頼 2 回 | 追加は 1 回だけ（`again`）、完了で 1 回出す、その完了でもう出さない |
| TP14 | 10,000 件の `Added` が同じフォルダ | `reload=[そのフォルダ]` 1 件、処理 ≤ 5 ms（リリースビルドの単体の計測） |

## 6. `plan_index`・`insert_if_absent`（R-09、R-08）— IP01〜IP10

| ID | 一覧の状態 | 変更 | 期待 |
| -- | -- | -- | -- |
| IP01 | Complete | `Removed src\a.rs` | `remove=[(src,a.rs)]`、`remove_dirs=[src/a.rs]` |
| IP02 | Complete | `Added src\b.rs` | `classify=[src/b.rs]` |
| IP03 | Complete | `RenamedFrom a.rs`・`RenamedTo b.rs` | `remove` に a、`classify` に b |
| IP04 | Complete | `Modified src\a.rs` | 何もしない |
| IP05 | Complete | overflow | `rebuild=true` |
| IP06 | Complete | 2,001 件 | `rebuild=true`（INDEX_DIFF_MAX） |
| IP07 | Building | `Added x.rs` | 差分なし、`stale_after_build` を立てる（A-018） |
| IP08 | なし（未作成） | 任意 | 何もしない |
| IP09 | `insert_if_absent(src, a.rs)` を 2 回 | 1 回目 true、2 回目 false、件数 +1 |
| IP10 | 除外対象 `target\x.rs` の `Added` | 何もしない |
