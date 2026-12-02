# Research: 外部変更の検知・反映

Phase 0。設計書（IF-002、M-012、M-027、ADR-010、SCR-010、SCR-011）と既存のコード（`crates/*`：単位 #1〜#6 の実装、単位 #7 の実装中の部分）、
単位 #8・#9 の計画（`specs/008-workspace-file-tree/`、`specs/009-tree-file-ops/`）を読んで決めた。R-番号は plan・data-model・contracts から引く。

既存のコードで確かめた事実（計画の前提）：

- `crates/app/src/workers.rs`：`Lane::Io`／`Lane::Scan` の 2 本は最初の `submit` で作る。`Io` は FIFO（読み込み・保存・`Stat`）。
  結果は 1 本の `mpsc::Sender<Notify>` と `UiWaker::wake()`（`WM_APP_NOTIFY`）。
- `crates/platform/src/fs.rs`：`Baseline { mtime, size }`、`FileStat { exists, is_dir, readonly_attr, mtime, size }`、`FsOps::stat`、
  `write_atomic(p, bytes, expected)` は保存先が存在して `expected` と違えば `ExternallyModified` を返して何も書かない（ASM-109 は単位 #3 で実装済み）。
- `crates/app/src/file_flow.rs`：`ExternallyModified` → C-006（`DialogTag::ConfirmExternal`、tag 6）→［上書きする］で `check_external=false` の保存。
  ダイアログの tag は 1〜3・5〜8 を単位 #3・#4 が使用、9〜10 を単位 #7、11〜14 を単位 #9 が予約。
- `crates/platform-win32/src/fs/atomic.rs`：一時ファイルは同じフォルダの `<名前>.tmp-<8 桁>`、置換は `MoveFileExW`（一時 → 本体の名前変更 1 回）。
- `crates/core/src/tabs.rs`：`Tab { path, final_path, baseline, saved_state, editor, highlighter, … }`、`needs_close_confirm()` は「単位 #10 で Conflict・Missing を足す」の注記つき。
  `Tabs::find_by_path` は `path`・`final_path` の両方を `Paths::same_path` で比べる。
- タイマー ID：1 `AUTOSCROLL_TIMER`、2 `NOTICE_TIMER`、3 `TIMER_SYNTAX`、5 `FIND_TIMER`（単位 #7）。`WM_APP` の番号：0x01 `WM_APP_NOTIFY`、0x50 probe、
  0x51 DPI の試験、0x52 IME の試験。`layout_owner` は 0xFFFF_FF01〜04 を使用・予約。
- `windows` の feature：`Win32_Storage_FileSystem`（`ReadDirectoryChangesW`・`CreateFileW`）と `Win32_System_IO`（`CreateIoCompletionPort`・
  `GetQueuedCompletionStatus`・`PostQueuedCompletionStatus`・`CancelIoEx`・`OVERLAPPED`）は単位 #3 で追加済み。

## R-01 監視の仕組み（ADR-010、IF-002、M-027）

- **Decision**: `ReadDirectoryChangesW`（非同期 I/O）＋ I/O 完了ポート 1 つ ＋ 監視専用スレッド 1 本（`ulide-fswatch`、スタック 64 KiB：00_Module_Common §1.6）。
  ワークスペースのルートは `bWatchSubtree=TRUE`、ワークスペース外（と除外対象の中：R-06）のタブのファイルの親フォルダは `FALSE`。
  フィルターは `FILE_NAME | DIR_NAME | SIZE | LAST_WRITE`（属性は監視しない：A-007）。ハンドルは `FILE_SHARE_READ|WRITE|DELETE`・`FILE_FLAG_BACKUP_SEMANTICS|OVERLAPPED`
  （利用者がフォルダを名前変更・削除できる）。完了の後は **先に次の `ReadDirectoryChangesW` を発行してから** 受け取った内容を解析する（IF-002 §3）。
  **改定（2026-12-02、A-026）**：次の発行は完了から 50 ms 後にする。その間の変更は OS がハンドルのバッファにため、次の発行でまとめて返す（あふれれば転送 0 で overflow）。即時の再発行では除外対象への書き込み 1,000 回で監視のスレッドが約 1,000 回起き、IDE の CPU が 14〜22 ms（SC-007 の 20 ms を超える）だった。50 ms 後の再発行で約 0.8 ms。
  スレッドは最初の `watch` で作り、監視対象が 0 になったら終わる（M-48）。追加・削除・終了の指示は `PostQueuedCompletionStatus` の予約キーで送る。
