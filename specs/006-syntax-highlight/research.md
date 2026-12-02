# Research: 構文ハイライト（単位 #6）

Phase 0 の調査結果。各項目は Decision／Rationale／Alternatives の形で書く。設計書（M-008、M-022 §4.3、M-030 §4.1、ADR-007、03 §6.2）が正で、ここでは設計書が決めていない実装上の点だけを決める。

## R-01 字句解析器の形（1 行の純関数）

- **Decision**: `ulide-core::syntax::lex_line(text: &str, start: LineState, out: &mut Vec<Span>) -> LineState` を 1 行ぶんの純関数にする。入力は行の本文（改行を含まない）と開始状態、出力はトークンの範囲と終了状態。バイト単位で `match` する手書きの状態機械（ASCII の記号だけを見て、非 ASCII は識別子の文字か通常の文字として読み飛ばす）。キャッシュ・予算・バッファはこの関数の外に置く。
- **Rationale**: 表駆動テスト（contracts/core-syntax.md §3）と「全体の再解析」の基準（R-07）を同じ関数で作れる。状態は 4 バイトの `LineState` だけで次の行へ渡る（M-008 §5）。1 行の解析は O(行長) で、割り当ては呼び出し側の `Vec` の再利用だけ。
- **Alternatives**: 文書全体を 1 本のトークン列にする（編集のたびに後ろを詰め直す・メモリが本文と同程度になる）／正規表現（依存が増え、生文字列の `#` の数・入れ子のコメントを表せない）。

## R-02 行状態キャッシュと伝播の打ち切り

- **Decision**: `RustCache { start: Vec<LineState>, valid: usize, dirty_end: usize, trusted: usize, revision: u64 }`。
  - `start[i]`＝行 i の開始状態。`start[..valid]` は正しい。`valid..trusted` は「編集前の値（行番号はずらし済み）」の候補。`start.len()` は解析した最も深い行＋1 までしか伸ばさない（ファイルの行数ぶん先に確保しない）。
  - 不変条件：候補 `start[valid..trusted]` を計算した後に内容が変わった行は、すべて `dirty_end` より手前にある。
  - `invalidate(first, end, delta, revision)`（`first..end`＝編集後の変わった行）：`first >= start.len()` なら `revision` だけ更新。そうでなければ、穴が無ければ（`valid == trusted`）`trusted = start.len()`、`dirty_end = 0` から始める。`start` を `first + 1` の位置で `delta` 行ぶん詰める／広げる（`Vec::splice`、20 万行でも 0.8 MB の memmove）。`first < dirty_end` なら `dirty_end += delta`、`trusted += delta`（`first < trusted` のとき）。その後 `dirty_end = max(dirty_end, end)`、`valid = min(valid, first + 1)`（行 `first` の開始状態は手前の行だけで決まるので有効のまま）、`start.truncate(trusted)`。
  - 解析時：行 k を解析して終了状態 s を得たら、`k + 1 >= dirty_end` かつ `k + 1 < trusted` かつ `s == start[k+1]`（候補）なら `valid = trusted` に飛ぶ（伝播の打ち切り：M-008 §4.3 手順 2、FR-015）。そうでなければ `start[k+1] = s`、`valid = k + 2`。
  - **実装での修正（ASSUMPTION A-016）**：解析が途中で止まって穴がある（`valid < trusted`）状態で `first + 1 < valid`（解析済みの手前）を編集したときは、候補 `start[valid..trusted]` を先に捨てる（`trusted = valid`）。`start[..valid]` と候補は別の時点の連鎖で、混ぜると誤って打ち切る（V01 のランダム編集で検出）。積み重なった編集の後の打ち切りの機会が少し減るだけで、正しさを優先する。
- **Rationale**: 1 か所の「穴」だけを管理する最小の形で、複数の編集が解析の前に重なっても正しい（`dirty_end` を最も後ろの変更まで広げるので、変わった行を飛び越えて打ち切らない）。打ち切りは「変更範囲の後ろ」でだけ判定する（変更範囲の内側で偶然一致しても、その後ろの行の内容は変わっているため）。正しさはランダム編集の性質テスト（R-07）で保証する。
- **Alternatives**: 打ち切りなしで `valid = first + 1` だけにする（実装は最小だが、末尾へ飛ぶたびに編集位置から全部を解析し直す。FR-015 に反する）／穴を複数持つ区間リスト（再利用は増えるが、表示行より手前の解析は数 ms で済むので見合わない）。

