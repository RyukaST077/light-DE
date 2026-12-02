# Implementation Plan: 起動・画面構成・キー操作の骨格

**Branch**: `001-app-shell-skeleton` | **Date**: 2026-11-28 | **Spec**: [spec.md](spec.md)

**Input**: Feature specification from `specs/001-app-shell-skeleton/spec.md`

## Summary

light-DE の最初の製品コード。Cargo workspace（`crates/app`・`ui`・`platform`・`platform-win32`、開発用 `perf`）を立ち上げ、
Win32 直接＋dwrite-gdi（帯状のメモリ DC）でメインウィンドウを「非表示で作成 → 1 枚目を描く → 表示とアクティブ化」の順に出す（M-38）。
画面はメニューバー・ファイルツリーパネル（空状態の案内）・タブバー（「無題-1」）とエディタ領域・ステータスバー・（非表示の）ターミナルパネルの枠だけを描く。
パネルの開閉・分割線のドラッグとキーでのサイズ変更・F6 のフォーカス巡回・自前描画のメニューバー（オーナードローのポップアップ）・ASM-059 の全キー対応表を実装し、
中身が後続単位のコマンドは何もしない（メニューはグレー）。描画・入力の中核は `prototype/phase0/src/main.rs` の dwrite-gdi 経路を移植する（[research.md](research.md) R-05）。
検証は `ulide-ui` の表駆動テストと、`ulide-perf`（SendInput＋GDI の画面取り込み＋プロセス計測）による Release exe の E2E・起動時間・アイドル測定で行う。

## Technical Context

**Language/Version**: Rust 1.100.0（edition 2024、`rust-toolchain.toml` で固定：CON-001）

**Primary Dependencies**: `windows` 0.61（必要な feature のみ）、`windows-core` 0.61（`#[implement]`）。ともに 00_Module_Common §1.1・M-022 §3 で採用済み（R-02、A-015）。それ以外は std のみ

**Storage**: N/A（この単位はファイルを読み書きしない。設定は単位 #13、退避は #11）

**Testing**: `cargo test`（`ulide-ui`・`ulide-platform` の単体テスト。表駆動）、`cargo clippy -D warnings`、`ulide-perf e2e|startup|idle`（Release exe に対する SendInput＋画面取り込みの E2E と性能測定）

**Target Platform**: Windows 11 x86_64（`x86_64-pc-windows-msvc`、CRT 静的リンク）

**Project Type**: desktop-app（Win32 ネイティブ、単一プロセス・単一 exe）

**Performance Goals**: コールド起動 中央値 ≤ 100 ms（NFR-001）、アイドル PWS ≤ 30 MB（NFR-002）、exe ≤ 10 MB（NFR-003）、アイドル CPU ≤ 0.1%（NFR-004）

**Constraints**: アイドル時のタイマー・再描画 0（CON-004、ASM-101）、起動時に UI スレッド以外を作らない（CON-005、00_Module_Common §1.6）、`unsafe` は platform-win32 と perf のみ、ファイル・レジストリへの書き込み 0、通信 0

**Scale/Scope**: 1 ウィンドウ、描画する領域 8 個、キー束縛 約 40、メニュー 5（項目 34）

## Constitution Check

*GATE: Must pass before Phase 0 research. Re-check after Phase 1 design.*

| # | 確認項目（憲章「開発フローと品質ゲート」） | 結果 | 根拠 |
| -- | -- | -- | -- |
| 1 | 使う性能予算の枠と見積もり（原則 I） | PASS | 起動：03 §6.2 の「ウィンドウ生成 10 ms」「DWrite 初期化 5 ms」「1 枚目の描画 10 ms」「表示・アクティブ化 35 ms」「予備 12 ms（Shell・Controller・テーマ）」を使用。Phase 0 の同方式はコールド 50.9 ms。メモリ：「描画基盤 5 MB」「フォント・レイアウト 4 MB」「UI 状態 2 MB」の枠内、見込み 10 MB 以下。アイドル CPU：タイマー・ポーリング 0。exe：見込み 1 MB 未満（R-12） |
| 2 | 追加する依存と判定記録（原則 II） | PASS | `windows`／`windows-core` 0.61 のみ。設計書で採用済みのため新規の判定記録は不要（A-015）。ライセンス MIT OR Apache-2.0。非同期ランタイム・GUI フレームワーク・ネットワーク系なし |
| 3 | 起動時・アイドル時に新たに動くものがないこと（原則 III） | PASS | スレッドは UI の 1 本だけ。タイマー 0。設定・ワークスペース・シェルは読まない／起動しない。描画は `WM_PAINT` の無効領域だけ。メニュー用の `WH_MSGFILTER` フックはメニューを開いている間だけ掛ける（R-08） |
| 4 | crate の依存方向と `unsafe` の位置（原則 IV） | PASS | `app → ui → platform`、`app → platform-win32 → platform`。`ui`・`platform`・`app` は `#![forbid(unsafe_code)]`。`unsafe` は `platform-win32` と `perf`（配布物外）のみ。キー対応・レイアウト・フォーカス・メニュー状態は `ui` の純粋なロジックとして GUI なしでテストする |
| 5 | 通信・書き込み先・常駐物の追加がないこと（原則 V） | PASS | 通信なし。ファイル・レジストリへの書き込みなし（レジストリは `AppsUseLightTheme` の読み取りのみ：I-02）。終了でプロセスが消え、子プロセス・常駐物を残さない（E2E の E13 で確認） |
| 6 | 引用する設計書の ID（原則 VI） | PASS | FNC-001・002・034、FR-001・002・063、NFR-001〜004・020、AC-001・002・076・086〜089・105、ADR-001・002・015・018・019、M-001・002・020〜022・029・034〜037、SCR-001、00_Screen_Common §3.1〜3.10、仮置き M-06・M-38・M-40・M-42・M-43・S-01・S-04・S-05・S-07・S-23 |

