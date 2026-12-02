# Research: ファイル内検索・置換（単位 #7）

Phase 0。仕様（spec.md）と設計書（M-007、M-033、SCR-003、M-030、M-003、M-002）、単位 #1〜#3 の実装（`crates/`）、単位 #4〜#6 の計画・契約から、技術的な未決事項を決める。
外部の情報が必要な未知は無く（OS の新しい API を使わない）、すべて既存のコードと設計書から判断した。

## R-01 一致の探し方（外部の部品なし）

- **Decision**: `ulide-core::search::find_all` は rope のチャンク列（`&str` の列。`Buffer::chunks()`／`BufferSnapshot::chunks()`）を **流しながら** KMP（失敗関数）で照合する。
  - 区別あり：検索語のバイト列で KMP。状態が 0 の間は、チャンクの残りから検索語の先頭バイトを `iter().position` で飛ばし読みする（自動ベクトル化が効く）。チャンクの境界は KMP の状態を持ち越すだけでまたげる（M-007 §4.1 手順 2 の「境界の前後をつなぐ」処理が要らない）。
  - 区別なし：検索語と本文を 1 文字ずつ `fold(c)` してから文字単位の KMP。`fold` は ASCII なら `to_ascii_lowercase`、それ以外は `char::to_lowercase` が 1 文字になるときだけその文字、複数文字なら元の文字（S-36）。一致範囲は **元の本文の** バイト位置で記録する（`fold` で UTF-8 の長さが変わる文字、例：U+212A KELVIN SIGN → `k` でも位置はずれない）。
  - 一致したら状態を 0 に戻す（重なる一致を数えない：M-007 §4.1 手順 4）。検索語が空なら空の結果。
  - 取り消し：`cancel` があれば 1 MiB ごとに確認し、立っていれば `None`（ワーカー用）。
- **Rationale**: KMP は最悪でも O(本文＋検索語)。素朴な照合は「aaaa…ab」のような検索語で O(本文 × 検索語)（10 MB × 1,000 文字で 10¹⁰）になり NFR-009 を守れない。流しながら照合するので本文の複製を作らない（入力経路で大量の確保をしない：原則 III）。見積もり：区別ありで飛ばし読みが効く通常の本文 ≈ 1 GB/s、区別なし ≈ 150〜300 MB/s（1 MB で 3〜7 ms、10 MB で 30〜70 ms、ワーカー）。quickstart §3 で実測する。
- **Alternatives considered**: `memchr`・`aho-corasick`・`regex` crate（速いが依存の追加：原則 II。必要な速さは std で出る）／rope を `String` に連結してから `str::find`（10 MB の確保・複製が毎回）／Boyer-Moore-Horspool（区別なしの文字単位では表の作り方が複雑、最悪計算量で KMP に劣る）／素朴な照合（最悪計算量）。(ASSUMPTION A-013)

## R-02 一致の保持

- **Decision**: 一致は `MatchRange { start: u32, end: u32 }`（8 バイト）の昇順の `Vec`。件数の表示用の検索は 100,000 件で打ち切り `truncated = true`（S-37）。すべて置換の検索は打ち切らない（M-19）。結果には求めたときの `(TabId, revision)` を付ける。
- **Rationale**: 開けるファイルは 50 MB まで（ASM-040）なので `u32` で足りる。`Range<usize>`（16 バイト）の半分で、100,000 件で 0.8 MB（03 §6.2 の「UI 状態」と予備の枠。バーを閉じたら解放：FR-025）。
- **Alternatives considered**: M-007 §5 どおり `Range<usize>`（100,000 件で 1.6 MB）／行番号も持つ（スクロールバーの目印用。+0.4 MB、求める時間 +10 ms：R-10 で不要にした）。(ASSUMPTION A-012)

## R-03 同期・ワーカーの使い分けと古い結果の扱い

