# Research: 設定・テーマ・フォント（単位 #13）

各項目は Decision／Rationale／Alternatives considered。数値は 2026-12-03 に基準機（Windows 11 26200、Release、LTO fat）で測ったもの。

## R-01 TOML の読み取り：`toml` crate を使わず、設定に要る範囲の読み取りを `core` に書く

- **Decision**: `ulide-core::settings::toml` に、TOML 1.0 の字句と構文を受け付ける小さな読み取り器（約 500 行）を書く。
  表の見出し（`[a]`・`[a.b]`・`[[a]]`）、ドット付きのキー、裸・引用のキー、値（基本・リテラル・複数行の文字列、整数（10・16・8・2 進、`_`、符号）、浮動小数（`inf`・`nan`・指数）、真偽、日時（字句だけ確かめ「その他」の型として扱う）、配列（入れ子・末尾のカンマ・改行・コメント）、インライン表）、コメント、キーの重複の検出までを行う。
  結果は「ドットで連結したキー → 値（`Str`／`Int`／`Array`／`Other(型名)`）」の平らな列。構文の誤りは行番号つきの `SyntaxError`（C2）。
  書き出しは TBL-001 §2.1 の固定の形を文字列で組み立てる（文字列のエスケープは `\\`・`\"`・制御文字の `\uXXXX`）。
- **Rationale**: 実測で `toml` 0.9（`Table` の取得には `serde` の feature が必須：`toml-0.9.12/src/lib.rs:193`）は空の exe に **+216,064 バイト**（121,856 → 337,920）。単位の上限（SC-009：100 KiB）を 1 つで超え、
  憲章 原則 I（軽さが最優先）・II（依存は最小限）に反する。設定ファイルの値の種類は文字列・整数・文字列の配列だけで、TOML の全機能の値を作る必要は無い。
  ただし「TOML として正しいが設定に無い形」（ドット付きのキー、インライン表、浮動小数など）を C2（壊れている）にすると、利用者が正しく書いた設定を全部捨ててしまう（BRL-016 の C2／C3 の区別が崩れる）。
  そのため字句・構文は TOML 1.0 の全体を受け付け、値は「使う型」と「その他」に分ける。読み取り器は `#![forbid(unsafe_code)]` の core で、表駆動のテスト（TR01〜）で網羅する。
- **Alternatives considered**:
  - `toml` 0.9（`serde`・`parse`）：+216 KB。退けた（上限超過）。
  - `toml` 0.5（`serde` 必須、古い）：同程度＋保守外。退けた。
  - TBL-001 のキーだけを読む最小の行パーサ（`key = value` のみ）：正しい TOML の一部を C2 にしてしまう。退けた。
  - 依存なし・OS の機能：Windows に TOML の解析は無い。
- **設計書との差分**：03 §7 の技術一覧（`toml`）と M-013 §1・§3（`toml` crate を `serde` なしで使う：0.9 では `serde` なしで `Table` が使えない）。設計書に注記する（T 末尾）。ASSUMPTION A-014。

## R-02 フォントの存在の確認：起動前に DirectWrite の共有ファクトリで 1 回

- **Decision**: `platform::ui::Display` に `font_exists(&str) -> bool` と `font_families() -> Vec<FontFamily>` を足す（M-020 §3 の表どおり）。
  `Win32Display::font_exists` は `DWriteCreateFactory(SHARED)` → `GetSystemFontCollection(checkForUpdates=FALSE)` → `FindFamilyName`。
  起動時は、設定のフォント名が**既定値（Cascadia Mono）と違うときだけ**呼ぶ（設定ファイルが無い・既定のままなら DirectWrite を早く呼ばない）。
- **Rationale**: 共有ファクトリとシステムのコレクションはプロセスで 1 つで、`TextEngine::new` が直後に同じものを取る（2 回目はキャッシュ）。早めに呼んでも全体の起動時間は増えない（移るだけ）。
  呼ぶのは既定と違うフォントを設定した利用者だけ。
- **Alternatives considered**: ウィンドウを作った後に `TextEngine` が見つからなかった役割を返し、それを W-002 に足す（起動の流れが 2 段になり、W-002 の組み立てが分かれる）。退けた。

## R-03 フォントの変更：DPI の変更と同じ経路で作り直す

- **Decision**: `FontRole` に `Terminal` を足し（`TextEngine` の枠を 3 つ）、`Window::set_fonts(&FontConfig)` で `TextEngine::set_fonts` を呼ぶ。
  `set_fonts` は変わった役割の `FontSlot` を作り直し（`make_slot`。無ければ Cascadia Mono → Consolas）、その役割の文字列キャッシュと行のキャッシュを捨てる。
  controller は続けて既存の `dpi_changed` と同じ 3 つ（`shell.dpi_changed`・`view.dpi_changed(win)`・`terminal_flow::dpi_changed`）を呼ぶ。
  エディタの測定値・ターミナルのセル・桁数の再計算と resize は単位 #2・#12 の DPI の処理がそのまま行う。