## R-03 `invalidate` の引数（変更範囲の終わり）

- **Decision**: M-008 §4.2 の `invalidate(first_line, line_delta)` に「変更範囲の終わりの行（編集後の行番号、排他）」と `revision` を足し、`invalidate(first, end, delta, revision)` とする。値は単位 #2 の `EditOutcome { changed: Option<Range<usize>>, lines_delta }` からそのまま取る（`changed == None` かつ `text_changed` は内容の丸ごとの置き換え → `reset()`）(ASSUMPTION A-007)。
- **Rationale**: 行数が変わらない複数行の置き換え（選択範囲への貼り付け、複数行の Undo）では、`first` と `delta` だけでは変更範囲の後ろの境界が分からず、R-02 の打ち切りが変更範囲の内側で起きて誤色になる。
- **Alternatives**: `delta == 0` のときも打ち切りを禁止する（1 行の編集でも毎回画面の下まで解析し直し、打ち切りの利点を失う）。

## R-04 変更の見落としへの安全策（revision の照合）

- **Decision**: `RustCache.revision` に最後に `invalidate`／`reset` で受け取った `Buffer::revision` を持つ。`spans`／`advance` の入口で `buf.revision() != revision` なら `reset()`（全キャッシュを捨てる）して解析し直す。テストでは `debug_assert!` を使わず、`ulide-ui` のテストで「`invalidate` を呼ばない経路が無い」ことを確かめる。
- **Rationale**: 編集の経路は単位 #2（キー）、#5（貼り付け・IME の確定）、#7（置換）と増える。どれかが通知を忘れても誤色にならず、表示行からの再解析（数 ms 以内）に落ちるだけにする。照合は u64 の比較 1 回。
- **Alternatives**: すべての経路が必ず通知する前提にする（後の単位での見落としが誤色として出る）。

## R-05 `spans` の戻り値（SmallVec を使わない）

- **Decision**: M-008 §4.3 の `Option<SmallVec<[Span; 16]>>` を、呼び出し側の `&mut Vec<Span>` に書き込んで `bool`（false＝予算切れで開始状態が求まらない）を返す形にする。`Vec` は `EditorView` が 1 つ持って再利用する (ASSUMPTION A-006)。
- **Rationale**: `smallvec` は新しい依存（原則 II）。再利用する `Vec` なら描画のたびの割り当ても 0 回（容量は最初の数行で決まる）。
- **Alternatives**: `smallvec` を追加（判定記録が要り、得るものは無い）／毎回 `Vec` を返す（行ごとに割り当て）。

## R-06 予算（Budget）

- **Decision**: `Budget { deadline: Option<Instant>, lines_left: u32 }`。`Budget::time(Duration::from_millis(4))`（製品）、`Budget::lines(n)`（テスト：決定的）、`Budget::unlimited()`。時刻は 32 行ごと、または 64 KB を解析するごとに 1 回だけ `Instant::now()` で確かめる (ASSUMPTION A-012)。1 回の描画（`paint`）で 1 つの予算を全表示行で共有する。
- **Rationale**: `Instant::now()`（QPC）は数十 ns だが、20 万行の解析で毎行呼ぶ必要はない。行数での予算はテストを時計に依存させない。`std::time` は OS 非依存の std なので core で使える（単位 #2 の `EditorState::apply(now: Instant)` と同じ）。
- **Alternatives**: バイト数だけの予算（機械の速さで時間が変わり、4 ms の約束を守れない）。

## R-07 正しさの基準（全体の再解析との一致）

