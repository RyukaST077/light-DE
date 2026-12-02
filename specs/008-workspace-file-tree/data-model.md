# Data Model: ワークスペース・ファイルツリー・ファイル名検索

型は計画の目安（名前・置き場所は research の R-番号に従う）。すべてメモリだけで、ディスクには書かない（spec FR-034）。

## 1. platform（`crates/platform/src/fs.rs`、`ui.rs`）

### 1.1 `DirEntry`（R-02、M-020 §5）

| フィールド | 型 | 説明 |
| -- | -- | -- |
| `name` | `OsString` | 項目の名前（`.`・`..` は含まない） |
| `is_dir` | `bool` | `FILE_ATTRIBUTE_DIRECTORY` |
| `is_reparse` | `bool` | `FILE_ATTRIBUTE_REPARSE_POINT`（ジャンクション・シンボリックリンク） |

`FsOps::list_dir(&self, p: &Path, chunk: &mut dyn FnMut(Vec<DirEntry>)) -> Result<(), PlatformError>`：5,000 件ごとに `chunk`、最後に残りを `chunk`（0 件のフォルダは `chunk` を呼ばずに `Ok`）。エラーの種類：`NotFound`／`PermissionDenied`／`Io`。途中で失敗したら、それまでの `chunk` は届いたまま `Err` を返す。

### 1.2 測定用（`ULIDE_PERF_READY` のときだけ。contracts/perf-cli.md §4）

- `PerfMark`：`TreeListed`／`IndexDone`／`Candidates`。`Window::mark_perf(&self, m: PerfMark)`（既定は何もしない）。
- `TreeProbe { root: Option<String>, rows: Vec<TreeRowProbe>, selected: Option<usize>, scroll: usize, rect: RectDip, row_h: f32, listings: u64, index: &'static str /* none|building|complete|truncated */, index_len: usize, focus: bool }`
- `TreeRowProbe { name: String /* 表示用に置き換えた名前 */, depth: u16, kind: &'static str /* file|dir|link */, state: &'static str /* none|notloaded|loading|loaded|unreadable */, expanded: bool, y: f32 }`（表示中の行だけ）
- `QuickOpenProbe { open: bool, query_chars: usize, items: Vec<String> /* 表示中の候補の名前（最大 12） */, total: usize /* 201 で頭打ち */, selected: usize, status: &'static str /* empty|count|over|building|no_match */, rect: RectDip, item_rects: Vec<RectDip> }`
- `WindowHandler::probe_tree() -> Option<TreeProbe>`、`probe_quick_open() -> Option<QuickOpenProbe>`（既定 `None`）。
- `layout_owner::QUICK_OPEN_INPUT = 0xFFFF_FF03`（表に `0xFFFF_FF04`＝単位 #9 のツリーの名前入力の予約を書く）。

## 2. core（`crates/core/src/workspace.rs` ＋ `workspace/{exclude,natural,tree,index}.rs`）

### 2.1 `ExcludeRules`（R-03、BRL-011 1、TBL-001 §5）

| フィールド | 型 | 説明 |
| -- | -- | -- |
| `names` | `Vec<Pattern>` | `/` を含まない要素。先頭は常に `.git` |
| `paths` | `Vec<Vec<Pattern>>` | `/` を含む要素を階層に分けたもの |

`Pattern = Literal(String /* fold 済み */) | Glob(Vec<GlobPart>)`、`GlobPart = Lit(String) | Star`。

- `from_list(items: &[String]) -> ExcludeRules`：空・先頭/末尾の `/`・`..`・`\`・制御文字を含む要素は捨てる。重複は 1 つに。
- `is_excluded(rel_dir: &str, name: &str) -> bool`：`names` のどれかが `name` に一致、または `paths` のどれかが `rel_dir` と `name` をつないだ階層に先頭から一致（要素数が同じ）。比較は `fold` 後。`rel_dir` は `/` 区切り（ルートは空）。

### 2.2 自然順 `natural::cmp(a, b) -> Ordering`（R-04）

数字の並び（ASCII 0〜9）同士は 先頭の 0 を除いた桁数 → 数字列 → 先頭の 0 の数、それ以外は `fold` 後の文字。全部同じなら元の文字列の順。並びのキー：`(kind が file か, cmp(name))`（フォルダ・リンクのフォルダが先）。

### 2.3 `Tree`（R-05、M-011 §5）

```text
Tree { root: PathBuf, nodes: Vec<Node>, names: String, child_lists: Vec<Vec<NodeId>>,
       odd: Vec<(NodeId, OsString)>, garbage: usize }
Node { name_off: u32, name_len: u16, parent: u32 /* ルートは u32::MAX */,
       kind: NodeKind, state: DirState, expanded: bool, children: u32 /* child_lists の添字、u32::MAX＝無し */ }