- **Decision**:
  1. タブの内容が 1,000,000 バイト以下：検索語の変更・区別の切り替え・内容の変更のたびに UI スレッドで `find_all`（S-18）。
  2. 超える場合：`FIND_TIMER`（150 ms の一度だけのタイマー）を張り直し、満了で `Job::Find { req, tab, snapshot, query, limit }` を `Lane::Scan` へ出す。前の `req` は `Workers::cancel` で取り消す（M-003 の `cancels` に Find も登録）。件数欄は「検索中…」、強調は前の結果のまま（SCR-003 §5）。
  3. 結果 `Notify::Found { req, tab, revision, result }` は、`req` が最新で `(tab, revision)` がアクティブなタブの現在と同じときだけ反映し、それ以外は捨てる（M-002 §4.3）。捨てた後の再検索は R-11 の「内容の変更」経路が既に予約している。
- **Rationale**: 1 MB の同期検索は R-01 の見積もりで 1〜7 ms（NFR-005 の 16.7 ms 内）。10 MB 以上は入力経路に置けない（NFR-009）。`revision` は `Buffer` ごとに 0 から数えるので、タブの切り替えをまたいで比べるために `TabId` と組にする。
- **Alternatives considered**: M-003 の `coalesce_key`（未着手のジョブの置き換え。実装に無く、取り消しフラグで足りる）／編集ごとに一致を差分で更新（重ならない一致の規則で境界の扱いが難しく誤りやすい。1 MB の全体の再検索が数 ms で済むので採らない）／常にワーカー（1 MB 以下でも 1 回分の往復と描画が遅れ、入力のたびに結果がちらつく）。

## R-04 置換・選択を既存の編集の経路に載せる

- **Decision**: `EditCmd` に 2 つ足し、置換・選択の移動は controller の既存の `edit()`（`EditorView::apply` → `EditorState::apply`）を通す。
  - `EditCmd::Select { anchor, head }`：内容を変えないコマンド（読み取り専用でも可）。`undo.seal()`、`preferred_x = None`。`EditorView::after_apply` の「カーソルが見える最小量のスクロール」がそのまま効く（FR-011）。
  - `EditCmd::ReplaceRanges { ranges: Vec<Range<usize>>, text: String }`：編集コマンド（読み取り専用は `ReadOnly`：FR-016）。`undo.begin_group()` → **末尾の範囲から先頭へ** `Buffer::replace(range, text)` → `end_group()` で Undo の 1 操作（FR-013、M-007 §4.4 手順 3）。1 件の置換も同じコマンドで 1 操作（FR-012）。改行の正規化はしない（置換語は改行を含まない：S-35）。
  - `Buffer::replace(range, text) -> Edit` を足す：削除と挿入を **1 つの `Edit`**（`removed` と `inserted` の両方を持つ）にする。`Buffer::apply`／`unapply` は既に両方を扱える。
  - 置換後の選択：1 件は「置換後の文字列の直後のカーソル」（続けて R-06 で次の一致を `Select`）。すべて置換は、元のカーソルの位置を置換による長さの差だけずらした位置（範囲の中なら、その範囲の置換後の文字列の直後）。Undo では元の選択に戻る（`cursor_before`）。
- **Rationale**: 未保存の表示（単位 #3）、`Tabs::on_edited`（単位 #4）、構文ハイライトの追従（単位 #6：`EditOutcome::changed`）、行のキャッシュの無効化・スクロール（単位 #2）が、すべて既存の 1 か所（`edit()` の後処理）で済み、置換だけの経路を増やさない（取りこぼしの不具合を作らない）。M-007 §4.3・§4.4 は `replace_one(ed, …)` が `EditorState` を直接変える形だが、それだと上の後処理を検索側で再現する必要がある。
- **Alternatives considered**: M-007 どおり `search::replace_one`／`replace_all` が `EditorState` を直接操作（後処理の重複）／置換を「選択 → `Insert`」の 2 コマンドで行う（すべて置換を 1 操作にできない、件数分のコマンド）。(ASSUMPTION A-011、A-017)

## R-05 すべて置換の速さとメモリ