- **Decision**: テスト用の `full_states(lines) -> Vec<LineState>`（行 0 から `lex_line` を順に当てた開始状態の列）を基準にし、`ulide-core` の単体テストで「ランダムな編集（挿入・削除・置き換え・Undo 相当の逆編集。行をまたぐ `/*`・`*/`・`"`・`r#"` を高い確率で含む）を 1,000 列 × 各 50 回、各回の後にランダムな表示範囲を `spans` で求め、全行の開始状態とトークンが基準と一致する」を確かめる（SC-003、FR-022）。乱数はテスト内の xorshift（種を固定、失敗時に種を表示）。
- **Rationale**: 外部の性質テストの crate（proptest 等）を使わずに、同じ網羅を決定的に再現できる（原則 II。dev-dependency も増やさない）。
- **Alternatives**: proptest（dev-dependency の追加・ビルド時間の増加）。

## R-08 色の適用（SetDrawingEffect と色オブジェクト）

- **Decision**: `ulide-platform-win32` に `windows-core` の `#[interface]` で 1 メソッドの COM インターフェース `IColorEffect { fn color(&self) -> u32 }` を定義し、`#[implement(IColorEffect)]` の色オブジェクトを `COLORREF` ごとに `GdiRenderer` が持つ（色ごとに 1 つ。ライト・ダークの両方を使っても ≤ 10 個。テーマが変わっても捨てない）。`draw_shaped(line, origin, default, runs)` は、キャッシュのレイアウトに最後に設定した色の範囲のハッシュ（FNV-1a、`u64`）を `LineEntry` 側（`TextEngine` のキャッシュ項目）に持ち、違えば `SetDrawingEffect(None, 全体)` → 範囲ごとに `SetDrawingEffect(色オブジェクト, UTF-16 範囲)` を設定し直す。`DrawGlyphRun` は `effect` が `IColorEffect` ならその色、無ければ `draw_context` の既定色で描く（カラー絵文字の `paletteIndex == 0xFFFF` の層も同じ色）(ASSUMPTION A-009)。
- **Rationale**: M-022 §4.3・§4.3.1 のとおり。DirectWrite は描画効果が変わる位置でだけグリフランを分けるので、色の数だけ `Draw` を繰り返す方式より軽い。同じテキストの行でも手前の行の編集で色だけが変わる（`/*` の入力）ため、レイアウトのキャッシュの鍵（owner, line, revision）とは別に、色の範囲の照合が要る。`windows-core` は既に platform-win32 の直接の依存で、`#[interface]` は追加の feature なしで使える（実装時に確かめる。使えなければ R-08 の代替 2 にする）。
- **Alternatives**: (1) 色ごとにレイアウトを切って `Draw` を繰り返す（行ごとの整形が増える）。(2) 既存の COM インターフェース（例：`IDWriteInlineObject`）を流用した色オブジェクト（意味の違うインターフェースの流用で読みにくい）。(3) `SetLocaleName` などで分割して文脈で色を渡す（日本語の字形が変わる恐れ）。

## R-09 表示用テキストへの範囲の変換（制御文字の記号・長い行の窓）

- **Decision**: `ulide-ui::editor_view` に `color_runs(entry: &LineEntry, spans: &[Span], theme: &Theme, out: &mut Vec<ColorRun>)` を置く。`Span` は行頭からのバッファのバイト位置、`ColorRun` は表示用テキスト（窓の先頭からの相対、記号への置き換え後）のバイト位置。`LineEntry.map`（制御文字の記号の対応表）と `LineEntry.window`（4,096 バイト超の行の窓）で変換し、窓の外は切り捨てる。`TokenKind::Plain` は範囲を作らない（既定の `fg`）。隣り合う同じ色の範囲はまとめる。
- **Rationale**: 字句の位置は元の本文で決まり（`\0` は字句として 1 バイト）、記号は 3 バイトになる。記号は属するトークンの範囲に含めるので、文字列・コメントの色で描かれる（FR-011）。窓の内側だけを変換するので、長い行でも変換は窓の大きさ（約 2 KB）で済む。
- **Alternatives**: 字句解析を表示用テキストに対して行う（記号が字句の規則を壊し、行状態がバッファと食い違う）。

## R-10 編集直後の後続行の描き直し