NodeKind = File | Dir | DirLink
DirState = NotLoaded | Loading | Loaded | Unreadable   // File は NotLoaded のまま意味を持たない
NodeId = u32（0 がルート）
```

| 操作 | 内容 |
| -- | -- |
| `Tree::new(root, root_name)` | ルート 1 つ（`Loading`、`expanded = true`） |
| `begin_load(id)` | `NotLoaded` → `Loading`（`Loaded`・`Unreadable` なら何もしない）。読み込みを出すべきなら true |
| `append_sorted(id, chunk: Vec<(DirEntry, 表示名)>)` | 並べ済みの塊を既存の子とマージ（O(n)）。項目を作る（名前は `names` に追記、UTF-8 でなければ `odd`） |
| `finish_load(id, Ok/Err)` | `Ok` → `Loaded`、`Err(PermissionDenied|NotFound|Io)` → `Unreadable`（A-005）・子なし・`expanded = false` |
| `toggle(id)`／`set_expanded(id, bool)` | 表示だけ（子は保持：FR-009）。`Unreadable` は展開しない |
| `reload_begin(id)` | 読み込み直し（FR-031、単位 #9・#10）：新しい子の一覧を作り始め、完了で差し替え、古い子を `garbage` に数える。`garbage > nodes.len()/2` で作り直す（展開状態・選択は名前で引き継ぐ） |
| `path_of(id) -> PathBuf`／`rel_dir_of(id) -> String` | ルート＋親を辿った名前 |
| `node_by_path(p) -> Option<NodeId>` | 読み込み済みの範囲で、`same_path` の規則（大文字小文字を区別しない）で探す（単位 #9 用） |
| `heap_bytes() -> usize` | `nodes`・`names`・`child_lists`・`odd` の確保量（テストで 1 項目あたり ≤ 64 バイトを確かめる） |

状態遷移（フォルダ）：`NotLoaded --展開--> Loading --全塊 Ok--> Loaded`、`Loading --Err--> Unreadable`、`Loaded --reload--> Loaded`。折りたたみ・再展開は `expanded` だけ。

### 2.4 `Workspace`（M-011 §5）

| フィールド | 型 | 説明 |
| -- | -- | -- |
| `rev` | `u64` | 版。置き換えのたびに増える（古い結果を捨てる：FR-005） |
| `tree` | `Tree` | |
| `rules` | `Arc<ExcludeRules>` | ジョブに複製を渡す |
| `index` | `Option<NameIndex>` | 初回の Ctrl+P で作る（ASM-104） |
| `pending` | `HashMap<u64 /* req */, NodeId>` | 列挙中の依頼 |

### 2.5 `NameIndex`（R-07、M-011 §4.7、M-10、M-25）

```text
NameIndex { chunks: Vec<Arc<IndexChunk>>, len: usize, state: IndexState }
IndexState = Building | Complete | Truncated      // Truncated＝1,000,000 件で打ち切り
IndexChunk { lower: String, names: String, dirs: Vec<Box<str>>, entries: Vec<IndexEntry>,
             odd: Vec<(u32, OsString)> }
