# Research: 起動・画面構成・キー操作の骨格

Phase 0 の調査結果。各項目は Decision / Rationale / Alternatives の形でまとめる。
出典の多くは `prototype/phase0/`（README.md、RESULTS.md、src/main.rs）と `docs/02_Detailed_Design/11_Module_Design/`。

## R-01 この単位で作る crate

- **Decision**: `crates/app`（ulide-app、bin `ulide`）、`crates/ui`（ulide-ui）、`crates/platform`（ulide-platform）、`crates/platform-win32`（ulide-platform-win32）、`crates/perf`（ulide-perf、配布物外の測定・E2E ツール）の 5 つだけを作る。`core`・`term`・`xtask` は作らない（ASSUMPTION A-014）。
- **Rationale**: この単位にはバッファ・タブ・設定などの判定ロジックが無く、`core` に入れるものが無い。`term` は単位 #12、`xtask`（CI 検査・配布）は単位 #15。空の crate はビルド時間とメンテナンスを増やすだけ。E2E 確認（憲章「開発フローと品質ゲート」）にはプロセス外から SendInput と画面取り込みを行う道具が必要で、その置き場は設計上 `crates/perf`（M-037）なので、最小限の範囲で先に作る。
- **Alternatives**: 8 crate をすべて空で作る（使わない crate が増えるだけ）／E2E を PowerShell スクリプトで行う（SendInput・画素の判定・PWS の取得を PowerShell から行うのは P/Invoke の塊になり、Phase 0 の Rust ツールの移植より重い）。

## R-02 依存 crate

- **Decision**: 配布物に入る依存は `windows = "0.61"`（必要な feature のみ）と `windows-core = "0.61"`（`#[implement]` で `IDWriteTextRenderer` を実装するため）だけ。`ulide-perf` も同じ 2 つのみ（serde_json 等は使わず JSON は手書き）。Phase 0 で同じ版を使い、起動 50.9 ms・メモリ約 5 MB・exe 238 KB を確認済み（ASSUMPTION A-015）。
- **Rationale**: どちらも 00_Module_Common §1.1 と M-022 §3 で採用済みの依存（MIT OR Apache-2.0、憲章 II の許可ライセンス）。新しい依存の追加ではないため BP-102 の判定記録（`docs/decisions/`）は作らない。
- **Alternatives**: 依存なし（Win32 の宣言をすべて手書き。COM の vtable 実装も手書きになり誤りやすい）／`windows-sys`（COM の `#[implement]` が無く、DirectWrite のテキストレンダラーを書けない）／より新しい `windows` の版（Phase 0 の計測の裏付けが無くなる）。

## R-03 ワークスペースとビルド設定

- **Decision**:
  - ルート `Cargo.toml`：`[workspace] members = ["crates/*"]`、`exclude = ["prototype"]`、`resolver = "3"`、`[workspace.package] edition = "2024"`、`[workspace.dependencies]` に windows / windows-core を置く。
  - `[profile.release]`：`opt-level = 3`、`lto = "fat"`、`codegen-units = 1`、`strip = true`、`panic = "unwind"`（ADR-015、ASM-106。Phase 0 の `Cargo.toml` と同一）。
  - `rust-toolchain.toml`：`channel = "1.100.0"`、`components = ["clippy", "rustfmt"]`、`targets = ["x86_64-pc-windows-msvc"]`（CON-001、ASSUMPTION A-023）。
  - `.cargo/config.toml`：`[target.x86_64-pc-windows-msvc] rustflags = ["-C", "target-feature=+crt-static"]`（Phase 0 の `.cargo/config.toml` をそのまま移す）。
- **Rationale**: `prototype/phase0` は自前の `[workspace]` を持つが、ルートで `exclude` しておかないとルートのワークスペースに巻き込まれて警告・ビルドエラーになる。
- **Alternatives**: `channel = "stable"`（再現性が無く CON-001 に反する）。

## R-04 マニフェストの埋め込み

- **Decision**: `crates/app/ulide.exe.manifest`（`asInvoker`、`dpiAwareness=PerMonitorV2`、`activeCodePage=UTF-8`、comctl32 v6 の依存）を作り、`crates/app/build.rs` で `cargo:rustc-link-arg-bin=ulide=/MANIFEST:EMBED` と `/MANIFESTINPUT:<絶対パス>` を出力して MSVC リンカーに埋め込ませる。バージョン情報リソース（.rc）は単位 #15（配布パッケージ）で加える（ASSUMPTION A-016）。
- **Rationale**: リンカーの機能だけで済み、`embed-resource` 等の依存も rc.exe も要らない。Phase 0 では `SetProcessDpiAwarenessContext` を API で呼んでいたが、製品はマニフェストで指定する（Phase 0 main.rs の `run()` 冒頭のコメントのとおり）。
- **Alternatives**: `embed-resource` crate（依存が増える）／API で DPI を設定（ウィンドウ作成前に必ず呼ぶ必要があり、UTF-8 コードページは API で設定できない）。

