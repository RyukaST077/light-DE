# Research: タブ管理（単位 #4）

番号は R-01〜。各項目は Decision／Rationale／Alternatives の順。前提は単位 #1〜#3 の plan・data-model・contracts（合意済みの境界）。

## R-01 タブ一覧の持ち方：`Tabs { tabs: Vec<Tab>, active: Option<TabId> }`

- **Decision**: `crates/core/src/tabs.rs`（単位 #3 が `Tab`・`UntitledCounter` を置いたファイル）に `Tabs` を足す。並び順は `Vec<Tab>` の順そのもの（`order: Vec<TabId>` と `HashMap<TabId, Tab>` の 2 本立てにしない）。`TabId(u32)` は 1 から増やすだけで再利用しない（M-010 §5 `next_id`）。`TabId` からの検索は線形探索。`UntitledCounter` は `Tabs` の中に移す。
- **Rationale**: タブの数は多くても数十〜数百で、線形探索は 1 µs 未満。`HashMap` は RandomState（初回に OS の乱数）とハッシュ表の確保が増え、並び順と二重管理になる（原則 I：軽い方）。`Vec` の並べ替え（挿入・削除）は要素の移動だけで、`Tab` の本体（rope）は `Arc` の中なのでコピーは小さい。
- **Alternatives**: M-010 §5 の `order + HashMap`（重く、整合を保つコードが増える）／`slab` 系 crate（依存追加）。設計書との差分として M-010 §5 に注記する（原則 VI）。

## R-02 単位 #3 の `AppState.doc: Tab` から `AppState.tabs: Tabs` への置き換え

- **Decision**: 単位 #3 research R-01 の予告どおり、`AppState.doc` を `tabs: Tabs` に置き換え、「今の文書」を参照していた箇所は `tabs.active()`／`active_mut()`（`Option`）にする。タブ 0 個の間は `None` で、エディタ・保存・閉じる系のコマンドは何もしない（`CommandContext.has_tabs = false` でメニューもグレー：A-006）。単位 #3 の `FileFlow` の効果 `ReplaceWithNew`／`ReplaceWithLoaded` は `OpenNewTab`／`OpenLoadedTab` に名前と意味を変え、C-004 による置き換えの確認（`DialogTag::ConfirmReplace`、`pending_replace`）は削除する（A-001）。
- **Rationale**: 単位 #3 は `Tab` を M-010 の名前と形で作っており、差し替え点が `doc` の参照に限られる。置き換えの確認は「新しいタブを開く」になれば要らない（FR-025）。
- **Alternatives**: `doc` を残してタブを別に持つ（二重管理）。

## R-03 タブを閉じる流れ：core の `TabCloseFlow`（M-016 の部分集合）＋ app の実行

- **Decision**: `crates/core/src/close_flow.rs` に M-016 §4.5・§5 の `TabCloseFlow`・`Step`・`Answer` を **タブを閉じる部分だけ** 置く（`ExitFlow`・`TerminalCloseFlow` は単位 #14・#12）。純粋な状態機械で、入力は「対象のタブが確認を要するか」と応答、出力は `Step`（`AskTabClose(id)`／`SaveTab(id)`／`CloseNow(id)`／`Abort`）。確認の要否は `Tabs::needs_close_confirm(id)`（この単位では `is_dirty`。単位 #10 で競合・ディスク上に無しを足す：A-002）。app の controller は 1 つだけ `Option<TabCloseFlow>` を持ち（M-32：実行中に来た閉じる指示は無視）、`SaveTab` は単位 #3 の `FileFlow` の保存の流れに `then: AfterSave::CloseFlow` を付けて依頼し、結果を `Answer::Saved { still_dirty }`／`SaveFailed`／`SaveCancelled` で返す。`still_dirty`（保存中に編集された）なら閉じずに `Abort`（spec Edge Cases、ASSUMPTION A-015）。
- **Rationale**: M-016 の設計（`Step` を返し応答を受ける）どおりで、決定表（BRL-006 のタブ部分）を OS なしで網羅できる（FR-018、SC-003）。保存の手順（新規・読み取り専用は保存先の選択、C-005、C-006）は単位 #3 の `FileFlow` をそのまま再利用し、二重に書かない。終了の流れ（単位 #14）も同じ `SaveTab` の経路を使える。
- **Alternatives**: 閉じる処理を `FileFlow` に混ぜる（単位 #3 の置き換えの確認と同じ形だが、終了の流れと共有できない）／app の controller に直接書く（表駆動テストに Win32 の偽物が要る）。

## R-04 保存の流れのタブ対応（単位 #3 の `FileFlow` の変更）

