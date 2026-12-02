# Data Model: ファイル内検索・置換（単位 #7）

型の置き場所は 00_Module_Common §2（core＝規則、ui＝表示と入力、app＝流れ）。単位 #1〜#6 の型に **追加・変更** する分だけを書く。
すべてメモリだけ（保存しない：FR-026、A-005）。

## 1. core：`ulide_core::search`（新規、M-007）

| 型・定数 | 内容 |
| -- | -- |
| `MATCH_LIMIT: usize = 100_000` | 件数の表示用の打ち切り（S-37） |
| `SYNC_SEARCH_LIMIT: usize = 1_000_000` | これ以下のバイト数なら UI スレッドで検索（S-18） |
| `QUERY_MAX_CHARS: usize = 1_000` | 検索語・置換語の上限（S-35） |
| `DEBOUNCE: Duration = 150 ms` | 1 MB 超の入力の待ち（S-18） |
| `CANCEL_STEP: usize = 1 << 20` | ワーカーで取り消しを確かめる間隔（1 MiB） |
| `Query { text: String, case_sensitive: bool }` | 検索条件。`text` は改行を含まない 0〜1,000 文字（入力欄が保証） |
| `MatchRange { start: u32, end: u32 }` | 一致の範囲（バイト、`start < end`）。`range() -> Range<usize>`（R-02、A-012） |
| `Matches { ranges: Vec<MatchRange>, truncated: bool }` | 昇順・重ならない。`truncated` は `limit` で止めたとき |
| `fold(c: char) -> char` | 単純な大文字小文字の変換（R-01、S-36） |
| `find_all<'a>(chunks: impl Iterator<Item=&'a str>, q: &Query, limit: Option<usize>, cancel: Option<&AtomicBool>) -> Option<Matches>` | `None` は取り消し。空の検索語は空の `Matches` |
| `FindState` | §1.1 |
| `ReplaceStep { Replace(Range<usize>), SelectOnly(Range<usize>), Nothing }` | `plan_replace_one` の結果（R-06） |

### 1.1 `FindState`

| フィールド | 型 | 内容 |
| -- | -- | -- |
| `query` | `Query` | 現在の検索条件 |
| `matches` | `Matches` | 最後に反映した結果 |
| `key` | `Option<(u32, u64)>` | 結果を求めたときの `(TabId, revision)`。`None`＝まだ無い |
| `current` | `Option<usize>` | 現在の一致の添字 |
| `pending` | `bool` | ワーカーで検索中・デバウンス中（件数欄は「検索中…」） |

| メソッド | 規則（contracts/core-search.md §3 の表が正） |
| -- | -- |
| `set_result(m, key, at)` | 結果を置き換え、`current` を「`start ≥ at` の最初、無ければ 0、空なら None」に |
| `next()`／`prev()` | 端で折り返す（A-008：打ち切った一覧の中で）。空なら `None`。新しい `current` の範囲を返す |
| `current_range()` | `Option<Range<usize>>` |
| `count_label()` | `""`（検索語が空）／`"検索中…"`／I-004／`"{i}/{n}"`／`"{i}/100,000+"` |
| `shift_after_replace(r, new_len)` | R-06 の仮の更新（1 MB 超の 1 件置換の後） |
| `plan_replace_one(sel)` | 選択＝現在の一致 → `Replace`、違う → `SelectOnly(カーソル以降の最初の一致、無ければ先頭)`、空 → `Nothing` |

### 1.2 `Buffer`・`EditCmd` の追加（M-004、M-006）

| 追加 | 内容 |
| -- | -- |
| `Buffer::chunks(&self) -> impl Iterator<Item=&str>` | rope のチャンク（`BufferSnapshot::chunks` と同じ） |
| `Buffer::replace(&mut self, r: Range<usize>, text: &str) -> Edit` | 削除＋挿入を 1 つの `Edit`（`removed`・`inserted` の両方）にする。`revision` は最後の値。改行の数え直しは既存の `insert`／`remove` と同じ |
| `EditCmd::Select { anchor: usize, head: usize }` | 内容を変えない（`is_edit() == false`）。範囲外は丸める。`undo.seal()` |
| `EditCmd::ReplaceRanges { ranges: Vec<Range<usize>>, text: String }` | 編集（読み取り専用は `ReadOnly`）。昇順・重ならない範囲を末尾から置換し、1 つの Undo の操作（`EditKind::Other`）。空の `ranges` は何もしない（履歴も積まない：A-003）。選択は R-04（1 件：置換後の直後のカーソル／複数：元のカーソルをずらした位置） |

`EditCmd::ReplaceRanges` は一致が密（`DENSE_MIN = 64` 件以上、区間 ÷ 件数 ≤ `DENSE_BYTES = 48`）なら区間を 1 つの `Edit` で置き換える（ASSUMPTION A-030）。

## 2. ui：`ulide_ui::overlays`（新規、M-033 の部分集合）

