# Data Model: クリップボードと日本語 IME 入力（単位 #5）

永続化するデータは無い。クリップボードの内容も IDE 内に保持しない（必要なときだけ OS から読み書きする：FR-026）。
以下はすべて UI スレッドのメモリ上の状態。単位 #2〜#4 の data-model に **追加・変更** する部分だけを書く。
位置は UTF-8 のバイトオフセット（core・ui）、座標は DIP（ui）。UTF-16 と物理ピクセルは platform-win32 の中だけで扱う。

## 1. クリップボードのテキスト（変換の規則：表駆動テストの正）

### 1.1 コピー（IDE → OS）：`to_crlf_utf16(s: &str) -> Vec<u16>`（platform-win32 `clipboard.rs`、M-024・M-44）

| 入力（UTF-8） | 出力（UTF-16、末尾に 0） | 根拠 |
| -- | -- | -- |
| `a\nb` | `a\r\nb\0` | I-11 |
| `a\r\nb` | `a\r\nb\0`（二重にしない） | I-11 |
| `a\rb` | `a\rb\0`（単独の CR はそのまま） | M-44 |
| `a\n\r\nb\r` | `a\r\n\r\nb\r\0` | 混在 |
| `` | `\0` | 空 |
| `😀` | `D83D DE00 0` | サロゲートペア |

### 1.2 貼り付け（OS → IDE）

| 段階 | 規則 | 場所 |
| -- | -- | -- |
| 取り出し | `CF_UNICODETEXT` が無ければ `None`。`GlobalSize / 2` の範囲で最初の 0 まで（0 が無ければ全体） | platform-win32 `clipboard.rs`（`utf16_until_nul`：純関数） |
| 文字列化 | `String::from_utf16_lossy`（対になっていないサロゲート → U+FFFD） | 同上 |
| 改行 | `normalize_eol(text, new_eol)`：CRLF・CR・LF → `new_eol`（`\r\n` を 1 つとして扱う。`\r` の直後が `\n` でなければ単独の CR） | core `editor.rs`（I-11） |

`normalize_eol` の表（`new_eol` = Lf ／ CrLf）：

| 入力 | Lf | CrLf |
| -- | -- | -- |
| `a\r\nb` | `a\nb` | `a\r\nb` |
| `a\rb` | `a\nb` | `a\r\nb` |
| `a\nb` | `a\nb` | `a\r\nb` |
| `a\r\r\nb` | `a\n\nb` | `a\r\n\r\nb` |
| `a\r`（末尾の CR） | `a\n` | `a\r\n` |
| 改行なし | 借用のまま（確保しない） | 同左 |

### 1.3 IME の確定文字列：`sanitize_ime(text, new_eol) -> String`（core、A-012）

| 入力 | 出力（new_eol = Lf） |
| -- | -- |
| `日本語` | `日本語` |
| `a\r\nb` ／ `a\rb` | `a\nb` |
| `a\tb` | `a\tb` |
| `a\u{0001}b\u{007F}` | `ab` |
| `\u{0000}` | ``（空 → 何も挿入しない） |

## 2. EditorState への追加（ulide-core `editor.rs`、M-006 §4.2〜§4.4）

フィールドの追加は無い（変換中の文字列は ui が持つ：§4、R-08）。

| メソッド | 前提 | 結果 | Undo |
| -- | -- | -- | -- |
| `copy_text(&self) -> Option<String>` | — | 選択が無ければ None。あればバッファのままの文字列（CRLF は CRLF：R-03） | 変えない |
| `cut_commit(&mut self, now) -> Result<EditOutcome, EditRejected>` | app がクリップボードへの設定に成功した後だけ呼ぶ | read_only → `Err(ReadOnly)`。選択が無ければ変化なし。あれば削除、カーソルは削除位置 | 前後を `seal`、`Other` の 1 Op |
| `paste(&mut self, text: &str, now) -> Result<EditOutcome, EditRejected>` | — | read_only → `Err(ReadOnly)`。`normalize_eol` 後が空なら変化なし。選択を置き換え（無ければカーソル位置に挿入）、カーソルは挿入の終端、選択は解除 | 前後を `seal`、`begin_group`〜`end_group` で削除＋挿入を 1 Op（`Other`） |
| `commit_ime(&mut self, text: &str, now) -> Result<EditOutcome, EditRejected>` | — | read_only → `Err(ReadOnly)`。`sanitize_ime` 後が空なら変化なし。それ以外は文字入力と同じ（選択の置き換え） | `Type`（単位 #2 の決定表のまま。改行を含めば新しい Op） |

純関数：`pub fn normalize_eol(text: &str, eol: Eol) -> Cow<'_, str>`、`pub fn sanitize_ime(text: &str, eol: Eol) -> String`。

## 3. platform の型の追加（`ulide_platform::ui`、M-020 §4.1）

| 型 | 内容 |
| -- | -- |
| `Composition` | `text: String`（UTF-8）、`clauses: Vec<Clause>`、`cursor: usize`（`text` 内のバイト位置、書記素境界に丸めない：IME の示すまま） |
| `Clause` | `range: Range<usize>`（`text` 内のバイト範囲）、`target: bool`（変換対象の文節 → 太線） |
| `ImeEvent` | `Composition(Composition)` ／ `Commit(String)` ／ `End` |
| `trait Clipboard` | `get_text() -> Result<Option<String>, PlatformError>`、`set_text(&str) -> Result<(), PlatformError>` |
| `trait ImeControl` | `set_caret(caret: RectDip, line: RectDip)`、`complete()`（後回し）、`enable(on: bool)` |