## R-05 移植する Phase 0 のコード

`prototype/phase0/src/main.rs` は計測用の分岐（d2d／gdi／trace／open／term／ime）を多く含む。製品へは **dwrite-gdi の帯状描画の経路だけ** を移す。

| 移植先 | 元（prototype/phase0/src/main.rs） | 変更点 |
| -- | -- | -- |
| `platform-win32/src/text.rs` | `GdiTextRenderer`（`#[implement(IDWriteTextRenderer)]`、L637〜733。`TranslateColorGlyphRun` による色の層の描画を含む）、`colorref`／`colorref_f`（L535〜545）、`init_dwrite`（L546〜565） | フォントを Consolas 固定から引数（UI は Segoe UI 9 pt＝12 DIP）に。`ja-JP` ロケールはそのまま。`clientDrawingEffect` による文字色の切り替えは後続単位（構文ハイライト）で追加し、今回は `color` フィールドを描画ごとに差し替える |
| `platform-win32/src/render.rs` | `DwGdi` 構造体（L431〜452）、`ensure_dw_target`（L859〜892）、`render_dwgdi`（L1016〜1031：表示前の 1 枚目）、`paint_dwgdi` の `band` 分岐（L1033〜1075：最初の転送で画面 1 枚分を `BitBlt` して解放 → 以降は 128 px の帯）、`row_px` の DIP→px 換算の考え方 | `draw_rows` の内容（コードの行の描画）は捨て、帯ごとに `f(&mut dyn Renderer, 帯の矩形)` を呼ぶ形にする（M-022 §4.2）。ブラシは色ごとにキャッシュ（M-022 §4.3） |
| `platform-win32/src/window.rs` | `run()`（L1943〜2073：クラス登録 → 非表示で `CreateWindowExW` → 描画初期化 → prerender → `DWMWA_TRANSITIONS_FORCEDISABLED` → `ShowWindow` → `UpdateWindow` → メッセージループ → COM を DLL が生きているうちに解放）、`handle_message` の `WM_PAINT`／`WM_ERASEBKGND`／`WM_SIZE`／`WM_DESTROY`（L1828〜1941）、`with_app` の `try_borrow_mut`（L522〜524：再入対策）、`client_size`（L735〜745） | `--show prerender+notransition` の組み合わせだけを残す（RESULTS 第 2 回の結論、M-38）。`SW_SHOW` を `SW_SHOWNORMAL` に。表示後に `DWMWA_TRANSITIONS_FORCEDISABLED` を FALSE に戻す（M-021 §4.2 手順 6）。初期サイズは作業領域の 80%（最大 1,600×1,000 DIP）を中央に（M-021 §4.1） |
| `platform-win32/src/perf.rs` | `on_paint` の最初の描画の判定（L1420〜1488 の `painted` フラグ） | `--report` の JSON 書き出しの代わりに、`ULIDE_PERF_READY` の名前付きイベントを `SetEvent`（M-06）。`SetPropW("ULIDE.RenderBackend", 1)`（M-40） |
| `perf/src/*` | `src/bin/ime.rs` の `key`（L134：SendInput 1 キー）・`private_ws`（L153：PWS の取得）・`capture`（L196：GDI の画面取り込み）・`screenshot`（L256：BMP 保存）・`ensure_foreground`（L306）・`percentile`（L124）、`src/bin/latency.rs` の `key_inputs`（L177）・`qpc`／`qpc_freq`（L29〜44）、`measure.ps1` の起動・アイドル測定の手順（WMI の代わりに API） | Desktop Duplication（D3D11/DXGI）は使わない（R-09）。percentile は最近傍順位法（M-58）に合わせる |

- **Rationale**: Phase 0 で起動・メモリ・帯の継ぎ目・ClearType を確認済みのコード。書き直すより移す方が速く、測定の裏付けも引き継げる。
- **Alternatives**: 設計書から新規に書く（同じものを再発明し、Phase 0 で踏んだ落とし穴を再び踏む：例 COM を thread_local に残すと終了コードが壊れる、L2068 のコメント）。

