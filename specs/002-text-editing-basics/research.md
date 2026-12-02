# Research: テキスト編集の基本（単位 #2）

Phase 0。spec の Technical Context の未決事項と、設計書（M-004〜006、M-030、M-020〜022）を単位 #1 の合意済みの境界（`specs/001-app-shell-skeleton/contracts/platform-ui.md`）に載せるための決定。
番号は R-01〜。各項目は Decision／Rationale／Alternatives の順。

## R-01 crate 構成：`crates/core`（ulide-core）を新設する

- **Decision**: `crates/core`（パッケージ名 `ulide-core`、`#![forbid(unsafe_code)]`、OS・GUI に依存しない）を作り、`buffer.rs`（M-004）・`undo.rs`（M-005）・`editor.rs`（M-006）を置く。エディタの表示（M-030）は `crates/ui/src/editor_view.rs`（＋ `editor_view/line_cache.rs`）に置く。依存の向きは `app → ui → core`、`app → core`（AppState が EditorState を持つ）、`ui → platform`。
- **Rationale**: 00_Module_Common §2 の配置どおり。編集の判定ロジック（NFR-019 の「編集バッファの操作」）を GUI なしで表駆動テストできる（原則 IV）。単位 #1 は core を作っていない（単位 #1 plan の Structure Decision）。
- **Alternatives**: ui に buffer を置く（原則 IV の層分けに反する）／tabs（M-010）まで作る（単位 #4 の範囲）。

## R-02 外部依存：`ropey` 1.6.1 と `unicode-segmentation` 1.12

- **Decision**: `ulide-core` に `ropey = { version = "1.6.1", default-features = false, features = ["simd"] }` と `unicode-segmentation = "1.12"` を加える。どちらも 00_Module_Common §1.1 の「配布物に入る外部依存」、03 §8 の依存表、TBL-007 に記載済みで、ADR-006（rope）で採用済み。新しい判定記録（BP-102）は要らないが、auto モードの規則に従い assumptions に記録する（A-015、A-016）。
  - `default-features = false`：`unicode_lines`・`cr_lines` を外し、LF だけを行区切りにする（CR 単独・NEL・LS・PS で行を分けない：M-004 §2、SCR-001 §2.3）。`simd` は行数・位置変換の速さのために残す。
- **Rationale**: Phase 0 第 5 回で ropey 1.6.1 は 10 MB の rope 構築を含めて NFR-007 の予算内（`prototype/phase0/src/open.rs`）。unicode-segmentation は拡張書記素クラスタ（ASM-063）と単語境界（S-25）の標準実装で、自前実装（UAX #29 の表を持つ）より小さく正確。ライセンスは MIT／MIT OR Apache-2.0（原則 II の許可リスト内）。
- **Alternatives**: 依存なし（自前のギャップバッファ＋自前の書記素判定：UAX #29 の表と絵文字の規則を自前で持つことになり、テスト・保守が重い。ADR-006 で却下済み）／DirectWrite のクラスタだけで境界を決める（core が OS に依存する：原則 IV に反する。R-05 参照）。
- **影響の見積もり**: exe +約 150〜250 KB（ropey ＋ 書記素・単語の表）。起動時は空の rope を 1 つ作るだけ（< 0.1 ms）。メモリは 1,000 行で < 0.2 MB（03 §6.2「テキスト 1 MB」の枠）。

## R-03 位置の単位と書記素・単語の境界

- **Decision**: core の位置はすべて UTF-8 のバイトオフセット（M-004 §4.3）。書記素の境界は `unicode_segmentation::GraphemeCursor` を rope のチャンク列に対して使う（ropey の公式の例 `graphemes_iter` と同じ方法）。単語の境界は、対象行（`RopeSlice`）を取り出して `split_word_bound_indices` で求める。
  - CRLF は UAX #29 の GB3 で 1 つの書記素になる（M-004 §4.5 の「CRLF は 1 つの境界」を追加の処理なしで満たす）。
  - 列（ステータスバーの「列」）＝行頭から位置までの書記素の数 ＋ 1。
  - Ctrl+→：現在位置より後ろで、空白でない区間（単語・記号）の **始まり** へ。行末では次の行頭へ。Ctrl+←：現在位置より前で、空白でない区間の始まりへ。行頭では前の行末へ。Ctrl+BackSpace／Delete は同じ位置まで削除する。ダブルクリックはクリック位置を含む区間（空白の区間なら空白の連続）を選ぶ（A-007：独自規則なし）。
