---
description: "Task list for 014-settings-theme-font（設定・テーマ・フォント、backlog 単位 #13）"
---

# Tasks: 設定・テーマ・フォント

**Input**: Design documents from `specs/014-settings-theme-font/`

**Prerequisites**: [plan.md](plan.md)、[spec.md](spec.md)、[research.md](research.md)、[data-model.md](data-model.md)、
[contracts/core-settings.md](contracts/core-settings.md)、[contracts/platform-settings.md](contracts/platform-settings.md)、[contracts/ui-app-settings.md](contracts/ui-app-settings.md)、
[contracts/perf-cli.md](contracts/perf-cli.md)、[quickstart.md](quickstart.md)、[assumptions.md](assumptions.md)。
単位 #1〜#12・#16 の全タスクが完了していること（`ulide-perf e2e` の既存の 253 件が合格）。

**Tests**: 含める（憲章 原則 IV・NFR-019：BRL-016 の決定表を表駆動で網羅）。表駆動テストの正は contracts の **TR01〜30・ST01〜30・SV01〜16**（core-settings.md）、
**PF01〜03・PW01〜06**（platform-settings.md）、**UI01〜06・SF01〜26**（ui-app-settings.md）。
画面の動作は最終フェーズの E2E（Release ＋ SendInput ＋ 画面の取り込み ＋ probe、**E265〜E284**、`--only settings`）と測定（`settingsperf` SP1〜SP6、`startup`・`idle`・`latency`）で確かめる。
Win32 ネイティブのデスクトップアプリでブラウザを使わないため、Playwright の代わりに既存の E2E の仕組み（`ulide-perf e2e`）を使う（単位 #1〜#16 と同じ）。

**Organization**: US1〜US7 は spec.md の User Story の番号。土台（core の設定・TOML の読み取り、platform の型、フォントの 3 枠、設定画面の骨組み、起動時の読み込み）は全ストーリーが使うので Phase 2 に置いた。

**共通の注意（全タスク）**:
- Git Bash では `export PATH="$HOME/.cargo/bin:$PATH"`。ビルド・テストは workspace のルートで行う。
- **新しい crate は入れない**（`toml` は使わない：R-01、A-014）。`windows` の feature は `Win32_UI_Controls` などの不足分だけ足す。
- `ulide-core`・`ulide-ui`・`ulide-platform`・`ulide-app` は `#![forbid(unsafe_code)]`。`unsafe` は `ulide-platform-win32`（`settings_dialog.rs`・`text.rs`・`theme.rs`・`window.rs`・`render.rs`・`perf.rs` の追加分）と `ulide-perf` だけ。
- **番号**：ダイアログの tag 18、コントロールの ID 1001〜1013、E2E は E265〜E284（次の単位は E285 から）。タイマー・`WM_APP` は足さない。
- **起動時に増えるのは設定ファイル 1 回の読み込みと検証だけ**。データ領域・ファイルを作らない、フォントを列挙しない、アイドルのタイマー・監視を足さない（SC-003・SC-004）。
- 設定の値（フォント名・シェル・除外対象）をエラーログ・probe・測定記録に出さない（ハッシュだけ：SC-010）。
- 開発者の `%LOCALAPPDATA%\UltraLightIDE\settings.toml` を消さない。E2E・測定は退避して戻す（A-016）。
- トレイトへの追加は必ず既定の実装つき。`specs/001`〜`013` のファイルは編集しない。
- コミットは利用者の指示があるときだけ。

## Format: `[ID] [P?] [Story] Description`

- **[P]**: 並行して進められる（別ファイル、未完了タスクへの依存なし）
- **[Story]**: US1〜US7

---

## Phase 1: Setup（前提の確認・基準値）

- [X] T001 `cargo test --workspace`・`cargo clippy --workspace --all-targets -- -D warnings` が通ることを確かめ、件数・`git rev-parse HEAD` を新しく作る `specs/014-settings-theme-font/e2e-report.md` の「§1 開始時点」に書く。変更の前の `cargo build --release -p ulide-app` の `ulide.exe` を `target/unit13-baseline/ulide.exe` に複製する（SP2・SP3・SC-008・SC-009 の比較用）
- [X] T002 [P] 番号が既存と衝突しないことをコードで確かめ e2e-report.md §1 に書く：ダイアログの tag（〜17 使用中、18 が空き）、E2E の最大番号（E264）、`FontRole` の `match` の箇所の一覧（`rg "FontRole::"`）、`TextEngine::new` の呼び出し箇所

