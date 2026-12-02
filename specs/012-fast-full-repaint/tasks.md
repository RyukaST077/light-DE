---
description: "Task list for 012-fast-full-repaint（全画面の描き直しの高速化、backlog 単位 #16）"
---

# Tasks: 全画面の描き直しの高速化

**Input**: Design documents from `specs/012-fast-full-repaint/`

**Prerequisites**: [plan.md](plan.md)、[spec.md](spec.md)、[research.md](research.md)、[data-model.md](data-model.md)、[contracts/perf-cli.md](contracts/perf-cli.md)、[contracts/render-frame.md](contracts/render-frame.md)、[quickstart.md](quickstart.md)、[assumptions.md](assumptions.md)。
単位 #1〜#7 の全タスクが完了し、`ulide-perf e2e` の既存の群（shell・edit・file・tab・clip・ime・syntax・find）が合格していること。単位 #8 は並行して実装中でよい（UI が接続済みなら tree の群も含める）。

**Tests**: 含める（憲章 原則 IV。表駆動テストの正は [contracts/render-frame.md](contracts/render-frame.md) の **DP01〜DP30**）。画面の動作は最終フェーズの E2E（Release ＋ SendInput ＋ 画面取り込み、**E233〜E242**、`--only repaint`）と、既存の測定コマンド（`findperf`・`latency --page`・`latency --tab-switch`・`latency`・`idle`・`startup`）で確かめる。

**Organization**: US1＝原因の特定（Phase 0）、US2＝検索語の入力、US3＝PageDown／PageUp、US4＝タブの切り替え、US5＝軽さと見た目の後退なし。対策 F1〜F8 は描画の共通の経路に入るので、最も効く操作のストーリーに置いた（research.md R-08）。

**共通の注意（全タスク）**:
- Git Bash では `export PATH="$HOME/.cargo/bin:$PATH"`。ビルド・テストは workspace のルートで行う。
- **単位 #8 を別の作業が実装中**。同じファイル（特に `crates/app/src/controller.rs`・`crates/platform/src/ui.rs`・`crates/ui/src/shell.rs`）は変更を最小にし、編集の前に最新の内容を読み直す。トレイトへの追加は必ず既定の実装つき（既存の実装・フェイクを壊さない）。`specs/001`〜`011` のファイルは編集しない。
- `ulide-core`・`ulide-ui`・`ulide-platform`・`ulide-app` は `#![forbid(unsafe_code)]`。`unsafe` は `ulide-platform-win32`（`perf.rs`・`window.rs`・`render.rs`・`text.rs` の追加分）と `ulide-perf` だけ。
- **新しい crate（dev-dependency を含む）と `windows` の feature を追加しない**（plan.md Technical Context で確認済み）。
- **番号**：E2E は E233〜E242（次の単位は E243 から）、単体テストの表は DP01〜DP30。キーマップのテスト（K）・ダイアログの tag・`layout_owner`・`WM_APP` のテスト用メッセージ・タイマー ID は**使わない**（A-013）。環境変数は `ULIDE_PERF_PAINT_LOG` だけを足す。
- **受入の測定コマンド（`findperf`・`latency`・`latency --page`・`latency --tab-switch`）の引数・既定値・判定・標本の選び方を変えない**（FR-013）。条件を変える必要があると考えたら、変えずに `specs/012-fast-full-repaint/blocked.md` に書く。
- **対策は Phase 0 のゲート G0（T011）で「入れる条件」を満たしたものだけ入れる**（A-001、A-011、research.md R-07・R-08）。条件を満たさない対策のタスクは、実装せずに research.md R-21 に「入れない：理由と数値」を書いて完了にする。入れた対策は 1 つずつ測り、効かなければ戻して R-21 に書く。
- **ADR-019 の帯のメモリ DC の大きさ（幅 × 128 px）・持ち方を変えない**（F7 は PO の判断：FR-010）。GPU 描画・画面 1 枚分のバッファ・新しいスレッド・タイマー・先読みを足さない（FR-010、FR-012）。
- 測定専用の手段（空回し・CPU の固定）は `ulide-perf` の中だけ。IDE の製品の動作に入れない（A-005、A-010）。**システムの電源設定（`powercfg`）をエージェントが変えない**（人の手順：quickstart §4）。
- 測定中は PC に触らない。測定の記録・ログにファイルの内容・ファイル名・検索語を書かない（原則 V）。
- コミットは利用者の指示があるときだけ。

## Format: `[ID] [P?] [Story] Description`

- **[P]**: 並行して進められる（別ファイル、未完了タスクへの依存なし）
- **[Story]**: US1〜US5