- **Rationale**: 新しい再計算の経路を作らない。DPI の変更は E2E（E238 ほか）で状態を保つことが確かめられている。
- **Alternatives considered**: ウィンドウの作り直し（状態を失う）、`TextEngine` 全体の作り直し（UI のレイアウトのキャッシュまで捨てる）。退けた。
- ターミナルは `FontRole::Terminal` に切り替える（単位 #12 の A-003「エディタと同じ」をこの単位で解く）。

## R-04 設定画面：メモリ上のダイアログテンプレート＋標準コントロール、ハンドラーへの問い合わせはモーダルループの中

- **Decision**: M-025 §4.3 のとおり `DialogBoxIndirectParamW`。`DialogRequest::Settings { init: SettingsInit, tag }` を既存の後回しのダイアログ（`run_deferred`）で実行する。
  ［適用］［OK］［既定に戻す］で、ダイアログのプロシージャが `with_handler` で `WindowHandler::settings_apply(win, SettingsInput) -> SettingsReply`／`settings_reset(win) -> SettingsReply` を呼ぶ
  （後回しのダイアログの間はハンドラーを借用していない：`window.rs` の `run_deferred`）。E-401・E-402 は返された `TaskSpec` を**設定画面を親にして**その場で表示し、E-401 なら該当コントロールへフォーカスして全選択する。
  閉じたら `dialog_done(tag, Button(IDOK|IDCANCEL))`。
- **Rationale**: SCR-004 §4 の順序（E-401 で留まる、E-402 を閉じてからダイアログを閉じる）を守れる。`with_handler` と `dialog_active` の既存の仕組みに乗る（表示中もメインウィンドウの WM_PAINT・WM_APP_NOTIFY は配送され、反映の描き直しが見える）。
- **Alternatives considered**: ダイアログを閉じてから結果を返す（［適用］で開いたまま反映できない）、自前描画の設定画面（ASM-102 に反し、コードが増える）。退けた。
- コントロールは `COMBOBOX`・`EDIT`・`msctls_updown32`（comctl32 v6。既に TaskDialog のためにマニフェストで読み込み済み）・`BUTTON`（グループボックス含む）・`STATIC`。
  テンプレートは約 2 KB をその場で組み立て、閉じたら捨てる（FR-034）。

## R-05 保存：設定画面の［適用］［OK］［既定に戻す］の処理の中で同期に行う

- **Decision**: `settings_apply`／`settings_reset` の中で `FsOps::create_dir`（データ領域が無いとき）→ `write_atomic` を UI スレッドで同期に呼ぶ。失敗は E-402 を返し、`unsaved = true`。
  M-013 §4.3 の「ワーカーで `write_atomic`、結果は `Notify::SettingsSaved`」は採らない（ASSUMPTION A-015）。spec FR-027 をこれに合わせて直した。
- **Rationale**: (1) SCR-004 §4 の「E-402 を閉じた後にダイアログを閉じる」「［適用］の結果をダイアログの中で示す」には保存の結果が同期で要る。
  (2) 書くのは数百バイト（フラッシュ＋置換で 1〜5 ms の見込み）で、利用者がモーダルの設定画面で明示的に押した時だけ。エディタの入力経路（原則 III の対象）ではない。
  (3) ワーカーの `Job`・`Notify`・待ちの状態を足さずに済み、コードが小さい。時間は SC-006（［OK］から描き終わりまで ≤ 100 ms）に含めて測る。
- **Alternatives considered**: ワーカーで保存し結果をダイアログへ戻す（ダイアログの中で待つ仕組みと再入の扱いが要る）、保存の結果を閉じた後に出す（［適用］の失敗が設定画面を閉じるまで分からない）。退けた。

## R-06 フォントの一覧：設定画面を開くときに DirectWrite から作る

- **Decision**: `Win32Display::font_families()`：システムのコレクションのファミリーを列挙し、`GetFamilyNames` から `GetUserDefaultLocaleName` の名前（無ければ `en-us`、それも無ければ最初の名前）、
  `GetFirstMatchingFont(NORMAL)` を `IDWriteFont1` にして `IsMonospacedFont`。等幅 → その他の順、各グループは名前の大文字小文字を区別しない順（S-38）。結果は設定画面の表示の間だけ持つ。
- **Rationale**: SCR-004 §4・IF-008 §3 のとおり。起動時に列挙しない（CON-005）。数百のファミリーで数十 ms の見込み（SC-007 の ≤ 300 ms で確かめる）。
- **Alternatives considered**: GDI の `EnumFontFamiliesExW`（DirectWrite の名前と一致しないことがある）、キャッシュして持ち続ける（メモリが残る）。退けた。

## R-07 テーマの変更

