# Data Model: 設定・テーマ・フォント（単位 #13）

元：TBL-001（キー・型・範囲・既定値）、M-013 §5、M-025 §5、M-035 §5。型名は実装の目安（contracts が正）。

## 1. core（`crates/core/src/settings.rs`・`settings/toml.rs`。OS・GUI に依存しない）

### 1.1 Settings（検証済みの設定。TBL-001 §2）

| フィールド | 型 | 既定値 | 範囲・規則 | TBL-001 のキー |
| -- | -- | -- | -- | -- |
| `theme` | `ThemeChoice { System, Light, Dark }` | `System` | `System` はファイルに書かない | `appearance.theme`（`"light"`／`"dark"`／省略） |
| `editor_font` | `FontChoice { family: String, size_pt: u8 }` | `"Cascadia Mono"`, 11 | family 1〜64 文字（`char` の数）・システムにある、size 6〜72 の整数 | `editor.font_family`、`editor.font_size` |
| `new_file_eol` | `Eol`（`ulide_core::Eol`） | `Lf` | `"lf"`／`"crlf"` | `editor.new_file_eol` |
| `terminal_font` | `FontChoice` | `"Cascadia Mono"`, 11 | editor と同じ | `terminal.font_family`、`terminal.font_size` |
| `shell` | `String` | `"cmd.exe"` | 前後の空白を除いて 1〜260 文字、制御文字・`"` なし。存在は確かめない | `terminal.shell` |
| `exclude` | `Vec<String>` | `[]` | 0〜100 要素、各 1〜260 文字、TBL-001 §5 の文法（`workspace::exclude::valid_item` と同じ規則）。重複なし | `workspace.exclude` |

`#[derive(Clone, Debug, PartialEq, Eq)]`。`Settings::default()` が既定値。`schema_version` は保持しない（読み込みで 1 を確かめ、書き出しで常に 1）。

### 1.2 読み込み（BRL-016 C1〜C3）

```text
pub enum ReadOutcome { NotFound, Failed, TooLarge, Bytes(Vec<u8>) }   // app が FsOps の結果から作る
pub enum Notice { None, W001(BrokenKind), W002(Vec<String>) }         // Vec はキー名（重複なし、出現順、全件）
pub enum BrokenKind { Read, TooLarge, NotUtf8, Syntax { line: u32 }, Version }
pub struct LoadResult { pub settings: Settings, pub notice: Notice }
pub fn load(read: ReadOutcome, font_exists: &dyn Fn(&str) -> bool) -> LoadResult
```

- `NotFound` → C1（`Notice::None`）。`Failed`／`TooLarge`／UTF-8 でない（BOM を除いた後）／`toml::parse` の `SyntaxError`／`schema_version` が 1 以外（型違いも） → C2（`W001`）。
- それ以外は各キーを検証（§1.4）。不正なキーは既定値、キー名を `W002` に集める（C3）。
- 未知のキー：上の 9 キーと `schema_version` 以外。表だけ（例 `[editor]` に何も無い）は不正ではない。`[[a]]`（表の配列）・インライン表の値は、そのキーの型違い（既知のキー）または未知のキー。
- フォント：`family` が既定値（Cascadia Mono）と違うときだけ `font_exists` を呼ぶ。無ければ C3（キー名 `editor.font_family` など）で既定値。
- `workspace.exclude`：配列でなければ型違い（既定値 `[]`）。要素ごとに検証し、不正な要素（文字列でない・空・261 文字以上・文法違反）を除く。1 つでもあればキー名 `workspace.exclude` を W002 に。101 要素以上は先頭 100 要素を使い W002。

### 1.3 TOML の読み取り（`settings/toml.rs`、R-01）

```text
pub enum Value { Str(String), Int(i64), Array(Vec<Value>), Other(&'static str) }   // Other：float／bool／datetime／inline-table
pub struct SyntaxError { pub line: u32 }
pub fn parse(src: &str) -> Result<Vec<(String, Value)>, SyntaxError>             // キーはドットで連結（`editor.font_size`）
pub fn write_str(out: &mut String, s: &str)                                     // 基本文字列のエスケープ
```