**設計書との差分（原則 VI、PO 承認が要る変更はなし）**：`WindowHandler` を `platform` に置き `&dyn Window` を引数で渡す（M-021 §5 の配置の具体化：A-017）、`Command::is_enabled` を ui の `CommandContext` で判定（M-034 §4.5 の具体化：A-018）。いずれも依存方向（ADR-001）を守るための具体化で、設計書の意図と食い違わない。実装時に M-020・M-021・M-034 の該当箇所へ注記を足す（タスクに含める）。

**Post-design re-check（Phase 1 後）**：data-model・contracts・quickstart の内容で 1〜6 を再確認し、すべて PASS。新しい依存・常駐物・書き込みは増えていない。Complexity Tracking は不要。

## Project Structure

### Documentation (this feature)

```text
specs/001-app-shell-skeleton/
├── spec.md
├── plan.md              # このファイル
├── research.md          # Phase 0（R-01〜R-12）
├── data-model.md        # Phase 1
├── quickstart.md        # Phase 1（確認手順）
├── contracts/
│   ├── keymap.md        # キー対応表・メニュー（表駆動テストの正）
│   ├── platform-ui.md   # OS 抽象のトレイトと Win32 実装の境界、perf との外部契約
│   └── perf-cli.md      # ulide-perf（E2E・測定）のコマンドライン
├── assumptions.md
├── checklists/requirements.md
└── tasks.md             # /feature-tasks で作成
```

### Source Code (repository root)

```text
Cargo.toml                    # [workspace] members=["crates/*"], exclude=["prototype"], resolver="3", [profile.release]（ADR-015）
rust-toolchain.toml           # channel="1.100.0", components=[clippy, rustfmt]
.cargo/config.toml            # +crt-static（prototype/phase0/.cargo/config.toml と同じ）

crates/
├── platform/                 # ulide-platform（std のみ、forbid(unsafe_code)）
│   └── src/
│       ├── lib.rs            # PlatformError / ErrorKind（M-020 §5 の型だけ。トレイトは ui.rs）
│       ├── ui.rs             # 幾何・Color・FontRole・KeyEvent・MouseEvent・PopupMenu・Window・Renderer・Display・WindowHandler
│       └── fake.rs           # feature="fake"：FakeWindow（無効化・後回し処理の記録）、RecordingRenderer（描画命令の記録）
├── platform-win32/           # ulide-platform-win32（unsafe はここだけ）
│   └── src/
│       ├── lib.rs            # init_process（SetDefaultDllDirectories）、fatal_message_box、Win32Display
│       ├── window.rs         # ← phase0 run()/handle_message()/with_app()/client_size()。作成・表示・wndproc・メッセージループ・後回し処理
│       ├── input.rs          # WM_KEYDOWN/SYSKEYDOWN/KEYUP・マウスの変換（DIP 換算、Alt 単独の判定は ui 側）
│       ├── render.rs         # ← phase0 DwGdi/ensure_dw_target/render_dwgdi/paint_dwgdi(band)。GdiRenderer（Renderer の実装）
│       ├── text.rs           # ← phase0 GdiTextRenderer/init_dwrite/colorref。テキスト形式とレイアウトのキャッシュ
│       ├── menu.rs           # オーナードローのポップアップ、WH_MSGFILTER による ←→
│       ├── theme.rs          # AppsUseLightTheme の読み取り、DWMWA_USE_IMMERSIVE_DARK_MODE
│       └── perf.rs           # ULIDE_PERF_READY の SetEvent、ULIDE.RenderBackend プロパティ
├── ui/                       # ulide-ui（forbid(unsafe_code)、依存は ulide-platform のみ）
│   └── src/
│       ├── lib.rs
│       ├── command.rs        # Command、name()、is_available()、is_enabled(&CommandContext)
│       ├── keymap.rs         # KeyChord、Scope、BINDINGS、lookup、MENUS（contracts/keymap.md）
│       ├── theme.rs          # Theme（LIGHT/DARK 全トークン）、resolve_theme
│       ├── messages.rs       # 画面の文言（案内文・メニュー見出し・タイトル）を集約（00_Screen_Common §3.11）
│       ├── shell.rs          # Shell：PanelState、Layout（純関数）、Area とフォーカス、paint、on_input、分割線ドラッグ
│       └── shell/menu.rs     # MenuBarState、メニューバーの描画とキー操作、PopupMenu への変換
├── app/                      # ulide-app（bin "ulide"、forbid(unsafe_code)）
│   ├── build.rs              # /MANIFEST:EMBED /MANIFESTINPUT（R-04）
│   ├── ulide.exe.manifest    # asInvoker、PerMonitorV2、activeCodePage UTF-8、comctl32 v6
│   └── src/
│       ├── main.rs           # M-001 の手順 1・2・5・6・7・9（設定・退避は後続単位）
│       └── controller.rs     # M-002 の部分集合：AppState、dispatch（View*・AppExit）、WindowHandler の実装
└── perf/                     # ulide-perf（bin "ulide-perf"、配布物外、unsafe 可）
    └── src/
        ├── main.rs           # startup / idle / e2e（contracts/perf-cli.md）
        ├── proc.rs           # 起動（ULIDE_PERF_READY）、PWS・CPU・子プロセス、終了
        ├── input.rs          # ← phase0 src/bin/latency.rs の SendInput 部分
        └── capture.rs        # GDI の画面取り込みと画素の判定、BMP 保存
```