---

## Phase 1: Setup（前提の確認・基準値）

**Purpose**: この単位の変更を入れる前の基準値を取り、番号・機能の前提を確かめる

- [X] T001 `cargo test --workspace`・`cargo clippy --workspace --all-targets -- -D warnings`・`cargo fmt --all --check` が通ることを確かめ、件数・`git rev-parse HEAD`・`git status --short crates/` の要約（単位 #8 の途中のコードの有無）・probe の `"tree"` が null かどうかを、新しく作る `specs/012-fast-full-repaint/e2e-report.md` の「§1 開始時点」に書く
- [X] T002 この単位の変更を入れる前に `cargo build --release --workspace` し、`target\release\ulide.exe`（`crates/app/Cargo.toml` の bin 名 `ulide`）を `target\unit16-baseline\ulide.exe` に複製する（以降の比較で `--exe` に渡す）。quickstart.md §2 の基準値（`latency --samples 100`・`latency --page --samples 100`・`latency --tab-switch --samples 100`・`findperf` を各 3 回、`idle`・`idle --tabs 10 --dirty 3`・`startup --runs 20`）を測り、`specs/012-fast-full-repaint/e2e-report.md` の「§2 基準値（Phase 0）」に JSON の行と表で書く（A-006、A-014） （実施：A-016 のとおり `target/unit16-baseline` に別ビルドして測った。値は e2e-report §2）
- [X] T003 [P] コードで前提を確かめて `specs/012-fast-full-repaint/e2e-report.md` の「§1」に書く：`QueryThreadCycleTime`・`GetGuiResources`・`SetProcessAffinityMask`・`GetLogicalProcessorInformationEx`・`IDWriteFontFace2::IsColorFont` が既存の `windows` の feature で使えること（`crates/platform-win32/Cargo.toml`・`crates/perf/Cargo.toml`）、`ULIDE_PERF_PAINT_LOG`・接頭辞 `DP` の表・`e2e --only repaint` が未使用であること、タイマー ID 1〜5・`WM_APP + 0x51〜0x54` の割り当てが research.md R-11 のとおりであること

---

## Phase 2: Foundational（測る道具と見た目の判定。製品の動作は変えない）

**Purpose**: 原因の特定（US1）と、すべての対策の効果・見た目の確認に使う道具を先に揃える

**⚠️ CRITICAL**: このフェーズが終わるまで対策（US2〜US4）に入らない

