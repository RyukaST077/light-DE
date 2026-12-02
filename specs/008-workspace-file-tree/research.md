# Research: ワークスペース・ファイルツリー・ファイル名検索

Phase 0 の調査結果。現状のコード（`crates/*`、単位 #1〜#4 実装済み・#5 実装中）と単位 #5〜#7 の計画（specs/005〜007）、設計書（M-003、M-011、M-020、M-028、M-031、M-033、IF-009、SCR-001、SCR-002、SCR-016）を読んで決めた。判断の基準は憲章 原則 I（軽いほう）。

## R-01 ワーカーのレーンと、一覧の作成中の展開の待ち時間

- **Decision**: 既存の `Lane::Scan`（`crates/app/src/workers.rs`。単位 #3 で定義だけあり、単位 #7 の `Job::Find` が最初に使う）に、`Job::ListDir`・`Job::IndexSlice`・`Job::QueryIndex` を載せる。スレッドは増やさない（M-003 の固定 2 本）。名前一覧の作成は **区切り（スライス）実行**：1 回の `IndexSlice` は最長 100 ms（またはキューが空になるまで）幅優先で列挙し、作った `IndexChunk` と続きのカーソル（未処理のフォルダの待ち行列）を `Notify::IndexChunk` で返す。UI スレッドは受け取ったら一覧に足し、ワークスペースの版が同じでカーソルが残っていれば次の `IndexSlice` を出す。
- **Rationale**: スライスの間に出された `ListDir` は次のスライスより先に Scan レーンの FIFO に並ぶので、一覧の作成中の展開の待ちは最長 1 スライス（≈100 ms）で済む（spec FR-032）。I-005 の「100 ms ごとの更新」もスライスの境目で自然に出る。ワークスペースを置き換えたら UI が次のスライスを出さないだけで止まる（取り消しの仕組みが要らない）。3 本目のスレッドを作らない（スタック 256 KiB・起動予算 0 のまま）。
- **Alternatives considered**: (a) 一覧の作成専用の 3 本目のスレッド（M-003 の 2 本の固定に反し、メモリ・常駐物が増える）(b) 1 つのジョブで最後まで作る（10 万ファイルで数百 ms〜数秒、その間ツリーの展開が待たされる）(c) ワーカーが自分のキューへ続きを積む（ワーカーが自分の送信側を持つ必要があり、取り消しの判定が UI と二重になる）。

## R-02 フォルダの列挙の API（platform）