- **Decision**: 一致ごとに 1 つの `Edit`（R-04）。見積もり：rope の削除＋挿入は 1 回 1〜3 µs、`Edit` 1 つ ≈ 100 バイト（`String` 2 つ）。10 MB・100,000 件で処理 0.2〜0.6 s、Undo の履歴 ≈ 10 MB（そのタブが開いている間。Undo の上限は操作数 10,000：BRL-008）。UI スレッドで行う（M-19：利用者が完了を待つ明示的な一括操作）。「応答なし」（5 秒）にならないこと・所要時間を `findperf` で測って記録する（SC-007）。
- **Rationale**: 設計書（M-007 §4.4）の方式そのままで、メモリは一致の数に比例する（まばらな一致で本文全体の複製を持たない）。
- **Alternatives considered**: 最初の一致から最後の一致までを 1 つの `Edit` にまとめて 1 回で入れ替える（速いが、ファイルの両端に 1 件ずつの一致で本文全体 ×2 を Undo に持つ：50 MB で 100 MB）／近い一致をまとめる（隙間の上限の調整が要る。実測で 1 s を超えたときの改善案として残す）／ワーカーで新しい本文を作る（内容の差し替えの間の編集との競合の扱いが増える）。

## R-06 1 件ずつの置換の後の次の一致

- **Decision**: `search::plan_replace_one(sel, &state)` が「選択＝現在の一致なら `Replace(range)`、違えば `SelectOnly(カーソル以降の最初の一致)`、一致なしなら `Nothing`」を返す（FR-012）。置換の後：
  - 1 MB 以下：その場で全体を再検索し、置換後の文字列の終端以降の最初の一致（無ければ先頭へ折り返す）を `Select`（A-009）。
  - 1 MB 超：手元の一覧を仮に更新する（置換した一致を除き、後ろの一致を長さの差だけずらす。置換した範囲の外の一致は文字列が変わらないので一致のまま。置換でできた新しい一致は含まない）→ 仮の一覧から次の一致を `Select` → すぐにワーカーで再検索（デバウンスなし）。
  - 一致が残っていなければ、置換後の文字列の直後にカーソルを置き（`Select` の空の選択）、件数欄に I-004。
- **Rationale**: 1 MB を超えるファイルで置換のたびに同期で全体を探すと入力をふさぐ（NFR-009）。仮の一覧は置換でできた文字列を対象にしない（A-009）点も満たす。件数はワーカーの結果で正しく直る。
- **Alternatives considered**: 置換位置から前方へだけ同期で探す（一致が遠いと 10 MB を走査）／ワーカーの結果まで次の選択を待つ（Enter の連打で置換が止まる）。(ASSUMPTION A-018)

## R-07 フォーカスとキーの振り分け

- **Decision**: `Shell` の `Area` は増やさず、`Area::Editor` の中の「バーの中のフォーカス」（`FindBar.focus: Option<FindItem>`）とする。controller の `key_down` は `Shell` より **先に** バーへ渡す：
  1. バーにフォーカスがある：入力欄のキー（文字以外の編集キー・←→・Home・End・Shift 選択・Ctrl+A／C／X／V・Ctrl+Z（段があるときだけ）・Ctrl+Y（取り消した段があるときだけ））、Enter・Shift+Enter・Ctrl+Alt+Enter・Esc・Tab・Shift+Tab・Alt+C・F3・Shift+F3・ボタンの上の Space／Enter をバーが処理する。
  2. バーが開いていてエディタにフォーカスがある：F3・Shift+F3・Esc・Alt+C だけをバーが処理する（A-002、A-007）。
  3. 処理しなかったキーは従来どおり `Shell::on_key_down`（全体のキー：Ctrl+S、Ctrl+Tab、F6、Alt のメニュー、Ctrl+F／Ctrl+H …）→ エディタ。入力欄に取り消しの段が無い Ctrl+Z はここでエディタの `EditUndo` になる（A-010 がそのまま成り立つ）。
  - `char_input`・`ime`・`ime_char_rect` も、バーにフォーカスがあれば入力欄へ渡す。クリックはバーの矩形の中ならバー、エディタの本文ならバーのフォーカスを外してエディタへ。F6 で別の領域へ移ったらバーのフォーカスを外す（バーは開いたまま）。
  - ステータスバーのカーソル位置の表示（フォーカスが `Editor` のとき）はバーにフォーカスがあっても出す（エディタのカーソルの位置）。
- **Rationale**: `Area` を増やすと、F6 の巡回・フォーカス枠・`Scope` の判定・単位 #4〜#6 が触っている箇所の `match` がすべて変わる。バーは Editor 領域に重ねる部品（SCR-003）なので、その中の副フォーカスとして閉じ込める方が変更が小さい。
- **Alternatives considered**: `Area::FindBar` を足す（変更範囲が広く、並行して実装中の単位 #4 と衝突しやすい）／キーマップに `Scope::FindBar` を足す（入力欄の編集キーを表に全部並べることになる）。(ASSUMPTION A-016)