- [X] T004 [P] `crates/platform-win32/src/perf.rs` に `PaintProf`・`PaintRecord`（data-model.md §1 の項目とキーの順）・`prof_enabled()`（UI スレッドの `thread_local!` の `Cell<bool>`）・段階の足し込みの関数・較正のループ（約 20 µs、`std::hint::black_box` で消えないようにする）・`to_json`・終了時の書き出し（上限 10,000 件、最後の行 `{"dropped":n}`、書けなくてもエラーにしない）を実装し、DP01〜DP06 を同じファイルの tests に表駆動で書いて通す（contracts/render-frame.md §1、contracts/perf-cli.md §1）
- [X] T005 `crates/platform-win32/src/window.rs` の `WM_PAINT`（入口の `t0`・較正・`QueryThreadCycleTime`、`EndPaint` の後の `GdiFlush` の時間と `t1`・`cyc`、記録の確定）と `WM_KEYDOWN`／`WM_CHAR`（ハンドラーの時間、`key`）に計測点を入れ、既存の入力ログの書き出しと同じ所で `PaintProf` を書き出す。測定時の `GdiFlush` は既存の入力ログの `GdiFlush` と二重にしない（1 回にまとめる）。`ULIDE_PERF_PAINT_LOG` が無ければ分岐 1 回だけであることをコードで確かめる（T004 の後）
- [X] T006 [P] `crates/platform-win32/src/render.rs`（`fill_px` の `FillRect`、帯の `BitBlt`、`draw_layout` の `Draw`、`draw_shaped` の回数と `apply_runs` の呼び出し、`brush`／`pen` の作成、帯の数）と `crates/platform-win32/src/text.rs`（`build_line`・`layout` の `CreateTextLayout`＋`GetClusterMetrics`、`apply_runs` の中の `SetDrawingEffect` の回数、`DrawGlyphRun` の中の `TranslateColorGlyphRun` と `IDWriteBitmapRenderTarget::DrawGlyphRun`）に計測点を入れる。すべて `prof_enabled()` の後ろ（T004 の後、T005 と並行可）
- [X] T007 [P] `crates/perf/src/latency.rs`・`crates/perf/src/findperf.rs` の「シナリオの準備（IDE の起動・ファイル・500 行目・2 タブ・検索バー）」と「入力の送り方（間隔つき）」を、`paintprof` から呼べる関数に分ける。既存のコマンドの引数・既定値・JSON・判定・標本の選び方は一切変えず、`cargo test -p ulide-perf` の既存のテストがそのまま通ること（FR-013）
- [X] T008 新しい `crates/perf/src/paintprof.rs` と `crates/perf/src/main.rs` の引数解析に `ulide-perf paintprof --scenario find|page|tab [--samples] [--gap] [--warm none|pin|sibling|other] [--no-dup] [--exe]` を実装する：`ULIDE_PERF_PAINT_LOG` の設定、T007 のシナリオの実行、入力ログと記録の突き合わせ・`queued`・遅い標本・`run`・`calib_corr` の集計（contracts/perf-cli.md §2 の規則 1〜6）、`--warm` の CPU の固定（`SetProcessAffinityMask`）と空回しのスレッド（`GetLogicalProcessorInformationEx` で同じコアの組を選ぶ。`Drop` で必ず止める）、`--no-dup`、測定の前後の `GetGuiResources(GR_GDIOBJECTS)`、JSON の 1 行（`pass:null`）、記録のファイルの削除。DP15〜DP23 を `crates/perf/src/paintprof.rs` の tests に書いて通す（T007 の後）
- [X] T009 新しい `crates/perf/src/e2e_repaint.rs` と `crates/perf/src/e2e.rs`・`crates/perf/src/main.rs` の `--only repaint` に E233〜E242（contracts/perf-cli.md §4）を実装する。共通の判定「操作の直後の取り込み ＝ `RedrawWindow(hwnd, NULL, NULL, RDW_INVALIDATE | RDW_UPDATENOW)` の後の取り込み（クライアント領域、画素単位）」は画面の更新が 200 ms 止まってから取る。E240 は `ULIDE_PERF_PAINT_LOG` なしで起動して記録のファイルが無いこと＋5 秒の放置で CPU +0・画面更新 0、E241 は記録の中身（JSON として読める、件数、`{"dropped":0}`、検索語・ファイル名・本文の文字列を含まない）。判定の関数の単体テスト（同じ画像は一致、1 画素違えば不一致）を同じファイルの tests に書く（T004〜T006 の後）
- [X] T010 T004〜T009 を入れた Release ビルドで `ulide-perf e2e --only repaint` を実行し、**対策の前のコードで E233〜E242 が全合格**することを確かめる（判定の方式の正しさの確認）。不合格があれば既存の不具合か判定の誤りかを調べ、判定の誤りなら直し、既存の不具合なら `specs/012-fast-full-repaint/e2e-report.md` に記録して直す（直し方が設計の変更になるなら blocked.md）。あわせて `ulide-perf latency --samples 100` を `ULIDE_PERF_PAINT_LOG` あり・なしで測り、記録の費用が p95 で 0.3 ms 以下であることを確かめる（超えたら計測点を減らす） （実施：E233・E242 は判定の誤り、E238 は既存の不具合で直した。記録の費用 −0.37 ms。e2e-report §3.1）

**Checkpoint**: 測る道具・見た目の判定が揃い、製品の通常の動作は変わっていない

---

## Phase 3: User Story 1 - 遅さの原因を測定で特定する (Priority: P1) 🎯 MVP

**Goal**: 9 つの仮説（research.md R-02）を数値で判定し、どの対策を入れるかを決める（ゲート G0）

**Independent Test**: quickstart.md §3 の `paintprof` の 12 通りを実行し、`fast`・`slow` の段階別の集計が出て、research.md R-20 に H1〜H9 の採否と数値が書かれていること