IndexEntry { lower_off: u32, name_off: u32, lower_len: u16, name_len: u16, dir: u32 }   // 16 バイト。name_len = 0 は削除済み
IndexCursor { queue: VecDeque<(PathBuf, String /* rel_dir */)>, seen: usize }
Candidate { chunk: u32, entry: u32, hit: (u16, u16) /* 名前の中の一致の文字範囲 */, prefix: bool, name_chars: u16 }
```

| 操作 | 内容 |
| -- | -- |
| `scan_slice(fs, rules, cursor, budget: Duration, cap) -> (IndexChunk, Option<IndexCursor>, truncated)` | ワーカーで実行。幅優先、`is_reparse` のフォルダは列挙しない、除外・列挙の失敗は飛ばす。ファイルだけを項目にする（A-006） |
| `push(chunk)` | UI スレッドで `Arc` に包んで足す。`len` が `INDEX_CAP = 1_000_000` に達したら `Truncated` |
| `query(term, limit=200) -> QueryResult { cands: Vec<Candidate>, total: usize /* 201 で頭打ち */ }` | R-07 の順位（前方一致 → 名前の文字数 → 相対パスの辞書順） |
| `query_chunks(&[Arc<IndexChunk>], term, limit)` | ワーカー用（同じ関数） |
| `insert(rel_dir, name)`／`remove(rel_dir, name)` | FR-031・単位 #9・#10。`Arc::make_mut` |
| `heap_bytes()` | テストで 1 件あたり ≤ 64 バイト |
| 定数 | `SYNC_QUERY_MAX = 100_000`（S-32）、`SLICE_BUDGET = 100 ms`、`INDEX_CAP = 1_000_000`（M-10）、`CANDIDATE_LIMIT = 200`（S-17）、`QUERY_MAX_CHARS = 260` |

## 3. ui（`crates/ui/src/tree_view.rs`、`overlays/quick_open.rs`）

### 3.1 `TreeView`（R-08、M-031 §5）

| フィールド | 型 | 説明 |
| -- | -- | -- |
| `rows` | `Vec<RowRef { node: u32, depth: u16, flags: u16 }>` | 展開済みを深さ優先で平らにした表示行（`flags`：読み込み中の行・ルート） |
| `scroll_top` | `usize` | 先頭の行 |
| `selected` | `Option<u32>` | 単一選択（S-45） |
| `drag` | `Option<ThumbDrag>` | スクロールバーのつまみ |
| `jump` | — | 頭文字ジャンプは状態を持たない（押した文字で毎回探す：M-51） |
| 定数 | `ROW_H = 22.0`（M-50）、`INDENT = 16.0`、`SCROLLBAR_W`（単位 #2 のエディタと同じ値） |

- `TreeAction = Expand(u32) | Collapse(u32) | Open(u32) | OpenFolderDialog`。
- `selection_kind() -> TreeSel`（`None`／`Root`／`Item`。controller が `CommandContext.tree_selection` に入れる：FR-020）。
- 単位 #9 用：`select(node)`、`reveal(node)`、`row_rect(node) -> Option<RectDip>`（名前入力を重ねる位置）。

### 3.2 `QuickOpen`（R-10、M-033 §4.1）

| フィールド | 型 | 説明 |
| -- | -- | -- |
| `input` | `TextInput` | 単位 #7 の部品（`owner = QUICK_OPEN_INPUT`、260 文字） |
| `results` | `Vec<CandidateView { name: String, rel: String, hit: (u16, u16), path_key: (u32, u32) }>` | 表示用（最大 200）。`name`・`rel` は S-13 の置き換え済み |
| `total` | `usize` | 201 で頭打ち |
| `selected`・`scroll` | `usize` | |
| `status` | `Empty｜Count｜Over｜Building(n)｜NoMatch` | 件数欄 |
| `query_req` | `u64` | ワーカーへ出した最新の依頼（古い結果を捨てる） |
| `prev_area` | `Area` | 閉じたら戻す |

## 4. app（`crates/app/src/workspace_flow.rs`、`workers.rs`、`file_flow.rs`）

### 4.1 ジョブと通知（R-01、M-003 §5）

| Job（`Lane::Scan`） | Notify |
| -- | -- |
| `ListDir { req, rev, node, path, rel_dir, rules: Arc<ExcludeRules> }` | `DirListed { req, rev, node, chunk: Vec<(DirEntry, String)>, last: bool, result: Result<(), CoreError> }`（5,000 件ごと、並べ済み） |
| `IndexSlice { rev, rules, cursor: IndexCursor }` | `IndexChunk { rev, chunk: IndexChunk, cursor: Option<IndexCursor>, truncated: bool }` |
| `QueryIndex { req, chunks: Vec<Arc<IndexChunk>>, term: String }` | `QueryDone { req, result: QueryResult }` |

取り消し：`ListDir`・`IndexSlice` は既存の `cancels` に登録し、ワークスペースの置き換えで立てる（列挙の 5,000 件ごと・スライスのフォルダごとに確認）。受け取り側は `rev`・`req` の不一致を捨てる。

### 4.2 `AppState` への追加

| フィールド | 型 | 説明 |
| -- | -- | -- |
| `workspace` | `Option<Workspace>` | 起動時 `None` |
| `ws_next_rev` | `u64` | 開く途中の版（最初の `DirListed` で `Workspace` を作る） |
| `ws_opening` | `Option<(u64 /* req */, PathBuf)>` | 開く途中のルート |
| `tree_view` | `TreeView` | 表示状態だけ（ワークスペースが無ければ使わない） |
| `quick_open` | `Option<QuickOpen>` | 表示中だけ |

### 4.3 `OpenFrom` と `Effect`（R-11）

- `OpenFrom::{User, Perf, Tree, QuickOpen}`。
- `Effect::FocusEditor`：`from` が `Tree`／`QuickOpen` の `OpenLoadedTab`・`ActivateTab` の後に出す。

### 4.4 ダイアログのタグ（R-12）

`WS_PICK_TAG = 9`（フォルダ選択）、`WS_ERROR_TAG = 10`（E-201）。

## 5. メッセージ（`crates/ui/src/messages.rs`、00_Screen_Common）

| ID | 文言 | 表示先 |
| -- | -- | -- |
| E-201 | フォルダ「{path}」を開けません。{cause} | SCR-018（TaskDialog、OK） |
| I-003 | 該当するファイルはありません | ファイル名検索の候補の位置 |
| I-005 | ファイル一覧を作成しています…（{n} 件） | ファイル名検索の件数欄 |
| I-007 | フォルダが開かれていません。ファイル名で開くには、先にフォルダを開いてください（Ctrl+Shift+O）。 | ステータスバー（5 秒） |
| — | 「（読み取り不可）」「読み込み中…」「{n} 件」「200 件以上（上位 200 件を表示）」「フォルダを開く」 | ツリー・件数欄・ダイアログのタイトル |
