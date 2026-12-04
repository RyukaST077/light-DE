# Implementation Plan: 設定・テーマ・フォント

**Branch**: `014-settings-theme-font` | **Date**: 2026-12-03 | **Spec**: [spec.md](spec.md)

**Input**: Feature specification from `specs/014-settings-theme-font/spec.md`（バックログの単位 #13。フォルダの番号は A-001）

## Summary

起動時に `%LOCALAPPDATA%\UltraLightIDE\settings.toml` を 1 回読み（≤ 3 ms）、BRL-016 で項目ごとに検証して、不正なら既定値と W-001／W-002 で起動する。
メニュー［ファイル］→［設定(T)…］で OS 標準のモーダルの設定画面（SCR-004、メモリ上のダイアログテンプレート）を開き、テーマ・エディタとターミナルのフォントと文字サイズ・新規ファイルの改行・シェル・除外対象を変え、
［適用］［OK］で検証 → 変わった項目の影響先だけに反映（再起動なし）→ 原子的に保存する。［既定に戻す］、保存の失敗（E-402、反映は維持、次の変更で再保存）を扱う。

軽さのための中心の決定：
- **TOML の読み取りは自前**（core、約 500 行、`#![forbid(unsafe_code)]`）。`toml` 0.9 は `serde` が必須で **+216 KB**（実測）のため採らない（R-01、A-014）。字句・構文は TOML 1.0 を受け付け、C2／C3 の区別を正しく保つ。
- **起動時に増えるのは 1 回の読み込みと検証だけ**。ファイルが無ければ `CreateFileW` の失敗 1 回。フォントの存在の確認は既定と違うフォント名のときだけ（R-02、R-09）。フォントの一覧は設定画面を開いたときだけ作り、閉じたら捨てる（R-06）。
- **反映は既存の経路を使う**：フォントは DPI の変更と同じ作り直し（`set_fonts` ＋ `dpi_changed` の 3 つ）、テーマは `Shell::set_theme`＋タイトルバー＋背景色、除外は `reload_dir`。全体の描き直しは 1 回（R-03、R-07、R-08）。
- **保存は設定画面の操作の中で同期に**（数百バイト、利用者が押した時だけ。E-402 をその場で出せる。Job・Notify を足さない：R-05、A-015）。
- アイドル時の処理は足さない（OS のモードの変化・設定ファイルの監視なし：S-23）。

検証は表駆動テスト（TR・ST・SV・PF・PW・UI・SF）、`ulide-perf e2e --only settings`（**E265〜E284**）、`settingsperf`（SP1〜SP6）、`startup`・`idle`・`latency`（前のビルドと交互）。

## Technical Context

**Language/Version**: Rust 1.100.0（edition 2024、`rust-toolchain.toml`：CON-001）

**Primary Dependencies**: 追加なし。`windows` の feature に `Win32_UI_Controls`（UPDOWN・`InitCommonControlsEx` が無ければ）を足す（comctl32 v6 は既にマニフェストで読み込み済み：TaskDialog）。新しい DLL の読み込みなし。

**Storage**: `%LOCALAPPDATA%\UltraLightIDE\settings.toml`（TBL-001。UTF-8・LF・≤ 64 KiB、原子的な書き込み：IF-009）

**Testing**: `cargo test -p ulide-core`（TR01〜30・ST01〜30・SV01〜16）、`-p ulide-platform --features fake`（PF01〜03）、`-p ulide-platform-win32`（PW01〜06）、`-p ulide-ui`（UI01〜06）、`-p ulide-app`（SF01〜26）、
`cargo clippy --workspace --all-targets -- -D warnings`、`ulide-perf e2e --only settings`（E265〜E284）と全群、`settingsperf`（SP1〜SP6）、`startup`・`idle`・`latency`

**Target Platform**: Windows 11 x86_64（`x86_64-pc-windows-msvc`、CRT 静的リンク）

**Project Type**: desktop-app（Win32 ネイティブ、単一プロセス・単一 exe）

**Performance Goals**（測り方は [contracts/perf-cli.md](contracts/perf-cli.md) §3）:

| 対象 | 基準 | NFR／SC | 測り方 | 見積もり |
| -- | -- | -- | -- | -- |
| 読み込み・検証 | 中央値 ≤ 3 ms | 03 §6.2、SC-003 | SP1、ST30 | ファイル無し：`CreateFileW` の失敗 ≈ 20〜50 µs。全項目：読み込み ≈ 50〜100 µs ＋ 解析 ≈ 10 µs ＋ フォントの確認（既定と違うときだけ）≈ 0.2〜1 ms |
| 起動 | 前のビルドから +3 ms 以内、≤ 100 ms | NFR-001、SC-003 | SP2 | 上の値だけ |
| アイドル | PWS +0.2 MB 以内、CPU ≤ 0.1%、タイマー 0 | NFR-002・004、SC-004 | SP3 | `Settings` ≈ 数百バイト。何も動かない |
| 設定画面の後始末 | 1 回目の開閉の後から、さらに 20 回で PWS +0.5 MB 以内、スレッドが開く前と同じ（1 回目の OS のコントロールの初期化の分は記録だけ：2026-12-03 改定） | SC-005 | SP4 | テンプレート ≈ 2 KB とフォントの一覧（数百 × ≈ 40 B）は閉じたら捨てる。comctl32 のコントロールのクラスの初回登録だけ残る |
| 反映 | ［OK］→ 描き終わり p95 ≤ 100 ms、全体の描き直し 1 回 | SC-006 | SP5 | 保存 1〜5 ms ＋ フォントの作り直し ≈ 1 ms ＋ 全体の描き直し（単位 #16：≈ 4 ms） |
| 設定画面を開く | 中央値 ≤ 300 ms | SC-007 | SP6 | フォントの列挙（数百のファミリー）≈ 20〜80 ms ＋ ダイアログの作成 ≈ 10〜30 ms |
| 入力の後退 | エディタの入力 p95 の差 ≤ 1.0 ms | NFR-005、SC-008 | `latency` | エディタの経路は変えない |
| exe | 増加 ≤ 170 KiB（当初 100 KiB、2026-12-03 改定）、合計 ≤ 10 MB | NFR-003、SC-009 | `idle` の `exe_bytes` | ≈ 45〜65 KB（R-12）→ 実測 +164,864 B |

**Constraints**: 起動時にフォントを列挙しない・データ領域を作らない（CON-005、FR-002）。アイドル時のタイマー・監視なし（CON-004）。書き込みは `settings.toml`（と同じフォルダの置換用の一時ファイル）だけ、レジストリは読むだけ（NFR-017）。
エラーログ・probe・測定記録に設定の値を出さない（SC-010）。`unsafe` は platform-win32 だけ（core の settings は `#![forbid(unsafe_code)]` の crate の中）。

**Scale/Scope**: 設定 9 キー、設定画面 13 項目、表駆動テスト約 130 ケース、E2E 20 ステップ、測定 6 項目。

## Constitution Check

*GATE: Must pass before Phase 0 research. Re-check after Phase 1 design.*

