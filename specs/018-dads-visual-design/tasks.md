# Tasks: デジタル庁デザインシステムに沿った見た目

**Input**: `specs/018-dads-visual-design/`（plan.md、spec.md、research.md、data-model.md、contracts/theme.md、quickstart.md）
**Tests**: SC-003・SC-004 が自動の検査を求めるので、配色の検査を先に書く。描画の単体テストは各タスクに含める。最終確認は、ブラウザーの UI が無いため Playwright ではなく `ulide-perf e2e`（実アプリの操作と画素の判定）で行う。
**色・太さ・位置の正**: `contracts/theme.md`（以下「契約」）。

> **中止（2026-12-07）**：PO が配色を不採用にし、残りも行わないと決めたため、T003〜T005 の変更は元に戻した。T008〜T010 は残した。T011 以降は行わない。

## Phase 1: Setup（比較の基準）

- [X] T001 `quality-preflight` で描画・E2E・測定に関する過去の失敗を確かめ、該当する点を `specs/018-dads-visual-design/e2e-report.md`（新規）に書く
- [X] T002 タグ `v0.2.0` をリポジトリの外の作業ツリーに取り出し、`ulide.exe` と `ulide-perf.exe` を Release でビルドする。場所・commit・exe のバイト数・測定する機械が基準機かどうかを `specs/018-dads-visual-design/e2e-report.md` に書く

## Phase 2: Foundational（配色。全ストーリーの前提）

- [X] T003 配色の検査を `crates/ui/src/theme.rs` のテストに書く：(1) ターミナルの 16 色を除く全トークンが DADS のパレットにある (2) 契約 §2 の全組み合わせが下限以上（検索の一致の背景を含む） (3) 構文の 5 色が互いに違う。パレットの一覧はテストだけに置く。今の値で失敗することを確かめる
- [X] T004 `crates/ui/src/theme.rs` の `LIGHT`・`DARK` を契約 §1 の値に替え、`FOCUS_RING_OUTER`・`FOCUS_RING_INNER` を足す。T003 を合格させ、値を直接書いている既存のテスト（`crates/ui/src/theme.rs`、`crates/ui/src/editor_view/tests.rs` ほか）を直す
- [X] T005 [P] `crates/perf/src/capture.rs` の `LIGHT`・`DARK` と、`crates/perf/src/e2e_syntax.rs` の構文の色を契約 §1 に合わせ、値を書いているテスト（`crates/perf/src/dpi.rs` を含む）を直す

**Checkpoint**: 色だけが変わった状態。`cargo test --workspace` が合格

## Phase 3: US1 見た目を変えても軽さが変わらない (P1)

**Goal**: 変更の前後を同じ条件で比べられるようにし、遅くなる変更を早く見つける
**Independent Test**: quickstart §2 の A・B・A の比較

- [X] T006 [US1] quickstart §2 の項目で 0.2.0 同士を測り、ばらつきを `specs/018-dads-visual-design/e2e-report.md` に書く。管理者権限が無ければコールド起動を「未測定」と書き、T030 で測る
- [X] T007 [US1] 色だけを変えた版を quickstart §2 の手順で 1 組測り、`specs/018-dads-visual-design/e2e-report.md` に書く。描画の量は同じなので、差が出たら測り方を先に調べる

## Phase 4: US2 どの文字も読みやすい (P1) 🎯 MVP

**Goal**: 全部の文字と目印が基準のコントラストで見え、色だけに頼らない
**Independent Test**: T003 の検査と、検索の目印・誤りの表示の単体テスト

- [X] T008 [P] [US2] 縦のつまみを左 2 DIP 空けて描く。`vthumb` の矩形（当たり判定）は変えない（`crates/ui/src/editor_view.rs`、research R-07）
- [X] T009 [P] [US2] 行へ移動の誤りの文言を `error` の色にする（`crates/ui/src/overlays/goto_line.rs`、FR-005）
- [X] T010 [US2] 未保存・競合・読み取り専用・一致なし・警告の各表示に記号か文言があることを `crates/ui/src/shell.rs`・`crates/ui/src/shell/tabbar.rs`・`crates/ui/src/overlays/find_bar.rs` で確かめ、足りない単体テストを足す（FR-006）

## Phase 5: US3 全体が DADS の見た目でそろう (P2)

**Goal**: 選択・重なり・境目の示し方を全領域でそろえる
**Independent Test**: 記録用の描画器で、契約 §3 の色・太さ・位置を確かめる

- [ ] T011 [P] [US3] 選択中のタブの上辺に `focus_border` 3 DIP の線を描き、ツールチップの枠を `line_number` にする。一部だけ見えるタブでは見える幅に収める（`crates/ui/src/shell/tabbar.rs`）
- [ ] T012 [P] [US3] ツリーの選択行の左端に `focus_border` 3 DIP の線を描き、ツールチップの枠を `line_number` にする。展開の記号に重ならないこと（`crates/ui/src/tree_view.rs`）
- [ ] T013 [US3] ファイル名検索と行へ移動の影と `SHADOW` を消し、外枠を `line_number` にする。ファイル名検索の選択行の左端に 3 DIP の線を描く（`crates/ui/src/overlays/quick_open.rs`、`crates/ui/src/overlays/goto_line.rs`。T009 の後）
- [ ] T014 [P] [US3] 分割線の中央に `line_number` 1 DIP の線を描く（縦・横の両方。`crates/ui/src/shell.rs`）
- [ ] T015 [US3] `MenuStyle` に `accent` を足し（`crates/platform/src/ui.rs`）、メニューの選択項目の左端に 3 DIP の線を描く（`crates/platform-win32/src/menu.rs`。ブラシはメニューを閉じるときに解放する）。`MenuStyle` を作っている `crates/platform-win32/examples/` も直す
- [ ] T016 [US3] `crates/ui/src/shell/menu.rs` で `accent` に `focus_border` を渡し、開いている・選択中の見出しの下辺に 2 DIP の線を描く（T015 の後）