### 2.1 `TextInput`（`overlays/text_input.rs`）

| フィールド | 型 | 内容 |
| -- | -- | -- |
| `text` | `String` | 改行を含まない、`max_chars` 文字まで |
| `caret`・`anchor` | `usize` | バイト位置（書記素境界） |
| `max_chars` | `usize` | 1,000 |
| `undo`・`redo` | `Option<(String, usize)>` | 直前の 1 段（A-010） |
| `composition` | `Option<Composition>` | IME の変換中の文字列（単位 #5 の型） |
| `owner` | `u32` | `LayoutKey.owner`（`0xFFFF_FF01`／`0xFFFF_FF02`：A-021） |
| `serial` | `u64` | 内容・変換中の文字列が変わるたびに増える（`LayoutKey.revision`） |
| `scroll_x` | `f32` | 欄の中の横のずれ（DIP） |
| `shaped` | `Option<ShapedLine>` | 最後の整形結果（描画・クリック・`ime_char_rect` で使う） |

| メソッド | 内容 |
| -- | -- |
| `new(owner, max_chars)`／`set_text(s)`／`select_all()`／`text()` | |
| `on_key(&KeyEvent, &dyn Clipboard) -> TextInputResult` | `Changed`（内容が変わった）／`Moved`（キャレット・選択だけ）／`Commit`（Enter）／`Cancel`（Esc）／`Ignored`（処理しない：Ctrl+Z で段が無い等） |
| `on_char(&str) -> TextInputResult` | 制御文字は捨てる |
| `on_ime(ImeEvent) -> TextInputResult` | 変換中は `Moved`（再描画だけ）、確定は `Changed` |
| `on_mouse(&MouseEvent, origin_x) -> bool` | クリック・Shift＋クリック・ドラッグ・ダブルクリック（単語）で選択 |
| `caret_rect(rect)`／`char_rect(byte, rect)` | IME の位置合わせ |
| `clear_history()` | 置換の実行時（A-010） |
| `paint(r, shaper, theme, rect, focused, error)` | §2.3 |

### 2.2 `FindBar`（`overlays/find_bar.rs`）

| フィールド | 型 | 内容 |
| -- | -- | -- |
| `mode` | `FindMode { Find, Replace }` | 1 段／2 段 |
| `query`・`replace` | `TextInput` | 検索語・置換語の欄 |
| `state` | `core::search::FindState` | 検索条件・結果・現在の一致 |
| `focus` | `Option<FindItem>` | `Query`・`Case`・`Prev`・`Next`・`Close`・`Replace`・`ReplaceOne`・`ReplaceAll`。`None`＝エディタ（R-07） |
| `anchor` | `usize` | 検索語の入力中の基準の位置（A-006） |
| `read_only` | `bool` | アクティブなタブが読み取り専用（置換の部品を無効：FR-016） |
| `req` | `u64` | 最新のワーカーの依頼番号（0＝無し） |
| `debounce` | `bool` | `FIND_TIMER` を張っているか |
| `rects` | `FindRects` | 最後に配置した各部品の矩形（当たり判定・probe） |

| 関数 | 内容 |
| -- | -- |
| `open(mode, prefill: Option<String>, memory: &FindMemory, anchor)` | §3 の初期値。検索語を全選択、`focus = Some(Query)` |
| `on_key(&KeyEvent, &dyn Clipboard) -> FindOutcome` | R-07 の 1・2 |
| `on_char`／`on_ime`／`on_mouse` | バーにフォーカスがあるとき |
| `layout(editor: RectDip, vbar_w)` | 幅 420（エディタ幅 440 未満なら幅 − 20）、エディタ上端 + 4、右端はスクロールバーの左、1 段 30・2 段 60 |
| `highlights() -> Option<FindHighlights<'_>>` | 検索語が空でなければ `{ ranges: &[MatchRange], current }` |
| `paint(r, shaper, theme)` | §2.3 |
| `probe() -> FindProbe` | §5 |

`FindOutcome { consumed: bool, actions: Vec<FindAction>, repaint_bar: bool }`、
`FindAction { Search, SelectNext, SelectPrev, ReplaceOne, ReplaceAll, Close, FocusEditor }`（controller が実行する：§4）。

### 2.3 表示（SCR-003 §1、R-09）

| 部品 | 色 |
| -- | -- |
| バーの背景／外枠 | `chrome_bg`／`line_number` 1 DIP |
| 入力欄 | 背景 `bg`、文字 `fg`、選択 `selection`、キャレット `caret`、枠 `line_number`（フォーカス中 `focus_border`、一致 0 件の検索語は `error`） |
| ボタン（`Aa` `↑` `↓` `×` ［置換］［すべて置換］） | 文字 `chrome_fg`、無効 `line_number`、`Aa` オン：背景 `chrome_hover`＋枠 `focus_border`、フォーカス中：枠 `focus_border` |
| 件数欄 | `chrome_fg`、一致 0 件（I-004）は `error` |
| 一致の背景 | `mix(selection, 行の背景, 0.5)`（`Theme::find_match_bg`） |
| 現在の一致 | 枠 1 DIP `focus_border`（A-014） |
| スクロールバーの目印 | 2 × 2 DIP、`focus_border`、溝の左端（R-10） |