| # | 確認項目（憲章「開発フローと品質ゲート」） | 結果 | 根拠 |
| -- | -- | -- | -- |
| 1 | 使う性能予算の枠と見積もり（原則 I） | PASS | 起動予算：03 §6.2 の「設定の読み込み・検証 3 ms」の枠（見積もり ≤ 1 ms、SP1 で実測）。メモリ：`Settings` 数百バイト、設定画面の間だけテンプレートとフォントの一覧（閉じたら捨てる：SP4）。フォントの枠を 1 つ足すが、文字列のキャッシュは既存の 4 MB の中で配分し直す（新しい上限を作らない）。入力経路：変えない（`latency`）。exe ≈ +45〜65 KB（≤ 100 KiB）。すべて SP1〜SP6・`idle`・`latency` で実測して記録 |
| 2 | 追加する依存と判定記録（原則 II） | PASS | 追加なし。ADR-012・03 §7 の `toml` は実測 +216 KB のため使わず、自前の読み取り器にする（R-01、A-014：「依存なし」を採った判定を research と設計書の注記に残す）。`windows` の feature の追加だけ（新しい DLL なし） |
| 3 | 起動時・アイドル時に新たに動くものがないこと（原則 III） | PASS | 起動時：1 回の読み込みと検証だけ（03 §6.2 の枠）。データ領域・ファイルを作らない。フォントの列挙をしない。アイドル：OS のアプリモードの変化（`WM_SETTINGCHANGE`）・設定ファイルの変更を監視しない（S-23、D-04）。タイマーなし。保存は利用者が設定画面で押した時だけ（R-05） |
| 4 | crate の依存方向と `unsafe` の位置（原則 IV） | PASS | 検証・読み取り・書き出し・差分は `ulide-core::settings`（OS・GUI なし）。platform は core に依存しない（画面の値は文字列と番号で渡し、変換は app）。向きは `app → ui → core`、`app → platform-win32 → platform` のまま。`unsafe` は platform-win32 の `settings_dialog.rs`・`text.rs`・`theme.rs` だけ。BRL-016 の決定表は ST・SV の表駆動テストで全条件を網羅（NFR-019） |
| 5 | 通信・書き込み先・常駐物の追加がないこと（原則 V） | PASS | 通信なし。書き込み先は `%LOCALAPPDATA%\UltraLightIDE\settings.toml`（ADR-013 で既に決めた場所）。レジストリは `AppsUseLightTheme` の読み取りだけ。常駐物なし。設定ファイルは信頼しない入力として 64 KiB の上限と項目ごとの検証（03 §3.4 境界 3）。ログ・probe に値を出さない（ハッシュだけ）。E2E のために設定ファイルの場所を変える入口を作らない（A-007） |
| 6 | 引用する設計書の ID（原則 VI） | PASS | FNC-001・033・035、FR-001・012・037・052・059・061・062・064〜067、AC-018・047・064・072・074・075・077〜080、NFR-001〜005・013・017・019・020、BRL-002・016、EX-003・028、ASM-023・042・045・059・061・062・102、CON-004・005、ADR-009・012・013・018・019、SCR-001・004・018、00_Screen_Common §3.1・§3.2・§3.4・§3.10・E-401・E-402・W-001・W-002・S-02・S-11・S-20・S-23・S-38・S-39、TBL-001（D-04・D-06・D-07・D-08）、IF-007・IF-008・IF-009、M-002 §4.4・M-011・M-013・M-015・M-020・M-022・M-025 §4.3・M-035・M-036・M-037 |

**設計書との差分（原則 VI。要件（FR／AC／NFR／BRL）と食い違うものは無い。実装と同じ変更で各設計書に注記する。PO の確認を推奨するものは assumptions の Status で確認する）**：
- `toml` crate を使わず自前の読み取り器（03 §7・M-013 §1・§3：A-014）。
- 保存は設定画面の操作の中で同期に行う（M-013 §4.3 のワーカーと `Notify::SettingsSaved` を使わない：A-015）。
- 設定画面とハンドラーのやり取りは `DialogRequest::Settings` ＋ `WindowHandler::settings_apply`／`settings_reset`（M-025 §5 の `SettingsHandler` トレイトの代わり。既存の後回しのダイアログの仕組みに乗せる）。
- `FontRole::Terminal`、`Window::set_fonts`、`Display::font_exists`・`font_families`（M-020 §3 の表に既にある名前。`FontRole` の追加を M-020・M-022 に注記）。
- probe の `settings`（M-037）。E2E の番号 E265〜E284、ダイアログの tag 18（A-026 と同じ規則）。

**Post-design re-check（Phase 1 後）**：data-model・contracts・quickstart の内容で 1〜6 を再確認し、すべて PASS。起動時に動くものは読み込みと検証だけ、アイドル時に動くものは無い。
新しい依存は無い。書き込み先は設定ファイルだけ。Complexity Tracking は不要。

## Project Structure

### Documentation (this feature)

```text
specs/014-settings-theme-font/
├── spec.md
├── plan.md               # このファイル
├── research.md           # R-01〜R-12
├── data-model.md
├── quickstart.md
├── assumptions.md
├── checklists/requirements.md
├── contracts/
│   ├── core-settings.md      # ulide_core::settings の公開面、TR・ST・SV
│   ├── platform-settings.md  # FontRole::Terminal・set_fonts・Display・設定画面・probe、PF・PW
│   ├── ui-app-settings.md    # 文言・反映・配線、UI・SF
│   └── perf-cli.md           # 設定ファイルの退避、E265〜E284、settingsperf（SP1〜SP6）
└── tasks.md              # /feature-tasks の出力
```