- **Decision**: `Highlighter::settle(buf, budget) -> Settle`。`invalidate` の直後（`EditorView` の編集後処理）に、`valid` から `dirty_end` までの行（＝編集した行。通常 1 行）と次の 1 行の境界だけを解析する。結果は `Settle::Stopped`（打ち切れた：後続の行の色は変わらない）／`Settle::Changed(line)`（行 `line` 以降の開始状態が変わった）／`Settle::Unknown`（予算切れ・開始状態が未解析）。`Stopped` 以外なら、`EditorView` は `line`（`Unknown` なら変更の先頭）から表示の下端までの行を無効化する (ASSUMPTION A-011)。予算はこの処理だけで 1 ms。
- **Rationale**: 色が変わる後続行だけを描き直す（FR-015）。1 文字の入力では 1 行の解析で済み、入力経路（03 §6.2「変更行の字句状態を再計算」）の範囲に収まる。`/*` の入力では画面の下までの描き直しになるが、整形は不要で（レイアウトのキャッシュは有効、色の範囲だけが変わる）描画だけ。
- **Alternatives**: 編集のたびに表示中の全行を無効化する（1 文字ごとに全行の描画が増え、NFR-005 の余裕を食う）／前回描いた色の範囲を表示行ごとに覚えて比べる（行ごとのメモリと比較が増える）。

## R-11 続きの解析の予約（入力をふさがない）

- **Decision**: 描画（または R-10）で予算を使い切った行があれば、`EditorView` は「続きが要る」印と、プレーンで描いた行の範囲を持ち、`win.waker().wake()`（`PostMessageW(WM_APP_NOTIFY)`：単位 #3 の既存の仕組み）で続きを予約する（M-008 §4.3 手順 3、仮置き M-20）。`AppHandler::notified` はワーカーの結果の処理の後に `EditorView::continue_syntax` を呼び、`Budget::time(4 ms)` で表示の最下行まで `advance` する。終われば印を消し、プレーンで描いた行を無効化して止まる。終わらなければ再び予約する。ただし `Window::input_pending()`（新設、既定 `false`。win32 は `GetQueueStatus(QS_INPUT)`）が真のときは、解析せずに一度だけの `set_timer(TIMER_SYNTAX, 1)` で再開する（`WM_TIMER` は入力の後に取り出される）。タイマーの処理で `kill_timer` してから同じ手順を行う (ASSUMPTION A-010)。
- **Rationale**: 投函したメッセージは入力より先に取り出されるため、投函だけを繰り返すと 10 MB の末尾へ飛んだ直後にキー入力が後回しになる（NFR-009）。入力がある間だけタイマーに切り替えれば、入力を先に処理し、続きもユーザーの操作なしに進む。印が消えれば投函もタイマーも無く、アイドル時に何も動かない（FR-019、CON-004）。新しいスレッドは作らない。
- **Alternatives**: ワーカースレッドで解析する（バッファの共有・スナップショットが要り、表示行だけの解析には重い）／常にタイマー（1 回 4 ms の解析に 15.6 ms の刻みが加わり、末尾の色分けが遅れる。M-20 の投函と異なる）／`PeekMessage` で入力を先に処理する（メッセージループを ui から操作できない）。

## R-12 Highlighter の置き場所と寿命

- **Decision**: M-010 §5 のとおり `Tab`（`ulide-core::tabs`、単位 #3・#4）に `highlighter: Highlighter` を足す。新規タブ＝`Plain`、開いた・開き直した＝`for_path(path)`（内容の置き換えは新しい `Highlighter`：FR-016）、別名保存の完了＝新旧のパスで Rust かどうかが変わったときだけ作り直す（変わらなければ解析の結果を残す。上書き保存は何もしない：US4-3）。`EditorView::paint` と編集後処理は `&mut Highlighter` を引数で受け取る（`EditorState` には入れない）(ASSUMPTION A-008)。
- **Rationale**: 設計書どおりの所有で、タブの切り替え（単位 #4）でも状態はタブと一緒に動く。`EditorState`（M-006）を構文ハイライトに依存させない。編集の通知を忘れた経路は R-04 で救う。
- **Alternatives**: `EditorState` に入れる（全編集経路で確実に通知できるが、M-006・M-010 の設計と食い違い、別名保存の作り直しが editor に入る）。

## R-13 識別子の文字と依存