- **Decision**: `ulide_platform::fs::FsOps` に M-020 §5 どおり `list_dir(&self, p, chunk: &mut dyn FnMut(Vec<DirEntry>)) -> Result<(), PlatformError>` と `DirEntry { name: OsString, is_dir: bool, is_reparse: bool }` を足す（M-020 §5 の `unreadable` は、M-028 §4.4 のとおり列挙時には調べないので持たない。子フォルダの読み取り不可は、そのフォルダを展開したときの `list_dir` の `PermissionDenied` で分かる。M-020 §5 に注記する）。実装は M-028 §4.4：`FindFirstFileExW(<p>\*, FindExInfoBasic, FindExSearchNameMatch, FIND_FIRST_EX_LARGE_FETCH)` → `FindNextFileW`、`.`・`..` を除き 5,000 項目ごとに `chunk`。`ERROR_ACCESS_DENIED` → `PermissionDenied`、`ERROR_PATH_NOT_FOUND`/`ERROR_FILE_NOT_FOUND`/`ERROR_DIRECTORY` → `NotFound`、その他 → `Io`。長いパスは既存の `Paths::normalize`（`\\?\`）を通したパスを渡す。`FakeFs` に同じ意味の `list_dir`（`put_dir`・`deny_dir`・`put_link_dir` と 5,000 件区切り）を足す。
- `windows` の feature は追加しない（`Win32_Storage_FileSystem` は単位 #3 で有効）。
- **Rationale**: `FindFirstFileExW` の `FindExInfoBasic`＋`LARGE_FETCH` は短い名前（8.3）を取らず、1 回のシステムコールで多くの項目を返すので最も軽い。隠し属性は S-15 で「表示する」ため区別が要らない（`DirEntry` を小さく保つ）。
- **Alternatives considered**: `std::fs::read_dir`（内部で `FindFirstFileW` の既定＝短い名前も取る、`DirEntry` ごとに `PathBuf` を作る。1 項目あたりの確保が多い）、`NtQueryDirectoryFile`（非公開に近い API、`unsafe` が増える）、`GetFileInformationByHandleEx(FileIdBothDirectoryInfo)`（速いが手順が長い。差は小さい）。

## R-03 除外の判定（BRL-011 1、TBL-001 §5）

- **Decision**: `ulide_core::workspace::exclude::ExcludeRules`。`from_list(&[String])` が TBL-001 §5 の文法で要素を `Name(Pattern)`（`/` を含まない）と `Path(Vec<Pattern>)`（`/` 区切りの各階層）に分ける。`Pattern` は「リテラル」か「`*` を含む 1 階層の glob」。比較は単純な大文字小文字変換（R-06 の `fold`）で区別しない。`.git` は常に先頭の `Name`。不正な要素（先頭・末尾の `/`、`..`、`\`、制御文字、空）は捨てる（設定の検証は単位 #13 でも行うが、ここでも二重に安全側に倒す）。`is_excluded(rel_dir: &str, name: &str) -> bool`：`Name` は `name` と、`Path` は `rel_dir/name` の各階層と照合する。フォルダが一致したら列挙の段階で配下に進まない（配下は自動的に除外）。判定はワーカーの列挙の中（`chunk` の受け取り）で行う（IF-009 §3.4）。規則は `Arc<ExcludeRules>` でワークスペースが持ち、ジョブへ複製を渡す。この単位の呼び出し側は `ExcludeRules::from_list(&[])`（＝`.git` だけ）を使う（ASSUMPTION A-001）。
- **Rationale**: glob の外部 crate（`globset` 等）を入れずに、文法の 3 種類だけを実装すれば足りる（原則 II）。`*` の照合は 1 階層内の素朴な後退つき照合で十分速い（名前は短い）。
- **Alternatives considered**: `globset`／`ignore` crate（`.gitignore` 相当まで入り大きい、TBL-001 の文法より広い）、正規表現（依存が増える）。

## R-04 並び順（自然順、S-15）

- **Decision**: `ulide_core::workspace::natural::cmp(a: &str, b: &str) -> Ordering`。左から比べ、両方が ASCII 数字の並びなら先頭の 0 を除いた桁数 → 数字列の辞書順 → 先頭の 0 の数の順で比べ、それ以外の文字は単純な大文字小文字変換の後の文字コードで比べる。全部同じなら元の文字列の順（安定）。並べるのは「フォルダが先 → `cmp`」。ワーカーが 5,000 件の塊を並べてから送り、UI スレッドは既存の子の並びと塊をマージする（O(n)）。
- **Rationale**: `StrCmpLogicalW`（shlwapi）を使うと `core` が OS に依存し（原則 IV）、shlwapi.dll のロードも増える。数字の扱いが同じなら実用上の並びはエクスプローラーと一致する。全角数字・記号の細部の違いは spec の Assumptions で許容済み。並べ替えをワーカーに寄せ、UI スレッドの入力経路では O(n) のマージだけにする（原則 III）。
- **Alternatives considered**: `StrCmpLogicalW` を platform-win32 経由で使う（トレイトの往復が 20,000 項目 × log で増え、テストに OS が要る）、単純な辞書順（`b10` が `b2` の前に来る：SCR-001 に反する）。

## R-05 ツリーのモデルとメモリ（M-011 §5、M-25 の考え方を流用）

- **Decision**: `ulide_core::workspace::Tree`。`nodes: Vec<Node>`（`NodeId = u32`、0 がルート）、名前は 1 本の `String` の領域（`names`）にまとめ、`Node { name_off: u32, name_len: u16, parent: u32, kind: NodeKind(u8), state: DirState(u8), expanded: bool, children: u32 }`（`children` は `child_lists: Vec<Vec<NodeId>>` の添字、`u32::MAX`＝無し。読み込み済みのフォルダだけ持つ）。1 項目 20 バイト＋名前のバイト＋子の参照 4 バイト。UTF-8 でない名前（対になっていないサロゲート）は `odd: Vec<(NodeId, OsString)>` に元の名前を持ち、`names` には置換文字の表示名を入れる（`core` は `unsafe` を使えないので `OsStr::from_encoded_bytes_unchecked` を使わない）。フォルダの読み込み直し（FR-031・単位 #9・#10）は子の一覧を差し替え、使われなくなった項目は残す（ゴミが全体の半分を超えたら作り直す）。`heap_bytes()` で使用量を数え、表駆動テストで 1 項目あたり平均 64 バイト以下を確かめる（spec SC-012）。
- **Rationale**: M-011 §5 の `Node { name: OsString, children: Vec<NodeId> }` は 1 項目 24＋24＋α バイトと名前ごとの確保（20,000 項目で 20,000 回）。領域にまとめると確保が塊ごとになり、メモリは半分以下。表示に要る情報（名前・深さ・状態）は変わらない。
- **Alternatives considered**: M-011 §5 のまま（約 2 倍のメモリと確保回数）、`Box<OsStr>` ごと（確保の回数は同じ）、子を連続領域に置く（読み込み直しで穴が空き、扱いが複雑）。

## R-06 大文字小文字を区別しない比較（ASM-043、SCR-002 §2 No.1）

- **Decision**: 単位 #7 の `ulide_core::search` の 1 文字 → 1 文字の単純な大文字小文字の変換（`fold`）をそのまま使う（ASCII は表で、それ以外は `char::to_lowercase` の結果が 1 文字のときだけその文字、複数文字なら元の文字：単位 #7 の S-19・S-36）。名前一覧は変換済みの名前（`lower`）と元の名前を持ち、1:1 の変換なので一致の文字位置は両方で同じ（強調の位置に使う）。単位 #7 が先に入っていない場合は、同じ関数を `ulide_core::text::fold` に置いて #7 と共有する（どちらか先に入れた側が定義する）。
- **Rationale**: 同じ「区別しない」の意味をファイル内検索と揃え、表を 2 つ持たない。

## R-07 名前一覧（NAME_INDEX、M-011 §4.7、M-10、M-25、S-17、S-32）

- **Decision**: `ulide_core::workspace::index::NameIndex { chunks: Vec<Arc<IndexChunk>>, len: usize, state: IndexState(Building|Complete|Truncated) }`。`IndexChunk { lower: String, names: String, dirs: Vec<Box<str>>, entries: Vec<IndexEntry>, odd: Vec<(u32, OsString)> }`、`IndexEntry { lower_off: u32, name_off: u32, lower_len: u16, name_len: u16, dir: u32 }`（16 バイト）。`dirs` は塊の中の相対フォルダ（`src\model`）で、同じフォルダのファイルが共有する。10 万件・名前平均 12 バイト・1,000 フォルダで約 4.1 MB（1 件約 41 バイト。spec SC-012 の 64 バイト以下）。
  - **query**：検索語を `fold` し、全塊の `lower` の各名前に `str::find`。候補は大きさ 200 の二分ヒープ（鍵＝(前方一致でない, 名前の文字数, 相対パス)）で上位だけ保ち、件数は 201 まで数える（「200 件以上」の判定に足りる）。入力ごとの大きな確保をしない（原則 III：UI スレッドの入力経路で大量の確保をしない）。1 回の確保はヒープの 200 件と結果の `Vec<Candidate>` だけ。
  - 件数が 100,000 以下なら UI スレッドで同期、超えたら `Job::QueryIndex { req, chunks: Vec<Arc<IndexChunk>>, term }` をワーカーへ（`Arc` の複製だけで共有。ロック不要）。最新の `req` の結果だけ反映（spec FR-029a、A-012）。
  - 作成：幅優先、再解析ポイント（`is_reparse`）のフォルダへは進まない、除外・読み取り不可（列挙の失敗）を飛ばす、1,000,000 件で `Truncated`（M-10）。
  - 追加・削除（FR-031、単位 #9・#10 用）：該当の塊を `Arc::make_mut` で書き換える（ワーカーが同じ塊を使っていれば複製される）。削除は項目を「墓標」（`name_len = 0`）にする。
- **Rationale**: 塊を不変にして `Arc` で渡すと、作成中・検索中の UI スレッドとワーカーで写しを作らずに共有でき、作成の途中でも作成済みの範囲を検索できる（SCR-002 §2 No.6）。オフセットで持つので 1 件ごとの確保が無い（M-25）。
- **Alternatives considered**: 1 本の `NameIndex` に `Mutex`（UI スレッドがロックを待つ可能性）、相対パスを 1 件ごとに持つ（M-011 §4.7 の `rel_off/rel_len`：フォルダ名が繰り返し入り 10 万件で約 2 倍）、検索を毎回の走査（ASM-104 に反する）。

## R-08 ツリーの表示（M-031）

- **Decision**: `ulide_ui::tree_view::TreeView`。`visible_rows: Vec<RowRef { node: u32, depth: u16, flags: u16 }>`（読み込み中の行・空の行を `flags` で表す）を、ツリーの変更（展開・折りたたみ・読み込み結果）のときだけ作り直す（変更のあったフォルダの範囲だけ差し替え）。描画は `scroll_top .. + rect.h / 22` の行だけ、各行は `Renderer::draw_text`（`FontRole::Ui`）で名前・▸▾ を描く。行のレイアウトのキャッシュは使わない（行数が少なく、1 行の `draw_text` は DirectWrite の 1 行のレイアウトで済む。`LayoutKey.owner` を使わない）。読み取り不可は `line_number` の色（グレー）＋「（読み取り不可）」、読み込み中は「読み込み中…」。名前の表示は S-13 の置き換え（`\u{XXXX}`）をした文字列を `TreeView` が行ごとに作る（表示行だけ）。縦スクロールバーは単位 #2 のエディタと同じ見た目・操作（つまみのドラッグ、溝のクリックで 1 ページ）を `TreeView` の中に小さく持つ。ルート行のフルパスのツールチップは単位 #4 のタブバーと同じ仕組み（`track_mouse(true)` → `Hover` → ツールチップの描画）。
- 入力は `TreeView::on_key(&KeyEvent) -> Option<TreeAction>`、`on_char(&str)`（頭文字ジャンプ：M-51）、`on_mouse(&MouseEvent, &dyn Window) -> Option<TreeAction>`。`TreeAction = Expand(NodeId) | Collapse(NodeId) | Open(NodeId) | OpenFolderDialog`。選択とスクロールは `TreeView` の中で完結させる（M-031 §4.2 の `tree.select` をコマンドにしない）。
- **Rationale**: M-031 の `Vec<Command>` は `Command`（`Copy`・引数なし中心のキーとメニュー用の列挙）に NodeId を持たせることになり、キー対応表・メニューの表を太らせる。ビューの中で閉じる操作はビューで処理する（エディタの `EditorView::on_key` と同じ形）。
- **Alternatives considered**: Win32 の TreeView コントロール（コモンコントロールの初期化・DLL のロード・テーマとの不一致。仮想化に `TVN_GETDISPINFO` が要る）、`Command::TreeSelect(u32)` などを足す（表が肥大化）。

## R-09 画面の重ね順・フォーカス（SCR-001 §4.1、SCR-002）

- **Decision**:
  - 描画：`paint_editor_base` → エディタ → **ツリー（`TreeView::paint`、ワークスペースがあるとき。ツリー領域を 1 DIP 内側に縮めた矩形）** → `paint_chrome`（ワークスペースがあるときはツリー領域の背景・案内文を描かない：`Shell::set_tree_hint(false)`） → 検索バー（単位 #7） → **ファイル名検索（`QuickOpen::paint`）**。フォーカス枠は `paint_chrome` が最後に描く（エディタと同じ方式）。ファイル名検索はツリーとエディタにまたがるので `paint_chrome` の後に描く。
  - キー：`key_down` の先頭（単位 #7 の検索バーより前）で、ファイル名検索が表示中ならそれへ渡す（Esc・↑↓・PageUp・PageDown・Enter・Ctrl+P と入力欄の編集キー。`composing` のキーは入力欄へ）。処理しなかったキーは捨てる（表示中のキー入力はこの画面が受ける：SCR-002 冒頭）。ただし Alt+F4 と F6 は通す。表示中でなければ従来の経路で、`Shell::on_key_down` が `PassToView` を返したときにフォーカスが `Area::Tree` なら `TreeView::on_key` へ。`char_input`・`ime` もファイル名検索 → ツリー（頭文字）→ エディタの順で振り分ける。
  - フォーカス：`Area` は増やさない。ファイル名検索は単位 #7 の検索バーと同じ「副フォーカス」で、閉じたら開いたときの `Area` に戻す。
  - マウス：表示中は画面内なら `QuickOpen::on_mouse`、画面外の `Down` なら閉じてから同じイベントを従来の経路へ渡す（A-010）。
- **Rationale**: 単位 #7 の R-07（`Area` を増やさない副フォーカス）と同じ形で、`Shell` のフォーカスの巡回・キー対応表を変えない。

## R-10 ファイル名検索の画面（M-033 §4.1、SCR-002）

- **Decision**: `ulide_ui::overlays::quick_open::QuickOpen { input: TextInput, results: Vec<Candidate>, selected: usize, scroll: usize, status: Status, prev_area: Area }`。入力欄は単位 #7 の `TextInput`（`TextInput::new(OWNER_QUICK_OPEN, 260)`）。`LayoutKey.owner` は `ulide_platform::ui::layout_owner::QUICK_OPEN_INPUT = 0xFFFF_FF03` を表に足し、`0xFFFF_FF04` を単位 #9 のツリーの名前入力の予約として表に書く（定数は #9 が足す）。候補の行は名前（`chrome_fg`、一致部分は `focus_border` の色：A-007）と相対フォルダ（`line_number`）を `draw_text` で描く。一致部分の x は名前の前半を `measure_text` して求める（表示する 12 行だけ）。件数欄は「{n} 件」「200 件以上（上位 200 件を表示）」「ファイル一覧を作成しています…（{n} 件）」（I-005）、0 件は候補の位置に I-003。タイマーは使わない（I-005 の更新は `Notify::IndexChunk` の到着ごと）。
- **Rationale**: 既存の部品（TextInput、draw_text、テーマ色）だけで作れる。太字の書体を足さない（A-007）。

## R-11 ファイルを開く経路とフォーカス（FR-018、A-004）

- **Decision**: 既存の `FlowIn::CmdOpenPath(path, OpenFrom)` を使い、`OpenFrom` に `Tree`・`QuickOpen` を足す。`FileFlow` は `from` が `Tree`／`QuickOpen` のとき、`OpenLoadedTab`／`ActivateTab` の後に新しい `Effect::FocusEditor` を出す（失敗時は出さない）。BRL-001 の判定・既存タブの検出（`Tabs::find_by_path`）・エラー表示は単位 #3・#4 のまま。パスはツリーの項目（ルートのパス＋親を辿った名前）・候補（ルート＋相対フォルダ＋名前）から作り、`Paths::normalize` を通す（既存の `cmd_open_path` が行う）。
- **Rationale**: 開く判定を 1 か所に保つ。フォーカスを読み込みの完了で移すので、大きなファイルの読み込み中に前のタブへ入力が入らない（A-004）。

## R-12 ワークスペースを開く流れ（FR-001〜005、SCR-016）

- **Decision**: 新しい `crates/app/src/workspace_flow.rs`（単位 #7 の `find_flow.rs` と同じく controller を太らせない）。
  1. `Command::FileOpenFolder`（Ctrl+Shift+O・メニュー・案内文のクリック）→ `DialogRequest::Pick { kind: OpenFolder, title: "フォルダを開く", initial_folder: 現在のルートの親 }`、`tag = WS_PICK_TAG (9)`。
  2. `Picked(path)` → `Paths::normalize` → `ws_rev += 1`（予定の版）→ `Job::ListDir { req, rev, node: ROOT, path, rules }`。この時点ではツリーを変えない。
  3. 最初の `DirListed` が `Ok` → `Workspace::new(root, rules, rev)` で置き換え（ツリーを作り直し、名前一覧を捨てる）、以降の塊を足す。ツリーを表示してフォーカスを移しルートを選択（A-011）。`Err` → E-201（`tag = WS_ERROR_TAG (10)`、原因は `messages::cause_text`）で、現在のワークスペースのまま（FR-003）。
  4. 版が違う結果（置き換えの後に届いた前の列挙・スライス・検索）は捨てる（FR-005、M-011 §6）。
  - ダイアログのタグ 9・10 は既存の 1〜8（`DialogTag`、`CLOSE_CONFIRM_TAG`）と重ならない（実装時に単位 #5〜#7 の追加と重ならないことを確かめる）。
  - 測定用：`ULIDE_PERF_READY` があるときだけ `ULIDE_PERF_WORKSPACE` を読み（M-54）、最初の描画の後に 2. から開く。`ULIDE_PERF_OPEN` は根の列挙の後に開く。`<READY>.opened` は、`ULIDE_PERF_OPEN` があればファイルを開いた後（既存）、無ければルートを表示した最初の描画の後。
- **Rationale**: M-011 §4.1 の手順（列挙の成功を確かめてから置き換え）をそのまま実装する。

## R-13 IDE 内の保存の反映（FR-031、A-002）

- **Decision**: controller の `on_save_finished` で `save_as == true` かつ保存先がワークスペースの中なら `workspace_flow::note_created(path)`：親のフォルダがツリーで `Loaded` なら `Job::ListDir`（読み込み直し：子の一覧の差し替え、展開状態は保つ）、名前一覧があれば `NameIndex::insert`。単位 #9 の作成・名前変更・削除は同じ `reload_dir`・`insert`・`remove` を使う。
- **Rationale**: 保存直後の食い違いを最小の仕組みで防ぎ、#9 の FR-047（ディスクの実際の状態を表示）の土台になる。

## R-14 測定と E2E（M-037、M-54、TBL-005）

- **Decision**:
  - probe に `"tree"`（ルート名、表示行の名前（表示用に置き換えた文字列）・深さ・種類・状態・矩形、選択、スクロール、`listings`（列挙の回数）、フォーカス）と `"quick_open"`（表示、検索語の文字数、候補の名前（12 行まで）、件数、選択、`status`、名前一覧の件数・状態）を足す。パス・検索語・内容は返さない（原則 V。名前は単位 #4 の `tabs` と同じ扱い）。
  - 時刻の印：`Window::mark_perf(PerfMark)`（既定は何もしない）。`PerfMark::{TreeListed, IndexDone, Candidates}` を受けたら platform-win32 が次の `EndPaint` の直後の QPC を記録し、probe の `"marks":{"tree":..,"index":..,"cands":..}` で返す。`ulide-perf` は `SendInput` の直前の QPC との差で「キーから画面に出るまで」を測る（同じ PC の QPC は全プロセスで共通）。
  - 準備：`fixtures` に `ws_a`・`ws_b`・`ws_deny`・`ws_link`（ジャンクション：`mklink /J` は管理者不要）・`ws_noaccess`（ルートの読み取り拒否、`DenyGuard`）・`ws_100k`（`flat\` に 20,000 ファイル＋80 フォルダ × 1,000 ファイル＝計 100,000 ファイル。初回だけ作り `target/ulide-perf/data/` に残す）・`s2`（M-037 §4.5：シード `0x5EED_0001`、`.rs` 100 個・約 10,000 行・3 階層・1,000 行のファイル 1 つ。生成物のハッシュを記録）。
  - フォルダ選択ダイアログの操作は単位 #3 の `dialog::pick`（ファイル名欄にフルパスを入れて Enter）。フォルダ選択では Enter がそのフォルダへの移動になる場合があるので、500 ms 後もダイアログが残っていればもう一度 Enter（空欄の Enter は現在のフォルダを選ぶ）。
  - サブコマンド：`e2e --only tree`（E134〜E158）、`treeperf`（TP1〜TP5）、`idle --s2`、`latency --s2`。詳細は contracts/perf-cli.md。
- **Rationale**: 単位 #3〜#7 と同じ測定の窓口を広げるだけで、製品の動作は `ULIDE_PERF_READY` が無ければ変わらない。

## R-15 性能予算の見積もり（憲章 原則 I、03 §6.2）

| 枠 | 使う量の見積もり | 根拠 |
| -- | -- | -- |
| 起動予算 | 0 ms | 起動時は `AppState.workspace = None`、`TreeView`・`QuickOpen` は作らない（`Option`）。ツリー領域は従来どおり案内文 |
| メモリ「UI 状態」2 MB | S2：ツリー 100 項目 × 約 40 バイト ≈ 4 KB ＋ 表示行 | R-05、R-08 |
| メモリ「テキスト」1 MB | S2 のツリーの名前（≈1 KB）。1,000 行のファイルは従来の枠 | 03 §6.2 の S2 の内訳 |
| メモリ「予備」13 MB | 名前一覧：使ったときだけ。S2（100 件）で ≈4 KB、10 万件で ≈4.1 MB（ワークスペースを閉じたら解放）。大きなフォルダのツリー：20,000 項目で ≈0.8 MB | R-05、R-07。NFR-002 の判定（S1・S2）では数 KB |
| 入力経路（NFR-005） | 1 キーで：ツリーの選択の移動は表示行の再描画だけ。検索語の 1 文字で 10 万件の `find` ≈1〜3 ms ＋ 12 行の描画 | R-07、R-08 |
| 実行ファイル | +60〜120 KB（core：exclude・natural・tree・index、ui：tree_view・quick_open、win32：list_dir） | 単位 #7 の実績（+40〜80 KB）と規模の比較 |

すべて quickstart §3 と `treeperf`・`idle --s2` で実測して記録する（原則 I：推測で軽いと言わない）。