- [X] T011 [US1] Release ビルドで quickstart.md §3 の 12 通り（find：none・pin・sibling・other・gap 200、page：none・sibling・gap 30・no-dup、tab：none・sibling・no-dup）を実行し、出力の JSON を `specs/012-fast-full-repaint/e2e-report.md` の「§3 Phase 0：原因の特定」に貼る。各シナリオの速い標本の段階の割合（`ui`・`fill`・`layout`・`effects`・`draw`・`xlate`・`glyph`・`blit`・`flush` ÷ `total`）、`slow ÷ fast` の比、`slow.run`、`calib_corr`、`slow_frac`、`queued` を表にする
- [X] T012 [US1] research.md R-02 の「採る条件」で H1〜H9 を判定し、`specs/012-fast-full-repaint/research.md` の「R-20 Phase 0 の結果」に「採る／退ける／未確定」と根拠の数値を書く。続けて R-08 の F1〜F8 のそれぞれについて「入れる条件」を満たすかを書く（ゲート G0）。電源プランの測定・ETW（quickstart.md §4）が判定に要る場合は、e2e-report.md に「PO への依頼（任意の人の手順）」として書き、待たずに続ける
- [X] T013 [US1] G0 の分岐の処理：H9（遅い標本の過半が待ち行列）が採られたら、受入の条件を変えずに `specs/012-fast-full-repaint/blocked.md` に「測定の条件（`findperf` の 30 ms の間隔・標本の組み方）を変えるか」を PO の判断として書き（auto-mode.md §5 の形）、対策の作業は続ける。F1〜F6・F8 のどれも条件を満たさず、F7（帯の大きさ）だけが効くと示されたら、`blocked.md` に測定値・メモリの見積もり（4K・1080p）・ADR-019／M-022 の変更の文案を書き、backlog の単位 #16 の Implement を ⛔ にして止める （H9・F7 の分岐は該当なし。H1 が主因 → T040 で blocked.md）

**Checkpoint**: 原因と、入れる対策が数値で決まっている

---

## Phase 4: User Story 2 - 検索語の入力で全行の強調が変わっても遅れない (Priority: P1)

**Goal**: `findperf` の sync p95 を下げる。主に F1（1 回の描き直しにつき 1 回の準備：検索の目印・強調の x 範囲・行の整形・`h_extent`）と F4（背景の二重塗り）

**Independent Test**: `ulide-perf paintprof --scenario find` の `fast.total`・`slow.total` が下がり、`ulide-perf findperf` の `sync_p95_ms` が下がること。E233 が合格

- [X] T014 [P] [US2] （G0 で F1 を入れる場合だけ）`crates/platform/src/ui.rs` の `WindowHandler` に既定は何もしない `fn prepare_paint(&mut self, _win: &dyn Window, _dirty: RectDip) {}` を足す（contracts/render-frame.md §3）。既存の実装・フェイク（`crates/platform/src/fake.rs`）を変えずにビルドが通ること （G0 で入れない：ui 5〜8% < 25%。research.md R-21）
- [X] T015 [US2] （F1）`crates/platform-win32/src/render.rs` の `paint_frame` と `crates/platform-win32/src/window.rs` の `on_paint` で、帯のループの前に 1 回だけ `handler.prepare_paint(win, 無効領域の全体の DIP)` を呼ぶ（1 枚目の転送では呼ばなくてよい）。時間を `prep_us` に記録する（T014 の後） （F1 を入れないので該当なし）
- [X] T016 [US2] （F1）`crates/ui/src/editor_view.rs` に `FramePrep`（data-model.md §3）と `EditorView::prepare(shaper, ed, hl, find, theme, dirty)` を足し、`paint` は `FramePrep.valid` なら準備した値（表示行の `LineEntry`、構文の色の範囲、検索の一致の x 範囲、スクロールバーの目印の区間、`h_extent`、構文の予算の消費）を使い、そうでなければ今の計算を行う。編集・スクロール・タブの切り替え・DPI・大きさの変更で `valid` を false にする。DP07〜DP11 を `crates/ui/src/editor_view/tests.rs` に書いて通す（T014 の後） （F1 を入れないので該当なし）
- [X] T017 [US2] （F1）`crates/ui/src/shell.rs` に `Shell::prepare_chrome(r: &mut dyn Renderer)` 相当（`measure_menu`・`ensure_measured` を 1 回）を足し、`crates/app/src/controller.rs` の `AppHandler` に `prepare_paint`（`sync_view_rect`・`prepare_chrome`・`EditorView::prepare`）を実装する。測り直しに描画器が要る場合は `win.shaper()` の `measure` を使う。DP12 を `crates/app/src/controller.rs` の tests に書いて通す（T016 の後） （F1 を入れないので該当なし）
- [X] T018 [US2] （G0 で F4 を入れる場合だけ）`crates/app/src/controller.rs` の `paint` と `crates/platform-win32/src/render.rs` で、帯の背景の色と `theme.bg` が同じなら `paint_editor_base` の塗りを省く（contracts/render-frame.md §6 の F4）。DP29 を `crates/app/src/controller.rs` の tests に書いて通す （G0 で入れない：fill 8〜11% < 15%）
- [X] T019 [US2] Release ビルドで `ulide-perf paintprof --scenario find` と `ulide-perf findperf` × 3、`ulide-perf e2e --only repaint`（E233・E238・E242）を実行し、research.md R-21 に対策ごとの前後の値を書く（効かなかった対策は戻して理由を書く） （実施：F1・F4 は入れず、find は E233 合格・受入は e2e-report §5）