- **Decision**: 識別子の先頭は `_` または `char::is_alphabetic()`、続きは `_` または `char::is_alphanumeric()`（std のみ）。外部 crate は追加しない（`smallvec`・`unicode-ident`・`logos`・`syntect`・`tree-sitter`・`proptest` のどれも使わない）(ASSUMPTION A-013)。
- **Rationale**: キーワードはすべて ASCII なので、非 ASCII の識別子の境界の細かな違い（XID と alphabetic の差）は色に影響しない（どちらでも Plain）。依存ゼロは ADR-007・原則 II・FR-021 の要求。
- **Alternatives**: `unicode-ident`（XID の正確な判定。色の結果は変わらず、表の分だけ exe が増える）。

## R-14 性能の見積もり

- **実測（2026-11-30、画面を使わない測定：`cargo test --release -p ulide-core bench_10mb_offscreen -- --ignored`、開発機）**：10 MB・26.5 万行の Rust で、全行の解析 102 ms（約 98 MB/s：見積もり 200〜500 MB/s より遅いが、rope の行の取り出しを含む）、末尾へ飛んだ直後に表示の最下行まで 4 ms の回 26 回・合計 102 ms（最悪の回 4.01 ms：SC-006 の 1 秒に十分）、解析済みの表示 50 行の `spans` 約 20 µs／描画、1 文字の編集の `invalidate`＋`settle` 0.7 µs（`Stopped`）、行状態 4 バイト × 26.5 万行（`Vec` の確保は倍々で 2 MB、使用 1.06 MB。20 万行の S3 なら使用 0.8 MB）。**実アプリの実測（2026-11-30、開発機、Release）**：exe +48,128 B（47.0 KB：1,076,224 → 1,124,352。見積もり +20〜40 KB より大きいが SC-008 の 100 KB 以内）、色分けの PWS（`synmem`、252,885 行）は行状態の確保を倍々にしていた間 1.91 MB（古い確保がヒープに残る）→ 残りの行数ちょうどを一度に確保するよう直して 0.98〜1.00 MB（行状態そのものが 0.96 MB。見積もりの「4 バイト × 行数」は正しいが、倍々の伸長の余りと古い確保を見落としていた）、`s2_1000.rs` の 500 行目の入力の遅延 p95 4.07 ms（見積もりどおり入力経路の追加は測定の誤差の内）、10 MB を開く中央値 10.3 ms（.txt 9.8 ms：開いた時点の解析なし）、末尾へ飛んだ直後の色分け 80〜109 ms（見積もり 20〜50 ms ＋描画）、アイドル CPU 0.00%。e2e-report.md「実アプリでの確認」。
- **Decision**: 次の見積もりで予算の枠を使う（測定は quickstart の手順で行い、plan の数字を置き換える）。
  - 解析の速さ：バイト単位の分岐で 200〜500 MB/s（基準機の想定）。10 MB の末尾の表示行まで ≈ 20〜50 ms ＝ 4 ms の回で 5〜13 回（SC-006 の 1 秒に十分）。
  - 入力経路：1 文字の入力で、編集行 1 行の解析（〜1 µs）＋表示行の `spans`（約 50 行 × 平均 40 バイト ≈ 2 KB、≈ 10 µs）＋色の範囲の変換。色が変わった行のレイアウトへの `SetDrawingEffect`（1 行あたり数 µs）。NFR-005 の 16.7 ms に対して 0.1 ms 未満。
  - メモリ：`LineState` 4 バイト × 解析した行数（S2 の 1,000 行で 4 KB、S3 の 20 万行で 0.8 MB）。`spans`・`ColorRun` の作業用 `Vec` は表示行 1 行ぶん（数百バイト）。色オブジェクト ≤ 10 個。起動時には何も確保しない（新規タブは `Plain`）。
  - exe：字句解析器・キャッシュ・色オブジェクト・変換で +20〜40 KB（SC-008 の 100 KB 以内）。
- **Rationale**: 03 §6.2 の入力経路（「変更行の字句状態を再計算」）とメモリ予算の「テキスト」の枠（文書に付随する状態）を使う。
- **Alternatives**: —