- **Rationale**: rope 全体を走査しない（M-004 §4.5、NFR-005）。チャンク単位の `GraphemeCursor` は 1 回の移動で触るのが前後のチャンク（最大 ~1 KB）だけ。
- **Alternatives**: 行全体を `String` にしてから境界を求める（長い行で毎回コピー：4 MB の行で数 ms）／文字（char）単位で移動（AC-051 に不合格）。

## R-04 Undo の 1 操作（M-005、仮置き M-07）

- **Decision**: M-005 §4.1 のとおり。`record(edit, kind, now, cursor_before)` が「直前の操作が `open`、同じ `kind`（`Type`／`DeleteBack`／`DeleteForward`）、位置が連続、1 秒以内、挿入に改行なし」を満たすときだけまとめる。`seal()` は移動・クリック・`EditCmd` 以外のコマンド・Undo／Redo の後に呼ぶ。改行（自動インデント込み）と選択範囲の置き換え入力は `begin_group`／`end_group` で 1 操作。上限 `UNDO_LIMIT = 10_000` を超えたら `VecDeque::pop_front`。時刻は呼び出し側が `Instant` を渡す（テストでは任意の時刻を注入できる）。
- **Rationale**: 設計書の決定表をそのまま表駆動テストにできる（SC-003）。Op は差分だけを持つため、10,000 操作でもメモリは入力量に比例（NFR-012）。
- **Alternatives**: バイト数での上限（BRL-008 は操作数で定義）／スナップショット型 Undo（rope の O(1) 複製は可能だが、まとめ方の判定と Redo の扱いが複雑）。

## R-05 テキストの整形・当たり判定を ui から使う方法（`TextShaper`）

- **Decision**: platform に `TextShaper` トレイトを追加し、`Window::shaper(&self) -> &dyn TextShaper` で **描画の外でも** 使えるようにする（マウスのクリック・上下移動・横スクロールの計算は `paint` の外で起きる）。`shape_line(key, text, font) -> ShapedLine` は DirectWrite の `IDWriteTextLayout` を作ってキャッシュ（M-022 §4.4 の LRU、上限 4 MB：M-11）に入れ、**クラスタの境界ごとの x 座標の表（`stops`）と行の幅** を返す。描画は `Renderer::draw_shaped(handle, origin, runs)`（色の範囲付き）で行う。
  - ui は `stops` だけで、カーソルの x・選択の左右端・クリック位置 → 書記素境界の変換（二分探索）を行う。DirectWrite のクラスタ（`GetClusterMetrics`）と UAX #29 の書記素が食い違う場合（合字など。Cascadia Mono は合字なし）は、書記素境界が含まれる DirectWrite のクラスタの左端に寄せる。
  - 実装は `platform-win32/src/text.rs`：`GdiRenderer` とレイアウトのキャッシュを `Rc<RefCell<TextCache>>` で共有し、`shaper()` は描画中でも使える（`paint` 中は Renderer と同じキャッシュを借りる。同時に可変借用しないよう、`draw_shaped` は描く直前に `IDWriteTextLayout` の参照を複製（COM の AddRef）してから借用を外す）。
  - テストでは `FakeShaper`（1 文字 = 8 DIP、全角は 16 DIP、`stops` を規則で作る）に差し替え、ui のカーソル位置・選択の描画命令を GUI なしで確かめる。
