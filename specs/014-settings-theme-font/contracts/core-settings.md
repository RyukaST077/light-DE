# Contract: core の設定（`ulide_core::settings`）

対象：`crates/core/src/settings.rs`（公開面と検証・書き出し・差分）、`crates/core/src/settings/toml.rs`（TOML の読み取り）、`crates/core/src/settings/tests.rs`。
OS・GUI に依存しない（原則 IV）。型は [data-model.md](../data-model.md) §1。

## 1. 公開面

```rust
pub mod toml;   // parse, Value, SyntaxError, write_str
pub const FILE_NAME: &str = "settings.toml";
pub const MAX_FILE: u64 = 64 * 1024;
pub const DEFAULT_FONT: &str = "Cascadia Mono";
pub const FALLBACK_FONT: &str = "Consolas";
pub enum ThemeChoice { System, Light, Dark }
pub struct FontChoice { pub family: String, pub size_pt: u8 }
pub struct Settings { pub theme, pub editor_font, pub new_file_eol, pub terminal_font, pub shell, pub exclude }
impl Default for Settings
pub enum ReadOutcome { NotFound, Failed, TooLarge, Bytes(Vec<u8>) }
pub enum BrokenKind { Read, TooLarge, NotUtf8, Syntax { line: u32 }, Version }
pub enum Notice { None, W001(BrokenKind), W002(Vec<String>) }
pub struct LoadResult { pub settings: Settings, pub notice: Notice }
pub fn load(read: ReadOutcome, font_exists: &dyn Fn(&str) -> bool) -> LoadResult;
pub struct Form { … }   // data-model §1.4
pub enum Field { EditorFont, EditorSize, TerminalFont, TerminalSize, Shell, ExcludeCount, ExcludeLine(u32) }
pub fn validate(form: &Form) -> Result<Settings, Field>;
pub fn to_form(s: &Settings) -> Form;
pub fn serialize(s: &Settings) -> String;
pub struct Changes(u8);  impl Changes { pub const THEME…; pub fn contains(self, c) -> bool; pub fn is_empty(self) -> bool }
pub fn diff(old: &Settings, new: &Settings) -> Changes;
pub fn valid_exclude_item(s: &str) -> bool;   // workspace::exclude の valid_item と同じ規則（1 か所に置き、workspace から使う）
```

`load` は panic しない（どんな入力でも `LoadResult`）。`font_exists` は既定値と違うフォント名に対してだけ呼ぶ。

## 2. 表駆動テスト

### 2.1 TOML の読み取り（TR01〜TR30）

| ID | 入力 | 期待 |
| -- | -- | -- |
| TR01 | 空・コメントだけ・空行だけ | `Ok([])` |
| TR02 | `a = "x"`、`a = 'x'`、`"a b" = 1`、`'k' = 1` | キー・値 |
| TR03 | `[editor]\nfont_size = 12` | `editor.font_size = Int(12)` |
| TR04 | `editor.font_size = 12`（ドット付きのキー）、`[a.b]\nc = 1` | `editor.font_size`、`a.b.c` |
| TR05 | 基本文字列のエスケープ `\t \n \" \\ \u00e9 \U0001F600` | 展開した文字列 |
| TR06 | 不正なエスケープ `\q`、`\uD800`（サロゲート） | `SyntaxError` |
| TR07 | 複数行の基本文字列（先頭の改行の除去、行末の `\`）、複数行のリテラル文字列 | 展開 |
| TR08 | 閉じない文字列・改行を含む単一行の文字列 | `SyntaxError` |
| TR09 | 整数 `+1`、`-0`、`1_000`、`0xFF`、`0o17`、`0b101` | `Int` |
| TR10 | `01`、`1__0`、`_1`、`1_`、`0x`、`9223372036854775808` | `SyntaxError` |
| TR11 | 浮動小数 `1.0`、`-3e2`、`inf`、`nan`、`+inf` | `Other("float")` |
| TR12 | `1.`、`.5`、`1e` | `SyntaxError` |
| TR13 | `true`／`false` | `Other("boolean")` |
| TR14 | `1979-05-27T07:32:00Z`、`1979-05-27`、`07:32:00` | `Other("datetime")` |
| TR15 | 配列 `["a", "b",]`、改行・コメントを含む配列、入れ子 `[[1],[2]]`、空 `[]` | `Array` |
| TR16 | 閉じない配列、`[,]`、`["a" "b"]` | `SyntaxError` |
| TR17 | インライン表 `x = { a = 1, b = "c" }` | `x = Other("table")` |
| TR18 | `[[t]]\na = 1\n[[t]]\na = 2` | `t = Other("array-table")`（中身を平らにしない） |
| TR19 | 同じキーの 2 回目、同じ見出しの 2 回目、`a = 1` の後に `[a]` | `SyntaxError` |
| TR20 | キーなし `= 1`、値なし `a =`、`a = 1 b = 2`（同じ行に 2 つ） | `SyntaxError` |
| TR21 | 行番号：3 行目の誤り | `line == 3` |
| TR22 | CRLF の改行 | LF と同じ結果 |
| TR23 | 制御文字（タブ以外）を含むコメント | `SyntaxError` |
| TR24 | 64 KiB の配列 1 万要素 | 1 ms 以下（release）で `Ok` |
| TR25 | `write_str` の往復：制御文字・`"`・`\`・日本語 | `parse` で同じ文字列に戻る |
| TR26〜TR30 | 任意のバイト列（決まった乱数の種で 10,000 個） | panic しない |