- **Rationale**: OS の機能だけでイベント駆動になり、通知が無い間はスレッドが `GetQueuedCompletionStatus(INFINITE)` で眠るだけ（CPU 0：NFR-004）。
  監視対象がいくつでもスレッドは 1 本（SC-009）。新しい crate も `windows` の feature の追加も要らない（原則 II）。
- **Alternatives considered**: `notify` crate（依存が増え、内部でスレッド・チャネルを持つ：ADR-010 で不採用）、定期ポーリング（NFR-004 に反する：ADR-010 案C）、
  監視対象ごとのスレッド（スレッドが増える）、`FindFirstChangeNotificationW`（何が変わったか分からず毎回フォルダを読み直すことになる）、
  `ReadDirectoryChangesExW` の拡張情報（属性・時刻が取れるが、ネットワーク共有で使えない場合があり、判定は結局 stat で行う：I-09）。
- **試作実測（2026-12-02）**: スタック 64 KiB の監視スレッド1本と 64 KiB の受信バッファで監視した。無変更5秒間のスレッド CPU は 0.00 ms、監視発行後のプロセス PWS は +156 KiB（再発行前に使うコピーを含む）。[T002 測定記録](../../prototype/fswatch/RESULTS.md)

## R-02 まとめ（150 ms）とタイマーを使わない待ち（I-09）

- **Decision**: まとめの待ちは監視スレッドの中だけで行う：`GetQueuedCompletionStatus` の待ち時間を、まとめ中の変更が無ければ `INFINITE`、あれば
  「最初の変更から 150 ms」までの残り時間にする。時間が来たら、まとめ表（監視対象ごとに「正規化した相対パス → 最後の種類」、名前変更の組）を 1 つの
  `WatchEvent::Changed` にしてシンクに渡し、表を空にして `INFINITE` に戻る。`WM_TIMER`・`SetTimer` は使わない。まとめ表の項目数が `BATCH_CAP = 4,096` を
  超えたら、表を捨てて「あふれ」の印にする（R-08、A-020）。
- **Rationale**: 待ちは変更が来たときだけ始まる 1 回限りの待ちで、UI スレッドにタイマーを足さない。変更が続く間も UI に届くのは 150 ms に 1 回まで。
  表の上限で、大量の変更の間のメモリと UI の処理量が一定になる。
- **Alternatives considered**: UI スレッドの `SetTimer` で 150 ms 後に処理（変更のたびにメッセージが UI に届く、タイマー ID が要る）、まとめない（10,000 件で 10,000 回 UI が起きる）、
  末尾からの 150 ms（デバウンス：変更が続くと永久に届かない、ASM-064 の 2 秒を守れない）。
- **試作実測（2026-12-02）**: 50 ファイルを 12.10 ms で作成し、最初の完了から 150.93 ms 後に 50 件を1回で取得した。10,000 ファイルの作成・削除を逐次取得した回は20,000件、完了の取得を遅らせた回は転送0バイトの完了を受け取った（ファイル更新2,371.45 ms、受信スレッド CPU 0.00 ms）。[T002 測定記録](../../prototype/fswatch/RESULTS.md)

## R-03 監視スレッドから UI への届け方

- **Decision**: `ulide_platform::watch::FsWatch` の実装は、作るときに `WatchSink`（`Arc<dyn Fn(WatchEvent) + Send + Sync>`）を受け取る。app はシンクを
  「`Workers` の `Sender<Notify>` の複製で `Notify::FsChanged(WatchEvent)` を送り、`UiWaker::wake()`」にする（`Workers::notifier()` を足す）。
  UI スレッドは既存の `notified` の中で他の結果と同じ順に処理する（M-16 の 8 ms の予算を含む）。
- **Rationale**: 結果の窓口は 1 本のまま（`WM_APP_NOTIFY` の仕組みを再利用）。platform は app の `Notify` を知らずに済む（層の向き：原則 IV）。
- **Alternatives considered**: 監視専用のチャネルと別の `WM_APP` 番号（受け口が 2 つになる）、`PostMessageW` に直接データを載せる（所有権の受け渡しが unsafe になる）。

## R-04 タブの判定：ディスクの状態の取り直しを Io レーンで（I-09、FR-005、FR-023）

