# Implementation Plan: 外部変更の検知・反映

**Branch**: `010-external-change` | **Date**: 2026-11-30 | **Spec**: [spec.md](spec.md)

**Input**: Feature specification from `specs/010-external-change/spec.md`

## Summary

ワークスペース（再帰）と、ワークスペース外・除外対象の中のタブのファイルの親フォルダ（非再帰）を `ReadDirectoryChangesW` で監視する（ADR-010、IF-002）。
監視は I/O 完了ポート 1 つ＋専用スレッド 1 本（最初の監視で作り、対象が 0 で終わる：M-48）。通知は監視スレッドの中で最初の変更から 150 ms まとめ
（`GetQueuedCompletionStatus` の待ち時間だけで実現し、UI のタイマーを使わない：I-09）、既存の `Notify` チャネルと `WM_APP_NOTIFY` で UI スレッドへ届ける。
タブは「通知の種類」ではなく **ディスクの更新日時・大きさを基準値と比べて** BRL-005 を判定する（core の純関数 `external_change::decide`）。stat は
保存と同じ FIFO の `Lane::Io` で行うので、IDE 自身の保存の通知は自然に「変更なし」になる。保存済み → 再読み込み（単位 #3 の `fileio::load`）、未保存 → 競合
（自前描画のバー SCR-010、Alt+K／Alt+R）、無い → 「ディスク上に無し」（単位 #9 の `Tab.missing`）。ツリーは読み込み済みのフォルダを単位 #8 の `reload_begin`＋
`ListDir` で読み直し（冪等な計画、フォルダごとに「実行中 1 ＋ 追加 1」）、名前一覧は冪等な差分か作り直しの扱い。IDE 自身の変更の echo は、一時ファイルの名前の
除外・基準値の比較・冪等な反映・短命の `SelfChanges` の 3 段で二重に扱わない。新しい crate・`windows` の feature・常駐のタイマーは無い。
検証は表駆動テスト（EC・TR・WT・SE・TP・IP・FW・K・CB・XF・AX）、`ulide-perf e2e --only watch`（**E184〜E208**）、`watchperf`（WP1〜WP9）。

## Technical Context

**Language/Version**: Rust 1.100.0（edition 2024、`rust-toolchain.toml` で固定：CON-001。単位 #1〜#9 と同じ）

**Primary Dependencies**: 新しい crate は追加しない。`windows` の既存の feature（`Win32_Storage_FileSystem`・`Win32_System_IO`。単位 #3 で追加済み）で足りる。
判定記録（`docs/decisions/`）は追加する依存が無いので不要

**Storage**: なし（ディスクへの書き込みなし。パス・内容をログ・測定記録に書かない：FR-033）

**Testing**: `cargo test -p ulide-core`（EC01〜EC18、TR01〜TR14、WT01〜WT12、SE01〜SE08、TP01〜TP14、IP01〜IP10）、`cargo test -p ulide-platform --features fake`（FW01〜FW04）、
`cargo test -p ulide-platform-win32`（FW10〜FW26）、`cargo test -p ulide-ui`（K68〜K71、CB01〜CB10）、`cargo test -p ulide-app`（XF01〜XF20、AX01〜AX24）、
`cargo clippy --workspace -- -D warnings`、`ulide-perf e2e --only watch`（E184〜E208）、`ulide-perf watchperf`・`startup`・`idle`・`idle --s2`・`latency --s2`（Release exe）

**Target Platform**: Windows 11 x86_64（`x86_64-pc-windows-msvc`、CRT 静的リンク）

**Project Type**: desktop-app（Win32 ネイティブ、単一プロセス・単一 exe）

