# Contract: core・ui・app の追加（クリップボード・IME）と表駆動テストの正

単位 #2 の `contracts/core-editor.md`、単位 #4 の `contracts/core-tabs.md` に **追加** する。SC-008 と FR-028 の正。
テストは各ファイルの `#[cfg(test)]`（表駆動）。ui・app は `ulide-platform` の `fake` feature（`FakeWindow`・`FakeClipboard`・`FakeIme`・`FakeShaper`）を使う。

## 1. 公開 API（ulide-core `editor.rs`）

```rust
pub fn normalize_eol(text: &str, eol: Eol) -> std::borrow::Cow<'_, str>;   // data-model §1.2
pub fn sanitize_ime(text: &str, eol: Eol) -> String;                          // data-model §1.3
impl EditorState {
    pub fn copy_text(&self) -> Option<String>;
    pub fn cut_commit(&mut self, now: Instant) -> Result<EditOutcome, EditRejected>;
    pub fn paste(&mut self, text: &str, now: Instant) -> Result<EditOutcome, EditRejected>;
    pub fn commit_ime(&mut self, text: &str, now: Instant) -> Result<EditOutcome, EditRejected>;
}
```

## 2. core の決定表（P = paste／cut／copy、I = IME）

表記は単位 #2 と同じ（`|` カーソル、`[ ]` 選択、内容は LF 区切り、`new_eol` は既定 Lf）。

| # | 前の状態 | 操作 | 後の状態 | Undo 1 回の後 | 根拠 |
| -- | -- | -- | -- | -- | -- |
| P01 | `a[bc]d` | copy_text | `Some("bc")`、内容・選択は不変 | — | FR-001 |
| P02 | `ab|c` | copy_text | `None` | — | Edge（選択なし） |
| P03 | `[a\r\nb]`（CRLF の行） | copy_text | `Some("a\r\nb")`（生のまま：R-03） | — | M-44 |
| P04 | `a[bc]d` | cut_commit | `a|d` | `a[bc]d` | FR-003、A-007 |
| P05 | `ab|c` | cut_commit | 変化なし、`text_changed=false` | — | Edge |
| P06 | `ab|c` | paste("XY") | `abXY|c` | `ab|c` | FR-004 |
| P07 | `a[bc]d` | paste("XY") | `aXY|d` | `a[bc]d`（1 回で戻る） | FR-004、US1-4 |
| P08 | `a|`（new_eol=Lf） | paste("1\r\n2\r3\n4") | `a1\n2\n3\n4|`、`lines_delta=3` | `a|` | FR-005、I-11 |
| P09 | `a|`（new_eol=CrLf） | paste("1\n2") | `a1\r\n2|` | — | FR-005 |
| P10 | `ab|`（「ab」を 0.1 秒間隔で入力した直後） | paste("X") →「y」を入力 | `abXy|` | 1 回目：`abX|`、2 回目：`ab|`、3 回目：`|` | A-007（前後とまとめない） |
| P11 | `a|` | paste("") | 変化なし | — | Edge |
| P12 | read_only | cut_commit ／ paste("x") | `Err(ReadOnly)`、内容・履歴・選択は不変 | — | FR-010、A-002 |
| P13 | read_only、`[ab]` | copy_text | `Some("ab")` | — | FR-010 |
| P14 | `|` | paste(1 MB の日本語混じり 2 万行、CRLF) | 内容＝`normalize_eol` の結果、`lines_delta`=20,000 | `|` | SC-004 |
| P15 | `|` | paste("a\u{FFFD}b😀") | そのまま挿入 | — | FR-006、FR-040 |
| I01 | `ab|` | commit_ime("日本語") | `ab日本語|` | `ab|`（直前の入力が 1 秒以上前なら） | FR-017 |
| I02 | `[ab]c` | commit_ime("日本語") | `日本語|c` | `[ab]c` | US2-6、A-005 |
| I03 | `a|` | commit_ime("") ／ commit_ime("\u{0001}") | 変化なし | — | Edge、A-012 |
| I04 | `a|` | commit_ime("x\r\ny") | `ax\ny|`（new_eol=Lf） | — | A-012 |
| I05 | read_only | commit_ime("日本語") | `Err(ReadOnly)`、不変 | — | FR-022、A-002 |
| I06 | 「に」を入力（Type）の 0.1 秒後 | commit_ime("本") | `に本|` | `|`（単位 #2 の C1 でまとまる） | 単位 #2 data-model §4.1 |