- **Decision**: UI スレッドは変更のまとまりからタブを選ぶだけ（メモリ上の比較）。選んだタブの `(TabId, path)` の列を `Job::StatTabs` として **`Lane::Io`** に送り、
  ワーカーが `FsOps::stat` を順に呼んで `Notify::TabsStat` で返す。UI スレッドは結果を受けた時点のタブの状態で `external_change::decide`（R-05）を引く。
  `Io` レーンは FIFO なので、先に依頼された保存（`Job::Save`）の後に stat が走り、結果も `Saved` の後に届く。
- **Rationale**: UI スレッドでディスク I/O をしない（原則 III）。自分の保存の通知（echo）は「保存の後の値＝新しい基準値」になるので何もしない（I-09）。
  保存と stat の順序を FIFO が保証するので、保存中の通知でも誤って競合・再読み込みにならない。外部の変更が保存の直後に来ても、実際の値で判定するので見逃さない（FR-023）。
- **Alternatives considered**: 監視スレッドで stat まで行う（タブを知らない platform が全ファイルを stat する：大量の変更で無駄）、UI スレッドで stat（I/O 禁止）、
  通知の種類だけで判定（自分の保存と区別できない：I-09 の理由）、内容のハッシュ（全体を読む：重い）。

## R-05 BRL-005 の判定表（M-012 §4.1、FR-005〜FR-014、NFR-019）

- **Decision**: `ulide_core::external_change::decide(facts: TabFacts, stat: Result<FileStat, ErrorKind>) -> Decision` の純関数。
  `TabFacts { dirty, conflict, missing, reloading, baseline: Option<Baseline>, ack: Option<Baseline> }`。
  `Decision = Nothing | Reload | Conflict | MarkMissing | ClearMissing | Defer`。順序：
  1. `Err(NotFound 以外)` → `Nothing`（WARN。M-012 §6）
  2. `!exists || is_dir` → `missing` なら `Nothing`、そうでなければ `MarkMissing`（競合も解く：SCR-010 §4）
  3. `reloading` → `Defer`（その再読み込みの完了後に 1 回だけ確かめ直す：A-015）
  4. 値 == `baseline` → `missing` なら `ClearMissing`、そうでなければ `Nothing`（自分の保存・ごみ箱からの復元）
  5. 値 == `ack`（「保持」で確認済み）→ `Nothing`（A-013）
  6. `conflict` → `Nothing`（バーは 1 つ）
  7. `dirty` → `Conflict`（`missing` も解く：M-26）
  8. それ以外（保存済み・読み取り専用・未編集の `missing`）→ `Reload`
  全条件列を EC01〜EC18（contracts/core-external.md §1）のテーブル駆動テストにする。テスト名に条件列 ID（例 `brl005_c2_unsaved_modified_becomes_conflict`）。
- **Rationale**: 判定を OS なしで網羅でき（原則 IV、FR-031）、UI スレッドの処理は表を引くだけ。
- **Alternatives considered**: controller の中に直接書く（テストしにくい）、M-012 の `on_fs_changed` の形（`&mut Tabs` と `fs` を受け取る：core が I/O 呼び出しを持ち、UI スレッドで stat することになる）。

## R-06 監視の対象の管理（M-012 §4.4、FR-002、FR-003、A-003）

- **Decision**: `ulide_core::external_change::wanted_folders(root: Option<&Path>, rules: Option<&ExcludeRules>, tabs, paths) -> Vec<PathBuf>` の純関数で
  「親フォルダを個別に監視すべきタブ」を出す：パスを持つタブのうち、ワークスペースの外、またはワークスペースの中の除外対象（`.git` を含む）の下にあるもの。
  `WatchSet { root: Option<(WatchId, PathBuf)>, folders: Vec<(PathBuf, WatchId)> }` は前回の集合との差だけ `watch`／`unwatch` する（同じフォルダは 1 つの監視を共有。
  M-012 の参照数は「そのフォルダを親に持つタブの数」として毎回数え直す）。呼ぶ契機：タブを開いた・閉じた・別名保存・単位 #9 の名前変更の追従・ワークスペースを開いた／置き換えた。
  `paths.same_path` で比べ、`final_path`（リンクの解決後）は使わない（リンク先の親を監視すると別のフォルダを見張ることになる。リンク経由の変更はリンクのある場所の通知で拾う）。