## R-08 1 行入力（TextInput）

- **Decision**: `ulide-ui::overlays::text_input::TextInput`（M-033 §4.4）。OS に依存しない純粋な部品で、後続の単位 #8・#9 でも使う。
  - 状態：`text`、`caret`・`anchor`（バイト、書記素境界）、`max_chars`（1,000）、`undo: Option<(String, usize)>`（直前の 1 段）、`redo` 同、`composition: Option<Composition>`、`scroll_x`。
  - 整形：`TextShaper::shape_line(LayoutKey { owner, line: 0, revision: serial })`。`owner` は入力欄ごとに固定の高い値（`OWNER_FIND_QUERY = 0xFFFF_FF01`、`OWNER_FIND_REPLACE = 0xFFFF_FF02`）。単位 #4 は `owner` にタブの ID（1 から増える）、単位 #2・#5 は 1〜3 を使うので重ならない。`serial` は内容・変換中の文字列が変わったときだけ増やす。キャレット・クリック位置は `ShapedLine::stops`（書記素境界）から求める。幅を超えたらキャレットが見える最小量だけ横にずらす。
  - クリップボード：`Window::clipboard()`（単位 #5 の `Clipboard`）。貼り付けは最初の `\r`／`\n` の前まで、`max_chars` を超える分は捨てる（S-35）。制御文字（U+0000〜U+001F、U+007F）は WM_CHAR では入れない（Tab・Enter はバーの操作）。貼り付けの Tab は空白にせずそのまま入れる。
  - IME：単位 #5 の `ImeEvent`。`Composition` は欄の中に下線付きで描き、`Commit` で挿入（`max_chars` まで）、変換中は検索しない（確定で検索）。`ime_char_rect` は保持した整形結果から答える（再整形しない：単位 #5 FR-027）。バーにフォーカスがある間の `ImeControl::set_caret` は入力欄のキャレットの矩形。
  - Undo：編集の直前の `(text, caret)` を 1 段だけ保存（連続する文字入力は 1 段にまとめる）。Ctrl+Z は段があれば戻して段を Redo 側へ、Ctrl+Y はその逆。置換の実行で両方消す（A-010）。
- **Rationale**: M-033 §4.4 の設計どおり。整形は欄の 1 行だけで、内容が変わったときだけ（入力 1 回 = 1 行の整形）。
- **Alternatives considered**: OS の EDIT コントロール（子ウィンドウ・テーマの配色・IME の扱いが別系統になり、自前描画の方針（00_Screen_Common §4）と外れる）。(ASSUMPTION A-021)

## R-09 一致の強調とバーの描画

- **Decision**:
  - 一致の背景：`Renderer` は不透明の塗りだけなので、「selection 色を 50% 不透明」は ui で行の背景（`bg` か `current_line`）と selection の色を 1:1 で混ぜた色を求めて塗る（`Theme::find_match_bg(row_bg)`）。描く順は 現在行の背景 → 一致の背景 → 選択 → 本文 → 現在の一致の枠。
  - 現在の一致の枠：`stroke_rect` の 1 DIP。現在の一致は通常選択されていて背景が selection 色になるため、枠の色は `focus_border`（selection 色の上で見える色）とする。
  - 表示範囲の行だけ：各行の `[line_start, line_end]` に掛かる一致を二分探索で引く（`partition_point`）。長い行は単位 #2 の窓（`Want::X`）の範囲の `x_of` で切る。
  - バー：背景 `chrome_bg`、外枠 1 DIP `line_number`。入力欄は背景 `bg`、枠 1 DIP（通常 `line_number`、フォーカス中 `focus_border`、一致 0 件の検索語は `error`）。ボタンの文字は `chrome_fg`、無効は `line_number`、`Aa` のオンは背景 `chrome_hover`＋枠 `focus_border`、フォーカス中のボタンは枠 `focus_border`。文字は `FontRole::Ui`（ボタン・件数は `draw_text`、入力欄は `draw_shaped`）。
  - 無効化：入力欄・件数の変化はバーの矩形だけ、一致の変化はエディタの表示領域だけ（`win.invalidate(Some(rect))`）。