## R-06 OS 非依存の境界（トレイトの置き場所）

- **Decision**: `WindowHandler`（ui 側が実装する受け手）、`Window`・`Renderer`・`Display` トレイト、幾何の型（`RectDip`・`SizeDip`・`PointDip`）、`Color`、入力イベント（`KeyEvent`・`MouseEvent`）、ポップアップメニューの記述（`PopupMenu`）は `ulide-platform` の `ui.rs` に置く。`WindowHandler` の各メソッドは `win: &dyn Window` を引数に受け取る（ASSUMPTION A-017）。
- **Rationale**: `ui` は `platform-win32` に依存できない（ADR-001、00_Module_Common §3 の禁止）。M-021 §5 は `WindowHandler` を platform-win32 側の節に書いているが、実装するのは ui/app なのでトレイトは `platform` に無いと依存の向きが守れない。ハンドラーはウィンドウより先に作られるため、ウィンドウへの参照は呼び出しごとに渡すのが最も単純。
- **Alternatives**: ハンドラーに `Rc<dyn Window>` を後から注入する（初期化順の不整合を生む）。

## R-07 ウィンドウプロシージャの再入（RefCell の二重借用）

- **Decision**: ハンドラーが要求する「中でメッセージループを回す OS 呼び出し」（`TrackPopupMenuEx`、`DestroyWindow`、`SetWindowPos`、`ShowWindow`）は、ハンドラーの借用中に呼ばず、`Window` の実装が **後回しの処理（deferred action）** として積み、ウィンドウプロシージャがハンドラーの借用を外した後に実行する。ポップアップメニューの結果（選ばれたコマンド）は、実行後に改めて `handler.menu_result(...)` で渡す（ASSUMPTION A-019）。
- **Rationale**: Phase 0 は `with_app` で `try_borrow_mut` を使い、再入時は処理を捨てていた（L522）。製品ではメニューのモーダルループ中に `WM_DRAWITEM`・`WM_PAINT` が届くため、捨てると描画が欠ける。後回しにすれば二重借用も処理の欠落も起きない。
- **Alternatives**: `try_borrow_mut` で捨てる（メニュー表示中に再描画されない）／`unsafe` で生ポインタを使う（未定義動作の危険）。

## R-08 メニューバーとポップアップメニュー

- **Decision**: メニューバーは自前描画（ADR-018）。ドロップダウンは `CreatePopupMenu` ＋ `MF_OWNERDRAW` ＋ `TrackPopupMenuEx(TPM_RETURNCMD)` で、`WM_MEASUREITEM`／`WM_DRAWITEM` は platform-win32 が GDI（Segoe UI の `HFONT`、テーマの不透明色）で描く（00_Screen_Common §3.7）。メニューを開いている間だけ `SetWindowsHookExW(WH_MSGFILTER, スレッド限定)` を掛け、`MSGF_MENU` 中の ←／→ を検出したら `EndMenu` して隣のメニューを開き直す。閉じたらフックを外す（アイドル時のコスト 0）。無効項目の文字色はテーマの `line_number` 色を使う（ASSUMPTION A-020）。
- **Rationale**: 設計どおり。Win32 の単独ポップアップは ←→ で隣のメニューへ移らないため、自前のメニューバーでは MSGF_MENU のフックが標準的な方法。フックはスレッド内のみで DLL 注入ではない。
- **Alternatives**: OS 標準のメニューバー（`SetMenu`。ダーク配色にできず ADR-018 に反する）／ポップアップも自前描画（キーボード操作・アクセスキー・画面外へのはみ出しの処理を全部書くことになり重い）。

## R-09 E2E・測定ツール（ulide-perf の最小版）

- **Decision**: `crates/perf` に bin `ulide-perf` を作り、次のサブコマンドだけを持たせる（M-037 の部分集合。残りは単位 #15）。
  - `startup --runs N [--rammap <RAMMap64.exe>]`：名前付きイベントを作り `ULIDE_PERF_READY` に渡して IDE を起動。値＝`ready_qpc − t0_qpc`（M-037 §4.1）。`--rammap` があれば各回の前に `RAMMap64.exe -Et` でスタンバイリストを空にする（コールド。Phase 0 と同じ方法、管理者権限が必要）。無ければウォーム。
  - `idle`：READY から 10 秒後を起点に 60 秒間、1 秒ごとに `GetProcessMemoryInfo`（`PROCESS_MEMORY_COUNTERS_EX2.PrivateWorkingSetSize`）の最大値と、`GetProcessTimes` の差 ÷（60 秒 × 論理 CPU 数）を出す（ASM-081）。子プロセスの数（Toolhelp スナップショットで親 PID が IDE のもの）も出す（AC-001）。
  - `e2e`：IDE を起動し、`SendInput` でキーを送り、画面を GDI で取り込んで（`GetDC(NULL)` → `BitBlt` → `GetDIBits`）、レイアウトから求めた座標の画素の色でパネルの開閉・幅の変化・メニューの表示・フォーカス枠を判定する。結果は JSON（手書き）で標準出力へ。必要なら `--shots <dir>` で BMP を保存。