- **Rationale**: 参照数を状態として持つと、タブの追加・削除の経路ごとに増減を合わせる必要があり食い違いやすい。集合の差なら 1 か所で済み、タブの数（数十）なら毎回の計算は 1 ms 未満。
  除外対象の中のタブは、ルートの監視の除外（I-10）で落ちるため、親フォルダを別に監視して拾う（A-003）。
- **Alternatives considered**: 参照数の増減（M-012 §4.4 の書き方。経路が多い）、除外のフィルターにタブのパスを例外として渡す（監視スレッドとの間で集合を共有する必要があり、ロックが要る）。

## R-07 ツリーへの反映（M-011 §4.8、FR-018、A-004）

- **Decision**: `ulide_core::workspace::fs_apply::plan_tree(tree, changes, overflow) -> TreePlan { reload: Vec<NodeId>, root_gone: bool }` の純関数。
  変更ごとに親の相対フォルダを `Tree::node_by_path` で引き、`Loaded`（折りたたみを含む）なら：作成・名前変更後で同じ名前の子が既にある／削除・名前変更前で子が無い場合は何もしない
  （冪等。IDE 自身の操作の echo はここで消える）、それ以外はそのフォルダを読み直し対象に加える（重複は 1 つに）。内容の変更（`Modified`）はツリーに影響しない。
  あふれは読み込み済みのフォルダすべて。読み直しは単位 #8 の `Tree::reload_begin(id)`＋`Job::ListDir`（`Lane::Scan`）をそのまま使う。
  フォルダごとに「読み直し中」「もう一度」の 2 ビットを持ち、読み直し中に来た依頼は「もう一度」を立てるだけ、完了時に立っていれば 1 回だけ読み直す（FR-025）。
  選択していた項目が消えたら、単位 #9 の `sibling_after_removal` と同じ規則（次の兄弟 → 前の兄弟 → 親）で選択を移す。
- **Rationale**: 1 フォルダの読み直しは小さなフォルダで 1 ms 未満、20,000 項目でも ≤ 500 ms（単位 #8 の測定、ワーカー）。単位 #9 の R-04 と同じ「ディスクの実際の状態を読み直す」
  1 つの経路で、挿入・削除の局所的な書き換えの経路を持たない。読み直しの回数はフォルダごとに「実行中 1 ＋ 追加 1」で上限があり、大量の変更でも仕事が増え続けない。
- **Alternatives considered**: 通知の内容で項目を直接挿入・削除する（ファイルかフォルダかが分からず stat が要る、並び順の計算、失敗時の経路と食い違う）、毎回ルートから全体を読み直す（重い）。

## R-08 あふれと大量の変更（IF-002 §5、FR-024、FR-025、A-009、A-020）

- **Decision**: 監視スレッドは、完了の転送バイト数 0 または `ERROR_NOTIFY_ENUM_DIR`(1022)、またはまとめ表の上限超えで `overflow=true` を送る。UI スレッドは
  (1) ツリー：読み込み済みのフォルダすべてを読み直し対象に（R-07 のまとめ方で）、(2) タブ：その監視の範囲の、パスを持つすべてのタブを `StatTabs`、
  (3) 名前一覧：「作り直しの扱い」（`index = None`。Ctrl+P の一覧が開いていればすぐ `IndexSlice` を始める、そうでなければ次の Ctrl+P で作る）。
  あふれでない場合も、1 回のまとまりの変更が `INDEX_DIFF_MAX = 2,000` 件を超えたら名前一覧は作り直しの扱い、タブの選び出しは「範囲内の全タブ」に切り替える（照合の手間を一定にする）。
- **Rationale**: あふれた後は個々の変更が分からないので、読み込み済みの範囲だけを確かめ直すのが最小。名前一覧の全体の作り直しは 10 万件で約 2 秒の背景の処理なので、
  変更が続く間に何度も行わず、次に使うときに 1 回だけ行う（A-009）。
- **Alternatives considered**: あふれの度にすぐ一覧を作り直す（大量の変更の間に繰り返される）、バッファを大きくする（ネットワーク共有では 64 KiB を超えると失敗する：IF-002 §3）。

## R-09 名前一覧への反映（FR-019、A-018）

