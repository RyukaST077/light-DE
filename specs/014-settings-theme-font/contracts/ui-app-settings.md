# Contract: ui・app（文言・反映・配線）

## 1. 文言（`ui::messages`。00_Screen_Common §5・SCR-004）

| 定数・関数 | 内容 |
| -- | -- |
| `NOTICE_W001` / `W001_TEXT` | `"W-001"` / `設定ファイルを読み込めないため、既定の設定で起動しました。` |
| `NOTICE_W002` / `w002(keys: &[String]) -> String` | `設定ファイルの次の項目が正しくないため、既定値を使っています：a, b, c, d, e ほか 2 件`（最大 5 件、区切りは `、`。超過分は「ほか {n} 件」） |
| `e401_task(field: Field) -> TaskSpec` | エラー、主文 `「{項目名}」の値が正しくありません。`、補足 `{許容範囲}`、ボタン OK。項目名と許容範囲は SCR-004 §4.1（除外対象の行は `表示・検索の除外対象（{n} 行目）`）。フォントは `「エディタのフォント」`／`「ターミナルのフォント」`・`一覧から選んでください。` |
| `e402_task(kind: ErrorKind, code: u32) -> TaskSpec`（実装：`PlatformError` の kind・code を渡す） | エラー、主文 `設定を保存できませんでした。`、補足 `{cause}／変更は IDE を終了するまで有効です。`（cause は既存の保存の失敗の原因の文言：E-101 と同じ変換） |
| `settings_texts() -> SettingsTexts` | 題名「設定」、グループ「表示」「エディタ」「ターミナル」「ワークスペース」、ラベル `テーマ(&H):` `フォント(&F):` `文字サイズ(&S):` `新規ファイルの改行(&L):` `フォント(&O):` `文字サイズ(&Z):` `シェル(&E):` `表示・検索の除外対象(&X)（1 行に 1 つ。.git は常に除外）:`、単位 `ポイント（6〜72）`、テーマの項目「Windows の設定に従う」「ライト」「ダーク」、改行「LF」「CRLF」、ボタン `参照(&B)…` `既定に戻す(&D)` `OK` `キャンセル` `適用(&A)`、［参照］の題名「シェルを選択」、種類（`実行ファイル (*.exe)`, `*.exe`） |
| `SETTINGS_TAG` | `18` |

## 2. ui の変更

- `command.rs`：`AppSettings` を `is_available` で常に利用可（メニュー［ファイル］→［設定(T)…］、ショートカットなし：A-011）。
- `theme.rs`：変更なし（`ThemeSetting`・`resolve_theme`）。
- `shell.rs`：`set_theme(&'static Theme)`。
- `terminal_view.rs`：描画・測定の `FontRole::Editor` を `FontRole::Terminal` に。
- テスト UI01〜UI06：W-002 の切り詰め（4・5・6・7 件）、E-401 の全項目の文言、E-402、`settings_texts` のアクセスキーが重複しない、`AppSettings` が利用可、`set_theme` の後の描画が新しい配色。

## 3. app：`settings_flow.rs`（新規）

| 関数 | 動作 |
| -- | -- |
| `load_startup(fs, paths, display) -> LoadResult`（main から） | `paths.data_dir()` が無ければ `NotFound` 扱い。`fs.read_file(dir/settings.toml, MAX_FILE)`：`NotFound` → `NotFound`、`TooLarge` → `TooLarge`、その他の失敗 → `Failed`。`settings::load(read, &|n| display.font_exists(n))` |
| `font_config(&Settings) -> FontConfig` | 変換 |
| `theme_setting(ThemeChoice) -> ThemeSetting` | 変換 |
| `show_startup_notice(h, win)` | 最初の `resized` の後に 1 回：`W001` → `shell.show_warning(W-001)`、`W002` → `w002(keys)`。C2・C3 ならエラーログに WARN `settings_invalid`（`detail="keys=<…>"` または `kind=<BrokenKind>`。値は出さない。`keys` は既知の 8 キーの名前だけで、利用者が書いた未知のキー名は `unknown` にまとめる：キー名も利用者の入力のため） |
| `open_dialog(h, win)` | `DialogRequest::Settings { form: to_platform(to_form(&settings)), texts, tag: 18 }`、`dialog_open = true` |
| `apply(h, win, form) -> SettingsReply` | `validate` → `Err(field)` は `Invalid`。`Ok(new)`：`new == current` なら `Applied`（何もしない）。違えば `apply_changes(old, new)` → `save()` → `Applied` か `SaveFailed` |
| `reset(h, win) -> SettingsReply` | `new = Settings::default()` で `apply_changes` → `save()`（同じでも保存する：FR-021「直ちに反映・保存」）→ `Reset { form, save_failed }` |
| `save(h, win) -> Result<(), PlatformError>`（`win` は通知を消したときの部分の無効化に使う） | `data_dir()` が無い → `Err(NotFound)`。`fs.create_dir(dir)`（`AlreadyExists` は成功扱い）→ `fs.write_atomic(path, serialize(..).as_bytes(), None)`。成功：`unsaved = false`、表示中の通知が W-001／W-002 なら消す（A-009）。失敗：`unsaved = true`、エラーログ ERROR `settings_save_failed`（kind・code だけ）、`save_failures += 1` |
| `apply_changes(h, win, old, new)` | data-model §1.6／research R-08 の配り先。フォント → `win.set_fonts(..)`（両方変わっても 1 回）→ エディタのフォントが変わったら `view.refresh_metrics(shaper)`（寸法の取り直しだけ。`view.dpi_changed` は自分で全体を無効化するため使わない。UI のフォントは変わらないので `shell.dpi_changed` も呼ばない）、ターミナルのフォントが変わったら `terminal_flow::dpi_changed`（パネルが隠れている間は resize せず、表示のときに行う：A-012）。テーマ → `resolve_theme`（`System` なら `Display` を 1 回読む）→ `shell.set_theme`・`win.set_dark_titlebar`。除外 → `workspace_flow::set_excludes(h, win, rules)`。最後に、テーマかフォントが変わったときだけ `win.invalidate(None)` を 1 回（除外・シェル・改行だけの変更は描き直さない。ツリーの読み直しはそれぞれの部分の無効化） |
| `dialog_done(h, tag 18)` | `dialog_open = false`、フォーカスを元の領域へ（`sync_ime`） |
| `probe(h) -> SettingsProbe` | platform-settings.md §5 |