- **Rationale**: M-020 の `Renderer` に `layout`／`hit_test_point` がある設計の意図（描画と当たり判定に同じレイアウトを使う）を守りつつ、単位 #1 の「measure は paint の中だけ」の制約を外す。`stops` を ui に返すことで、当たり判定・選択の矩形計算が純粋なロジックになり、COM の呼び出し回数も 1 行 1 回（`GetClusterMetrics`）に減る。Phase 0 の `text_x`（`HitTestTextPosition` を位置ごとに呼ぶ）より軽い。
- **Alternatives**: (a) paint の中で測った値だけを保持して使う（クリック位置の行がまだ描かれていない・End で横スクロールが要る場合に、描画を 2 回に分ける必要がある）／(b) `HitTestPoint`／`HitTestTextPosition` を毎回 COM で呼ぶ（上下移動・選択の描画で呼び出しが増える）／(c) 等幅を前提に「桁数 × 文字幅」で計算（全角・絵文字・代替フォントで AC-051 に不合格）。

## R-06 表示用の行テキストと長い行（M-030 §4.2、S-06、S-09、M-49）

- **Decision**: `LineCache` が行ごとに「表示用テキスト」を作る。
  - タブ：`'\t'` のまま渡し、エディタのテキスト形式に `SetIncrementalTabStop(4 × 半角の幅)` を設定する（表示幅 4 桁：S-06。DirectWrite がタブ位置を計算するので位置の対応表は不要）。
  - タブ以外の C0（0x01〜0x1F）・0x7F・単独の CR・NUL：U+2400 台の記号（`0x7F` は U+2421）へ置き換え、元のバイト位置 ↔ 表示上の位置の対応表を持つ（その行に該当文字があるときだけ作る）。
  - 長い行（4,096 バイト超）：表示位置（横スクロール量）の前後 1,024 バイト（書記素境界に合わせる）だけを整形する。窓の左端の x は「窓より前の文字数（`byte_to_char` の差：O(log n)）× 半角の幅」で近似する（ASSUMPTION A-014）。近似のため、全角を含む長い行では横スクロールの位置が実際の字幅とずれることがあるが、カーソル・選択は窓の中の `stops` で正しく描く。
  - キャッシュ：キーは `(line_index, line_revision)`、表示行 ± 64 行まで保持（M-030 §4.2）。編集で変わった行・フォント／DPI の変更で無効化。
- **Rationale**: 03 §6.2「長い行は表示範囲だけレイアウト」、NFR-009。窓の左端の正確な x を求めるには窓より前を全部整形する必要があり、1 MB の行では入力ごとに数十 ms かかる。
- **Alternatives**: 窓の前を全部整形（遅い）／`unicode-width` で全角を 2 桁と数える（配布物の依存に入っていない：00_Module_Common §1.1 では term 用。core に追加するには BP-102 が要る）。

## R-07 DPI の追従（FR-041、M-021、M-022 §4.5）

- **Decision**: `WM_DPICHANGED` で (1) `Window` が保持する DPI を `wParam` の値に更新（`dpi()` はこの値を返す）→ (2) 推奨矩形へ `SetWindowPos`（`SWP_NOZORDER | SWP_NOACTIVATE`）→ (3) `GdiRenderer::set_dpi`（`SetPixelsPerDip`、描画パラメータの作り直し、レイアウトのキャッシュを空に）→ (4) `WindowHandler::dpi_changed(dpi)`（ui：エディタのフォントの行高・数字の幅を取り直し、`LineCache` を空にする。先頭行・カーソル・選択はそのまま）→ (5) 全体を無効化。`SetWindowPos` の中で届く `WM_SIZE` は単位 #1 の再入対策（借用は各メッセージの処理の間だけ）でそのまま処理する。
  - フォントの大きさは DIP（pt × 96 / 72）で持ち、物理ピクセルへの換算は `SetPixelsPerDip` に任せる（pt × DPI / 72 と同じ：00_Screen_Common §3.4）。行の高さは DirectWrite のフォントのメトリクスから求めた DIP を、その DPI での物理ピクセルに丸めてから DIP に戻す（行の境目が画素の途中に来ないように）。
  - マニフェストは単位 #1 で PerMonitorV2（ビットマップ拡大は OS が行わない）。