- 受け付ける：コメント、空行、`[a.b]`・`[[a]]`、裸・`"…"`・`'…'` のキー、ドット付きのキー、基本・リテラル・複数行の文字列（エスケープ `\b\t\n\f\r\"\\\uXXXX\UXXXXXXXX`、行末の `\`）、
  整数（`+-`、`_`、`0x`・`0o`・`0b`、先頭の 0 は不可）、浮動小数（`.`・指数・`inf`・`nan`）、真偽、日時（RFC 3339 の形の字句）、配列（入れ子・改行・コメント・末尾のカンマ）、インライン表。
- 構文の誤り（C2）：上の形に合わない、キーの再定義（同じキー・同じ表の見出しの 2 回目）、整数の範囲外（i64）、不正なエスケープ、閉じない文字列・配列。
- インライン表と表の配列の中身は `Other` として 1 つにまとめる（中のキーを平らに出さない）。

### 1.4 IDE 上の変更（BRL-016 C4、SCR-004 §4.1）

```text
pub struct Form { pub theme: ThemeChoice, pub editor_font: String, pub editor_size: String, pub new_file_eol: Eol,
                  pub terminal_font: String, pub terminal_size: String, pub shell: String, pub exclude: String }
pub enum Field { EditorSize, TerminalSize, Shell, ExcludeCount, ExcludeLine(u32), EditorFont, TerminalFont }
pub fn validate(form: &Form) -> Result<Settings, Field>     // 上から順に最初の不正で止める
pub fn to_form(s: &Settings) -> Form                         // 除外対象は "\r\n" で連結
```

- 文字サイズ：前後の空白を除いて `^[0-9]{1,2}$` で 6〜72（`ES_NUMBER` でも貼り付けは入るので検証する）。
- シェル：`trim()` 後 1〜260 文字、`char::is_control`・`"` なし。保存する値は `trim()` 後。
- 除外対象：`\r\n`／`\n` で分割 → 各行 `trim()` → 空行を除く → 101 行以上は `ExcludeCount` → 各行 1〜260 文字と文法（不正は `ExcludeLine(元の行番号 1 始まり)`）→ 重複を除く（A-005）。
- フォント：1〜64 文字（一覧から選ぶので通常は通る）。順序は画面の上から：EditorFont → EditorSize → TerminalFont → TerminalSize → Shell → Exclude。

### 1.5 書き出し（TBL-001 §2.1）

```text
pub fn serialize(s: &Settings) -> String
```

```toml
# Ultra Lightweight IDE settings (UTF-8)
schema_version = 1

[appearance]          # theme が System のときは [appearance] ごと書かない
theme = "dark"

[editor]
font_family = "Cascadia Mono"
font_size = 11
new_file_eol = "lf"

[terminal]
font_family = "Cascadia Mono"
font_size = 11
shell = "cmd.exe"

[workspace]
exclude = ["target", "*.log"]
```

改行は LF、BOM なし。`serialize` → `load` で同じ `Settings` に戻る（往復のテスト）。

### 1.6 変更の集合（M-013 §4.4）

```text
pub struct Changes(u8);  // THEME=1, EDITOR_FONT=2, TERMINAL_FONT=4, EXCLUDE=8, SHELL=16, EOL=32
pub fn diff(old: &Settings, new: &Settings) -> Changes
```

## 2. platform（`crates/platform/src/ui.rs`）