- **Rationale**: 新しい描画の機能（半透明の塗り）を platform に足さない。色はすべて既存の配色トークンから作り、配色の項目を増やさない（単位 #13 の設定に影響しない）。
- **Alternatives considered**: `Renderer` にアルファ付きの塗りを足す（GDI のメモリ DC で `AlphaBlend` が要り、platform-win32 の変更と測定が増える）／枠を selection 色にする（選択の上で見えない）。(ASSUMPTION A-014、A-015)

## R-10 スクロールバーの横の目印

- **Decision**: 縦スクロールバーの溝を描くとき、溝の高さの画素の行（DIP の 2 単位ごと）を上から順に見て、その行が表す文書の行の範囲 `[l0, l1)` → バイト範囲 `[line_start(l0), line_start(l1))` に一致の開始があるかを `partition_point` で調べ、あれば溝の左に幅 2 DIP・高さ 2 DIP の印を `focus_border` で描く（S-34）。
- **Rationale**: 一致の数によらず、溝の高さ（≤ 約 1,000 DIP → 500 区間）× 二分探索 2 回で 0.1 ms 程度。一致ごとに行番号を求める方式（100,000 件 × `line_of` ≈ 10 ms）を避ける。溝が無効化されたときだけ描く。
- **Alternatives considered**: 一致ごとに行番号を求めて区間に振り分ける（件数に比例）／バイト位置の割合で置く（長い行があるとつまみの位置とずれる）。

## R-11 検索し直す契機

- **Decision**: controller の 1 つの関数 `find_flow::sync(…)` を、`edit()` の後、ファイルの読み込み・置き換えの完了（単位 #3 の `after_replace`）、タブの切り替え・閉じる（単位 #4）、`notified` の後に呼ぶ。バーが開いていて、検索語が空でなく、アクティブなタブの `(TabId, revision)` が一致の一覧の鍵と違えば、R-03 の規則で検索し直す（選択・スクロールは動かさない：FR-010a）。タブが無くなったらバーを閉じる（FR-020）。読み取り専用の状態は毎回アクティブなタブから写す（FR-019）。
- **Rationale**: 内容を変えるすべての経路（編集・Undo・置換・開き直し・後続の外部変更の反映）を 1 つの比較で拾える。`revision` の比較は O(1) で、変わらないときは何もしない（アイドル時 0）。
- **Alternatives considered**: 経路ごとに検索し直しを呼ぶ（取りこぼす）。

## R-12 測定と E2E

- **Decision**: `ulide-perf e2e --only find`（E115〜E133、単位 #6 の E100〜E114 の次）と `ulide-perf findperf`（入力の遅延・応答なし・結果までの時間・すべて置換の時間）を足す。IDE の状態は probe に `find`（`FindProbe`：開閉・モード・フォーカス・総数・現在の番号・打ち切り・検索中・一致なし・置換の可否・入力欄の文字数・区別・部品の矩形）を足して読む。検索語・置換語・本文は返さない（原則 V）。画素は単位 #2 の `capture` で、一致の背景の混色・枠・バー・目印の色を判定する。
- **Rationale**: 憲章の E2E（SendInput ＋ 画面の取り込み、Release exe）。部品の矩形を probe で返すと、DPI・幅によらずクリック位置を決められる（単位 #2 の `text_left` と同じ考え方）。
- **Alternatives considered**: 画面の文字の読み取りで件数を判定（OCR が要る）／部品の位置を perf 側で計算し直す（レイアウトの変更で壊れやすい）。(ASSUMPTION A-019)

## R-13 新しい依存

- **Decision**: 追加しない。`windows` の feature も追加しない（新しい OS の API を使わない。タイマー・クリップボード・IME は既存または単位 #5 のもの）。
- **Alternatives considered**: R-01 の `memchr`・`aho-corasick`・`regex`。判定記録（`docs/decisions/`）は依存を足さないので不要。

## R-14 予算の見積もり（quickstart §3 で実測して直す）

