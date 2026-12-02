# Contract: ulide-core::workspace（除外・自然順・ツリー・名前一覧）

`crates/core/src/workspace.rs` と `workspace/{exclude,natural,tree,index}.rs`。OS に依存しない（`FsOps` は `FakeFs` に差し替える）。下の表が表駆動テストの正（憲章 原則 IV、spec FR-035・SC-007）。

## 1. 除外 `ExcludeRules`（BRL-011 1、TBL-001 §5、R-03）

`from_list(list).is_excluded(rel_dir, name)`。`rel_dir` は `/` 区切り（ルートは `""`）。

| ID | list | rel_dir | name | 期待 |
| -- | -- | -- | -- | -- |
| X01 | `[]` | `""` | `.git` | true（常に除外） |
| X02 | `[]` | `"a/b"` | `.GIT` | true（どの階層でも、区別なし） |
| X03 | `[]` | `""` | `.github` | false |
| X04 | `[]` | `""` | `target` | false（既定では表示：AC-018） |
| X05 | `["target"]` | `""` | `target` | true（AC-018 後半） |
| X06 | `["target"]` | `"crates/app"` | `Target` | true（名前の一致はどの階層でも） |
| X07 | `["*.log"]` | `""` | `build.log` | true |
| X08 | `["*.log"]` | `""` | `log` | false |
| X09 | `["*.log"]` | `""` | `a.log.txt` | false |
| X10 | `["docs/generated"]` | `"docs"` | `generated` | true |
| X11 | `["docs/generated"]` | `"x/docs"` | `generated` | false（相対パスはルートから） |
| X12 | `["docs/generated"]` | `""` | `generated` | false |
| X13 | `["src/*.tmp"]` | `"src"` | `a.tmp` | true |
| X14 | `["src/*.tmp"]` | `"src/sub"` | `a.tmp` | false（`*` は 1 階層） |
| X15 | `["a*b*c"]` | `""` | `aXXbYc` | true（複数の `*`） |
| X16 | `["*"]` | `""` | `anything` | true |
| X17 | `["/target", "target/", "..", "a\\b", "x\u{1}", ""]` | `""` | `target` | false（不正な要素はすべて捨てる） |
| X18 | `["**"]` | `""` | `a` | true（`**` は `*` 2 つとして 1 階層：`**` の特別扱いは無い） |
| X19 | `["ＴＡＲＧＥＴ"]` | `""` | `ｔａｒｇｅｔ` | true（単純な大文字小文字変換は全角英字にも効く） |
| X20 | `["target", "target"]` | — | — | 規則の数は `.git`＋1（重複を除く） |

## 2. 自然順 `natural::cmp`（S-15、R-04）

| ID | a | b | 期待 |
| -- | -- | -- | -- |
| O01 | `b2.txt` | `b10.txt` | Less |
| O02 | `B2` | `b2` | 大文字小文字だけ違う：元の文字列の順（`B2` < `b2`）で、比較は Equal にならない（安定） |
| O03 | `a` | `B` | Less（区別なし） |
| O04 | `x01` | `x1` | Greater（同じ値なら先頭の 0 が多いほうが後） |
| O05 | `x9` | `x009` | Less |
| O06 | `file` | `file1` | Less |
| O07 | `1000` | `999` | Greater |
| O08 | `a10b2` | `a10b10` | Less（複数の数字の並び） |
| O09 | `_a` | `a` | Less（記号は文字コード順） |
| O10 | `日本2` | `日本10` | Less（非 ASCII の後の数字） |
| O11 | 99 桁の数字 | 100 桁の数字 | Less（桁あふれしない） |
| O12 | 並び：`[Zeta/, src/, b10.txt, a.txt, B2.txt, docs/]` | — | `docs/, src/, Zeta/, a.txt, B2.txt, b10.txt`（フォルダが先） |

## 3. ツリー `Tree`（M-011 §4.2、R-05）

`FakeFs` にフォルダを置き、`list_dir` の結果を `append_sorted`・`finish_load` に流す形で確かめる（ワーカーの並べ替えも core の関数）。