**Performance Goals**（測り方は contracts/perf-cli.md §3。spec の SC と NFR の対応）:
- 外部の変更 → 画面：ツリー・タブとも中央値 ≤ 500 ms、最大 ≤ 2,000 ms（SC-001・SC-002、ASM-064。WP1・WP2）。内訳の見積もり：OS の通知 ≲ 10 ms ＋ まとめ 150 ms ＋ stat／列挙 ≲ 5 ms ＋ 読み込み（小さなファイル ≲ 5 ms）＋ 描画 ≲ 16 ms
- 大量の変更（10,000 ファイル）：応答なし 0、入力 p95 ≤ 100 ms、止んでから 5 秒以内に一致（SC-006、NFR-009。WP3）。UI に届くのは 150 ms に 1 回まで、まとめ表は 4,096 項目で頭打ち（超えたら overflow）、フォルダの読み直しは「実行中 1 ＋ 追加 1」
- アイドル：監視中の 5 秒の CPU 時間 ≤ 5 ms、変更の処理 0 回、CPU ≤ 0.1%（SC-007、NFR-004。WP5・WP6）。`.git`・除外対象の変更で UI を起こさない（WP9）
- メモリ：監視による PWS の増加 ≤ 0.5 MB（S2＋外の 10 フォルダ）、大量の変更 100 回の後の追加 ≤ 0.5 MB（SC-008、NFR-002。WP7）。見積もり：スタック 64 KiB（触れた分だけ）＋ルートのバッファ 64 KiB＋外のフォルダ 4 KiB × 10＋まとめ表（上限 4,096 項目 × 約 100 バイト ≈ 0.4 MB、まとめの後に解放）
- スレッド：監視の対象が無いとき 0、あるとき 1（SC-009。WP8）
- 後退なし：コールド起動 ≤ 100 ms（起動時に何も作らない）、S1・S2 のアイドル、入力 p95、exe ≤ 10 MB（見積もり +40〜70 KB）（SC-011）

**Constraints**: 起動時・ワークスペースを開く前に監視を作らない（CON-005）。UI スレッドでディスク I/O をしない（stat・読み込み・列挙はワーカー：原則 III）。
タイマー・ポーリング・定期の描画を足さない（まとめの待ちは監視スレッドの中の 1 回限りの待ち）。未保存のタブの内容とディスクを、利用者が選ぶまで変えない（BRL-005、例外承認の対象外）。
`unsafe` は platform-win32 だけ

**Scale/Scope**: 1 ワークスペース（〜100,000 ファイル）＋外のフォルダ数十。表駆動テスト約 170 ケース、E2E 25 ステップ、測定 1 種（9 項目）

## Constitution Check

*GATE: Must pass before Phase 0 research. Re-check after Phase 1 design.*

| # | 確認項目（憲章「開発フローと品質ゲート」） | 結果 | 根拠 |
| -- | -- | -- | -- |
| 1 | 使う性能予算の枠と見積もり（原則 I） | PASS | 起動予算：0（監視・ポート・スレッドはワークスペースを開くか外のファイルを開いたときに作る）。メモリ：監視（スタック・バッファ・まとめ表）は「プロセス基盤」5 MB の枠、タブの状態の追加（数バイト／タブ）と `SelfChanges`（≤ 256 件）は「UI 状態」2 MB の枠。合計の目標 +0.5 MB 以下（WP7）。入力経路：変化なし（競合のバーの有無はレイアウトの分岐 1 つ）。再読み込み・stat・列挙はワーカー。exe：+40〜70 KB の見積もり。すべて quickstart §3 で実測して記録 |
| 2 | 追加する依存と判定記録（原則 II） | PASS | 新しい crate なし、`windows` の feature の追加なし（`ReadDirectoryChangesW`・完了ポートは単位 #3 の feature に含まれる）。`notify` crate・ポーリングは ADR-010 で不採用（R-01） |
| 3 | 起動時・アイドル時に新たに動くものがないこと（原則 III） | PASS | 起動時の処理なし。監視スレッドは対象がある間だけ存在し、変更が無ければ `GetQueuedCompletionStatus(INFINITE)` で眠る（CPU 0）。まとめの待ちは変更が来たときだけの 1 回限り。UI のタイマーを足さない（タイマー ID の追加なし）。`.git`・除外対象・IDE の一時ファイルの変更は監視スレッドで捨てて UI を起こさない（I-10）。echo の記録の掃除はタイマーではなく次のまとまりの処理のとき（R-10）。E184・WP5・WP6・WP8・WP9・AX23 で確かめる |
| 4 | crate の依存方向と `unsafe` の位置（原則 IV） | PASS | 判定（BRL-005：NFR-019 の対象）・監視の対象の計算・echo の記録・ツリー／一覧の計画・タブの遷移は `ulide-core`（std と `ulide-platform` の型だけ）。`FsWatch` トレイトと `FakeWatch` は `ulide-platform`、`Win32FsWatch`（`CreateFileW`・`ReadDirectoryChangesW`・完了ポート）は `ulide-platform-win32`、競合のバー・キー・文言は `ulide-ui`、流れ（`ExternalFlow`・`WatchFlow`）は `ulide-app`。依存の向きは `app → ui → core`、`app → platform-win32 → platform` のまま。`unsafe` は platform-win32 だけ。BRL-005 の全条件を EC01〜EC18 の表駆動テストで網羅（FR-031、SC-010） |
| 5 | 通信・書き込み先・常駐物の追加がないこと（原則 V） | PASS | 通信なし。ディスクへの書き込みなし（読み取り・監視だけ）。監視のハンドルは削除共有を許し、利用者のフォルダの名前変更・削除を妨げない（IF-002 §2。リムーバブルドライブの取り外しは A-011）。終了で監視スレッドを止める（NFR-018）。probe・ログにパス・内容を出さない |
| 6 | 引用する設計書の ID（原則 VI） | PASS | FNC-028、FR-048〜051・069、AC-059〜062・082、BRL-004・005、EX-017〜019、ASM-018・020・021・033・064・109、NFR-002・004・005・009・018・019、ADR-010、RSK-103、IF-002、IF-009、SCR-001 §2.2・§4.6、SCR-010、SCR-011、SCR-018、M-001、M-002、M-003、M-009 §4.2、M-010 §4.3・§5、M-011 §4.8、M-012、M-014、M-016、M-020、M-027、M-029、M-033 §4.3、M-034、00_Screen_Common C-006・C-010・W-201・I-001・I-002・S-02、00_Interface_Common I-09・I-10、00_Module_Common §1.6・M-22・M-26・M-27・M-48 |