- **Rationale**: M-021 §4.3 の表のとおり。`GetDpiForWindow` は `WM_DPICHANGED` の処理中に新しい値を返すが、値の出どころを 1 か所にして描画とレイアウトの食い違いを防ぐ。
- **Alternatives**: DPI 変更時にウィンドウを作り直す（状態の受け渡しが重い）／`WM_DPICHANGED` を無視して OS のビットマップ拡大に任せる（PMv2 では起きない、かつ AC-052 に不合格）。

## R-08 キー・文字の入力経路（M-030 §4.3、SCR-001 §4.4）

- **Decision**:
  - `WindowHandler` に `char_input(&mut self, win, text: &str)` を追加。platform-win32 は `WM_CHAR` のサロゲートペアを結合し、**0x20 未満と 0x7F を捨てて** から渡す（Enter・Tab・BackSpace は `WM_KEYDOWN` 側で扱う。`TranslateMessage` が作る 0x0D／0x09／0x08 や Ctrl+英字の制御文字（0x01〜0x1A）、Ctrl+BackSpace の 0x7F を二重に処理しないため）。
  - `key_down`：単位 #1 の `keymap::lookup` が `PassToView` を返したキーを `EditorView::on_key` が `EditInput` に変換（矢印・Home・End・PageUp／Down・Ctrl+Home／End・Ctrl+←→・各＋Shift、Enter、Tab、BackSpace／Delete、Ctrl+BackSpace／Delete）。`Run(EditUndo|EditRedo|EditSelectAll)` は controller が editor に渡す。`VK_PROCESSKEY`（IME が処理中のキー）は無視する。
  - IME：この単位では `WM_IME_*` を処理しない（単位 #5）。既定の処理（`DefWindowProcW`）で、確定した文字列は `WM_IME_CHAR` → `WM_CHAR` として届くので、日本語の確定文字は `char_input` で入る（変換中の表示は IME の既定のウィンドウ。インライン表示は単位 #5）。
- **Rationale**: 1 つのキーを 1 か所でだけ編集に変える。単位 #1 の keymap（K27・K32・K46 が `PassToView`）と整合する。
- **Alternatives**: Enter・Tab を `WM_CHAR` で扱う（Ctrl+M・Ctrl+I が同じ文字になり区別できない）。

## R-09 マウス・スクロール・タイマー

- **Decision**:
  - クリック回数は ui の `ClickTracker` が数える：前回の押下から `Window::double_click_ms()`（`GetDoubleClickTime`）以内で、`SM_CXDOUBLECLK`／`SM_CYDOUBLECLK` の範囲内なら回数 +1（3 で頭打ち）。`MouseEvent` に `time_ms`（`GetMessageTime`）を追加する。単位 #1 の `MouseKind::DoubleClick`（`CS_DBLCLKS`）は `Down` と同じに扱う。
  - ホイール：`MouseKind::Wheel { delta: i16, horizontal: bool }` を追加（`WM_MOUSEWHEEL`／`WM_MOUSEHWHEEL`、Shift+縦ホイールは横）。行数は `Window::wheel_scroll_lines()`（`SPI_GETWHEELSCROLLLINES`、取得できなければ 3。`WHEEL_PAGESCROLL` は 1 画面）。
  - 自動スクロール：`Window::set_timer(id, ms)`／`kill_timer(id)` を追加（`SetTimer`／`KillTimer`、`WindowHandler::timer(id)`）。ドラッグ中にマウスがエディタ領域の外へ出たときだけ 50 ms で動かし、戻る・ボタンを離す・キャプチャを失ったら止める（CON-004）。
  - スクロールバー：自前描画（A-013）。幅 10 DIP、つまみの最小の長さ 24 DIP。縦の範囲は `line_count − 1` 行（最終行が先頭に来るまで）、横の範囲は見えている行の最長の幅 ＋ 4 桁分（A-012）。
- **Rationale**: 00_Screen_Common §3.8、M-030 §4.3。タイマーは使う間だけ（アイドル時のタイマー 0）。
- **Alternatives**: OS 標準のスクロールバー（子ウィンドウ。A-013 で退けた）。