| ID | 準備 | 操作 | 期待 |
| -- | -- | -- | -- |
| W01 | ルート直下に `.git/`・`src/`・`b.txt` | `Tree::new` → 列挙 | ルートの子＝`src`, `b.txt`（`.git` 無し）、ルート `Loaded`・展開 |
| W02 | W01 | `begin_load(src)` | true、`src` が `Loading`。2 回目は false |
| W03 | `src` に 12,000 項目 | 5,000・5,000・2,000 の塊を順に `append_sorted` | 子が 12,000、全体が自然順、各塊の後も並びが保たれる |
| W04 | `src` が `PermissionDenied` | `finish_load(Err)` | `Unreadable`、子なし、`toggle` しても展開されない（FR-012） |
| W05 | `src` が `NotFound`／`Io` | `finish_load(Err)` | `Unreadable`（A-005） |
| W06 | `src` 読み込み済み・展開 | `toggle` → `toggle` | 折りたたみ → 展開。列挙は 1 回だけ（FR-009） |
| W07 | 空のフォルダ | 列挙 | `Loaded`、子 0、展開できる |
| W08 | ジャンクション `loop` → ルート | 列挙 | 種類 `DirLink`、展開・列挙できる（ツリーでは辿る） |
| W09 | 名前に U+202E | 列挙 | `name()` は元の名前、`display_name()` は `\u{202E}` を含む（S-13） |
| W10 | UTF-8 でない名前（対でないサロゲート） | 列挙 → `path_of` | パスは元の名前を含む（`odd`）、表示名は置換文字 |
| W11 | 3 階層 | `path_of(深い項目)`／`rel_dir_of` | ルート＋名前の連結、`a/b` 形式 |
| W12 | 読み込み済みの `src` | `reload_begin(src)` → 子 +1 → 完了 | 子が新しい一覧、展開状態を保つ、`garbage` が増える |
| W13 | `garbage` が半分を超える | 次の `reload` の完了 | 作り直され `garbage = 0`、展開状態・名前は同じ |
| W14 | `node_by_path(r"C:\WS\SRC\MAIN.RS")` | — | `src/main.rs` の項目（区別なし） |
| W15 | 20,000 項目（名前平均 12 バイト） | `heap_bytes() / 20_000` | ≤ 64（spec SC-012） |
| W16 | 版の違う結果 | `Workspace::accept(rev)` | 古い `rev` は false（FR-005） |

## 4. 名前一覧 `NameIndex`（BRL-011 2〜4、M-011 §4.7、R-07）

ワークスペース `ws`：`src/main.rs`、`src/lib.rs`、`src/model/domain.rs`、`docs/MAIN_notes.txt`、`target/debug.txt`、`.git/HEAD`、`locked/secret.rs`（`locked` は `PermissionDenied`）、`loop`（ルートへのジャンクション）、`README.md`。

| ID | 操作 | 期待 |
| -- | -- | -- |
| Q01 | `scan_slice` を完了まで | 件数 6（main.rs・lib.rs・domain.rs・MAIN_notes.txt・debug.txt・README.md。実装時の訂正：当初の 7 は数え違い。`.git` の中・`locked` の中・`loop` の中を含まない、フォルダを含まない：A-006）、`Complete` |
| Q02 | `query("main")` | `main.rs`、`MAIN_notes.txt`、`domain.rs` の順（前方一致 2 件 → 短い順、`do-main` の途中一致が最後）、`total = 3`（AC-019 (1)。実装時の訂正：`domain.rs` も「main」を含む） |
| Q03 | `query("src")` | 0 件（パスは対象外：AC-019 (2)） |
| Q04 | `query("zzz")` | 0 件（呼び出し側が I-003：AC-019 (3)） |
| Q05 | `query("")` | 0 件・`total = 0`（空は候補なし） |
| Q06 | `query("ain")` | `main.rs` → `domain.rs` → `MAIN_notes.txt`（どれも前方一致でない → 短い順）、`hit` は (1,4)・(3,6)・(1,4)（実装時の訂正：`domain.rs` を足した） |
| Q07 | `query("debug")` | `debug.txt`（`target` は既定で含む：AC-018） |
| Q08 | `query("HEAD")` | 0 件（`.git` の中） |
| Q09 | `query("secret")` | 0 件（読み取り不可の中：AC-020） |
| Q10 | `query("a/b")`・`query("a\\b")` | 0 件（区切り文字は名前に無い） |
| Q11 | 同じ名前 `mod.rs` が `b/` と `a/` に | 相対パスの辞書順で `a` が先 |
| Q12 | 300 件一致 | `cands.len() == 200`、`total == 201`（「200 件以上」） |
| Q13 | 前方一致と途中一致が混在 | 前方一致がすべて先 |
| Q14 | `query("Ｍａｉｎ")` と全角名 `ｍａｉｎ.txt` | 一致（単純な大文字小文字変換） |
| Q15 | 1 スライス目だけ `push` | 作成済みの範囲から候補が出る（作成中の検索） |
| Q16 | 2,000,000 ファイル相当の `FakeFs` | `len == 1_000_000`、`Truncated`、以降のスライスを出さない（M-10） |
| Q17 | スライスの予算 0 ms | 1 フォルダ処理するごとに返り、カーソルが残る（必ず進む） |
| Q18 | `insert("src", "new_file.rs")` | `query("new_file")` で出る（FR-031） |
| Q19 | `remove("src", "main.rs")` | `query("main")` は `MAIN_notes.txt`・`domain.rs`（実装時の訂正：`domain.rs` も残る） |
| Q20 | `query_chunks`（ワーカー用）と `query` | 同じ結果 |
| Q21 | 100,000 件（名前平均 12 バイト、1,000 フォルダ） | `heap_bytes() / 100_000 ≤ 64`（spec SC-012） |
| Q22 | ランダムな名前 2,000 件 × ランダムな検索語 500 個 | 候補の集合と順序が素朴な全探索（`fold` して `contains`、同じ鍵で並べ替え、先頭 200）と一致 |