**設計書との差分（原則 VI。要件と食い違うものは無い。実装と同じ変更で各設計書に注記する）**：
- stat は UI スレッドの `fs.stat` ではなく `Lane::Io` の `Job::StatTabs`（M-012 §4.1 の 2 の具体化。UI スレッドで I/O をしない原則 III と、保存との順序：R-04）。
- 監視の対象は参照数の増減ではなく「望む集合との差」で管理（M-012 §4.4 の具体化：R-06）。除外対象の中のタブも親フォルダを監視（A-003）。
- 外のフォルダ（非再帰）のバッファは 4 KiB（IF-002 §3 の 64 KiB はルートに適用：R-14、A-019）。まとめ表の上限 4,096 項目で overflow（A-020）。
- まとめ表は監視ごとに `WatchEvent::Changed`（M-027 §5 のとおり）。監視スレッドからは `WatchSink` のクロージャで渡す（M-027 §4.1 の `tx`＋`waker` の一般化：R-03）。
- ツリーは「読み込み済み（折りたたみを含む）」のフォルダに反映（M-011 §4.8 の「展開済み」の具体化：A-004）。あふれ・2,000 件超えでの名前一覧は作り直しの扱い（IF-002 §5 の「作り直す」の時期：A-009）。作成中の一覧は完了後に作り直しの扱い（A-018）。
- 「保持」の時点のディスクの値 `ack`（A-013）。再読み込み中の編集は競合（A-006）。タブごとの再読み込みは 1 つ（A-015）。
- `Tab.conflict`・`confirm_on_next_save`・`ack`（M-010 §5 の `TabState` の代わりに単位 #9 の `missing` と同じビットの形）。`SaveDecision::NeedConfirmExternal`（M-009 §4.2 のとおり）で既存の C-006（tag 6）を再利用。
- 試験用の入口 `WM_APP + 0x53`、`ULIDE_PERF_WATCH_FAIL`、`ULIDE_PERF_WATCH_OFF`（M-54 の測定時だけ：A-021）。
- 新しいダイアログの tag・`layout_owner`・タイマー ID は使わない（競合のバーは `draw_text` で描く）。

**Post-design re-check（Phase 1 後）**：data-model・contracts・quickstart の内容で 1〜6 を再確認し、すべて PASS。新しい常駐物はワークスペース・外のタブがある間の監視スレッド 1 本だけで、
設計書（00_Module_Common §1.6、M-48）の範囲。起動時の処理・通信・書き込み・外部依存・タイマーは増えていない。Complexity Tracking は不要。

## Project Structure

### Documentation (this feature)

