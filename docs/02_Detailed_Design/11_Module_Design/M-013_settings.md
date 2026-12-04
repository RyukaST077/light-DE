# M-013 settings

← FNC-001、FNC-033、FNC-035、SCR-001、SCR-004、IF-008、IF-009、TBL-001、FR-061〜067、BRL-016、EX-003、EX-028、ADR-012、ASM-061、ASM-062 ／ → [M-009 fileio](M-009_fileio.md)、[M-035 ui_theme](M-035_ui_theme.md)、[M-011 workspace](M-011_workspace.md)、[M-036 ui_messages](M-036_ui_messages.md)

## 1. 概要
設定ファイル（TBL-001）の読み込み・項目ごとの検証（BRL-016 の決定表）・保存・初期化と、IDE 上での変更（SCR-004）の検証を行う。`toml` crate を `serde` なしで使い、`toml::Table` を手で検証する（仮置き M-02）。
- 単位 #13 の注記（specs/014-settings-theme-font、R-01、A-014）：`toml` crate は使わず、`ulide-core::settings::toml`（`crates/core/src/settings/toml.rs`）の自前の TOML 1.0 読み取り器で構文解析する（`toml` 0.9 は `serde` を要し +216 KB）。

## 2. パッケージ/配置
- **Package**: `ulide-core`
- **File**: `crates/core/src/settings.rs`

## 3. 依存関係
- `toml`：構文解析（`str::parse::<toml::Table>()`）と出力
- 単位 #13 の注記（specs/014-settings-theme-font、R-01、A-014）：`toml` crate には依存しない（上記 §1）。依存は `ulide-core` 内の自前モジュールだけ。
- `fileio`（M-009）：原子的な書き込み（`write_atomic`）
- `platform::FsOps`：読み込み（64 KiB 上限）
- `platform::Display::font_exists`（M-020、実装 M-022）：フォント名の存在確認（IF-008）

## 4. 公開メソッド/関数定義
### 4.1 `load(fs, fonts, path) -> LoadResult`
#### 概要
起動時（FNC-001）に UI スレッドで同期に読む（起動予算 3 ms：03 §6.2。08 共通 §2.2 の例外）。
#### 返り値
| 型 | 説明 |
| -- | -- |
| `LoadResult { settings, notice }` | `notice`：`None`／`W001`／`W002(Vec<String>)` |
#### 処理フロー（BRL-016）
1. 読み込み。NotFound → C1：全項目を既定値、通知なし。
2. 権限・ロック等の読み込み失敗、64 KiB 超、UTF-8 でない（先頭の BOM は除いて判定）、TOML の構文エラー、`schema_version` が 1 以外 → C2：全項目を既定値、`W001`。ファイルは書き換えない。
3. 各キーを TBL-001 §2 の型・範囲で検証する（`validate_key`）。型違い・範囲外・未知のキー（テーブル名とキー名の組で判定）は既定値にし、キー名を集める → C3：`W002`（最大 5 件、超過は件数：M-036）。ファイルは書き換えない。
4. `editor.font_family`／`terminal.font_family` が存在しなければ C3 の不正として既定値。既定値も無ければ `Consolas`（仮置き D-06）。
5. `workspace.exclude` は要素ごとに検証し、不正な要素だけを除く（TBL-001 §5）。要素の不正も C3 としてキー名 `workspace.exclude` を通知する（仮置き M-28: 要素単位で無視するが、利用者に気付かせるため通知は出す）。
6. `appearance.theme` が省略なら `theme = None`（OS のアプリモードを M-035 が IF-008 で読む）。
7. 不正があった場合は WARN `settings_invalid`（`detail="keys=<キー名,…>"`）を M-015 へ。