- **Decision**: `FileFlow` の保存の状態を「1 つ」から「タブごとに最大 1 つ」へ変える：`saving: Vec<SaveReq { req, tab: TabId, job_state, then }>`、`save_again: Vec<TabId>`。同じタブの保存中の再指示は完了後に 1 回にまとめる（単位 #3 の A-011 をタブ単位に）。ワーカーの `Io` レーンは直列なので、別のタブの保存は順に実行される。保存の結果（`Saved { req, .. }`）は `req` から `TabId` を引き、そのタブに `on_saved` する。タブが既に無ければ捨てる（M-010 §6）。`FlowIn::CmdSave`／`CmdSaveAs` は `TabId` を引数に取る（Ctrl+S はアクティブなタブ、右クリックメニューはそのタブ）。保存先の選択・C-005・C-006 のダイアログは同時に 1 つ（`dialog: Option<DialogTag>` は単位 #3 のまま）で、ダイアログの `tag` に `TabId` を含める。
- **Rationale**: FR-011（保存の結果は保存を始めたタブにだけ反映）。ダイアログはモーダルなので同時に 1 つで十分。
- **Alternatives**: 全タブで保存を 1 つに限る（単位 #3 の規則のまま。別のタブの Ctrl+S が待たされる理由が利用者に見えない）。

## R-05 複数の読み込み（A-005、単位 #3 FR-014 の置き換え）

- **Decision**: `FileFlow.loading` を `Vec<LoadReq { req, path }>` にし、新しい開く操作で前の読み込みを取り消さない。`CmdOpenPath(p)` は (1) `tabs.find_by_path(p)` があればアクティブにして終わる（FR-003）、(2) `loading` に同じパス（`Paths::same_path`）があれば何もしない、(3) なければ `SubmitLoad`。`Loaded(req, ok)` で `OpenLoadedTab`（その時点のアクティブなタブの右隣、S-04 の置き換え判定もその時点）。読み込み完了の時点で、同じファイルのタブが（別経路で）できていれば新しいタブを作らずそのタブをアクティブにする（`final_path` を含めて再判定）。I-002 の進み具合は最後に依頼した読み込みについて表示する。
- **Rationale**: タブがある以上、先に指示したファイルが黙って開かれないのは不自然。`Io` レーンは直列なので同時に動く読み込みは 1 つで、メモリの増加は「待っている依頼の数 × パス」だけ。
- **Alternatives**: 単位 #3 の取り消しを維持（spec A-005 で不採用）。

## R-06 タブの表示状態（スクロール位置）の保存場所

- **Decision**: `Tab` に `view: TabView { top_line: usize, scroll_x: f32 }` を持たせる（M-010 §5 の `view: ViewState`）。カーソル・選択範囲は単位 #2 の `EditorState` が既に持つ。ui の `EditorView`（単位 #2：`top_line` 等）は「アクティブなタブの表示状態の作業コピー」とし、切り替えの直前に `tab.view` へ書き戻し、切り替え後に新しいタブの `view` を読み込む。ドラッグ・自動スクロールのタイマー（単位 #2 の TimerId 1）は切り替え時に止める。
- **Rationale**: core は OS・GUI に依存しないが、`usize`・`f32` の値を持つだけなら依存は生まれない（原則 IV）。ビューをタブの数だけ持たない（レイアウトのキャッシュ等は 1 つ）。
- **Alternatives**: ui の `EditorView` をタブごとに持つ（ui に `TabId` の対応表が要り、閉じたときの後始末が 2 か所になる）。

## R-07 切り替え時の処理と速さ（SC-002：p95 ≤ 16.7 ms）

- **Decision**: 切り替え（`activate`・`next`・`prev`・閉じた後の隣のアクティブ化）は (1) 前のタブの `editor.undo.seal()`（M-010 §4.8）、(2) `EditorView` → `tab.view` の書き戻し、(3) `active` の変更、(4) 新しいタブの `view` の読み込み（`top_line` を行数で丸める）、(5) タブバー・エディタ・ステータスバーの無効化とタイトルの更新（変わったときだけ）。行のレイアウトは単位 #2 の `TextShaper` のキャッシュ（`LayoutKey.owner` = `TabId`）を使い、表示範囲の行だけを整形する。ディスクの読み書き・全体の再計算はしない（FR-027）。
- **Rationale**: 1 画面分（約 50 行）の整形は単位 #2 のスクロールと同じ費用で、NFR-005 の予算に収まる（単位 #2 の測定で入力 1 回の描画が数 ms：Phase 0 第 2 回）。`owner` にタブ番号を使えば、戻ったときにキャッシュが当たる。
- **Alternatives**: 切り替え時に全タブのレイアウトを保持（メモリを使う。キャッシュの上限 4 MB：M-11 で十分）。