- **Rationale**: 憲章の E2E 方式（SendInput ＋ 画面取り込み ＋ プロセスの計測値）。機能の判定は「どの色の領域がどこにあるか」で足り、Desktop Duplication（提示時刻の取得が要る入力遅延の測定、単位 #2）は不要。PWS は WMI より API の方が軽く依存も無い（ASSUMPTION A-021）。
- **Alternatives**: Playwright（ブラウザ専用で使えない、憲章で禁止）／Desktop Duplication（D3D11・DXGI の feature が要り、機能判定には過剰）／`NtSetSystemInformation` でスタンバイリストを破棄（M-037 の最終形。権限の扱いを含めて単位 #15 で実装）。

## R-10 コマンドの有効・無効の判定の置き場所

- **Decision**: `ui` に `CommandContext`（タブの有無、読み取り専用、ワークスペースの有無、ツリーの選択、ターミナルの起動状態）を置き、`Command::is_enabled(&CommandContext)` で判定する。この単位では、中身のあるコマンドを `Command::is_available()`（`ViewToggleTree`、`ViewToggleTerminal`、`ViewFocusNext`／`Prev`、`ViewResizePanel`、`AppExit` だけ `true`）で表し、`is_enabled` は `is_available() && 状況の条件` とする。後続単位はコマンドを実装したときに `is_available` の腕を足す（ASSUMPTION A-018）。
- **Rationale**: M-034 §4.5 は `&AppState` を受けるが、`AppState` は app（M-002）にあり、ui から参照すると循環する。判定に要る情報だけを ui の型にすれば向きが守れ、表駆動テストもしやすい。
- **Alternatives**: `AppState` を ui に移す（core の状態まで ui が持つことになり層が崩れる）。

## R-11 パニックの扱い

- **Decision**: ウィンドウプロシージャから呼ぶハンドラーを `std::panic::catch_unwind` で囲み、捕まえたら `std::process::abort()`（M-021 §6）。エラーログへの記録（M-001 §4.3、M-015）は単位 #11 で加える（ASSUMPTION A-024）。
- **Rationale**: `extern "system"` の境界をまたいで巻き戻すと未定義動作になる。ログ機能が無い今は abort だけで十分。

## R-12 起動予算・メモリ予算の使い方（憲章 I）

| 区間（03 §6.2） | 予算 | Phase 0 実測（コールド empty） | この単位で増えるもの |
| -- | --: | --: | -- |
| プロセス生成〜main | 25 ms | 20.2 ms | なし（新しい DLL は advapi32 の `RegGetValueW` のみ。user32/gdi32/dwrite/dwmapi は Phase 0 と同じ） |
| 設定の読み込み | 3 ms | — | 使わない（単位 #13） |
| ウィンドウ生成 | 10 ms | 4.2 ms | クラス登録・作業領域の取得（`MonitorFromPoint`・`GetMonitorInfoW`）：< 1 ms |
| DWrite の初期化 | 5 ms | 1.0 ms | UI フォント 1 書体（Segoe UI）の `IDWriteTextFormat` のみ |
| 1 枚目の描画 | 10 ms | 0.9 ms | 枠（矩形 10 個程度）と短い文字列 10 個程度のレイアウト：数 ms |
| 表示・アクティブ化 | 35 ms | 24.6 ms | なし |
| 予備 | 12 ms | — | Shell・Controller・テーマの初期化（メモリ確保のみ、< 1 ms） |

- メモリ：描画基盤（帯のメモリ DC：1920 幅で約 1 MB）＋ DWrite ＋ UI のレイアウト（数十個、推定 < 100 KB）。Phase 0 の dwrite-gdi は約 5 MB。予算 30 MB に対し 10 MB 以下を見込む。
- アイドル：タイマー 0、描画 0（WM_PAINT は無効化時だけ）。Phase 0 で 0.000〜0.006%。
- exe：Phase 0 第 4 回の 238 KB 相当（ropey・vte を含まない）。予算 10 MB。