`normalize_eol`・`sanitize_ime` は data-model §1.2・§1.3 の表の各行を 1 ケースとする（N01〜N07、S01〜S05）。

## 3. platform-win32 の純関数のテスト（`#[cfg(test)]`、Windows 上の `cargo test`）

| # | 関数 | ケース |
| -- | -- | -- |
| W01 | `to_crlf_utf16` | data-model §1.1 の 6 行 |
| W02 | `utf16_until_nul(&[u16]) -> &[u16]` | 0 なし（全体）、途中の 0、先頭の 0、空 |
| W03 | `String::from_utf16_lossy` の確認 | `[0x61, 0xD800, 0x62]` → `a\u{FFFD}b`、`[0xDC00]` → `\u{FFFD}` |
| W04 | `utf16_to_utf8_offsets(&[u16]) -> Vec<usize>`（UTF-16 の位置 i → UTF-8 のバイト位置） | ASCII、かな（3 バイト）、サロゲートペア（位置 1 は下位サロゲートの中 → 次の文字の先頭へ丸める）、末尾（len） |
| W05 | `clauses_from(attr: &[u8], clause: &[u32], text16: &[u16]) -> Vec<Clause>` | 区切りなし（全体 1 つ）、2 文節で 2 つ目が `ATTR_TARGET_CONVERTED`、`ATTR_TARGET_NOTCONVERTED`、区切りの値が範囲外（丸める） |
| W06 | `set_caret` の DIP → 物理ピクセル | 96／144／192 DPI で、キャレットの左上・行の矩形が `round(x × dpi / 96)` |

## 4. ui の表駆動テスト（`editor_view.rs`・`shell.rs`）

| # | 前の状態 | 事象 | 期待 | 根拠 |
| -- | -- | -- | -- | -- |
| U01 | `ab|c`、ime なし | `Composition{"にほんご", [0..12 untarget], cursor 12}` | `ime.owner`=active、キャレットの行だけ無効化。描画：行のテキストが「abにほんごc」で `draw_shaped` 1 回、`fill_rect`（下線）が「にほんご」の左右の x、高さ 1 | FR-014、A-010 |
| U02 | U01 の後 | `Composition{"日本語", [0..9 target], cursor 9}` | `serial`=2、下線の高さ 2、キャレットの x＝「ab日本語」の右端 | FR-014、FR-015 |
| U03 | U02 の後 | 同じ `serial` のまま `ime_char_rect(0)` を 10 回 | `shape_line` の呼び出しが増えない（キャッシュを引くだけ）、x＝「ab」の右端 | FR-027 |
| U04 | U02 の後 | `Commit("日本語")` → `End` | `owner` に `commit_ime`、内容「ab日本語c」、`ime` None | FR-017、FR-018 |
| U05 | U02 の後 | `End`（Commit なし：Esc） | 内容不変、`ime` None | US2-5 |
| U06 | U02 の後 | `focus_changed(false)` | `ime` None、行を無効化 | FR-018 |
| U07 | 行の右端近くにカーソル | 長い `Composition` | `x_offset` が `comp.cursor` の x が見える最小量だけ増える | A-006 |
| U08 | `[ab]c` | `Composition{"に"}` | 選択の描画は残り、「に」は `sel.head` の位置に差し込まれる | A-005 |
| U09 | エディタ、右ボタンの Down | — | `popup_menu` 1 回（4 項目＋区切り、anchor＝マウスの位置）、`popup_owner`=Editor、カーソル・選択は不変 | FR-012、A-003 |
| U10 | フォーカスがエディタ | Shift+F10 ／ `VK_APPS` | 同じメニュー、anchor＝キャレットの左下 | FR-012 |
| U11 | フォーカスがツリー | Shift+F10 | エディタのメニューは開かない | FR-012 |
| U12 | read_only のタブ | エディタのメニューを開く | 切り取り・貼り付けの `enabled=false`、コピー・すべて選択は true | FR-011 |
| U13 | タブ（パスあり）／新規タブ | タブを右クリック | 「パスのコピー」の `enabled` が true ／ false | FR-013 |
| U14 | 変換中（`composing=true` の KeyEvent） | Shift+F10 | メニューは開かない（IME に任せる） | FR-021 |
| K01 | `Command::is_available` | EditCut・EditCopy・EditPaste・TabCopyPath | true | M-034 §4.5 |