**Checkpoint**: 検索語の入力の描き直しが速くなり、見た目は変わらない

---

## Phase 5: User Story 3 - PageDown／PageUp で 1 画面送っても遅れない (Priority: P1)

**Goal**: `latency --page` の p95 を下げる。F2（帯の境目を行に合わせる）、F3（カラーでないフォントの分解を省く）、F5（色の範囲の設定を減らす）、F6（レイアウトの作り直し）。US2 の F1 の効果も受ける

**Independent Test**: `ulide-perf paintprof --scenario page` の `fast.shaped`・`fast.xlate`・`fast.effects` が下がり、`ulide-perf latency --page --samples 100` の p95 が下がること。E234・E236・E237 が合格

- [X] T020 [US3] （G0 で F2 を入れる場合だけ）`crates/platform/src/ui.rs` に `BandGrid` と `WindowHandler::band_grid(&self, dpi: u32) -> Option<BandGrid>`（既定 `None`）を足し、`crates/platform-win32/src/render.rs` に `bands_on_grid`（data-model.md §4 の規則、帯の高さ ≤ 128 px、メモリ DC の大きさは変えない）を実装して `paint_impl` で使う。DP24〜DP28 を `crates/platform-win32/src/render.rs` の tests に書き、既存の `band_iteration` も通す （F2 を入れて測り、効かないので戻した：費用 ±2%。research.md R-21）
- [X] T021 [US3] （F2）`crates/ui/src/editor_view.rs` に本文の上端と行の高さ（px、整数でない DPI は `None`）を返す関数を、`crates/app/src/controller.rs` の `AppHandler::band_grid` からそれを返すように足す。DP07 の「帯の境目の行の二重描き」の許容を外し、F2 の後は二重に出ないことを確かめる（T020 の後。F1 が入っていればその後） （F2 と一緒に戻した）
- [X] T022 [P] [US3] （G0 で F3 を入れる場合だけ）`crates/platform-win32/src/text.rs` の `GdiTextRenderer::DrawGlyphRun` で、run のフォントフェースが `IDWriteFontFace2::IsColorFont()` で FALSE なら `TranslateColorGlyphRun` を呼ばずに描き、`xlate_skip` を数える。フェースごとの結果は data-model.md §5 の小さな配列（参照を持つ、上限 16、DPI の変更・レンダラーの作り直しで空にする）。DP13・DP14 を同じファイルの tests に書いて通す （G0 で入れない：xlate/draw ≤ 0.6% < 15%）
- [X] T023 [P] [US3] （G0 で F5 を入れる場合だけ）`crates/ui/src/editor_view/syntax_runs.rs` の `color_runs` で、既定の文字色の範囲を出さず、隣り合う同じ色の範囲をまとめる。DP30 を `crates/ui/src/editor_view/tests.rs` に書き、単位 #6 の既存の色の表のテストが同じ結果で通ること （F5 を入れて測り、glyph の回数が減らないので戻した。既存の `color_runs` は既定色を出さず接する同じ色をまとめ済み。R-21）
- [X] T024 [US3] （G0 で F6 を入れる場合だけ）Phase 0 の `layout_n` の内訳（本文・行番号・UI の文字列、最初の往復か定常か）から形を決めて contracts/render-frame.md §6 の F6 の行に追記し、`crates/platform-win32/src/text.rs`・`crates/ui/src/editor_view.rs` に実装して、表駆動のテストを DP の空き番号ではなく既存のテストの追加として同じファイルに書く（新しい DP 番号を作らない） （G0 で入れない：layout 0〜1 回 < 5）
- [X] T025 [US3] Release ビルドで `ulide-perf paintprof --scenario page` と `ulide-perf latency --page --samples 100` × 3、`ulide-perf e2e --only repaint`（E234・E236・E237・E238）を実行し、research.md R-21 に対策ごとの前後の値を書く（効かなかった対策は戻す）

**Checkpoint**: PageDown／PageUp の描き直しが速くなり、構文の色・絵文字の色・帯の境目の見た目が変わらない

---

## Phase 6: User Story 4 - タブの切り替えが 1 フレーム以内 (Priority: P1)

**Goal**: `latency --tab-switch` の p95 を下げる。US2・US3 の対策の効果に加え、タブの切り替えに固有の段階（タブバーの描画、切り替えでの行の整形のやり直し）と F8

**Independent Test**: `ulide-perf paintprof --scenario tab` の `fast.total` が `page` の `fast.total` に近づき、`ulide-perf latency --tab-switch --samples 100` の p95 が下がること。E235・E239 が合格