### Source Code (repository root)

```text
crates/
├── core/src/
│   ├── settings.rs           # 新規：Settings・load・validate・serialize・diff（BRL-016）
│   ├── settings/toml.rs      # 新規：TOML 1.0 の読み取り器・文字列の書き出し
│   ├── settings/tests.rs     # 新規：TR・ST・SV
│   ├── workspace/exclude.rs  # valid_item を settings::valid_exclude_item と共有
│   └── lib.rs
├── platform/src/
│   ├── ui.rs                 # FontRole::Terminal、FontSpec・FontConfig・FontFamily、Display・Window・WindowHandler の追加、DialogRequest::Settings、SettingsForm 等、SettingsProbe
│   └── fake.rs               # FakeDisplay、FakeWindow.set_fonts、FakeShaper の寸法
├── platform-win32/src/
│   ├── text.rs               # 3 枠、TextEngine::new(dpi, &FontConfig)・set_fonts
│   ├── theme.rs              # Win32Display::font_exists・font_families
│   ├── settings_dialog.rs    # 新規：DLGTEMPLATEEX・ダイアログのプロシージャ
│   ├── dialogs.rs            # Settings を settings_dialog へ
│   ├── window.rs             # create(handler, dark, &FontConfig)、set_fonts、set_dark_titlebar の背景色
│   ├── render.rs             # 背景色の変更
│   └── perf.rs               # probe の settings
├── ui/src/
│   ├── messages.rs           # W-001・W-002・E-401・E-402・設定画面の文言・tag 18
│   ├── command.rs            # AppSettings を利用可
│   ├── shell.rs              # set_theme
│   └── terminal_view.rs      # FontRole::Terminal
├── app/src/
│   ├── settings_flow.rs      # 新規：読み込み・通知・設定画面・反映・保存・probe
│   ├── controller.rs         # AppState.settings、with_settings・with_display、dispatch・dialog_done・settings_apply/reset・改行の既定
│   ├── workspace_flow.rs     # set_excludes、replace_workspace の規則に設定を足す
│   ├── terminal_flow.rs      # SHELL の定数 → 設定のシェル
│   └── main.rs               # 読み込み → テーマ → フォント → ウィンドウ
└── perf/src/
    ├── settings_guard.rs     # 新規：設定ファイルの退避・復元
    ├── e2e_settings.rs       # 新規：E265〜E284
    ├── settingsperf.rs       # 新規：SP1〜SP6
    ├── dialog.rs             # 設定画面の操作
    ├── probe.rs              # settings の解析
    ├── e2e.rs / main.rs      # --only settings、settingsperf、退避
docs/                         # 設計書の注記（03 §7、M-013、M-020、M-022、M-025、M-002、M-037、IF-008）
```

**Structure Decision**: 新しい crate は無い。core・platform-win32・app・perf にモジュールを 1 つずつ足し、他は既存のファイルの追加。

## 実装の要点（順序と注意）

1. **core を先に**：`settings/toml.rs`（TR）→ `settings.rs`（ST・SV）。画面なしで BRL-016 を全部確かめてから配線する。
2. platform のトレイトの追加はすべて既定の実装つき。`FontRole::Terminal` の追加で `match` が増える箇所（`role_slot`・`FakeShaper` など）を同時に直す。
3. `TextEngine::new` の引数の追加で `pw_tests.rs` などの既存の呼び出しを直す（`FontConfig::default()`）。
4. controller は大きいので、判断は `settings_flow.rs` に置き、controller は呼ぶだけにする（単位 #11・#12 と同じ）。
5. ターミナルを `FontRole::Terminal` に切り替えても、既定の設定（Cascadia Mono 11）では寸法が同じになることを既存の E243〜E264 で確かめる。
6. 既存の E2E（253 件）と測定は、設定ファイルを退避した既定の状態で走らせる（A-016）。開発者の手元の `settings.toml` を勝手に消さない（退避して戻す）。
7. 設計書の注記（差分の 5 点）を同じ変更で入れる。