## R-10 描画の無効化範囲（FR-026、NFR-005）

- **Decision**: 編集・移動のたびに「変わった行の矩形」だけを無効化する：編集された行の範囲（`EditOutcome.changed`、行数が変わったら以降の表示行すべて）、カーソル・選択が変わった前後の行（現在行の背景・行番号の強調を含む）。行番号の欄の幅が変わった（桁数が変わった）・スクロールした・DPI が変わった場合はエディタ全体。ステータスバーのカーソル位置は文字列が変わったときだけその部分。
  - スクロールは `ScrollWindowEx` を使わず、エディタ領域の再描画で行う（帯状のメモリ DC で 1 画面の描き直しは Phase 0 で数 ms。最適化は測定で必要になってから）。
- **Rationale**: Phase 0 で 1 行の描き直しは受信 → 転送完了 p95 1.3 ms（ASM-082 の区間）。差分の無効化を守れば 16.7 ms に十分な余裕がある。
- **Alternatives**: 毎回エディタ全体を無効化（1,000 行でも見えている行だけなので数 ms で済むが、帯の数だけ BitBlt が増える）。

## R-11 入力遅延の記録（FR-032、M-037 の M-05、ASM-082）

- **Decision**: `platform-win32/src/perf.rs` に入力ログを追加。`ULIDE_PERF_READY` と `ULIDE_PERF_INPUT_LOG` の両方があるときだけ有効。`WM_KEYDOWN`／`WM_SYSKEYDOWN` の受信時の QPC を「待っている入力」の列へ積み、`WM_PAINT` の `EndPaint` → `GdiFlush` の後の QPC と組にして記録（待っている入力がすべて同じ転送時刻を得る）。終了時（`WM_DESTROY`）に `{"qpc_freq":..,"samples":[[recv,done],...]}` を書く（Phase 0 の `write_input_log` と同じ形式）。記録の上限は 100,000 組（メモリ ~1.6 MB、測定時のみ）。
  - 変数が無いときは分岐 1 回だけで、記録用のメモリも確保しない（原則 V：ファイルを作るのは測定時だけ）。
- **Rationale**: 設計書（M-021 の `WM_KEYDOWN`／`WM_PAINT` の行、M-037）どおり。Phase 0 の `latency.rs` と同じ形式なので、測定側を移植しやすい。
- **Alternatives**: ETW で測る（ツールが重い、再現性の確保が難しい）。

## R-12 E2E・測定の拡張（憲章「開発フローと品質ゲート」）

- **Decision**: 単位 #1 の `ulide-perf` に次を追加する（contracts/perf-cli.md）。
  - `e2e` に編集のステップ E20〜E39（AC-028・029・031・033・034・051、US2 のマウス、US4 の桁の変化、自動スクロール）。内容はキー入力で作る（`SendInput` の `KEYEVENTF_UNICODE` で行をまとめて送る：A-001）。判定はステータスバーのカーソル位置の画素の比較ではなく、**画面の取り込みの画素** と、IDE が測定時だけ出す **状態の要約**（下記）の両方で行う。
  - 状態の要約：`ULIDE_PERF_READY` があるときだけ、ウィンドウのプロパティ `ULIDE.EditorProbe` にメッセージ番号を登録し、perf が `SendMessageW(WM_APP+0x50)` を送ると、IDE は内容の FNV-1a ハッシュ・長さ・行数・カーソルの行と列・選択の範囲・先頭行を `WM_COPYDATA` で perf のメッセージ専用ウィンドウへ返す（内容そのものは送らない：原則 V の「内容を記録に書き出さない」）。
  - `latency [--samples 100] [--lines 1000]`：`prototype/phase0/src/bin/latency.rs` の Desktop Duplication の手順（M-037 の M-05）を移植。1,000 行の内容をキー入力で作ってから、'a' と BackSpace を交互に 100 回送り、IDE の入力ログ（R-11）で p95 を判定、`t1 − t0` を記録する。
  - `dpi [--attach]`：今の表示スケールで、IDE のウィンドウの DPI（`GetDpiForWindow`）・DPI 認識（`GetWindowDpiAwarenessContext` が PMv2）・行の高さの画素（行番号の欄の文字の上端の間隔）と 100% のときの比・文字の輪郭のコントラストを判定する。`--attach` は起動中の IDE を使う（表示中に拡大率を変えた後の確認：US6 シナリオ 2）。表示スケールの切り替えは人が行う（A-006、A-018）。