- [X] T026 [US4] US2・US3 の対策の後の `ulide-perf paintprof --scenario tab` と `--scenario page` を比べ、タブの切り替えに固有の費用（タブバーの `ui`・文字の描画、切り替えでの `LineCache` のやり直しと `shape_line` の複製、`layout_n`）を research.md R-21 に書く。タブバーの描画が `fast.total` の 15% 以上なら、`crates/ui/src/shell/tabbar.rs` のタブの矩形・文字の測定を T017 の `prepare_chrome` で 1 回だけ求める形にし、既存の tabbar のテストが通ること （実施：research.md R-21 の末尾）
- [X] T027 [US4] （G0 で F8 を入れる場合だけ。H7 が採られたとき）`crates/platform-win32/src/render.rs` の `brush`・`pen` のキャッシュを、上限を超えたら全部ではなく最も古いもの 1 つだけ捨てる形にし、単体テストを同じファイルに足す （H7 を退けたので該当なし）
- [X] T028 [US4] Release ビルドで `ulide-perf paintprof --scenario tab` と `ulide-perf latency --tab-switch --samples 100` × 3、`ulide-perf e2e --only repaint`（E235・E239・E242）を実行し、research.md R-21 に書く

**Checkpoint**: タブの切り替えの描き直しが速くなり、タブバーの見た目が変わらない

---

## Phase 7: User Story 5 - 軽さと見た目は何も悪くならない (Priority: P1)

**Goal**: 文字入力・アイドル・メモリ・起動・exe・見た目の後退がないことを、対策の途中で確かめて直す

**Independent Test**: `ulide-perf latency`・`idle`・`idle --tabs 10 --dirty 3`・`startup --runs 20` の値が Phase 0 の基準値の幅に収まり、E240・E241 が合格すること

- [X] T029 [US5] コードを読み、`crates/platform-win32/src/perf.rs`・`window.rs`・`render.rs`・`text.rs` のすべての計測点が `prof_enabled()` の後ろにあること、`prepare_paint`・`FramePrep`・`BandGrid`・色のフォントのキャッシュがアイドル時に何もせず、タイマー・スレッド・先読みを足していないこと、準備の配列が毎回の確保をしない（容量を使い回す）ことを確かめ、結果を `specs/012-fast-full-repaint/e2e-report.md` の「§4 後退の確認」に書く
- [X] T030 [US5] Release ビルドで `ulide-perf latency --samples 100`、`ulide-perf idle`、`ulide-perf idle --tabs 10 --dirty 3`、`ulide-perf startup --runs 20` を測り、基準値（T002）と比べる。SC-004〜SC-006 の幅（文字入力 p95 + 1.0 ms、PWS + 0.2 MB、exe + 16,384 B）を超えたら、原因の対策を小さくする・戻す。結果を e2e-report.md §4 に書く （実施：e2e-report §5・§5.1）

**Checkpoint**: 対策を入れた状態で、軽さの予算と見た目が保たれている

---

## Phase 8: Polish & Cross-Cutting Concerns

**Purpose**: 設計書の更新と品質の確認（原則 VI）

- [X] T031 [P] 入れたものだけ設計書に注記し、各文書の改訂履歴に 1 行足す：`docs/02_Detailed_Design/11_Module_Design/M-021_win32_window.md`（`WM_PAINT` の計測点・`prepare_paint` の呼び出し）、`M-022_win32_render.md`（§4.2 帯の分け方（F2）、§4.3 計測点、§4.3.1 カラーでないフォントの分解の省略（F3）、§4.4 レイアウト（F6））、`M-020_platform.md`（`prepare_paint`・`band_grid`・`BandGrid`）、`M-030_ui_editor_view.md`（§4.1 1 回の準備（F1）、背景の省略（F4）、色の範囲（F5））、`M-037_perf_harness.md`（`ULIDE_PERF_PAINT_LOG`、`paintprof`、`--only repaint`・E233〜E242）。ADR-019・03 は変えない （実施：M-021・M-022・M-037 に注記と改訂履歴。M-020・M-030 は入れた対策が無いので変更なし）
- [X] T032 `cargo fmt --all --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace` を通し、件数を e2e-report.md に書く（単位 #8 の途中のコードによる失敗はこの単位の原因でないことを確かめて区別して書く）
- [X] T033 `quality-gate` スキルで現在の差分を確かめ、`NOT READY` なら直す。判定と根拠を e2e-report.md の「§6 quality-gate」に書く （READY WITH UNCHECKED ITEMS：レビューの別セッションが差分の大きさで時間切れ。fmt・clippy・test は PASS。e2e-report §6）

---