- **Decision**: 一覧が `Complete`／`Truncated` のとき：削除・名前変更前 → `remove(rel_dir, name)` と `remove_dir(rel)`（どちらか一方は空振り。単位 #9 の API）、
  作成・名前変更後 → `Job::ClassifyPaths { rels }`（`Lane::Scan`、`FsOps::stat`）で種類を調べ、ファイルは `insert_if_absent`（新規：既にあれば何もしない）、
  フォルダは `IndexSlice` をそのフォルダから始めて `insert_if_absent` で足す（外から中身ごと持ち込まれたフォルダ）。除外対象は捨てる。
  一覧が `Building`（作成中）のときは差分を当てず、`stale_after_build` を立て、作成の完了時に立っていれば作り直しの扱いにする（作成中の走査と差分の重複を避ける：A-018）。
- **Rationale**: 冪等な追加・削除で、IDE 自身の操作の echo や同じ通知の繰り返しでも重複しない（FR-019）。作成中の一覧は走査の待ち行列と差分が重なるため、単位 #9 A-010 と同じく作り直しで単純にする。
- **Alternatives considered**: 作成中も差分を当てる（走査がまだ来ていないフォルダのファイルが二重になる）、作成・名前変更後のたびに一覧を捨てる（Ctrl+P のたびに作り直し）。

## R-10 IDE 自身の変更の echo の抑止（FR-021、FR-022、A-002）

- **Decision**: 3 段で抑える。
  1. **一時ファイル**：`ulide_platform::fs::is_atomic_temp_name(name)` に当たる名前は監視スレッドで捨てる。既存の保存処理は `<名前>.tmp-<16 進数字 8 桁>` を生成する。保存処理と監視は接尾辞の定数を共有する。
  2. **タブ**：判定は基準値との比較（R-04・R-05）なので、自分の保存の通知は `Nothing` になる。
  3. **ツリー・一覧**：反映は冪等（R-07・R-09）。加えて `ulide_core::external_change::SelfChanges` に、単位 #9 の作成・名前変更（前後）・削除と、
     ワークスペース内への名前を付けて保存（単位 #8 の `note_created`）のパスと種類を、操作の完了時に `now` 付きで記録し、変更のまとまりから一致するもの（パスは `same_path`、
     種類が対応するもの）を 1 回だけ取り除く。記録は次のまとまりの処理のときに「記録から 2 秒を過ぎたもの」を捨てる（タイマーを使わない遅延の掃除）。上限 256 件（超えたら古いものから捨てる）。
- **Rationale**: 正しさは冪等性と実際の値の比較で保ち、記録は「IDE 自身の操作の読み直しの後に同じフォルダをもう一度読み直す」無駄（単位 #8 の 20,000 項目のフォルダで最大 500 ms）を省くためだけに使う。
  記録が外れても（通知が 2 秒以上遅れた等）表示は正しく、読み直しが 1 回増えるだけ。
- **Alternatives considered**: IDE の操作の間は通知を止める（その間の外部の変更を取りこぼす：FR-023 に反する）、記録だけに頼る（外れると重複表示）、UI のタイマーで記録を消す（タイマーが要る）。
- **試作実測（2026-12-02）**: `MoveFileExW` による上書きでは、同じ順で一時ファイルの追加・更新、置換前ファイルの削除、一時ファイルの名前変更元、置換後ファイルの名前変更先が届いた。置換を150 msの内側と外側で行うと、1回または2回のまとまりになった。一時ファイルの名前を各通知から除き、保存対象は stat の基準値で判定する必要がある。[T002 測定記録](../../prototype/fswatch/RESULTS.md)

## R-11 タブの状態と再読み込み（M-010 §4.3、FR-006〜FR-014、A-005、A-006、A-013〜A-016）

- **Decision**: `Tab` に `conflict: bool`、`confirm_on_next_save: bool`、`ack: Option<Baseline>` を足す（`missing` は単位 #9：A-001）。`Tabs` に
  `mark_conflict`・`keep_mine(id, ack)`・`reload(id, Loaded)`・`set_baseline_only(id, b)` を足す。`reload` は、内容を置き換え、カーソルを (行, 列) で保ち（行数・行の長さで切り詰め、
  選択は解除）、先頭の表示行を保ち（`TabView.top_line` を行数で切り詰め）、Undo を消し、`saved_state`・`baseline`・`read_only`・`final_path` を新しい値に、
  `conflict`・`missing`・`confirm_on_next_save`・`ack` を解き、`Highlighter` を新しく作る（単位 #6 の「本文を丸ごと置き換えるときは新しいもの」）。
  再読み込みの流れ（依頼・進み具合・結果の照合）は app の `external_flow.rs`（副作用なしの状態機械：`FileFlow` と同じ形）が持つ：
  `Job::Load`（既存）を `Io` レーンへ、`req` は自分の表に記録し、`Notify::Loaded` は controller が `external_flow` の `req` かを先に見て振り分ける。
  依頼時の `undo.state_id()` を覚え、結果の時点で違えば（再読み込み中に編集された）置き換えずに `decide` をやり直す（`Conflict`：A-006）。
  再読み込みの失敗（`TooLarge`・`InvalidEncoding`・`Platform`）は、自動なら E-101〜E-103 を 1 回出して `set_baseline_only(stat の値)`（M-27）、競合のバーからなら E-10x を出して競合のまま。