## R-08 タブバーの配置と当たり判定：ui の純関数 `tabbar::layout`

- **Decision**: `crates/ui/src/shell/tabbar.rs`（M-029 §2 の配置）に、`layout(widths: &[f32], bar: RectDip, scroll: f32) -> TabBarLayout`（各タブの矩形、閉じるボタンの矩形、矢印の有無と矩形、スクロールの最大値）と `hit(&TabBarLayout, p) -> TabHit { Tab(i), Close(i), ArrowLeft, ArrowRight, Empty }` を純関数で置く。タブ幅＝表示名の幅＋40 を 80〜240 DIP に収める（M-029 §4.2）。表示名の幅は描画時に `TextShaper::measure`（単位 #2：描画の外でも使える）で測り、表示名が変わったタブだけ測り直す（`Vec<(String, f32)>` のキャッシュ）。矢印は両端 20 DIP。`ensure_visible(i)` と `step(dir)`（A-011：隠れている最初のタブが全部見えるまで）も純関数。
- **Rationale**: 当たり判定とスクロールの規則を `FakeShaper` の幅で表駆動テストできる（SC-003 の一部）。測り直しを名前の変化時だけにして、切り替えのたびに全タブを整形しない。
- **Alternatives**: OS のタブコントロール（`WC_TABCONTROL`：子ウィンドウ。ADR-018 の「子ウィンドウを作らない」に反し、comctl32 の読み込み・テーマの描画が増える）。

## R-09 マウスの離脱・ホバーの検出（× の表示、ツールチップ：A-010）

- **Decision**: `ulide_platform::ui::MouseKind` に `Leave` と `Hover` を足し、`Window::track_mouse(&self, hover: bool)` を足す。platform-win32 は `WM_MOUSEMOVE` で追跡中でなければ `TrackMouseEvent(TME_LEAVE)` を 1 回呼び（追跡は離脱まで有効）、ui が `track_mouse(true)` を依頼したときだけ `TME_HOVER | TME_LEAVE`（`HOVER_DEFAULT`＝OS の既定のホバー時間）を設定する。`WM_MOUSELEAVE` → `Leave`、`WM_MOUSEHOVER` → `Hover`。ui はマウスが別のタブに入ったときだけ `track_mouse(true)` を呼ぶ。
- **Rationale**: ホバーの時間計測は OS（user32）が行い、IDE は常時動くタイマーを持たない（原則 III、FR-028）。`TME_HOVER` は 1 回通知すると解除される。`TrackMouseEvent` は既に読み込まれている user32 の関数で、DLL も feature も増えない（`Win32_UI_Input_KeyboardAndMouse` は単位 #1 で有効）。
- **Alternatives**: 自前の `SetTimer` で遅延表示（タイマーが増える）／comctl32 のツールチップ（R-10）。

## R-10 ツールチップの描画：クライアント領域内の自前描画（ASSUMPTION A-014）

- **Decision**: ツールチップはメインウィンドウのクライアント領域に自前で描く（タブの下端から 4 DIP 下、タブの左端に合わせ、ウィンドウの右端で左へずらす。背景 `chrome_bg`、枠 `focus_border` 1 DIP、文字 `chrome_fg`、`FontRole::Ui`）。`Hover` で表示、`Leave`・マウスが別のタブへ移動・クリック・キー入力で消す（その矩形だけ無効化）。
- **Rationale**: ADR-018（1 つのクライアント領域に描く、子ウィンドウを作らない）と一貫し、comctl32 のツールチップ（ポップアップウィンドウ、`TTM_*` の管理、テーマ）を使わない。タブバーはウィンドウ上部にあり、下に描けば欠けない。
- **Alternatives**: `TOOLTIPS_CLASS`（comctl32 の初期化と別ウィンドウ。単位 #3 で遅延ロードにしているが、ホバーのたびに読み込みを誘発する）。

## R-11 タブ操作のコマンドと右クリックメニュー