**Structure Decision**: 00_Module_Common §1.1・§2 の crate 構成のうち、この単位で使う 4 crate と開発用の perf だけを作る（R-01、A-014）。`core`・`term`・`xtask` は、それを必要とする単位（#2・#12・#15）で追加する。テストは各 crate の `#[cfg(test)]`（純ロジック）と `crates/ui/tests/`（表駆動のキー対応）に置き、E2E は `ulide-perf e2e` で行う。

## 実装の要点（tasks への申し送り）

1. **移植元を明示する**：[research.md](research.md) R-05 の表のとおり、`prototype/phase0/src/main.rs` の dwrite-gdi 経路（`GdiTextRenderer`、`init_dwrite`、`DwGdi`、`ensure_dw_target`、`render_dwgdi`、`paint_dwgdi` の band 分岐、`run()` の起動順序、`with_app` の再入対策）を移し、計測用の分岐（d2d・gdi・trace・open・term・ime・`--report`）は持ち込まない。E2E ツールは `src/bin/latency.rs` の SendInput 部分と `measure.ps1` の手順を移す。
2. **起動順序（M-001・M-021 §4.2、M-38）**：`init_process` → テーマ決定（`apps_use_light_theme`）→ `Shell::new` → `Win32Window::create`（非表示、描画器も作成）→ `show_and_first_paint`（prerender → TRANSITIONS 無効 → `ShowWindow(SW_SHOWNORMAL)` → `UpdateWindow` → `ULIDE_PERF_READY` → TRANSITIONS を戻す）→ `run_message_loop`。COM はループを抜けた後、DLL が生きているうちに解放する。
3. **再入対策（R-07）**：`popup_menu`・`close` は後回し処理。`ShowWindow`・`SetWindowPos` 中に届く `WM_SIZE` 等はハンドラーの借用外で処理されるよう、借用は各メッセージの処理の間だけにする。
4. **描画（M-022、M-42）**：表示前の 1 枚目だけ画面 1 枚分、以降は 128 px の帯。`Renderer` の呼び出し側（Shell）は DIP で描き、帯は意識しない。全体の無効化はパネル開閉・リサイズ・フォーカス移動・メニューバーの状態変化のとき。可能なら変化した領域だけ無効化する。
5. **Alt 単独の判定**：`WM_SYSKEYDOWN(VK_MENU)` → 他のキーが来ずに `WM_SYSKEYUP(VK_MENU)` → MenuBar へ。`DefWindowProcW` に Alt を渡すとシステムメニューのモードに入るため、Alt・F10 は処理済みとして返す。Alt+F4・Alt+Space は `DefWindowProcW` へ（Alt+F4 は `WM_CLOSE` → `close_requested` → `AppExit`）。
6. **設計書の注記**：M-020（`WindowHandler` の置き場所と `&dyn Window` 引数）、M-021 §5、M-034 §4.5（`CommandContext`）に、この単位での具体化を 1〜2 行ずつ追記する（原則 VI）。
7. **E2E と測定**：`ulide-perf e2e`（E01〜E13）、`startup`（ウォーム 20 回、可能ならコールド 20 回）、`idle` を実行し、結果を `e2e-report.md` に記録する。

## Complexity Tracking

該当なし（Constitution Check に違反なし）。