---

## Phase 2: Foundational（設定のモデル・TOML・フォントの 3 枠・設定画面の骨組み・起動時の読み込み）

**⚠️ CRITICAL**: このフェーズが終わるまで US の反映に入らない

- [X] T003 [P] `crates/core/src/settings/toml.rs`（新規）に TOML 1.0 の読み取り器 `parse`・`Value`・`SyntaxError`・`write_str`（data-model.md §1.3、research R-01）を実装し、`crates/core/src/settings/tests.rs` に TR01〜TR30 を表駆動で書いて通す
- [X] T004 `crates/core/src/settings.rs`（新規）に `Settings`・`ThemeChoice`・`FontChoice`・`ReadOutcome`・`BrokenKind`・`Notice`・`LoadResult`・`load`・`Form`・`Field`・`validate`・`to_form`・`serialize`・`Changes`・`diff`・`valid_exclude_item`（contracts/core-settings.md §1）を実装し、`crates/core/src/lib.rs` で公開する。`crates/core/src/workspace/exclude.rs` の `valid_item` を `settings::valid_exclude_item` と共有する。ST01〜ST30・SV01〜SV16 を書いて通す（T003 の後）
- [X] T005 [P] `crates/platform/src/ui.rs` に `FontRole::Terminal`、`FontSpec`・`FontConfig`・`FontFamily`、`Display::font_exists`・`font_families`、`Window::set_fonts`、`SettingsForm`・`SettingsControl`・`SettingsReply`・`SettingsTexts`、`DialogRequest::Settings`（`tag()` も）、`WindowHandler::settings_apply`・`settings_reset`・`probe_settings`、`SettingsProbe`（contracts/platform-settings.md §1・§5。すべて既定の実装つき）を足す。`crates/platform/src/fake.rs` に `FakeDisplay`、`FakeWindow.fonts_set`、`FakeShaper` の Terminal と size_pt に比例する寸法を足し、PF01〜PF03 を書いて通す。`FontRole` の `match` の不足をすべて直す
- [X] T006 `crates/platform-win32/src/text.rs` を 3 枠にし、`TextEngine::new(dpi, &FontConfig)`・`set_fonts(&FontConfig)`（変わった役割だけ作り直し、その役割のキャッシュだけ捨てる。Cascadia Mono → Consolas の代替）を実装する。文字列のキャッシュの内訳を Ui 1 MB・Editor 384 KB・Terminal 128 KB にする。`crates/platform-win32/src/window.rs` の `Win32Window::create(handler, dark, &FontConfig)`・`Window::set_fonts`、既存の呼び出し（`pw_tests.rs`・`perf` など）を `FontConfig::default()` で直す。PW01〜PW03 を書いて通す（T005 の後）
- [X] T007 [P] `crates/platform-win32/src/theme.rs` の `Win32Display` に `font_exists`・`font_families`（research R-06、contracts/platform-settings.md §3）を実装し、PW04・PW05 を書いて通す（T005 の後）
- [X] T008 [P] `crates/ui/src/messages.rs` に `NOTICE_W001`・`W001_TEXT`・`NOTICE_W002`・`w002`・`e401_task`・`e402_task`・`settings_texts`・`SETTINGS_TAG`（contracts/ui-app-settings.md §1）を足し、UI01〜UI03 を書いて通す（T004・T005 の後）
- [X] T009 `crates/platform-win32/src/settings_dialog.rs`（新規）に `DLGTEMPLATEEX` の組み立てとダイアログのプロシージャ（contracts/platform-settings.md §4：初期化・フォントの一覧・［適用］の有効化・［参照］・`settings_apply`／`settings_reset` の呼び出しと E-401・E-402 の表示・フォーカス・閉じる）を実装し、`crates/platform-win32/src/dialogs.rs` の `run` から `DialogRequest::Settings` を渡す（`with_handler` を使うため `window.rs` から `Inner` を渡す経路を足す）。PW06（テンプレートの読み直し）を書いて通す（T005・T007 の後）
- [X] T010 `crates/app/src/settings_flow.rs`（新規）に `load_startup`・`font_config`・`theme_setting` を実装し、`crates/app/src/controller.rs` に `AppState.settings`・`settings_unsaved`・`settings_notice`・`settings_stats`、`with_settings(LoadResult)`（起動時の新規タブの改行も設定の値に）・`with_display(Arc<dyn Display>)` を足す。`crates/app/src/main.rs` を「読み込み → テーマ（`ULIDE_PERF_THEME` があれば優先）→ `with_settings`・`with_display` → `Win32Window::create(handler, dark, &font_config)`」に直す。SF01・SF26 を書いて通す（T004・T006 の後）