不変条件：`clauses` は `text` を隙間なく覆う昇順の範囲（IME が区切りを返さなければ全体で 1 つ）。`cursor ≤ text.len()`。

## 4. ImeView（ulide-ui `editor_view.rs`、R-08・R-09）

`EditorView` に `ime: Option<ImeView>` を足す（単位 #2 data-model §6 への追加）。

| フィールド | 型 | 規則 |
| -- | -- | -- |
| `owner` | `TabId`（単位 #4） | 最初の `Composition` を受けた時点のアクティブなタブ。確定はこのタブに入る |
| `comp` | `Composition` | 最新の変換中の文字列 |
| `anchor` | usize | 変換を始めた時点の `owner` のカーソル（`sel.head`）。表示の差し込み位置 |
| `serial` | u64 | `Composition` を受けるたびに +1（`LayoutKey.revision` に使う） |
| `shaped` | `Option<ShapedLine>` | キャレットの行＋変換中の文字列の整形結果（`LayoutKey.owner = 3`）。`serial` が変わったときだけ作り直す |

### 4.1 状態遷移

| 現在 | 事象 | 次 | 副作用 |
| -- | -- | -- | -- |
| None | `Composition(c)`（`c.text` が空でない） | Some（`owner` = active、`anchor` = cursor、`serial` = 1） | キャレットの行を無効化、`ensure_visible`（A-006） |
| None | `Composition(c)`（空） | None | なし |
| Some | `Composition(c)`（空でない） | Some（`comp` 更新、`serial` + 1、`shaped` = None） | キャレットの行を無効化 |
| Some | `Composition(c)`（空：BackSpace で全部消した） | Some（空のまま。`End` を待つ） | 行を無効化（変換中の文字列なしで描く） |
| 任意 | `Commit(s)` | 表示中の文字列を消す（`owner` は残す。`End` の前に次の `Composition` が来たら、差し込み位置 `anchor` を確定後のカーソルから取り直す：ASSUMPTION A-020） | `owner` のタブに `commit_ime(s)`（閉じていれば捨てる）。`Err(ReadOnly)` なら I-006 |
| Some | `End` | None | 行を無効化 |
| Some | `focus_changed(false)` | None | 行を無効化（確定は platform が先に済ませる：R-07） |
| Some | アクティブなタブが変わる（キー以外の経路） | 変えない | `win.ime().complete()` を依頼（確定は `owner` へ） |
| Some | `owner` のタブが閉じる | None | `complete()` を依頼。届いた `Commit` は捨てられる |

## 5. 右クリックメニューの持ち主（単位 #4 `PopupOwner` への追加）

`PopupOwner::Editor`。項目の id → コマンド：1 → `EditCut`、2 → `EditCopy`、3 → `EditPaste`、4 → `EditSelectAll`。`enabled` は `Command::is_enabled(&CommandContext)`。

## 6. platform-win32 の状態（`Inner` への追加）

| 名前 | 型 | 内容 |
| -- | -- | -- |
| `ime` | `RefCell<ImeState>` | `caret_px: RECT`、`line_px: RECT`（クライアント座標の物理ピクセル）、`composing: bool`、`enabled: bool`（初期 true）、`last_comp: Vec<u16>`（`IMR_QUERYCHARPOSITION` の位置変換用） |
| `ime_complete` | `Cell<bool>` | `ImeControl::complete()` の後回しの印（`run_deferred` で `CPS_COMPLETE`） |

`KeyEvent.composing` は `ImeState.composing` から埋める（単位 #1 は常に false）。

## 7. controller（app）の追加

| 名前 | 内容 |
| -- | -- |
| `last_caret: Option<(RectDip, RectDip)>` | 前回 `set_caret` に渡した値（変わったときだけ呼ぶ：R-10） |
| `ime_enabled: bool` | 前回 `enable` に渡した値（R-11。platform 側でも比べるが、呼び出し自体を減らす） |

コマンドの処理（M-002 への追加）：

| コマンド | 処理 |
| -- | -- |
| `EditCopy` | `active().editor.copy_text()` が Some なら `win.clipboard().set_text`。失敗は無視（FR-008） |
| `EditCut` | read_only → I-006（クリップボードを変えない：A-002）。`copy_text` が Some で `set_text` が Ok のときだけ `cut_commit` → `after_edit` |
| `EditPaste` | read_only → I-006。`get_text()` が `Ok(Some(t))` なら `paste(&t)` → `after_edit`。`Ok(None)`・`Err` は何もしない |
| `TabCopyPath(id)` | そのタブの `path` があれば `set_text(path.to_string_lossy())` |
| `ime(Commit)` | §4.1 |

## 8. 測定用の状態（`ULIDE_PERF_READY` があるときだけ）

| 名前 | 内容 |
| -- | -- |
| EditorProbe の `ime` | `{composing, comp_len, comp_hash, cursor, caret:[x,y,w,h], line:[x,y,w,h], enabled}`（物理ピクセル、クライアント座標） |
| 入力ログ | 単位 #2 の `(recv, done)` に、`WM_IME_COMPOSITION` の受信 → その更新の描画完了の組を `kind = 1` で足す |
| `WM_APP + 0x52` | IME のオン（`wParam` = 1：ひらがな・ローマ字）／元に戻す（0）。戻すための元の状態（オン／オフ・変換モード）を 1 組だけ保持 （ASSUMPTION A-019：0x51 は単位 #2 の DPI の模擬が使用中） |
