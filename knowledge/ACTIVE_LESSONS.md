# Active Lessons

Compact index of lessons that must still influence implementation and completion checks.
Route this file through quality-context.cjs; open reports only when DETAIL_REQUIRED is yes.

## Entries

<!-- lesson:repeated-operation-pws-growth-check-volatile-cache-keys-cost-estimates-and-heap-type:start -->
- [INC-20261204-001: 操作を繰り返すと IDE の PWS が増え続ける（変わり続ける文字列のレイアウトキャッシュと、従来ヒープの確保済みの増加）](./2026-12-04-pws-growth-status-cursor-layout-cache-and-legacy-heap.md)
  - Severity: high
  - Related paths: crates/ui/src/shell.rs, crates/app/src/controller.rs, crates/platform/src/ui.rs, crates/platform/src/fake.rs, crates/platform-win32/src/text.rs, crates/ui/src/overlays/find_bar.rs, crates/ui/src/overlays/quick_open.rs, crates/app/ulide.exe.manifest, crates/perf/src/soak.rs
  - Applies: 画面に出す文字列が頻繁に変わる部品（行・列、件数、進捗）を足すとき、レイアウトやグリフのキャッシュの推定コストを決める・変えるとき、または長時間試験（soak）で操作の繰り返しに比例して PWS が増えるとき
  - Lesson: 頻繁に変わる文字列を文字列キーのレイアウトキャッシュに入れない（枠 1 つを使い回すか、キャッシュしない描画にする）。推定コストは文字数だけでなく代替フォント（日本語・絵文字）を含めて実測で確かめる。使用中の量が一定で確保済みだけが増えるなら、従来ヒープの性質を疑い、マニフェストの heapType=SegmentHeap を試す。
  - Preflight: 頻繁に変わる文字列を描く部品を足すときは、その文字列をキャッシュに入れない（枠の使い回し／transient）設計にし、レイアウトの推定コストを日本語の文字列でも実測して決める
  - Gate: ulide-perf soak --minutes 3 が比 ≤ 1.10 で合格し、termperf TM7 のエディタ入力の対照（100 打鍵）が +0.5 MB 以内である証拠
  - Detection: ulide-perf soak（L1：比 ≤ 1.10）と termperf TM7 の対照。text.rs の単体テスト（fallback_fonts_add_to_the_cost_estimate）、shell.rs の単体テスト（shaped_status_cursor_reuses_one_slot_and_reshapes_only_on_change）
  - Recurrence: 1
  - Prevention level: 3
  - Promotion condition: 別の変わり続ける文字列（件数・進捗・タイトル）で同じ増加が再発したとき、文字列キーのキャッシュへ入れる経路を限定する（描画 API の既定を transient にする）
  - Promotion candidate: UI の draw_text に渡す文字列の種類（固定ラベル／変わる値）を型で分けるか、soak を CI の週次に加えて検出を自動化する（perf.yml は設定済み）
<!-- lesson:repeated-operation-pws-growth-check-volatile-cache-keys-cost-estimates-and-heap-type:end -->

<!-- lesson:latency-measurement-must-verify-samples-reached-target:start -->
- [INC-20261203-005: 入力遅延の測定（TM10）で打鍵がエディタの監視領域に届かず、測定が無効なまま数値が出る](./2026-12-03-latency-probe-keystrokes-not-reaching-editor.md)
  - Severity: medium
  - Related paths: crates/perf/src/termperf.rs, crates/perf/src/latency.rs, crates/perf/src/input.rs, specs/013-integrated-terminal/contracts/perf-cli.md
  - Applies: SendInput で打鍵して遅延を測る測定ツールを書く・条件を足すとき（パネルの表示・フォーカスの移動・レイアウトの変更を伴う準備があるとき）
  - Lesson: 遅延の測定は、打鍵が意図した場所に届き画面に出たこと（failures が 0）を毎回確かめ、1 件でも出なかった標本があれば測定を無効にする。準備でレイアウトやフォーカスが変わったら、監視領域を決める前に位置を取り直す。
  - Preflight: 測定の準備でフォーカス・レイアウトが変わる条件を足すとき、フォーカスの巡回順と、準備後のカーソルや監視領域の位置を確かめる
  - Gate: 全ての条件で failures が 0 で、termperf TM10 が pass:true になっている証拠
  - Detection: termperf TM10 が、どの条件でも画面に出なかった標本（failures）があるとエラーにする。latency.rs の setup で監視領域を取り直す
  - Recurrence: 1
  - Prevention level: 3
  - Promotion condition: 別の測定（findperf・paintprof など）で同じ無効な標本が出たとき、failures の確認を共通の処理にする
  - Promotion candidate: latency 系の測定に共通の「failures が 0」の判定を入れる