**Checkpoint**: `cargo test --workspace` が通る。既定の設定（ファイル無し）で実アプリの見た目・動作が前と同じ

---

## Phase 3: User Story 1 - テーマをライト／ダークに切り替え、再起動しても維持される (Priority: P1) 🎯 MVP

**Goal**: 設定画面でテーマを変えると再起動なしで全領域とタイトルバーに反映され、保存されて次回も維持される

**Independent Test**: 設定画面でダーク →［OK］→ 画素がダーク、再起動してもダーク、ファイルに `theme = "dark"`（E270〜E274）

- [X] T011 [P] [US1] `crates/ui/src/shell.rs` に `set_theme` を足し、`crates/ui/src/command.rs` の `is_available` で `AppSettings` を利用可にする（`controller.rs` の既存テスト `unavailable_command_does_nothing` を別の利用不可のコマンドに直す）。UI04〜UI06 を書いて通す
- [X] T012 [P] [US1] `crates/platform-win32/src/window.rs`・`crates/platform-win32/src/render.rs` で `set_dark_titlebar(dark)` の時に `GdiRenderer` の背景色も替える
- [X] T013 [US1] `crates/app/src/settings_flow.rs` に `open_dialog`・`apply`・`save`・`apply_changes`（テーマの分：`System` は `Display` を 1 回読む、`shell.set_theme`・`set_dark_titlebar`、最後に全体の無効化 1 回）・`dialog_done` を実装し、`controller.rs` の `dispatch(AppSettings)`・`settings_apply`・`dialog_done`（tag 18）から呼ぶ。SF04〜SF06・SF12・SF20〜SF21・SF23 を書いて通す（T008〜T012 の後）

**Checkpoint**: 実アプリで［ファイル］→［設定］→ ダーク →［OK］で全体がダークになり、再起動してもダーク

---

## Phase 4: User Story 2 - エディタとターミナルのフォント・文字サイズを変える (Priority: P1)

**Goal**: フォント・文字サイズの変更が再起動なしでエディタとターミナルに反映され、範囲外は E-401

**Independent Test**: 文字サイズ 6・72 で行の高さが比例、5・73 で E-401、ターミナルの桁数が新しいセルに合う（E275〜E278）

- [X] T014 [P] [US2] `crates/ui/src/terminal_view.rs` の描画・測定の `FontRole::Editor` を `FontRole::Terminal` に替える（既定の設定で寸法が同じであることを既存の TV テストで確かめる）
- [X] T015 [US2] `crates/app/src/settings_flow.rs` の `apply_changes` にフォントの分（`win.set_fonts` → `shell.dpi_changed`・`view.dpi_changed(win)`・`terminal_flow::dpi_changed`、両方変わっても 1 回、先頭の表示行を保つ：A-004）を足す。パネルを隠している間は resize を次の表示まで遅らせることを確かめる（A-012）。SF07〜SF11 を書いて通す（T013・T014 の後）

---

## Phase 5: User Story 3 - 設定ファイルが無い・壊れている・一部が不正でも起動できる (Priority: P1)

**Goal**: BRL-016 C1〜C3 の通知（W-001／W-002）とエラーログ、ファイルを書き換えない