```text
specs/010-external-change/
├── spec.md
├── plan.md              # このファイル
├── research.md          # Phase 0（R-01〜R-16）
├── data-model.md        # Phase 1
├── quickstart.md        # Phase 1（確認手順）
├── contracts/
│   ├── core-external.md      # 判定・タブ・監視の対象・echo・ツリー／一覧の計画（EC・TR・WT・SE・TP・IP）
│   ├── platform-fswatch.md   # FsWatch・FakeWatch・Win32FsWatch（FW）
│   ├── ui-app-external.md    # キー・競合のバー・ExternalFlow・監視の管理（K68〜K71・CB・XF・AX）
│   └── perf-cli.md           # ulide-perf への追加（e2e E184〜E208、watchperf、probe、試験用の入口）
├── assumptions.md
├── checklists/requirements.md
└── tasks.md             # /feature-tasks で作成
```

### Source Code (repository root)

単位 #1〜#9 の構成（各 plan.md）に、次を **追加・変更** する。

```text
crates/
├── core/src/
│   ├── external_change.rs    # 新規：TabFacts・decide（EC）、wanted_folders・diff（WT）、SelfChanges（SE）
│   ├── tabs.rs               # conflict・confirm_on_next_save・ack、mark_conflict・keep_mine・reload・set_baseline_only、needs_close_confirm、on_saved（TR）
│   ├── fileio.rs             # SaveDecision::NeedConfirmExternal（TR14）
│   ├── workspace/fs_apply.rs # 新規：plan_tree・DirReloadState・plan_index（TP・IP）
│   └── workspace/index.rs    # insert_if_absent（IP09）
├── platform/src/
│   ├── watch.rs              # 新規：WatchId・Change・WatchEvent・WatchSink・WatchFilter・FsWatch
│   ├── fs.rs                 # is_atomic_temp_name（FW04。platform-win32 の atomic.rs も使う）
│   ├── fake.rs               # FakeWatch（FW01〜FW03）
│   └── ui.rs                 # WatchProbe・ConflictBarProbe・TabProbeItem.conflict/confirm_next・PerfMark::FsApply・perf_force_overflow
├── platform-win32/src/
│   ├── fswatch.rs            # 新規：Win32FsWatch（R-01・R-02・R-14・R-15、FW10〜FW26）
│   ├── fs/atomic.rs          # temp_name を is_atomic_temp_name と同じ規則に（共有のテスト）
│   ├── window.rs・perf.rs    # WM_APP + 0x53、probe の JSON の追加
│   └── lib.rs                # pub use Win32FsWatch
├── ui/src/
│   ├── overlays/conflict_bar.rs  # 新規：ConflictBar（CB03〜CB08）
│   ├── shell.rs              # conflict の矩形・描画・ヒット、Notice.warning
│   ├── shell/tabbar.rs       # ⚠（CB09）
│   ├── command.rs・keymap.rs # ConflictKeep・ConflictReload、active_conflict・conflict_busy（K68〜K71）
│   └── messages.rs           # C-010・ボタン・W-201・I-001・ルートの「（ディスク上に無し）」（CB10）
├── ui/tests/keymap.rs        # K68〜K71
├── app/src/
│   ├── external_flow.rs      # 新規：ExternalFlow（XF01〜XF20）
│   ├── watch_flow.rs         # 新規：WatchFlow（監視の作成・対象の差・Changed の振り分け・ツリー／一覧・echo・W-201：AX）
│   ├── workers.rs            # Job::StatTabs・ClassifyPaths、Notify::TabsStat・Classified・FsChanged、notifier()
│   ├── file_flow.rs          # NeedConfirmExternal → C-006（AX19・AX20）
│   ├── controller.rs         # AppState.watch・external、on_notify の振り分け、dispatch(Conflict*)、タブの増減・別名保存・ワークスペースの開閉で WatchFlow::sync、終了で shutdown、probe
│   └── main.rs               # Win32FsWatch のファクトリを AppHandler に渡す（ULIDE_PERF_WATCH_OFF／FAIL は測定時だけ）
└── perf/src/
    ├── fixtures.rs           # xw・outside、2 つ目のウィンドウの起動
    ├── e2e_watch.rs          # 新規：E184〜E208
    ├── watchperf.rs          # 新規：WP1〜WP9
    ├── probe.rs              # tabs[].conflict/confirm_next・conflict_bar・watch・marks.fsapply の読み取り
    └── main.rs               # e2e --only watch、watchperf
```