### 4.2 `validate_change(input) -> Result<Settings, InvalidField>`
#### 概要
SCR-004 の［適用］［OK］（BRL-016 C4）。
#### 処理フロー
1. 画面の入力値（文字列）を項目ごとに検証：文字サイズは整数 6〜72、シェルは前後の空白を除いて 1〜260 文字で制御文字・`"` を含まない、除外対象は空行を除いて 0〜100 行・各行 1〜260 文字・TBL-001 §5 の文法、フォントは一覧にあること。
2. 最初の不正な項目で止め、`InvalidField { field, line }` を返す（E-401。項目名と許容範囲は SCR-004 §4.1）。不正が 1 つでもあれば何も反映しない（仮置き S-20）。

### 4.3 `save(settings, fs, path) -> Job<Result<(), CoreError>>`
1. 全項目を TBL-001 §2.1 の順序で直列化する（先頭コメント 1 行。未知の項目・利用者のコメントは残らない：仮置き D-07）。`theme == None` のときは `appearance.theme` を書かない。
2. ワーカーで `fileio::write_atomic`（データ領域が無ければ作る）。結果は `Notify::SettingsSaved`。
3. 失敗：`CoreError` → E-402。メモリ上の値は反映済みのまま `unsaved = true` とし、次の設定変更時に再度保存する（TBL-001 §4）。
- 単位 #13 の注記（specs/014-settings-theme-font、R-05、A-015）：保存はワーカーに出さず、設定画面の操作（［適用］・［OK］・［既定に戻す］）の中で同期に行い、`Notify::SettingsSaved` は使わない。書くのは数百バイトで、利用者の操作のときだけなので、E-402 をその場で表示できる。

### 4.4 `apply(old, new) -> Changes`
変更された項目の集合を返し、M-002 が影響先へ配る：テーマ → M-035・ウィンドウ全体の再描画（AC-074）、フォント・文字サイズ → M-035（レイアウトの作り直し、ターミナルの桁数変更 → `terminal.resize`）、除外対象 → M-011（ツリーと名前一覧の再計算）、シェル → 次回のターミナル起動から、改行コード → 次の新規ファイルから。
- 単位 #13 の注記（specs/014-settings-theme-font、R-03、R-08、A-012）：フォントは 2 つとも変わっても `Window::set_fonts` を 1 回だけ呼び、エディタの寸法は `dpi_changed` ではなく `view.refresh_metrics` で読み直す（全体の無効化を 1 回に保つため）。テーマ・フォントのどちらかが変わったときだけ全体を 1 回無効化する。除外対象の変更は規則を置き換え、名前の一覧を破棄し、展開済みフォルダを再読み込みする（`workspace_flow::set_excludes`）。シェル・改行は次のターミナル起動・次の新規ファイルから有効。W-002 の WARN には既知の項目名だけを記録し、未知の項目名は `unknown` と記録する。

### 4.5 `reset() -> Settings`
全項目を既定値（`theme = None`）にする。呼び出し元は `apply` → `save`（FNC-035、FR-066。確認なし：仮置き S-39）。

## 5. 内部構造
```rust
pub struct Settings {
    pub theme: Option<Theme>,                 // None = OS のアプリモード
    pub editor_font_family: String,           // 既定 "Cascadia Mono"
    pub editor_font_size: u8,                 // 6..=72、既定 11
    pub new_file_eol: Eol,                    // Lf（既定） / Crlf
    pub terminal_font_family: String,
    pub terminal_font_size: u8,
    pub terminal_shell: String,               // 既定 "cmd.exe"
    pub workspace_exclude: Vec<String>,       // 0..=100
    pub unsaved: bool,                        // 保存失敗後の再試行用
}
pub enum Notice { W001, W002(Vec<String>) }
pub struct InvalidField { pub field: Field, pub line: Option<u32> }
const MAX_FILE: u64 = 64 * 1024;
```

## 6. エラーハンドリング
- 読み込み時はエラーを返さず、BRL-016 C1〜C3 の結果（既定値＋通知）にする。
- IDE 上の変更の不正：`InvalidField` → E-401。
- 保存失敗：`CoreError::Platform` → E-402、ERROR を記録（03 §10.1）。
- 複数ウィンドウ：他のウィンドウの保存を監視しない。最後に保存したウィンドウの内容が残る（仮置き D-04）。