**Independent Test**: 無い・壊れた・`font_size = 999` の 3 状態で起動（E265〜E269）

- [X] T016 [US3] `crates/app/src/settings_flow.rs` に `show_startup_notice`（最初の `resized` の後に 1 回、W-001／W-002 を `shell.show_warning`、WARN `settings_invalid`）と、保存の成功で W-001／W-002 を消す処理（A-009）を実装し、`controller.rs` の最初の `resized` から呼ぶ。SF02・SF03・SF19・SF24 を書いて通す（T013 の後）

---

## Phase 6: User Story 7 - 設定の仕組みが IDE を重くしない (Priority: P1)

**Goal**: 起動・アイドル・設定画面の後始末・反映の回数を測れるようにする

**Independent Test**: SP1〜SP6

- [X] T017 [US7] `crates/app/src/settings_flow.rs` に `probe`（`SettingsProbe`：ハッシュ・回数・寸法・`font_sets`・`full_invalidations`、測定モードだけの `settings_load_us`）を実装し、`controller.rs` の `probe_settings` から返す。`crates/platform-win32/src/perf.rs` の probe の JSON に `"settings"` を足す。SF22・SF25 を書いて通す

---

## Phase 7: User Story 4 - 改行コード・シェル・除外対象の設定が反映され、次回も維持される (Priority: P2)

**Goal**: 新規ファイルの改行・ターミナルのシェル・ツリーと名前一覧の除外に設定の値を使う

**Independent Test**: CRLF の新規保存、PowerShell の起動、`target` の除外（E279〜E282）

- [X] T018 [P] [US4] `crates/app/src/controller.rs` の `Eol::Lf` の固定（`Job::Load` の `new_file_eol`、`Effect::OpenNewTab` の `new_untitled`）を `state.settings.new_file_eol` に替え、SF13 を書いて通す
- [X] T019 [P] [US4] `crates/app/src/terminal_flow.rs` の `SHELL` の定数を `st.settings.shell` に替える（起動・E-301・見出し・ログ。見出しとログはファイル名の部分だけ）。既存の TF テストを直し、SF14 を書いて通す
- [X] T020 [US4] `crates/app/src/workspace_flow.rs` に `set_excludes`（`rules` の置き換え、`discard_index`、読み込み済みのフォルダの `reload_dir`）を足し、`replace_workspace` の規則を `settings.exclude ＋ perf_excludes` から作る。`settings_flow::apply_changes` の除外・シェル・改行の分から呼ぶ。SF15 を書いて通す（T015 の後）

---

## Phase 8: User Story 5 - 設定を既定値に戻す (Priority: P2)

**Goal**: ［既定に戻す］で確認なしに既定値へ戻し、反映・保存する

**Independent Test**: ダーク・20 pt から［既定に戻す］→ 既定値、再起動しても既定値（E283）

- [X] T021 [US5] `crates/app/src/settings_flow.rs` に `reset`（既定値で `apply_changes` → `save` → `Reset { form, save_failed }`）を実装し、`controller.rs` の `settings_reset` から呼ぶ。SF18 を書いて通す

---

## Phase 9: User Story 6 - 保存に失敗しても変更は今の画面に効き、失敗が分かる (Priority: P3)

**Goal**: E-402、反映の維持、`unsaved` と次の変更での再保存、ERROR の記録

**Independent Test**: 読み取り専用の設定ファイルでテーマを変える（E284）

- [X] T022 [US6] `crates/app/src/settings_flow.rs` の `save` の失敗の扱い（`SaveFailed { e402_task }`、`unsaved = true`、ERROR `settings_save_failed`（kind・code だけ）、`save_failures += 1`、次の変更で全項目を保存）を仕上げ、SF16・SF17 を書いて通す

---

## Phase 10: Polish & Cross-Cutting Concerns

- [X] T023 `cargo test --workspace`・`cargo clippy --workspace --all-targets -- -D warnings`・`cargo fmt --all --check` を通す
- [X] T024 設計書に実装との差分の注記を入れる（plan.md「設計書との差分」：03 §7、M-013 §1・§3・§4.3、M-025 §4.3・§5、M-020（`FontRole::Terminal`・`set_fonts`・`Display`）、M-022、M-002 §4.4、M-037（probe の settings）、IF-008）。`CLAUDE.md` の Active Spec Kit Feature がこの単位の plan を指していることを確かめる