<!-- lesson:latency-measurement-must-verify-samples-reached-target:end -->

<!-- lesson:paint-by-bounding-rect-of-split-invalid-region-repaints-gap:start -->
- [INC-20261203-004: 離れた 2 か所の無効化で間にあるターミナルの行まで描き直され、エディタの入力が遅くなる](./2026-12-03-partial-repaint-bounding-rect-redraws-terminal-rows.md)
  - Severity: medium
  - Related paths: crates/platform-win32/src/render.rs, crates/platform-win32/src/window.rs, docs/02_Detailed_Design/11_Module_Design/M-022_win32_render.md
  - Applies: WM_PAINT の描画範囲・帯描画・無効化の矩形の扱いを変えるとき、または複数の領域（エディタとステータスバーとパネル）が同時に無効になる画面を作るとき
  - Lesson: 無効領域が離れた複数の矩形になるとき、rcPaint（外接矩形）で描画範囲を切ると間の領域まで描き直す。GetUpdateRgn で領域を取り、帯ごとに帯と無効領域の重なりだけを描く。
  - Preflight: 描画の範囲を決めるコードは、無効領域が複数の矩形のとき（COMPLEXREGION）に間の領域を描かないことを確かめる
  - Gate: ターミナル表示中のエディタの入力で 1 打鍵あたりの整形行数が未起動と同じ（描画プロファイル）で、termperf TM10 が合格している証拠
  - Detection: ulide-perf termperf（TM10）。描画ログ ULIDE_PERF_PAINT_LOG の bands・shaped の数
  - Recurrence: 1
  - Prevention level: 3
  - Promotion condition: 別のパネルの追加で同じ過剰な描き直しが再発したとき、複数矩形の無効化を使った描画の単体テストを足す
  - Promotion candidate: render.rs の帯と無効領域の交差の計算の単体テスト、または 1 打鍵あたりの shaped 行数の上限を見る E2E
<!-- lesson:paint-by-bounding-rect-of-split-invalid-region-repaints-gap:end -->

<!-- lesson:many-small-allocations-are-not-returned-to-os-use-large-chunks:start -->
- [INC-20261203-003: スクロールバックを閉じても IDE のメモリが戻らない（小さな確保の残留とレイアウトキャッシュの費用漏れ）](./2026-12-03-scrollback-small-allocations-not-returned-to-os.md)
  - Severity: high
  - Related paths: crates/term/src/scrollback.rs, crates/term/src/grid.rs, crates/term/src/session.rs, crates/ui/src/terminal_view.rs, crates/platform-win32/src/text.rs, crates/perf/src/termperf.rs
  - Applies: 数万個の小さな確保を長く保持して後でまとめて解放する構造（履歴・バッファ・キャッシュ）を作る・直すとき、またはキャッシュのキーや費用の計算を変えるとき
  - Lesson: Windows のヒープは小さな確保を解放しても OS へ返さないことがあり、1 MiB 以上の確保は直接返る。大きな塊にまとめて詰め、閉じるときに塊ごと返す。キャッシュのキーは出力の通し番号ではなく表示位置にし、費用には色の範囲なども足す。
  - Preflight: メモリを返す要件（閉じた後に元へ戻る）がある構造は、確保の単位を大きな塊にし、解放後の PWS を実測する計画を立てる
  - Gate: termperf TM6（色付き 10,000 行 ≤ 3 MB、1 文字ごとの色 ≤ 12 MB、閉じた後 +0.5 MB 以内）の合格の証拠
  - Detection: ulide-perf termperf（TM6）と scrollback.rs・text.rs の単体テスト
  - Recurrence: 1
  - Prevention level: 3
  - Promotion condition: 別の履歴・バッファ（ターミナル以外）でも解放後の残留が出たとき、共通の塊の確保の仕組みにまとめる
  - Promotion candidate: 解放後の PWS を見る測定を TM6 以外の履歴にも足す