## 5. app（controller）の表駆動テスト（`FakeWindow` ＋ `FakeClipboard` ＋ `FakeIme`）

| # | 前の状態 | コマンド・事象 | 期待 | 根拠 |
| -- | -- | -- | -- | -- |
| G01 | `a[bc]d` | EditCopy | `FakeClipboard.text`=「bc」、内容不変 | FR-001 |
| G02 | 選択なし | EditCopy ／ EditCut | `set_text` の呼び出し 0 回 | Edge |
| G03 | `a[bc]d` | EditCut | クリップボード「bc」、内容「ad」 | FR-003 |
| G04 | `a[bc]d`、`set_text` が `Err(Locked)` | EditCut | 内容不変、通知なし | FR-003、FR-008 |
| G05 | `ab|`、クリップボード「X\r\nY」 | EditPaste | 内容「abX\nY」 | FR-004、FR-005 |
| G06 | `get_text` が `Ok(None)` ／ `Err(Locked)` | EditPaste | 内容不変、通知なし | FR-008 |
| G07 | read_only | EditCut ／ EditPaste | 内容不変、`set_text` 0 回、通知 I-006 | FR-010、A-002 |
| G08 | read_only、選択あり | EditCopy | クリップボードに設定 | FR-010 |
| G09 | タブ 0 個 | EditCopy ／ EditCut ／ EditPaste | 何もしない（クリップボードにも触れない） | FR-011 |
| G10 | パスのあるタブ | TabCopyPath(id) | クリップボード＝フルパス | FR-013 |
| G11 | 新規タブ | TabCopyPath(id) | 何もしない | FR-013 |
| G12 | タブ A で変換中 | ワーカーの読み込み完了でタブ B が開く | `FakeIme.complete` が 1 回、続く `Commit("x")` はタブ A に入り、B は空 | FR-020、R-08 |
| G13 | タブ A で変換中（`owner`=A） | A を閉じた後に `Commit("x")` | 捨てられる（パニックしない） | R-08 |
| G14 | read_only のタブで変換中 | `Commit("日本語")` | 内容不変、通知 I-006 | FR-022 |
| G15 | フォーカスがエディタ | F6 でツリーへ ／ F6 でエディタへ | `FakeIme.enable(false)` ／ `enable(true)`（それぞれ 1 回） | FR-023 |
| G16 | タブ 1 個 | Ctrl+W で閉じて 0 個 ／ Ctrl+N | `enable(false)` ／ `enable(true)` | A-009 |
| G17 | エディタにフォーカス | カーソル移動・スクロール・リサイズ | キャレットの矩形が変わったときだけ `set_caret`、同じ値なら呼ばない | FR-019、R-10 |
| G18 | 変換中 | `Composition` → `Commit` → `End` の後、10 秒何もしない | `set_timer` の呼び出し 0 | FR-026 |