### 2.4 その他の ui の追加

| 追加 | 内容 |
| -- | -- |
| `FIND_TIMER: TimerId = 5` | デバウンス（1：自動スクロール、2：通知、単位 #6 の `TIMER_SYNTAX` と異なる値。値の重複は ui のテストで確かめる：A-020） |
| `messages::I004_NO_MATCH`・`I008_REPLACED(n)`・`NOTICE_I008`・`FIND_SEARCHING`・`FIND_TRUNCATED` | 「一致する箇所はありません」「{n} 件を置換しました。」「検索中…」「100,000+」 |
| `Command::EditFind`／`EditReplace` の `is_available() = true` | メニュー［編集］→［検索］［置換］が有効に（タブがあるとき） |
| `EditorView::paint(…, find: Option<FindHighlights>)` | 一致の強調と目印（M-030 §4.1 の `find` 引数） |

## 3. app：`FindMemory` と `find_flow`（新規 `crates/app/src/find_flow.rs`）

| 型 | 内容 |
| -- | -- |
| `FindMemory { query: String, replace: String, case_sensitive: bool }` | 前回の値（セッション中だけ：A-005）。バーを閉じても残る |
| `AppState.find: Option<FindBar>` | 開いている間だけ（閉じたら drop：FR-025） |
| `AppState.find_memory: FindMemory` | |

| 関数（controller から呼ぶ） | 内容 |
| -- | -- |
| `open(st, win, mode)` | `edit.find`／`edit.replace`。初期値：選択が空でなく 1 行以内ならその文字列（1,000 文字まで）、そうでなければ `find_memory.query`。既に開いていればモードを合わせて検索語へフォーカス・全選択・`anchor` を取り直す（A-004、A-006） |
| `run(st, win, actions)` | `FindAction` を実行 |
| `sync(st, win)` | R-11 |
| `search_now(st, win, move_selection: bool)` | R-03 の同期／デバウンス。`move_selection` は検索語の変更・区別の切り替えで true（A-006） |
| `on_found(st, win, req, tab, revision, result)` | R-03 の 3 |
| `on_timer(st, win)` | `FIND_TIMER`：`kill_timer` → ワーカーへ |
| `replace_one(st, win)`／`replace_all(st, win)` | R-04〜R-06。置換したら `TextInput::clear_history` |
| `close(st, win)` | `find_memory` へ書き戻し → `find = None` → エディタの表示領域とバーの矩形を無効化 → タイマー・ワーカーの依頼を取り消す |

`FindJob { seq, at, move_selection, key }`（`AppState.find_job`）：ワーカーでの検索の通し番号（`FIND_REQ_BASE = 1 << 62` から）、結果を反映するときの基準、選択を動かすか、予約中の検索の `(TabId, revision)`（ASSUMPTION A-031）。

### 3.1 ワーカー（M-003）

| 追加 | 内容 |
| -- | -- |
| `Job::Find { req: u64, tab: u32, snapshot: BufferSnapshot, query: Query, limit: usize }` | `Lane::Scan`。`cancels` に登録 |
| `Notify::Found { req: u64, tab: u32, revision: u64, result: Option<Matches> }` | `None`＝取り消し（捨てる） |

## 4. 状態の遷移

```text
閉 ──Ctrl+F──▶ 検索モード ──Ctrl+H──▶ 置換モード
 ▲                │  ▲                  │
 └──Esc／×／最後のタブを閉じる──┴──Ctrl+F──┘

検索の状態（検索語が空でないとき）：
  確定 ──検索語・区別・内容・タブの変化──▶ (≤1 MB) 確定（同期）
                                       ▶ (>1 MB) 検索中（デバウンス 150 ms → ワーカー）──結果（req・key 一致）──▶ 確定
                                                                                   └─古い結果──▶ 捨てる
```

## 5. 測定用（`ulide_platform::ui`、`ULIDE_PERF_READY` があるときだけ）

```rust
pub struct FindProbe {
    pub open: bool, pub replace_mode: bool,
    pub focus: &'static str,          // "query"|"case"|"prev"|"next"|"close"|"replace"|"replace_one"|"replace_all"|"editor"
    pub total: usize, pub current: usize, // current は 1 始まり、無ければ 0
    pub truncated: bool, pub pending: bool, pub no_match: bool,
    pub case_sensitive: bool, pub replace_enabled: bool,
    pub query_chars: usize, pub replace_chars: usize,
    pub bar: RectDip, pub items: [RectDip; 8], // FindItem の順
}
```

`WindowHandler::probe_find(&self) -> Option<FindProbe>`（既定 `None`）。検索語・置換語・本文は含めない（原則 V）。