```text
pub enum FontRole { Ui, Editor, Terminal }                       // Terminal を追加
pub struct FontSpec { pub family: String, pub size_pt: u8 }
pub struct FontConfig { pub editor: FontSpec, pub terminal: FontSpec }   // Default：Cascadia Mono 11 ×2
pub struct FontFamily { pub name: String, pub mono: bool }
trait Display { fn font_exists(&self, _: &str) -> bool { true }  fn font_families(&self) -> Vec<FontFamily> { vec![] } }
trait Window  { fn set_fonts(&self, _: &FontConfig) {} }
pub struct SettingsForm { theme: u8 /*0 System 1 Light 2 Dark*/, editor_font, editor_size, eol: u8 /*0 LF 1 CRLF*/, terminal_font, terminal_size, shell, exclude: String }
pub enum SettingsControl { Theme, EditorFont, EditorSize, Eol, TerminalFont, TerminalSize, Shell, Exclude }
pub enum SettingsReply {
    Applied,
    Invalid { control: SettingsControl, line: Option<u32>, msg: TaskSpec },   // E-401
    SaveFailed { msg: TaskSpec },                                           // E-402（反映は済み）
    Reset { form: SettingsForm, save_failed: Option<TaskSpec> },            // ［既定に戻す］
}
pub struct SettingsTexts { title, group/label の文言（アクセスキー付き）, theme_items[3], eol_items[2], buttons, browse_title, exe_filter: (String, String), units: String }
DialogRequest::Settings { form: SettingsForm, texts: SettingsTexts, tag: u32 }
trait WindowHandler { fn settings_apply(&mut self, _: &dyn Window, _: SettingsForm) -> SettingsReply { Applied }
                      fn settings_reset(&mut self, _: &dyn Window) -> SettingsReply { Applied }
                      fn probe_settings(&self) -> Option<SettingsProbe> { None } }
pub struct SettingsProbe { … contracts/platform-settings.md §5 }
```

`platform` は `core` に依存しないので、画面の値は文字列と番号（`u8`）で受け渡し、`core::settings::Form` との変換は app が行う。

## 3. ui

- `theme.rs`：`ThemeSetting` はそのまま（`core::settings::ThemeChoice` から app が変換）。`resolve_theme` を反映時にも使う。
- `Shell::set_theme(&'static Theme)`：置き換えて全体の無効化は呼び出し側。
- `messages.rs`：`NOTICE_W001`・`W001_TEXT`・`w002(keys)`（最大 5 件＋「ほか {n} 件」）、`e401_task(field)`、`e402_task(kind, code)`、`settings_texts()`、`SETTINGS_TAG = 18`。
- `terminal_view.rs`：`FontRole::Editor` → `FontRole::Terminal`。
- `command.rs`：`AppSettings` を利用可にする。

## 4. app

```text
AppState { …, settings: Settings, settings_unsaved: bool, settings_notice: Notice（起動時の。最初の resized で表示）,
           settings_stats: { applies: u32, saves: u32, save_failures: u32, dialog_open: bool } }
```

- `settings_flow.rs`（新規）：`open_dialog`・`apply(form)`・`reset()`・`save(win)`・`apply_changes(old, new)`・`show_startup_notice`・`probe`。
- 状態の遷移：`unsaved`：保存の失敗で `true`、保存の成功で `false`。設定画面の `dialog_open`：`DialogRequest::Settings` を出してから `dialog_done(18)` まで。
- 起動時の通知：`W001`／`W002` を `shell.show_warning`。保存の成功（［既定に戻す］を含む）で、表示中の通知が W-001／W-002 なら消す（A-009）。

## 5. 状態遷移（設定画面）

```text
閉 ──AppSettings──▶ 表示（［適用］無効）
表示 ──値の変更──▶ 表示（［適用］有効）
表示 ──［適用］──▶ settings_apply ─┬─ Applied／SaveFailed（E-402 表示）──▶ 表示（［適用］無効）
                                  └─ Invalid（E-401 表示・フォーカス）──▶ 表示（［適用］はそのまま）
表示 ──［OK］──▶ （変更なし → 閉）／settings_apply ─┬─ Applied ──▶ 閉
                                                  ├─ SaveFailed（E-402 を閉じてから）──▶ 閉
                                                  └─ Invalid ──▶ 表示
表示 ──［既定に戻す］──▶ settings_reset（全コントロールに既定値。E-402 なら表示）──▶ 表示（［適用］無効）
表示 ──［キャンセル］／Esc／×──▶ 閉（未適用の変更を捨てる）
```

「変更なし」：画面の値が最後に適用（または表示）した時の値と同じ。`settings_apply` は検証の後 `new == current` なら反映も保存もせず `Applied`（A-003）。