## Phase 6: US4 キーボードの操作位置がひと目で分かる (P2)

**Goal**: 入力欄とボタンは黄と黒の二重の枠、領域は青い枠
**Independent Test**: 検索バーの全部品にフォーカスを移し、枠が 1 つだけ付くこと

- [ ] T017 [US4] 内側に黒 2 DIP・黄 1 DIP を描く共通の関数を `crates/ui/src/overlays/text_input.rs` に作り、フォーカスのある `TextInput` で使う。文字・選択・キャレットが枠に重ならないよう範囲を調整し、小さい矩形でもはみ出さないことをテストする
- [ ] T018 [US4] 検索バーのボタンのフォーカスに同じ枠を使う。`Aa` のオンは青い枠のまま。一致なしは契約 §3 の優先順にする（`crates/ui/src/overlays/find_bar.rs`）
- [ ] T019 [US4] ファイル名検索・行へ移動・ツリーの名前の入力で二重の枠が出ること、領域の枠が `focus_border` 1 DIP のままであることを単体テストで確かめる（`crates/ui/src/overlays/quick_open.rs`、`crates/ui/src/overlays/goto_line.rs`、`crates/ui/src/tree_view.rs`、`crates/ui/src/shell.rs`。T012・T013 の後）

## Phase 7: Polish

- [ ] T020 既存の E2E の判定を新しい表示に合わせる。青の画素を数える判定は枠の位置に絞り、タブや選択行の線で誤って合格しないようにする（`crates/perf/src/e2e.rs`・`e2e_find.rs`・`e2e_tree.rs`・`e2e_ops.rs`・`e2e_term.rs`・`e2e_tab.rs`・`e2e_repaint.rs`）
- [ ] T021 [P] design-tokens の MIT の全文（Copyright (c) 2023 デジタル庁）を `about.hbs` の本文部に足し、出典と「デジタル庁の製品ではない」旨を `xtask/package/README.txt` に書く（research R-09）。生成した `THIRD_PARTY_LICENSES.txt` に入ることを確かめる
- [ ] T022 [P] plan.md「設計書の改訂」の一覧を `docs/01_Project_Design/`・`docs/02_Detailed_Design/` に反映する（PO 承認 2026-12-07）
- [ ] T023 `cargo xtask ci` に合格し、exe の増加が 16,384 B 以下であることを `specs/018-dads-visual-design/e2e-report.md` に書く

## Phase 8: Final Verification（`ulide-perf e2e`）

- [ ] T024 [US3] 群 `theme` を `crates/perf/src/e2e_theme.rs`（新規）に作って `e2e --only theme` で実行できるようにし、E317（タブの線が移る）を書く
- [ ] T025 [US4] E318（F6 で領域の青い枠が移る）と E319（検索バーの二重の枠が Tab で移る）を `crates/perf/src/e2e_theme.rs` に書く
- [ ] T026 [US2] E320（ファイル名検索・行へ移動に影が無く枠がある、行へ移動の誤りが赤い）を `crates/perf/src/e2e_theme.rs` に書く
- [ ] T027 [US3] E321（ライトとダークの切り替えで全領域が変わる）を `crates/perf/src/e2e_theme.rs` に書く。利用者の設定ファイルは既存の仕組みで退避して戻す
- [ ] T028 [US1] E322（60 秒放置して描き直し 0 回）を `crates/perf/src/e2e_theme.rs` に書く
- [ ] T029 `ulide-perf e2e` の全群を実行し、全合格を `specs/018-dads-visual-design/e2e-report.md` に書く
- [ ] T030 [US1] 基準機で quickstart §2 の比較を 5 組と正式測定を行い、`specs/018-dads-visual-design/e2e-report.md` に書く。不合格なら原因の変更を軽くするか外し、測り直す（コールド起動は管理者権限が要る）
- [ ] T031 quickstart §3 の 6 通りの画面を撮り、PO が見た目を確かめる。ダークの黒い周りの採否を含め、結果を `specs/018-dads-visual-design/e2e-report.md` に書く
- [ ] T032 `quality-gate` で READY を確かめ、`specs/backlog.md` の #18 の Implement に結果を書く

## Dependencies

- Setup → Foundational → US1 の基準の測定（T006・T007）→ US2 → US3 → US4 → Polish → Final。
- T007 は T004・T005 だけが入った状態で測る。T008 以降を先に入れない。
- US2・US3・US4 は別々に確かめられるが、`goto_line.rs`・`quick_open.rs`・`tree_view.rs` を共有するので順に進める。
- T031 で色を変えたら、T003 の検査・T005 の写し・T022 の設計書・T029 をやり直す。

## Parallel Example

- Foundational：T004 と T005
- US2：T008 と T009
- US3：T011・T012・T014
- Polish：T021 と T022

測定と E2E は画面とキー入力を使うので、ほかの作業と同時に行わない。

## Implementation Strategy

1. MVP は Phase 1〜4（配色とコントラスト）。ここで画面を 1 度見れば、ダークの印象を早く判断できる。
2. US3・US4 で線と枠を足す。
3. 性能の合否は T030 で決める。満たさない見た目は採らない。
