# Contract: platform／platform-win32 の追加（フォント・設定画面・probe）

既存の実装・テスト用の実装を壊さないよう、トレイトへの追加はすべて既定の実装つき。

## 1. `ulide_platform::ui`

```rust
pub enum FontRole { Ui, Editor, Terminal }
pub struct FontSpec { pub family: String, pub size_pt: u8 }
pub struct FontConfig { pub editor: FontSpec, pub terminal: FontSpec }   // Default = Cascadia Mono 11 × 2
pub struct FontFamily { pub name: String, pub mono: bool }

pub trait Display {
    fn apps_use_light_theme(&self) -> Option<bool>;
    fn font_exists(&self, _name: &str) -> bool { true }
    fn font_families(&self) -> Vec<FontFamily> { Vec::new() }
}
pub trait Window { /* 既存 */ fn set_fonts(&self, _f: &FontConfig) {} }
pub enum DialogRequest { Task{..}, Pick{..}, Settings { form: SettingsForm, texts: SettingsTexts, tag: u32 } }
pub trait WindowHandler {
    /* 既存 */
    fn settings_apply(&mut self, _win: &dyn Window, _form: SettingsForm) -> SettingsReply { SettingsReply::Applied }
    fn settings_reset(&mut self, _win: &dyn Window) -> SettingsReply { SettingsReply::Applied }
    fn probe_settings(&self) -> Option<SettingsProbe> { None }
}
```

`SettingsForm`・`SettingsControl`・`SettingsReply`・`SettingsTexts` は [data-model.md](../data-model.md) §2。`SettingsTexts` は画面のすべての文言（ラベル・アクセスキー・項目・ボタン・単位・［参照］のダイアログの題名と種類）。
platform-win32 は ui の文言に依存しない（既存の `TaskSpec.title` と同じ方針）。

### 1.1 fake（`--features fake`）

- `FakeDisplay { light: Option<bool>, fonts: Vec<FontFamily> }`：`font_exists` は `fonts` に名前があるか。
- `FakeWindow.set_fonts` は呼ばれた `FontConfig` を記録（`fonts_set: RefCell<Vec<FontConfig>>`）。`FakeShaper` は `FontRole::Terminal` も Editor と同じ等幅（`size_pt` に比例した `digit_w`・`line_h` を返す：テストで寸法の変化を確かめるため）。
- `request_dialog` の `Settings` は既存と同じく `dialogs` に積む。

## 2. Win32：フォント（`text.rs`）

- `TextEngine::new(dpi, &FontConfig)`：Ui・Editor・Terminal の 3 つの枠。Editor・Terminal は `family` が無ければ Cascadia Mono、それも無ければ Consolas（`find_family`）。`size_dip = size_pt × 96 / 72`。
- `TextEngine::set_fonts(&FontConfig)`：前と違う役割だけ `make_slot` で作り直し、その役割の文字列のキャッシュ（`strs`）と、その役割の行のキャッシュ（`keyed` の `font` が一致するもの）を捨てる。作れなければ前の枠のまま（`debug_out`）。
- 文字列のキャッシュの内訳：Ui 1 MB・Editor 384 KB・Terminal 128 KB（合計は従来の 4 MB の中：M-11）。
- `Win32Window::create(handler, dark, &FontConfig)`。`Window::set_fonts` は `TextEngine::set_fonts` を呼ぶだけ（無効化は呼び出し側）。
- `Window::set_dark_titlebar(dark)`：既存のタイトルバーに加えて、`GdiRenderer` の背景色（`BG_LIGHT`／`BG_DARK`）を替える。

## 3. Win32：`Win32Display`（`theme.rs`）

- `font_exists(name)`：`DWriteCreateFactory(SHARED)` → `GetSystemFontCollection(false)` → `FindFamilyName`。失敗は `true`（確かめられないときは設定を捨てない）。
- `font_families()`：全ファミリー（R-06）。名前は `GetUserDefaultLocaleName` → `en-us` → 0 番目。`mono` は `IDWriteFont1::IsMonospacedFont`（取れなければ false）。
  名前が空・`@` で始まる（縦書き用）ものは除く。等幅 → その他、各グループの中は大文字小文字を区別しない名前順（実装：ASCII の大文字小文字だけを同一視するバイトの比較。比較のたびに小文字の文字列を作らない）。同じ名前は 1 つ。

## 4. Win32：設定画面（`settings_dialog.rs`、新規）