- **Decision**: `Shell::set_theme(&'static Theme)`、`Window::set_dark_titlebar(dark)` の Win32 実装で背景色（`GdiRenderer` の `bg`）も変える、全体を無効化（1 回）。
  「Windows の設定に従う」を反映するときは `Display::apps_use_light_theme()` を 1 回読む（A-002）。`WM_SETTINGCHANGE` は扱わない（S-23）。
  測定用の `ULIDE_PERF_THEME`（`ULIDE_PERF_READY` のときだけ）は起動時のテーマを設定より優先する（既存の E2E の前提を変えない）。
- **Rationale**: 配色は描画のたびに `shell.theme()` から引いており、置き換えれば次の描画から全領域に効く（単位 #1 からの構造）。

## R-08 反映の配り先（M-013 §4.4・M-002 §4.4）

- **Decision**: core の `settings::diff(old, new) -> Changes`（ビットの集合：THEME・EDITOR_FONT・TERMINAL_FONT・EXCLUDE・SHELL・EOL）。app の `settings_flow::apply_changes` が、
  THEME → R-07、EDITOR_FONT／TERMINAL_FONT → R-03（両方変わっても 1 回）、EXCLUDE → ワークスペースの `rules` を置き換え、`discard_index`、読み込み済みのフォルダを `reload_dir`（展開の状態を保つ）、
  SHELL・EOL → `AppState.settings` を置き換えるだけ（次のターミナル・次の新規ファイルから）。描き直しは最後に全体を 1 回無効化（FR-024）。
- **Rationale**: 除外の変更は既存の `reload_dir`（単位 #10 の外部変更の再読み込み）で、展開を保ったまま新しい規則で並べ直せる。消えたフォルダの下の選択は単位 #10 の規則で親へ移る。

## R-09 起動時の読み込みの位置と時間

- **Decision**: `main.rs` で `Win32Paths.data_dir()` → `settings.toml` を `Win32Fs.read_file(limit = 64 KiB)` で読み、`core::settings::load` で検証してから `AppHandler::new(...).with_settings(loaded)`、
  `Win32Window::create(handler, dark, &FontConfig)`。通知（W-001／W-002）とエラーログの WARN は最初の `resized` の後（ステータスバーの準備後）に controller が出す。
- **Rationale**: 03 §6.2 の起動予算「設定の読み込み・検証 3 ms」。ファイルが無ければ `CreateFileW` 1 回の失敗だけ。読み込みは 64 KiB までの 1 回の `ReadFile`。
- エラーログ（単位 #11）は起動の後半で初期化されるので、WARN は controller の初期化の後に `st.log` で書く。

## R-10 E2E と測定

- **Decision**: `ulide-perf e2e --only settings`（**E265〜E284**）。設定ファイルは実際の `%LOCALAPPDATA%\UltraLightIDE\settings.toml` を使い、`ulide-perf` が開始時に退避し、各ステップで置き換え、終了時（失敗・中断を含む）に元へ戻す。
  `ulide-perf e2e`（全群）も開始時に設定ファイルを退避して既定の状態で走らせる（既存の 253 件の前提を守る：利用者の設定で既存の E2E が落ちないように）。
  設定画面の操作は、ダイアログ（クラス `#32770`、所有者が IDE）の子コントロールへ `WM_SETTEXT`・`CB_SELECTSTRING`・`BM_CLICK` を送る（標準コントロールの文字列のメッセージは OS がプロセスの間で受け渡す）。
  測定は `settingsperf`（SP1〜SP6）：読み込みの時間、起動（設定あり・なし、前のビルドと交互）、アイドル、設定画面の開閉 20 回、反映の時間と描き直しの回数、設定画面を開く時間。
- **Rationale**: 設定ファイルの場所を変える入口を製品に作らない（A-007）。

## R-11 番号

- ダイアログの tag：**18**（設定画面）。既存の 8〜17 と衝突しない。E-401・E-402 は設定画面の中で表示し tag を使わない。
- E2E：**E265〜E284**（E264 まで使用中）。タイマー・`WM_APP` の追加なし。
- コントロールの ID：1001〜1020（ダイアログの中だけ）。

## R-12 実行ファイルの大きさの見積もり

- 読み取り器・書き出し・検証（core）≈ 20〜30 KB、設定画面（テンプレート・プロシージャ・フォントの列挙）≈ 15〜25 KB、反映・文言・probe ≈ 10 KB。合計 ≈ 45〜65 KB（SC-009：≤ 100 KiB）。
- **実測（2026-12-03）**：+164,864 B（`.text` +137 KB、`.rdata` +23 KB。リンカーのマップで比べた内訳：TOML の読み取り器 +25 KB、controller の配線（インライン化を含む）+20 KB、フォントの一覧 +13 KB、設定画面 +13 KB、文言 +9 KB、settings_flow +9 KB、その他 std の具体化など）。見積もりは列挙・ソート・インライン化の分を少なく見ていた。SC-009 は利用者の判断で 170 KiB に改定（A-008）。