- **Rationale**: 判定（core）と流れ（app）と表示（ui）を分ける既存の形（単位 #3・#4）に合わせる。読み込みは単位 #3 の `fileio::load`（BRL-001）をそのまま使うので、開くときと同じ判定・進み具合（I-002）になる。
- **Alternatives considered**: `FileFlow` に再読み込みを足す（開く・保存の状態機械が太る）、`TabState` 列挙への置き換え（単位 #3・#4・#9 のコードを広く書き換える）。

## R-12 「保持」の後の保存の確認（FR-009、SCR-011、M-009 §4.2）

- **Decision**: `fileio::plan_save` に `SaveDecision::NeedConfirmExternal` を足す（`Overwrite` かつ `confirm_on_next_save` のとき。M-009 の設計どおり）。`FileFlow` はそれを受けたら
  書き込む前に C-006（既存の `DialogTag::ConfirmExternal`、tag 6 を再利用）を出し、［上書きする］で `check_external=false` の保存、［キャンセル］で `Cancelled`（閉じる・終了の流れは中止：BRL-006）。
  保存の成功で `on_saved` が `confirm_on_next_save`・`conflict`・`ack`・`missing` を解く。
- **Rationale**: 新しいダイアログ・tag を足さない。「保持」では基準値を更新しないので、印が無くても `write_atomic` の `expected` の比較で C-006 は出るが、
  ディスクが偶然元の値に戻った場合も確認を出す（設計書の印をそのまま実装）。
- **Alternatives considered**: 印を持たず `expected` の比較だけに頼る（設計書と違う、偶然の一致で確認が出ない）、新しい tag 15 の確認（文言が同じ C-006 なので不要）。

## R-13 競合のバー・キー・表示（SCR-010、M-029、M-033 §4.3、M-034）

- **Decision**: `ulide_ui::overlays::conflict_bar::ConflictBar { busy: bool, hover: Option<Btn>, rects }`。`Shell` のレイアウトに `conflict: Option<RectDip>`（アクティブなタブが競合のときだけ高さ 32、
  タブバーの下・エディタの上）。描画は `draw_text`（キャッシュする配置を持たない。`layout_owner` を使わない）、背景 `conflict_bar_bg`、左端 3 DIP の `warning`、文言 C-010、右寄せのボタン 2 つ
  （幅が足りなければ文言を省略記号で切る）。キーは `Command::ConflictKeep`／`ConflictReload`（Alt+K／Alt+R、M-034 の表どおり）を `keymap` に足し、`CommandContext.active_conflict` と
  エディタのフォーカスのときだけ有効。`busy`（再読み込み中）はボタンを無効にする。タブバーの `TabItem` に `conflict: bool`（`⚠`、warning 色）。キー対応表のテストは **K68〜K71**。
- **Rationale**: 設計書のとおり。メニューのアクセスキー（F・E・W・V・T）と Alt+K・Alt+R は重ならない（`messages::MENU_ACCESS`）。
- **Alternatives considered**: TaskDialog（モーダル：05 §9 の決定で不採用）。

## R-14 監視できない場合とネットワークドライブ（IF-002 §4、RSK-103、A-012）