- **Rationale**: 画面の画素だけでは「内容が b になった」「列が 1 ずつ増えた」の判定が不安定（ClearType・フォント差）。内容を外へ出さずにハッシュと位置だけを返す口を測定時だけ開けば、AC の判定が確実になる。OS の表示スケールを自動で変える公開 API は無い（非公開の `SPI_SETLOGICALDPIOVERRIDE` は使わない）。
- **Alternatives**: OCR（依存が重い）／UI Automation（自前描画のため使えない：S-10）／非公開 API で表示スケールを自動切り替え（基準機の設定を書き換える、将来の Windows で動かない恐れ）。

## R-13 起動・メモリ・CPU への影響（原則 I・III）

- **Decision**: 起動時に増えるのは、エディタのテキスト形式 1 つ（Cascadia Mono の `FindFamilyName` と `CreateTextFormat`：Phase 0 の実測で DWrite の初期化全体が 1.0 ms）、空の `EditorState`、1 枚目のエディタ描画（行番号「1」とキャレットのみ）。アイドル時のタイマー・スレッドの追加はない。メモリはレイアウトのキャッシュ（上限 4 MB、通常 < 0.5 MB）と rope（1,000 行で < 0.2 MB）。
- **Rationale**: 03 §6.2 の「DWrite の初期化、フォント取得 5 ms」「1 枚目の描画 10 ms」「フォント・テキストレイアウト 4 MB」「UI 状態 2 MB」「テキスト 1 MB」の枠に入る。
- **Alternatives**: エディタのフォントを最初の入力まで遅らせる（1 枚目に行番号を描くため結局必要。効果が小さい）。

## R-14 Phase 0 から再利用するコード

| 移植元（`prototype/phase0/src/`） | 用途 | 移植先 |
| -- | -- | -- |
| `main.rs` `init_dwrite()`（システムフォントコレクション、`DWRITE_WORD_WRAPPING_NO_WRAP`、ロケール `ja-JP`） | エディタのテキスト形式（Consolas → Cascadia Mono、フォールバック確認を追加） | `platform-win32/src/text.rs` |
| `main.rs` `GdiTextRenderer`（`TranslateColorGlyphRun` によるカラー絵文字） | 絵文字の描画（AC-051） | 単位 #1 が移植済み。`draw_shaped` から使う |
| `main.rs` `draw_rows()` の現在行・選択・キャレットの描き方（行の背景を先に `FillRect`、キャレット幅 2 DIP、物理ピクセルの丸め） | `EditorView::paint` の描画順の参考 | `ui/src/editor_view.rs`（ui は DIP で描き、丸めは platform） |
| `main.rs` `text_x()`（`HitTestTextPosition`） | `stops` の作り方の比較対象（製品は `GetClusterMetrics` で 1 回にまとめる：R-05） | `platform-win32/src/text.rs` |
| `main.rs` `on_char()`／`invalidate_caret_row()`／`write_input_log()` | 行だけの無効化、入力ログの形式 | `platform-win32/src/perf.rs`、`ui/src/editor_view.rs` |
| `open.rs` `Loaded`（rope ＋ LF／CRLF の数） | `Buffer::from_loaded` の引数の形（単位 #3 が使う。この単位では `new_untitled` と単体テストのみ） | `core/src/buffer.rs` |
| `bin/latency.rs`（Desktop Duplication、`SendInput` の交互入力、標本と記録の対応付け） | `ulide-perf latency` | `perf/src/latency.rs` |
| `bin/latency.rs` の `SendInput`（`KEYEVENTF_UNICODE` の分岐、L187 付近） | E2E で内容を入力する | `perf/src/input.rs`（単位 #1 の移植に追加） |