| 項目 | 見積もり | 枠・基準 |
| -- | -- | -- |
| 起動 | 0（バー・TextInput・一致の一覧は Ctrl+F まで作らない。`Overlays` は `None` 2 つ） | 03 §6.2 起動予算を使わない |
| アイドル | 0（タイマーはデバウンスの 150 ms の一度だけ。バーを開いたままの放置で処理なし） | NFR-004、FR-025 |
| メモリ（バー表示中） | 一致 100,000 件で 0.8 MB ＋ 入力欄の整形 2 行。閉じたら解放 | 「UI 状態」2 MB と予備 |
| メモリ（すべて置換の後） | Undo の履歴に一致 1 件 ≈ 100 バイト（10 万件で ≈ 10 MB、そのタブを閉じるまで） | 「テキスト」の枠（文書に付随）。SC-007 で記録 |
| 入力経路 | 検索語の 1 文字：1 MB で 1〜7 ms（同期の検索）＋ 1 行の整形 ＋ 表示行の強調。エディタの 1 文字（バー表示中・1 MB 以下）：+1〜7 ms | NFR-005（SC-005）。1 MB 超は 150 ms 後のワーカー（NFR-009、SC-006） |
| exe | +40〜80 KB（search・TextInput・FindBar・find_flow） | NFR-003（10 MB） |

## 実測（オフスクリーン、2026-11-30、feature-implement）

画面を使わない測定（`cargo test --release -p ulide-core editor::tests::bench_find_replace_10mb -- --ignored --nocapture`、5 回の最良値）。実アプリの `findperf`・`startup`・`idle` は未測定（e2e-report.md の「保留」）。

| 項目 | 見積もり | 実測 |
| -- | -- | -- |
| R-01：1 MB の `find_all`（区別あり `needle` 13,513 件／区別なし 27,026 件） | 1〜7 ms | 0.46 ms／2.05 ms |
| R-01：10 MB の `find_all`（区別あり・区別なし `needle`、100,000 件で打ち切り） | — | 3.72 ms／7.69 ms |
| R-01：10 MB の `e`（区別なし・打ち切りなし 1,351,350 件） | — | 23.6 ms |
| R-05：10 MB・1,351,350 件のすべて置換（1 件ずつの `Buffer::replace`） | 1 秒前後 | 2,064 ms（Undo 1,688 ms）→ 密な区間の 1 回の置き換え（A-030）で 39.6 ms（Undo 17.6 ms） |
| R-14：exe の増分 | +40〜80 KB | +62,976 B（1,124,352 → 1,187,328 B。単位 #6 の後の基準は harness の `exe_bytes`、この単位の後は別の target ディレクトリで同じ設定の Release ビルドを測った値） |

## 実測（実アプリ、2026-11-30、Release、144 Hz・96 DPI）

e2e-report.md §4。

| 項目 | 見積もり | 実測 |
| -- | -- | -- |
| R-14 起動 | 0 | `startup --runs 20` 中央値 30.81 ms（≤ 100） |
| R-14 アイドル | 0 | `idle` PWS 1.50 MB・CPU 0.00 %、E133 でバーを開いたまま 5 秒の CPU +0.00 ms |
| R-14 入力経路（検索語の 1 文字、1 MB） | 1〜7 ms ＋ 1 行の整形 ＋ 表示行の強調 | キー処理（同期の検索、12,500 件）≈ 2 ms。ただし強調が全表示行で変わるので **1 画面の描き直し**になり、入力ログの p50 9.0〜14.3 ms／p95 44.84〜53.41 ms（SC-005 未達、PO 判断待ち） |
| R-01 10 MB（ワーカー） | 30〜70 ms | 入力が止まってから件数まで 176〜196 ms（デバウンス 150 ms を含む）、入力の p95 14.97〜30.13 ms |
| R-05 すべて置換（10 MB、`e` 区別あり 211,245 件） | 1 秒前後 | 194〜218 ms、Undo で元の `hash` |
| R-14 exe | +40〜80 KB | `exe_bytes` 1,203,200 B（単位 #6 の後から +78,848 B。単位 #8 の途中のコードを含む） |
| R-07 Alt+C | — | Alt の押下で立つメニューバーの「Alt 単独」の待機を、バーが処理したキーで取り消す必要があった（`Shell::key_taken`） |