- **Decision**: `ulide_ui::Command` に `TabActivate(u32)`、`TabCloseId(u32)`、`TabSaveId(u32)`、`TabSaveAsId(u32)`、`TabCopyPath(u32)` を足す（`u32` は `TabId` の値。ui は core の型に依存してよいが、`Command` を `Copy` の小さな値に保つため数値で持つ）。既存の `TabClose`／`TabNext`／`TabPrev`（キー・メニュー）はアクティブなタブが対象。`is_available` で `TabClose`・`TabNext`・`TabPrev`・`TabActivate`・`TabCloseId`・`TabSaveId`・`TabSaveAsId` を true、`TabCopyPath` は false（単位 #5：A-004）。`is_enabled` は `has_tabs`（0 個ならグレー）、`TabNext`／`TabPrev` は `tab_count >= 2` も条件に加える（`CommandContext` に `tab_count` を追加）。
  - 右クリック：`Shell` が `PopupMenu`（閉じる(C)／保存(S)／名前を付けて保存(A)／── ／パスのコピー(P)）を `popup_menu` で依頼し、`popup_owner: PopupOwner::Tab(id)` を覚えておく。`menu_result` は `popup_owner` でメニューバーとタブを区別する（単位 #1 のメニューバーの `MenuOutcome` 処理と分ける）。
  - 中クリック：`Down(Middle)` の位置のタブを覚え、`Up(Middle)` が同じタブの上なら `TabCloseId`。`×`：`Down(Left)` と `Up(Left)` が同じ閉じるボタンの上なら `TabCloseId`。タブの本体の `Down(Left)` で `TabActivate`。
- **Rationale**: キー・メニューの既存の経路（単位 #1 の `dispatch(cmd)`）を変えずに、タブを指定する操作だけを足す。
- **Alternatives**: `TabClose(Option<u32>)` に変える（単位 #1 のキー対応表・テストの変更が要る）。

## R-12 キーの範囲（A-009）

- **Decision**: 単位 #1 の `BINDINGS` の Ctrl+W（K07）・Ctrl+Tab（K08）・Ctrl+Shift+Tab（K09）が `Scope::Global` であることを確認する（Tree でも `Run`）。ターミナルの「IDE が処理するキー」（M-034 §4.3）に Ctrl+Tab／Ctrl+Shift+Tab があり Ctrl+W が無いこと（`PassToShell`）を表のテストに足す（キー対応表 K48〜K51：contracts/core-tabs.md §6）。表の本体は変えない見込み。違っていたら直す。
- **Rationale**: 単位 #1 の表が M-034 §4.2・§4.3 どおりなら追加の実装は無く、テストで固定するだけ。

## R-13 タブを閉じたときのメモリの解放（SC-006）

- **Decision**: `Tabs::close(id) -> Option<Tab>` は取り除いた `Tab` を返し、controller はその場で `drop` する（rope・Undo 履歴・`Arc` の参照が 0 になれば解放）。保存中のスナップショット（`BufferSnapshot`）はワーカーが保存を終えた時点で解放される（閉じる操作は保存中は受け付けない：FR-017）。`TextShaper` のキャッシュに残る閉じたタブの行は LRU で追い出される（上限 4 MB：M-11）。測定は `ulide-perf tabmem`（contracts/perf-cli.md §3.2）で、10 MB のファイルを開いて閉じる操作を 10 回繰り返した後の PWS が 1 回目の後から 5 MB 未満の増加であることを確かめる。増え続ける場合は Rust の既定のアロケーター（HeapAlloc）の断片化を疑い、大きな `Vec` の確保を見直す（単位 #3 の読み込み一時領域は rope 構築後に解放済み）。
- **Rationale**: 原則 I（測定で裏付ける）。所有権で解放されるため、閉じる処理に特別な後始末は要らない。
- **Alternatives**: `TextShaper` に `forget_owner(owner)` を足して閉じた時点で消す（LRU の上限で十分なので見送る。測定で問題が出たら追加）。

## R-14 E2E と測定の拡張

- **Decision**: `ulide-perf e2e --only tab`（E60〜E79）を足す。タブの位置は probe の `tabs[i].rect`（物理ピクセルのクライアント座標）から求めてクリック・中クリック・右クリック・ホバーを `SendInput` で送る。未保存の印・閉じるボタン・スクロール矢印・空状態の案内は画面の取り込みで画素を確かめ、状態は probe（`tabs`、`active`、`tabbar`、`tooltip`、`dialog_target`）で確かめる。測定は `latency --tab-switch`（SC-002）、`tabmem`（SC-006）、`idle --tabs 10 --dirty 3`（SC-004）を足し、`startup`・`idle`・`size` は単位 #1 のまま回して後退が無いことを見る（SC-005）。
- **Rationale**: 憲章「開発フローと品質ゲート」の E2E の方式（SendInput＋画面の取り込み＋プロセスの計測値）。単位 #1〜#3 の `ulide-perf` の作り（1 行 JSON、終了コード、probe）に合わせる。
- **Alternatives**: UI Automation（自前描画のため要素が無い）。