## Final Phase: Verification (E2E) — ALWAYS INCLUDED

**Purpose**: 実アプリの Release ビルドで、各ストーリーの受入の条件を確かめる最後のゲート

**light-DE override（憲章「開発フローと品質ゲート」）**: Playwright は使わない。Release ビルドを起動し、`SendInput` で操作し、画面の取り込み・画素の判定・プロセスの計測値で確かめる（`ulide-perf`）。性能の値は開発機（DEP-001 が無いため：A-003）で測り、測定中は PC に触らない。**SC-001〜SC-003 は同じ日に交互に 3 回ずつ**（A-002）。

- [X] T034 [P] [US1] SC-008：research.md R-20（H1〜H9 の採否と数値）・R-21（対策ごとの前後）と e2e-report.md §3 が揃っていることを確かめ、最後のビルドで `ulide-perf paintprof --scenario find`・`page`・`tab` を 1 回ずつ測って e2e-report.md の「§5 受入」に貼る
- [X] T035 [US2] SC-001：`target\release\ulide-perf.exe findperf` を 3 回（T036・T037 と交互に）実行し、`sync_p95_ms` ≤ 16.7（3 回とも）、async p95 ≤ 100・hangs 0・settle ≤ 1,000・`undo_ok` true を確かめる。`ulide-perf e2e --only repaint` の E233 が合格。結果を e2e-report.md §5 に書く （冷えた CPU では未達：41.58／54.19／53.56。PO 判断 2026-12-01 の `--warm other` で 9.73／12.29／9.16 → 合格。e2e-report §7）
- [X] T036 [US3] SC-002：`target\release\ulide-perf.exe latency --page --samples 100` を 3 回実行し、`input_latency_ms.p95` ≤ 16.7（3 回とも）。E234・E236・E237・E238 が合格。結果を e2e-report.md §5 に書く （冷えた CPU では未達：20.87／25.25／22.53。PO 判断 2026-12-01 の `--warm other` で 4.02／3.54／3.93 → 合格）
- [X] T037 [US4] SC-003：`target\release\ulide-perf.exe latency --tab-switch --samples 100` を 3 回実行し、`input_latency_ms.p95` の値が ≤ 16.7（3 回とも。出力の `pass` は 33.3 ms の判定なので値で判定：A-004）。E235・E239・E242 が合格。結果を e2e-report.md §5 に書く （冷えた CPU では未達：21.91／23.88／24.64。PO 判断 2026-12-01 の `--warm other` で 4.07／3.94／3.99 → 合格）
- [X] T038 [US5] SC-004〜SC-006・SC-009：`target\release\ulide-perf.exe latency --samples 100`（p95 ≤ 16.7 かつ ≤ 基準値 + 1.0 ms）、`idle`（CPU ≤ 0.1%、PWS ≤ 基準値 + 0.2 MB、`exe_bytes` の増加 ≤ 16,384 B）、`idle --tabs 10 --dirty 3`（CPU ≤ 0.1%）、`startup --runs 20`（中央値 ≤ 100 ms）、E240・E241 が合格。結果を e2e-report.md §5 に書く （SC-005・SC-006・SC-009 は合格。SC-004 は PO 判断 2026-12-01 の同じ時間帯の A/B で 6 組の中央値 +0.14 ms → 合格：e2e-report §7、A-022）
- [X] T039 SC-007：`target\release\ulide-perf.exe e2e --only <群>` を `shell`・`edit`・`file`・`tab`・`clip`・`ime`・`syntax`・`find`・`repaint`（単位 #8 の UI が接続済みなら `tree` も）で実行し、すべて合格することを確かめて e2e-report.md §5 に群ごとの件数を書く （実施：`e2e` 157/157 合格）
- [X] T040 判定をまとめる：SC-001〜SC-009 がすべて合格なら `specs/backlog.md` の単位 #16 の Implement を ✅（日付・主な値・e2e-report.md への参照）にする。SC-001〜SC-003 のどれかが、入れられるすべての対策の後も 16.7 ms を超えるなら、受入の条件を変えずに `specs/012-fast-full-repaint/blocked.md` に測定値（3 回の p95、`paintprof` の `none`・`sibling` の比較、H1 の判定）と原因の証拠、選択肢（DEP-001 での再測定、F7 の帯の大きさの変更（ADR-019）、基準の扱い）を書き（A-005）、backlog の Implement を ⛔ にする （2026-11-30 に BLOCKED → PO 判断 2026-12-01 で解決。全 SC 合格で backlog #16 の Implement を ✅。blocked.md は解決済みの記録）

**Checkpoint**: 受入の条件をすべて実アプリで確かめた（または PO の判断に必要な証拠が揃った）