- **Decision**: `watch` の失敗（`CreateFileW`・最初の `ReadDirectoryChangesW`。ネットワーク共有の 64 KiB 超・`ERROR_INVALID_FUNCTION` の FS・権限）と、監視中の `Failed`
  （次の発行の失敗・スレッドのパニック）は W-201（警告、次の通知まで表示：S-02）。回数は A-012（ワークスペースは開くたびに 1 回、外のフォルダは実行中 1 回）。
  `ERROR_ACCESS_DENIED`(5)／`ERROR_NOTIFY_CLEANUP` での完了は `Gone`：ルートなら「（ディスク上に無し）」＋ W-201 ＋ 範囲内の全タブの `StatTabs`、外のフォルダならそのフォルダのタブの `StatTabs` だけ（W-201 なし）。
  ネットワークドライブも同じ手順で監視を試みる（成功すれば通知を使う。届かない場合は受入の対象外：RSK-103）。保存前の確認（単位 #3 の `write_atomic` の比較）はどこでも続く。
  バッファは、ワークスペースのルート 64 KiB（IF-002 §3）、外のフォルダ（非再帰）は 4 KiB（あふれてもそのフォルダのタブの stat だけで済む。A-019）。
- **Rationale**: 監視できないことで他の機能を止めない。外のフォルダは 1 フォルダ・非再帰で変更が少なく、64 KiB を監視対象の数だけ持つ必要が無い（メモリ：SC-008）。
- **Alternatives considered**: ネットワークドライブを最初から監視しない（使える環境でも通知を捨てる）、外のフォルダも 64 KiB（10 フォルダで 640 KiB の確保）。
- **試作実測（2026-12-02）**: 4 KiB の非再帰監視で1,000件を逐次取得できた。完了の取得を遅らせた場合には転送0バイトの完了が発生し、どちらのバッファサイズでも `ERROR_NOTIFY_ENUM_DIR` の完了は観測されなかった。監視対象の直接削除は5で完了した。名前変更は500 ms以内に完了せず、その後、移動先での操作の通知は元のハンドルに届いた。親の非再帰監視は名前変更元・先を取得できたため、対象の旧パスの消失を検知するには、親のディレクトリ名の変更を同じ完了ポート・スレッドで補う。[T002 測定記録](../../prototype/fswatch/RESULTS.md)

## R-15 終了・寿命（M-001、M-48、FR-028、FR-030）

- **Decision**: `Win32FsWatch` は app が最初の監視の依頼で作り（`AppState.watch: Option<Box<dyn FsWatch>>`）、スレッドは最初の `watch` で起動、`unwatch` で 0 件になったら
  スレッドに終了を送って `join`（`CancelIoEx` → `ERROR_OPERATION_ABORTED` の完了を待ってからハンドル・バッファを解放）。IDE の終了では `shutdown()` で同じことを行い、最大 1 秒待つ（M-001 §55）。
- **Rationale**: 監視対象が無い間はスレッドもポートも無い（SC-009）。

## R-16 測定と E2E（M-037、M-54、TBL-005）

- **Decision**:
  - E2E：`ulide-perf e2e --only watch`（**E184〜E208**、25 ステップ）。外部の変更は道具（別プロセス）が行う。2 つ目のウィンドウは道具が同じ exe をもう 1 つ起動する。
  - 測定：`ulide-perf watchperf`（WP1〜WP9：反映の時間・大量の変更・アイドル・メモリ・スレッド）。`idle --s2`・`latency --s2`・`startup`・`idle`・exe の大きさで後退なし。
  - probe（`ULIDE_PERF_READY` のときだけ）：`tabs[].conflict`・`tabs[].missing`（単位 #9）・`tabs[].confirm_next`、`conflict_bar { visible, busy, keep, reload }`、
    `watch { thread, targets, root_ok, batches, overflows, stat_jobs, reloads, dir_reloads }`、`marks.fsapply`（変更の反映後の最初の描画の QPC）。
  - 試験用の入口（`ULIDE_PERF_READY` があるときだけ。M-54）：`WM_APP + 0x53`（wParam 1＝次のまとまりを強制的にあふれにする）、環境変数 `ULIDE_PERF_WATCH_FAIL=1`（`watch` を常に失敗させ W-201 を再現）、
    `ULIDE_PERF_WATCH_OFF=1`（監視を作らない：メモリの比較の基準）。通常の起動では環境変数を 1 回引くだけ（A-021）。
- **Rationale**: あふれと監視の失敗は自然には再現しにくい（あふれは時間の偶然、失敗はネットワーク共有・管理者権限が要る）ので、測定時だけの入口で決定的に試す。
  自然なあふれは WP3 の大量の変更で `overflows` を記録する（0 でも合格。起きた場合の一致を確かめる）。
- **Alternatives considered**: 管理者権限で SMB 共有を作る（NFR-015・利用者の環境を汚す）、あふれを待つ（不確実）。