- `DialogRequest::Settings` を `dialogs::run` から `settings_dialog::run(owner, inner, &form, &texts)` へ。`DLGTEMPLATEEX` をメモリ上に組み立て（M-025 §5 の配置。幅 360 × 高さ 300 DLU 前後で表示確認して決める）、`DialogBoxIndirectParamW`。
- コントロール ID：1001 テーマ（COMBOBOX `CBS_DROPDOWNLIST`）、1002 エディタのフォント（同、`WS_VSCROLL`）、1003 エディタの文字サイズ（EDIT `ES_NUMBER`）＋ 1004（UPDOWN `UDS_SETBUDDYINT|UDS_ALIGNRIGHT|UDS_ARROWKEYS`、`UDM_SETRANGE32(6,72)`）、
  1005 改行（COMBOBOX）、1006 ターミナルのフォント、1007／1008 ターミナルの文字サイズ、1009 シェル（EDIT `ES_AUTOHSCROLL`）、1010［参照(B)…］、1011 除外対象（EDIT `ES_MULTILINE|ES_WANTRETURN|ES_AUTOVSCROLL|WS_VSCROLL`）、
  1012［既定に戻す(D)］、`IDOK`（既定ボタン）、`IDCANCEL`、1013［適用(A)］。ラベル（STATIC）とグループボックスは ID なし（`-1`）。タブ順は上から下。入力欄の長さで切らない（`EM_LIMITTEXT` を大きく：A-006）。
- `WM_INITDIALOG`：`Win32Display.font_families()` で 2 つのフォントの一覧を作る（等幅のグループの後に区切りは入れない。現在の値が一覧に無ければ先頭に足して選ぶ）。各値を入れ、［適用］を無効。ダイアログを IDE のウィンドウの中央に置く。
- `EN_CHANGE`・`CBN_SELCHANGE`（初期化の後）：［適用］を有効。
- ［参照］：`dialogs::pick(dlg, OpenFile, 種類 = texts.exe_filter)`。選ばれたら 1009 に入れる（［適用］が有効になる）。
- ［適用］・［OK］：全コントロールから `SettingsForm` を作り `with_handler(inner, |h, w| h.settings_apply(w, form))`：
  - `Applied`：［OK］なら `EndDialog(IDOK)`、［適用］なら［適用］を無効。
  - `Invalid { control, line, msg }`：`dialogs::task(dlg, &msg)`、該当コントロールへ `SetFocus`・全選択（除外対象で `line` があればその行を選ぶ）。閉じない。
  - `SaveFailed { msg }`：`dialogs::task(dlg, &msg)`。その後［OK］なら閉じる、［適用］なら［適用］を無効。
  - ハンドラーを借用できない（ありえないが再入）：何もしない。
- ［既定に戻す］：`settings_reset` → `Reset { form, save_failed }` の値を全コントロールに入れ（`EN_CHANGE` で［適用］が有効にならないよう、入れる間は通知を無視）、E-402 があれば表示、［適用］を無効。
- Enter：既定ボタン［OK］。除外対象の中では改行（`ES_WANTRETURN`）。Esc・×：`IDCANCEL`。
- 閉じたら `dialog_done(tag, DialogResult::Button(IDOK | IDCANCEL))`。作れない（`DialogBoxIndirectParamW` が -1）：`DialogResult::Failed(Internal)`。
- テーマは適用しない（ASM-102）。DPI は OS のダイアログの自動スケーリング（Per-Monitor v2）。

## 5. probe（`perf.rs`）

`WindowHandler::probe_settings` を probe の JSON の `"settings"` に出す（測定モードだけ）。値の文字列（フォント名・シェル・除外対象）は出さずハッシュだけ（原則 V、SC-010）。

```json
"settings": { "theme": 0|1|2, "dark": bool, "editor_font_hash": u64, "editor_size": u8, "terminal_font_hash": u64, "terminal_size": u8,
              "eol": 0|1, "shell_hash": u64, "exclude_len": u32, "unsaved": bool, "applies": u32, "saves": u32, "save_failures": u32,
              "dialog_open": bool, "notice": "W-001"|"W-002"|"", "editor_line_h": f32, "editor_digit_w": f32, "terminal_cell_w": f32, "terminal_cell_h": f32,
              "font_sets": u32, "full_invalidations": u32 }
```

ハッシュは FNV-1a 64（既存の probe と同じ関数）。`font_sets`・`full_invalidations` は反映の回数の確認（SC-006：反映 1 回で全体の無効化 1 回）。

## 6. テスト

| ID | 内容 |
| -- | -- |
| PF01 | `FakeDisplay::font_exists`・`font_families` |
| PF02 | `FakeWindow::set_fonts` の記録、`FakeShaper` の Terminal の寸法が size_pt に比例 |
| PF03 | `DialogRequest::Settings` の `tag()` |
| PW01 | `TextEngine::new` の 3 枠：存在しないフォント名 → Cascadia Mono／Consolas の寸法と同じ |
| PW02 | `set_fonts`：Editor の size 6 と 72 で `line_h`・`digit_w` が比例（±1 px）、Ui・Terminal は変わらない |
| PW03 | `set_fonts`：Terminal だけ変えると Editor の行のキャッシュは残り、Terminal の行のキャッシュは捨てられる |
| PW04 | `Win32Display::font_exists("Segoe UI") == true`、`font_exists("NoSuchFont_ulide") == false` |
| PW05 | `font_families()`：`Consolas`・`Cascadia Mono` が `mono == true` で含まれ、等幅が先、名前順、重複・`@` なし。時間 ≤ 300 ms |
| PW06 | 設定画面のテンプレートの組み立て：コントロールの数・ID・タブ順（`DLGITEMTEMPLATEEX` の列を読み直して確かめる。表示はしない） |