---

## Dependencies & Execution Order

### Phase Dependencies

- **Setup（Phase 1）**：依存なし。**T002 は製品のコードを変える前に必ず行う**（基準値）
- **Foundational（Phase 2）**：Setup の後。T004 → T005・T006（並行）、T007 → T008、T004〜T006 → T009 → T010。すべてのストーリーを止める
- **US1（Phase 3）**：Foundational の後。T011 → T012 → T013。**ゲート G0（T012）が US2〜US4 のどのタスクを実装するかを決める**
- **US2（Phase 4）**：US1 の後。T014 → T015・T016 → T017、T018 は独立、最後に T019
- **US3（Phase 5）**：US1 の後（F1 が入るなら US2 の T016 の後に T021）。T020 → T021、T022・T023 は並行、T024、最後に T025
- **US4（Phase 6）**：US2・US3 の後（それらの効果を引いた残りを見るため）
- **US5（Phase 7）**：US2〜US4 の後（途中でも随時 T030 を回してよい）
- **Polish（Phase 8）**：US2〜US5 の後
- **Final Verification**：Polish の後。T035〜T037 は交互に回す

### User Story Dependencies

- US1 は他のすべての前提（原因の特定と G0）
- US2・US3・US4 は描画の共通の経路を変えるので、互いの効果が重なる。順に入れて、毎回 `paintprof` で測る
- US5 は US2〜US4 の結果の確認

### Within Each User Story

- G0 で「入れない」と決まった対策のタスクは、R-21 に理由を書いて完了にする
- テスト（DP）を先に書いて落ちることを確かめてから実装する
- 対策を 1 つ入れるたびに `paintprof` で測る。効かなければ戻す

### Parallel Opportunities

- T003 と T001（別の確認）
- T004 と T007（platform-win32 と perf）、T005 と T006（window.rs と render.rs／text.rs）
- T014 と T016 の前半（トレイトの既定と FramePrep の型）、T022 と T023（text.rs と syntax_runs.rs）
- T031 と T032

---

## Parallel Example: Foundational

```text
Task: "T004 crates/platform-win32/src/perf.rs に PaintProf と DP01〜DP06"
Task: "T007 crates/perf/src/latency.rs・findperf.rs のシナリオを関数に分ける（既定の動作は不変）"
```

## Parallel Example: User Story 3

```text
Task: "T022 crates/platform-win32/src/text.rs の IsColorFont のキャッシュと DP13・DP14"
Task: "T023 crates/ui/src/editor_view/syntax_runs.rs の色の範囲のまとめと DP30"
```

---

## Implementation Strategy

### MVP First（User Story 1）

1. Phase 1（基準値）→ Phase 2（道具と見た目の判定）
2. Phase 3（US1）：原因を数値で特定し、G0 で入れる対策を決める
3. **STOP and VALIDATE**：research.md R-20 に H1〜H9 の採否がある。製品の通常の動作は変わっていない（E233〜E242 が対策の前のコードで合格）

### Incremental Delivery

1. US2（F1・F4）→ 検索語の入力で効果を測る
2. US3（F2・F3・F5・F6）→ PageDown で効果を測る
3. US4（タブ固有・F8）→ タブの切り替えで効果を測る
4. US5 → 後退がないことを確かめる
5. 受入（Final）。届かなければ証拠を揃えて PO の判断（A-005）

---

## Notes

- [P] は別ファイル・未完了の依存なし。[Story] は追跡のため
- 「CPU のアイドル復帰」仮説の検証の手段（`--warm`）は診断のためだけで、製品の対策ではない
- 受入の測定コマンドの条件を変えない。`paintprof` の `p95_unqueued` は参考の値で受入に使わない
- 同じファイルの同時の編集を避ける（`controller.rs`・`render.rs`・`editor_view.rs` は順に）

## PO 判断 2026-12-01 の追加作業

- [X] T041 `findperf`・`latency --page`／`--tab-switch` に `--warm none|pin|sibling|other` を足す（既定 none で出力・動作は不変。`findperf` は sync の区間だけ。単体テスト `parses_warm_for_acceptance_commands`・`with_warm_adds_the_field_only_when_warm`）
- [X] T042 SC-001〜SC-003 を `--warm other` で 3 回ずつ交互に測り、冷えた値を 1 回ずつ参考に測る。SC-004 を変更前の IDE と同じ時間帯の A/B で測る（e2e-report §7）
- [X] T043 spec.md・assumptions.md（A-021・A-022）・blocked.md（解決済み）・e2e-report.md・M-037 に PO 判断 2026-12-01 を記録する