---

## Phase 11: Final Verification（E2E と測定。Playwright の代わりに `ulide-perf`）

**Purpose**: Release ビルドで実アプリを起動し、各ストーリーの受入を画面・probe・ファイル・プロセス一覧で確かめる

- [X] T025 `crates/perf/src/settings_guard.rs`（新規：設定ファイルの退避・復元、`Drop` で戻す、前回の中断の後始末）を実装し、`crates/perf/src/e2e.rs`・`main.rs` の IDE を起動するすべての測定の開始時に使う（A-016）。`crates/perf/src/dialog.rs` に設定画面の操作（`settings_dialog`・`set_combo`・`set_edit`・`click`）、`crates/perf/src/probe.rs` に `settings` の解析を足す
- [X] T026 `crates/perf/src/e2e_settings.rs`（新規）と `crates/perf/src/e2e.rs` の `--only settings` に E265〜E284（contracts/perf-cli.md §2）を実装する
- [X] T027 [US3] E265〜E269 を実行して合格を確かめる（無い・壊れた・一部が不正・7 つの不正・BOM）
- [X] T028 [US1] E270〜E274 を実行して合格を確かめる（設定画面の表示、ダーク、再起動、OS に従う、適用とキャンセル）
- [X] T029 [US2] E275〜E278 を実行して合格を確かめる（文字サイズ 6・72、E-401、フォント、ターミナルの桁数）
- [X] T030 [US4] E279〜E282 を実行して合格を確かめる（CRLF、PowerShell、除外、再起動で全項目の維持）
- [X] T031 [US5] E283 を実行して合格を確かめる（既定に戻す）
- [X] T032 [US6] E284 を実行して合格を確かめる（書き込み不可で E-402、次の変更で保存）
- [X] T033 [US7] `crates/perf/src/settingsperf.rs`（新規：SP1〜SP6）を実装し、`settingsperf`・`startup --runs 20`・`idle`・`latency --samples 100`（前のビルドと交互）を実行して SC-003〜SC-010 の判定を `specs/014-settings-theme-font/e2e-report.md` に記録する
- [X] T034 `ulide-perf e2e`（全群）を実行して既存の E01〜E264 と E265〜E284 が全合格することを確かめ、e2e-report.md に件数を書く。`specs/backlog.md` の単位 #13 の Implement を ✅ にする

---

## Dependencies & Execution Order

- Phase 1 → Phase 2 → US の各フェーズ → Polish → Final Verification。
- Phase 2 の中：T003 → T004。T005 は T003 と並行可。T006・T007 は T005 の後（互いに並行可）。T008 は T004・T005 の後。T009 は T005・T007 の後。T010 は T004・T006 の後。
- US1（T011〜T013）が他の US の前提（設定画面と `apply`・`save` の経路）。US2・US3・US7 は US1 の後なら互いに独立。US4 は US2（T015）の後（`apply_changes` を同じファイルで続ける）。US5・US6 は US1 の後。
- Final Verification は T025・T026 → T027〜T032（並行可）→ T033 → T034。

## Parallel Example

```text
# Phase 2 の最初に並行で：
T003 core/src/settings/toml.rs
T005 platform/src/ui.rs ＋ fake.rs
# T005 の後に並行で：
T006 platform-win32/src/text.rs ＋ window.rs
T007 platform-win32/src/theme.rs
# US1 の中で並行で：
T011 ui/src/shell.rs・command.rs
T012 platform-win32/src/window.rs・render.rs
```

## Implementation Strategy

- **MVP**：Phase 1・2 と US1（T001〜T013）。設定画面でテーマを変え、保存され、再起動でも維持される。
- 次に P1 の US2（フォント）・US3（起動時の検証の通知）・US7（測定の入口）、続けて P2 の US4・US5、P3 の US6。
- 最後に E2E と測定で全体を判定し、e2e-report.md に記録する。