### 2.2 読み込み（ST01〜ST30：BRL-016 C1〜C3、TBL-001 §2 の境界値）

| ID | 入力 | 期待（settings・notice） |
| -- | -- | -- |
| ST01 | `NotFound` | 既定値、`None`（C1） |
| ST02 | `Failed` | 既定値、`W001(Read)`（C2） |
| ST03 | `TooLarge` | `W001(TooLarge)` |
| ST04 | 不正な UTF-8 | `W001(NotUtf8)` |
| ST05 | BOM ＋正しい内容 | ファイルの値、`None` |
| ST06 | 構文エラー | `W001(Syntax{line})` |
| ST07 | `schema_version = 2`、`schema_version = "1"` | `W001(Version)` |
| ST08 | `schema_version` なし・全項目あり | ファイルの値、`None` |
| ST09 | TBL-001 §2.1 の例（全項目） | その値 |
| ST10 | `editor.font_size = 999`、テーマ dark | size だけ 11、theme Dark、`W002(["editor.font_size"])`（AC-078 (3)） |
| ST11 | font_size 5／6／72／73 | 5・73 は不正、6・72 は採用（editor・terminal とも） |
| ST12 | font_size `11.5`、`"11"` | 型違い → 不正 |
| ST13 | theme `"blue"`、`1` | 不正、`System` |
| ST14 | new_file_eol `"crlf"`、`"CRLF"`、`"cr"` | `"crlf"` だけ採用 |
| ST15 | shell `""`、261 文字、`"a\"b"`（`"` を含む）、制御文字、`"  pwsh.exe  "` | 前 4 つ不正、最後は `pwsh.exe`（trim） |
| ST16 | font_family `""`、65 文字、存在しないフォント（`font_exists` が false） | 不正、既定値 |
| ST17 | font_family `"Cascadia Mono"`（既定） | `font_exists` を呼ばない |
| ST18 | exclude `["target", "/x", "a/../b", "", "c\\d", "ok/*.log"]` | `["target", "ok/*.log"]`、`W002(["workspace.exclude"])` |
| ST19 | exclude 101 要素 | 先頭 100、`W002` |
| ST20 | exclude が文字列（配列でない）、要素に整数 | 型違い／要素だけ除く |
| ST21 | 未知のキー `editor.tab_size`、未知の表 `[foo]\nx = 1`、トップの `x = 1` | 他はファイルの値、`W002` にそのキー名 |
| ST22 | 空の表 `[foo]` だけ | 不正なし |
| ST23 | 不正 7 つ | `W002` に 7 件すべて（表示の 5 件の切り詰めは ui） |
| ST24 | 同じキーがドット付きと表で 2 回 | 構文エラー（C2） |
| ST25 | インライン表 `editor = { font_size = 12 }` | `editor` は未知のキー（型が表）として `W002(["editor"])`、他は既定値 |
| ST26 | 64 KiB ちょうどの正しいファイル（コメントで埋める） | 読める |
| ST27 | `serialize(s)` → `load` の往復（既定値、TBL-001 の例、theme System） | 同じ `Settings`、`None` |
| ST28 | `serialize`（theme System） | `[appearance]` を含まない。LF のみ、BOM なし、先頭行がコメント |
| ST29 | `serialize`（シェルに `\` と `"` を含む値は検証で弾かれるので `C:\\Windows\\…`） | TBL-001 §2.1 の例と同じ文字列 |
| ST30 | 読み込み 64 KiB の全項目ありのファイル × 1,000 回 | 平均 0.3 ms 以下（release。SC-003 の 3 ms に余裕） |

### 2.3 IDE 上の変更（SV01〜SV16：BRL-016 C4、SCR-004 §4.1）

| ID | Form | 期待 |
| -- | -- | -- |
| SV01 | `to_form(default)` | `validate` が既定値を返す |
| SV02 | editor_size `"5"`／`"73"`／`""`／`"abc"`／`"6"`／`"72"`／`" 12 "` | 前 4 つ `EditorSize`、後 3 つ採用 |
| SV03 | terminal_size も同じ | `TerminalSize` |
| SV04 | shell `""`／`"   "`／261 文字／`"a\"b"`／`"a\tb"` | `Shell` |
| SV05 | exclude 空 | `[]` |
| SV06 | exclude `"target\r\n\r\n  *.log  \r\ntarget"` | `["target", "*.log"]`（空行・空白・重複を整理） |
| SV07 | exclude 101 行（空行を除いて） | `ExcludeCount` |
| SV08 | exclude 3 行目が `../x` | `ExcludeLine(3)`（空行も数えた元の行番号） |
| SV09 | exclude の行が 261 文字 | `ExcludeLine(n)` |
| SV10 | 複数の不正（size と shell） | 上の項目（`EditorSize`）だけ |
| SV11 | font `""` | `EditorFont` |
| SV12 | theme・eol の各値 | そのまま |
| SV13 | `diff`：各項目を 1 つずつ変える | 対応するビットだけ |
| SV14 | `diff`：フォントの family だけ・size だけ | `EDITOR_FONT` |
| SV15 | `diff`：同じ | `is_empty` |
| SV16 | `validate(to_form(s)) == s`（TBL-001 の例） | 往復 |