<!-- lesson:many-small-allocations-are-not-returned-to-os-use-large-chunks:end -->

<!-- lesson:conpty-owns-alt-screen-test-output-after-return:start -->
- [INC-20261203-002: ConPTY の代替画面（?1049）の中で出した出力が画面に残らない](./2026-12-03-conpty-alt-screen-output-not-preserved.md)
  - Severity: low
  - Related paths: crates/perf/src/termchild.rs, crates/perf/src/e2e_term.rs, specs/013-integrated-terminal/contracts/perf-cli.md
  - Applies: ConPTY 経由のターミナルで代替画面（ESC\[?1049h/l）や画面の復元を伴う出力の E2E・試験用プログラムを書くとき
  - Lesson: 代替画面は ConPTY 自身が扱い、戻すときに元の画面を描き直すため、代替画面の中の出力は表示に残らない。IDE の VT 実装の不具合と決めつけず、判定したい出力は代替画面から戻した後に出す。
  - Preflight: 代替画面や画面の復元を含むテスト出力を設計するとき、ConPTY が元の画面を描き直すことを前提に、確認したい出力の位置（戻した後）を決める
  - Gate: E250（termchild unsupported の後の行が OK、クリップボード・タイトル不変）が合格している証拠
  - Detection: ulide-perf e2e --only terminal の E250
  - Recurrence: 1
  - Prevention level: 2
  - Promotion condition: 代替画面を使う別のテスト（E2E・termchild の新しい種類）で同じ消え方に再び当たったとき
  - Promotion candidate: termchild の出力規約（確認したい出力は代替画面から戻した後）を contracts/perf-cli.md のチェックリストにして新しい種類を足すときに確認する
<!-- lesson:conpty-owns-alt-screen-test-output-after-return:end -->

<!-- lesson:inherited-process-state-must-be-reset-before-spawning-child:start -->
- [INC-20261203-001: 統合ターミナルで Ctrl+C が効かない（Ctrl+C 無視の印がシェルへ引き継がれる）](./2026-12-03-inherited-ctrl-c-ignore-flag-blocks-shell-interrupt.md)
  - Severity: medium
  - Related paths: crates/platform-win32/src/pty.rs, crates/perf/src/e2e_term.rs
  - Applies: 子プロセス（シェル等）を起動するコードを書く・直すとき、特に測定ツールやランチャー経由で起動された場合の挙動を確かめるとき
  - Lesson: 親プロセスの Ctrl+C 無視状態（SetConsoleCtrlHandler(NULL,TRUE) 相当）は子へ引き継がれる。子を作る前に自分で明示的に解除し、起動元の状態に頼らない。
  - Preflight: 子プロセスを起動する前に、親から引き継ぐ状態（Ctrl+C 無視・環境変数・ハンドル）を明示的に初期化しているか確認する
  - Gate: 測定ツール（ulide-perf）経由で起動した IDE でも E263（ping 中の Ctrl+C でプロンプトへ戻る）が合格している証拠
  - Detection: ulide-perf e2e --only terminal の E263（ツールから IDE を起動するため、無視の印つきで起動された状態を毎回再現する）
  - Recurrence: 1
  - Prevention level: 3
  - Promotion condition: 別の子プロセス起動経路（別のシェル・補助プロセス）で同じ継承の問題が再発したとき、子の起動を 1 か所にまとめて初期化を強制する
  - Promotion candidate: 子プロセスの起動を 1 つの関数にまとめ、その関数の単体テストか E2E で引き継ぎ状態の解除を検査する
<!-- lesson:inherited-process-state-must-be-reset-before-spawning-child:end -->