**Structure Decision**: 判定・計画（BRL-005、監視の対象、echo、ツリー／一覧の差分）は core（OS なしで表駆動テスト）、OS の監視は platform-win32、表示・キーは ui、
流れ（stat・再読み込みの往復、監視の管理）は app の `external_flow.rs`・`watch_flow.rs` に分けて controller を太らせない（00_Module_Common §2 の配置、単位 #3 の `file_flow.rs`・単位 #9 の `tree_ops.rs` と同じ形）。

## 実装の要点（tasks への申し送り）

1. **前提の単位**：単位 #8（`Tree::reload_begin`・`node_by_path`・`NameIndex`・`Lane::Scan` の `ListDir`／`IndexSlice`・`ULIDE_PERF_WORKSPACE`）と単位 #9（`Tab.missing`・`tabs_under`・
   `mark_missing`・`sibling_after_removal`・`tree_ops` の完了の口）が入ってからツリー・一覧・echo の部分を書く。core の `decide`・タブの遷移・`wanted_folders`・`SelfChanges`、platform の
   `FsWatch`・`Win32FsWatch`・`FakeWatch`、ui の競合のバー、app の `ExternalFlow` は単位 #3〜#7 のコードだけに依存するので先に書いてよい。単位 #9 が未実装なら `Tab.missing` を
   009 data-model §2.3 の定義どおりに作る（A-001）。
2. **試作（CON-013）**：製品コードの前に `prototype/` で `ReadDirectoryChangesW`＋完了ポートの最小の監視を作り、(a) 150 ms のまとめが `GetQueuedCompletionStatus` の待ち時間だけで動く、
   (b) 10,000 ファイルの作成・削除での overflow の起き方と CPU、(c) 原子的な保存（一時ファイル → `MoveFileExW`）が生む通知の並び、(d) 監視中のフォルダの削除での完了コード、
   (e) 4 KiB のバッファでの外のフォルダの監視、を測って `RESULTS.md` と research（R-01・R-02・R-10・R-14）に反映する。
3. **表駆動を先に**：contracts の EC・TR・WT・SE・TP・IP・FW・K・CB・XF・AX をテストとして先に書き、core → platform → ui → app の順に通す。
4. **UI スレッドで I/O をしない**：stat は `StatTabs`（Io）、種類の判定は `ClassifyPaths`（Scan）、読み込みは `Load`（Io）、列挙は `ListDir`（Scan）。AX22 で `FakeFs` の呼び出しが UI スレッドに無いことを確かめる。
5. **順序（R-04）**：`StatTabs` は必ず `Lane::Io`（保存の後に並ぶ）。結果は受けた時点のタブの状態で判定し、再読み込みの結果は依頼時の `undo.state_id()` と照合する（A-006）。
6. **echo（R-10）**：`is_atomic_temp_name` を `atomic.rs` の生成と同じ関数にして、名前の規則が食い違わないことをテストで固定する（FW04）。`SelfChanges::record` は単位 #9 の `on_op_done`（成功時）と単位 #8 の `note_created` で呼ぶ。
7. **競合のバー（R-13）**：`Shell` のレイアウトの分岐を足し、エディタの矩形が変わったら `EditorView` に知らせる（単位 #7 の検索バーと同じ経路）。Alt+K／Alt+R は `CommandContext` で有効を決める。
8. **測定（R-16）**：probe の追加と試験用の入口を先に入れてから E184〜E208・WP1〜WP9 を書く。`ULIDE_PERF_WATCH_*` は `ULIDE_PERF_READY` があるときだけ読む（M-54）。
9. **設計書の注記（原則 VI）**：上の「設計書との差分」を IF-002 §3、M-003 §4、M-009 §4.2、M-010 §5、M-011 §4.8、M-012 §4.1・§4.4、M-020、M-027 §4・§5、M-029、M-033 §4.3、
   M-037 §3、00_Module_Common §1.6 に 1〜2 行ずつ追記する。
10. **完了の確認**：`cargo test --workspace`、`ulide-perf e2e`（E01〜E208）、`watchperf`、後退なしの測定、quickstart §4 の手動確認を行い、
    `specs/010-external-change/e2e-report.md` に記録する。`quality-gate` を通す。

## Complexity Tracking

該当なし（Constitution Check に違反なし）。