- `workspace_flow::set_excludes(h, win, items)`：`ws.workspace` があれば `rules = ExcludeRules::from_list(settings.exclude ＋ perf_excludes)` に置き換え、`discard_index`、読み込み済みのフォルダを親から順に `reload_dir`。無ければ次に開くときに使う（`replace_workspace` が `settings.exclude ＋ perf_excludes` から作る）。
- `terminal_flow`：`SHELL` の定数を `st.settings.shell` に置き換える（起動・E-301・見出し・ログ）。見出しとログはファイル名の部分だけ（パスを出さない：既存の `shell_name` と同じ）。
- `controller.rs`：`AppState.settings` ほか、`with_settings(LoadResult)`（`tabs` の起動時の新規タブの改行も設定の値に）、`Job::Load { new_file_eol }`・`new_untitled` に設定の値、`dispatch(AppSettings)`、`settings_apply`／`settings_reset`／`probe_settings`、`dialog_done` の tag 18、最初の `resized` で `show_startup_notice`。
- `main.rs`：`load_startup` → テーマ（`ULIDE_PERF_THEME` があればそれを優先）→ `AppHandler::new(..).with_settings(loaded).with_display(Arc::new(Win32Display))` → `Win32Window::create(handler, dark, &font_config)`。

## 4. app のテスト（SF01〜SF26。`FakeWindow`・`FakeFs`・`FakeDisplay`）

| ID | 内容 |
| -- | -- |
| SF01 | `load_startup`：ファイル無し → 既定値、通知なし、`create_dir`・書き込み 0 回 |
| SF02 | 壊れたファイル → 最初の `resized` で W-001、WARN 1 件、書き込み 0 回 |
| SF03 | `font_size = 999` → W-002「editor.font_size」、書き込み 0 回 |
| SF04 | `AppSettings` → `DialogRequest::Settings`（tag 18、現在の値） |
| SF05 | `settings_apply`（テーマ Dark）→ `shell.theme().is_dark`、`set_dark_titlebar(true)`、全体の無効化 1 回、`write_atomic` 1 回（内容に `theme = "dark"`）、`Applied` |
| SF06 | テーマ System（OS ライト）→ ライト、ファイルに `[appearance]` なし |
| SF07 | エディタの size 72 → `set_fonts` 1 回、エディタの `line_h` が大きくなる、先頭の表示行が同じ（A-004） |
| SF08 | エディタとターミナルのフォントを同時に → `set_fonts` 1 回、無効化 1 回 |
| SF09 | ターミナル実行中に terminal size を変える → `Pty` の resize に新しい桁数・行数。パネルを隠している間は resize なし、表示で resize（A-012） |
| SF10 | size `"73"` → `Invalid { EditorSize }`、状態・ファイルが変わらない |
| SF11 | 除外 3 行目 `..` → `Invalid { Exclude, line: Some(3) }` |
| SF12 | 変更なし → `Applied`、書き込み 0 回、無効化 0 回 |
| SF13 | 改行 CRLF → 次の新規タブの `new_eol == CrLf`、既存のタブは変わらない、`Job::Load` の `new_file_eol == CrLf` |
| SF14 | シェル `powershell.exe` → 次の `TerminalOpen` の `OpenRequest.shell`。実行中のシェルは変わらない |
| SF15 | 除外 `target` をワークスペースを開いた状態で → `rules` が置き換わり、読み込み済みのフォルダの `ListDir` が積まれ、名前一覧が捨てられる |
| SF16 | 書き込みが失敗する `FakeFs` → `SaveFailed`、反映は済み、`unsaved == true`、ERROR 1 件 |
| SF17 | SF16 の後に書き込みが成功する状態で別の変更 → 書き込み 1 回（全項目）、`unsaved == false` |
| SF18 | `settings_reset` → 既定値、書き込み 1 回（`[appearance]` なし）、`Reset { form == to_form(default) }` |
| SF19 | W-002 の表示中に保存が成功 → 通知が消える。W-002 以外の通知（I-006 など）は消さない |
| SF20 | データ領域のフォルダが無い → `create_dir` の後に書き込み |
| SF21 | `data_dir()` が `None` → `SaveFailed` |
| SF22 | `probe_settings`：値のハッシュ・回数。文字列を含まない |
| SF23 | `dialog_done(18)` → `dialog_open == false` |
| SF24 | 起動時の C3 の後に設定画面を開く → 既定値に置き換えた後の値（A-010） |
| SF25 | エラーログ・probe に設定の値（フォント名・シェル・除外）が出ない（SC-010） |
| SF26 | 起動の `with_settings`：`new_file_eol = CrLf` の設定で起動時の新規タブが CRLF |
