# Implementation Plan: ワークスペース・ファイルツリー・ファイル名検索

**Branch**: `008-workspace-file-tree` | **Date**: 2026-11-29 | **Spec**: [spec.md](spec.md)

**Input**: Feature specification from `specs/008-workspace-file-tree/spec.md`

## Summary

Ctrl+Shift+O の OS 標準のフォルダ選択（単位 #3 の `PickKind::OpenFolder`）でワークスペースを開き、ツリー領域に自前描画の仮想化ツリー（M-031）を表示する。フォルダは展開したときに直下だけを既存のワーカーの `Lane::Scan` で列挙し（`FsOps::list_dir`＝`FindFirstFileExW` の `FindExInfoBasic`＋`LARGE_FETCH`、5,000 件ずつ）、ワーカーで自然順に並べた塊を UI スレッドでマージする。`.git` は常に除外し、TBL-001 §5 の文法の除外規則を core に作る（設定からの読み込みは単位 #13：A-001）。
Ctrl+P のファイル名検索（SCR-002、M-033 §4.1）は単位 #7 の `TextInput` を使うオーバーレイで、名前一覧（NAME_INDEX）を初回の表示で **100 ms ずつの区切り実行** で作り（ツリーの展開を待たせない）、不変の塊を `Arc` で共有して作成中も検索する。候補は名前だけの単純な大文字小文字変換の部分一致で、上位 200 件をヒープで選ぶ（入力ごとの大きな確保なし）。10 万件を超えたら検索をワーカーへ回す（S-32）。
新しい外部の部品・スレッド・常駐物・起動時の処理は無い。検証は表駆動テスト（X・O・W・Q・D・TV・QO・K・AW）、`ulide-perf e2e --only tree`（**E134〜E158**）、`treeperf`（展開・一覧の作成・検索語の入力・メモリ）、`idle --s2`・`latency --s2`（ワークスペースを開ける最初の単位なので S2 の NFR-002・004・005 をここで初めて測る）。

## Technical Context

**Language/Version**: Rust 1.100.0（edition 2024、`rust-toolchain.toml` で固定：CON-001。単位 #1〜#7 と同じ）

**Primary Dependencies**: 新しい crate は追加しない（`globset`・`ignore`・`walkdir`・`std::fs::read_dir` を検討して不採用：R-02、R-03）。`windows` の feature も追加しない（`FindFirstFileExW` は単位 #3 で有効にした `Win32_Storage_FileSystem`）。自然順は core で実装し `StrCmpLogicalW`（shlwapi）を使わない（R-04）

**Storage**: なし（ツリー・名前一覧・検索語はメモリだけ。ディスクに書かない：FR-034）

**Testing**: `cargo test -p ulide-core`（X01〜X20、O01〜O12、W01〜W16、Q01〜Q22）、`cargo test -p ulide-platform --features fake`（D01〜D06）、`cargo test -p ulide-platform-win32`（D07〜D12）、`cargo test -p ulide-ui`（TV01〜TV22、QO01〜QO17、K57〜K61）、`cargo test -p ulide-app`（AW01〜AW22）、`cargo clippy --workspace -- -D warnings`、`ulide-perf e2e --only tree`（E134〜E158）、`ulide-perf treeperf`・`idle --s2`・`latency --s2`・`startup`・`idle`（Release exe）

**Target Platform**: Windows 11 x86_64（`x86_64-pc-windows-msvc`、CRT 静的リンク）

**Project Type**: desktop-app（Win32 ネイティブ、単一プロセス・単一 exe）

**Performance Goals**（測り方は contracts/perf-cli.md §3・§4）:
- 小さなフォルダ（≤ 50 項目）の展開：キー → 画面の p95 ≤ 16.7 ms（SC-008、TP1）
- 20,000 項目の展開：最初の表示の中央値 ≤ 100 ms、全件 ≤ 500 ms、入力の p95 ≤ 100 ms、応答なし 0（SC-009、NFR-009、TP2）
- 10 万ファイルの名前一覧の作成：中央値 ≤ 2,000 ms（温）、作成中の入力 p95 ≤ 100 ms、応答なし 0（SC-010、NFR-009、TP3）
- 10 万件での検索語の入力：p95 ≤ 16.7 ms（SC-011、NFR-005、TP4）
- メモリ：ツリー 1 項目 ≤ 64 バイト・名前一覧 1 件 ≤ 64 バイト（`heap_bytes` の表駆動テスト W15・Q21）、PWS の増加は 20,000 項目の展開で ≤ 2 MB・10 万件の一覧で ≤ 8 MB、置き換え後は開いた直後 + 2 MB 以下（SC-012、TP5）
- S2：PWS ≤ 30 MB、CPU ≤ 0.1%、入力 p95 ≤ 16.7 ms（SC-013、NFR-002・004・005、AC-087・089・090）
- 後退なし：コールド起動 ≤ 100 ms、S1 のアイドル、exe ≤ 10 MB（SC-014、NFR-001〜004）

**Constraints**: 起動時にワークスペースの処理をしない（CON-005）。UI スレッドで列挙・ディスク I/O をしない（原則 III）。並べ替えはワーカー、UI スレッドはマージ O(n) だけ。検索語の 1 文字で大きな確保をしない（ヒープ 200 件）。スレッドを増やさない（既存の Scan レーン）。名前一覧は初回の Ctrl+P まで作らず、1,000,000 件で打ち切る（M-10）。`unsafe` は platform-win32 だけ（`list_dir` の実装）

**Scale/Scope**: ワークスペース 1 つ（ASM-065）。〜100,000 ファイル（測定の規模）、上限 1,000,000 件。表駆動テスト約 150 ケース＋ランダムの比較 1,000,000 通り（Q22）、E2E 25 ステップ、測定 1 種（5 項目）＋ S2 の 2 種

## Constitution Check

*GATE: Must pass before Phase 0 research. Re-check after Phase 1 design.*

| # | 確認項目（憲章「開発フローと品質ゲート」） | 結果 | 根拠 |
| -- | -- | -- | -- |
| 1 | 使う性能予算の枠と見積もり（原則 I） | PASS | 起動予算：0（`workspace`・`quick_open` は `None`、`TreeView` は空。ツリー領域は従来の案内文）。メモリ：ツリーは「UI 状態」2 MB と「テキスト」1 MB（S2 は約 4 KB）、名前一覧は「予備」13 MB の枠で使ったときだけ（10 万件 ≈4.1 MB、ワークスペースを閉じたら解放）。入力経路（03 §6.2）：選択の移動は表示行の再描画だけ、検索語の 1 文字で 10 万件の部分一致 ≈1〜3 ms ＋ 12 行の描画、10 万件超はワーカー。exe：+60〜120 KB の見積もり（R-15）。すべて quickstart §3 で実測して記録する |
| 2 | 追加する依存と判定記録（原則 II） | PASS | 新しい外部 crate なし（`globset`・`ignore`・`walkdir` は不採用：R-02、R-03）。`windows` の feature の追加もなし。shlwapi（`StrCmpLogicalW`）も使わない（R-04）。判定記録（`docs/decisions/`）は追加する依存が無いので不要 |
| 3 | 起動時・アイドル時に新たに動くものがないこと（原則 III） | PASS | ワークスペースは利用者が開くまで何もしない（CON-005）。名前一覧は初回の Ctrl+P で作り始め、完了したら止まる（A-009：一度きりの処理で常駐しない）。タイマー・定期の描画・ポーリングを足さない（I-005 の更新はスライスの結果の到着ごと）。新しいスレッドなし（Scan レーンは最初の依頼で作られる既存の仕組み）。外部変更の監視（常駐の監視スレッド）は単位 #10 で、この単位は張らない。放置で CPU 0（E158） |
| 4 | crate の依存方向と `unsafe` の位置（原則 IV） | PASS | 除外・自然順・ツリー・名前一覧は `ulide-core`（std と `ulide-platform` のトレイトだけ。`FakeFs` でテスト）。ツリーとファイル名検索の画面は `ulide-ui`、流れ（開く・列挙・スライス・検索の振り分け）は `ulide-app`、`list_dir` の実装と probe の JSON だけ `ulide-platform-win32`。依存の向きは `app → ui → core`、`app → platform-win32 → platform` のまま。`unsafe`（`FindFirstFileExW`）は platform-win32 だけ。BRL-011 の 1〜4 と自然順・並び順は contracts/core-workspace.md の全条件を表駆動テストで網羅し、ランダムな比較で素朴な全探索と一致を確かめる（FR-035、SC-007） |
| 5 | 通信・書き込み先・常駐物の追加がないこと（原則 V） | PASS | 通信なし。ファイル・レジストリへの書き込みなし（フォルダ選択ダイアログは単位 #3 と同じ `FOS_DONTADDTORECENT`：RSK-101 の範囲は変わらない）。常駐物なし。利用者のフォルダの中身を読まない（名前だけ）。probe は名前（表示用に置き換えた文字列）・件数・状態・矩形だけで、パス・検索語・内容を返さない（contracts/perf-cli.md §5）。E2E の ACL（`DenyGuard`）とジャンクションは `target/ulide-perf/data/` の中だけで、終了時に ACL を戻す |
| 6 | 引用する設計書の ID（原則 VI） | PASS | FNC-009〜011・013、FR-010〜014・030・068、AC-015〜020・087・089・090、BRL-011、ASM-042・043・065・068・071・081・082・104、EX-007〜009、NFR-001〜005・009、CON-004・005、BP-002、03 §6.2・§6.3、SCR-001 §2.1・§4.2、SCR-002、SCR-016、TBL-001 §5、IF-007、IF-009 §3.4、M-003・011・020・028・031・033 §4.1・034・037、00_Screen_Common E-201・I-003・I-005・I-007・S-12・S-13・S-15・S-17・S-32・S-45、00_Module_Common M-10・M-25・M-50・M-51・M-54、00_Interface_Common I-20 |

**設計書との差分（原則 VI。要件と食い違うものは無い。実装と同じ変更で各設計書に注記する）**：
- 名前一覧の作成は 1 つのジョブではなく 100 ms ずつのスライスを UI が出し直す（M-011 §4.7 手順 1・M-003 §4.1 の具体化：R-01）。I-005 の更新はスライスごと。
- ツリーの項目は名前を 1 本の領域に持つ `Node { name_off, name_len, parent, kind, state, expanded, children }`（M-011 §5 の `name: OsString`・`children: Vec` の代わり：R-05）。名前一覧は相対フォルダを塊ごとのフォルダ表で共有する（M-011 §5 の `rel_off/rel_len` の代わり：R-07）。
- `DirEntry` から `unreadable` を外す（M-020 §5。子フォルダの読み取り不可は展開時の `PermissionDenied`：M-028 §4.4 と同じ考え方：R-02）。
- ツリーの入力は `Vec<Command>` ではなく `TreeAction`（展開・折りたたみ・開く・フォルダを開く）を返し、選択・スクロールは `TreeView` の中で処理する（M-031 §4.2 の `tree.select` 等をコマンドにしない：R-08）。
- 候補の一致部分は太字ではなく `focus_border` の色（SCR-002 §1：A-007）。
- 自然順は core の自前の比較（SCR-001 §2.1 の「`StrCmpLogicalW` 相当」：R-04）。
- ファイル名検索のフォーカスは `Area` を増やさず副フォーカス（単位 #7 の検索バーと同じ：R-09）。
- `OpenFrom::{Tree, QuickOpen}` と `Effect::FocusEditor` を足す（M-009／M-002 の `file.open_path { from }` の具体化：R-11、A-004）。
- 子フォルダの読み取り不可以外の失敗（消えていた・入出力エラー）も「（読み取り不可）」（M-011 §6 の拡張：A-005）。
- 測定の窓口に `Window::mark_perf`・probe の `tree`・`quick_open`・`marks`、`ULIDE_PERF_WORKSPACE`（M-54 の実装）、S2 の生成（M-037 §4.5）を足す（R-14）。
- `LayoutKey.owner` に `QUICK_OPEN_INPUT = 0xFFFF_FF03` を足し、`0xFFFF_FF04` を単位 #9 のツリーの名前入力の予約として表に書く（`ulide_platform::ui::layout_owner` の 1 か所の表：単位 #4 の A-017）。
- ダイアログのタグ `9`（フォルダ選択）・`10`（E-201）（既存の 1〜8 と重ならない：R-12）。

**Post-design re-check（Phase 1 後）**：data-model・contracts・quickstart の内容で 1〜6 を再確認し、すべて PASS。新しい常駐物・起動時の処理・通信・書き込み先・外部依存・スレッドは増えていない。Complexity Tracking は不要。

## Project Structure

### Documentation (this feature)

```text
specs/008-workspace-file-tree/
├── spec.md
├── plan.md              # このファイル
├── research.md          # Phase 0（R-01〜R-15）
├── data-model.md        # Phase 1
├── quickstart.md        # Phase 1（確認手順）
├── contracts/
│   ├── core-workspace.md       # 除外・自然順・ツリー・名前一覧（X・O・W・Q：表駆動テストの正）
│   ├── platform-fs-listdir.md  # list_dir・測定の窓口（D）
│   ├── ui-tree-quickopen.md    # TreeView・QuickOpen・キー・コマンド・app の流れ（TV・QO・K57〜K61・AW）
│   └── perf-cli.md             # ulide-perf への追加（e2e E134〜E158、treeperf、idle/latency --s2、probe）
├── assumptions.md
├── checklists/requirements.md
└── tasks.md             # /feature-tasks で作成
```

### Source Code (repository root)

単位 #1〜#7 の構成（各 plan.md）に、次を **追加・変更** する。

```text
crates/
├── core/src/
│   ├── lib.rs              # pub mod workspace
│   ├── workspace.rs        # 新規：Workspace（rev・tree・rules・index・pending）、accept(rev)（M-011）
│   ├── workspace/exclude.rs  # 新規：ExcludeRules（R-03、X01〜X20）
│   ├── workspace/natural.rs  # 新規：natural::cmp、sort_entries（R-04、O01〜O12）
│   ├── workspace/tree.rs     # 新規：Tree・Node・DirState・append_sorted・reload（R-05、W01〜W16）
│   └── workspace/index.rs    # 新規：NameIndex・IndexChunk・scan_slice・query（R-07、Q01〜Q22）
├── platform/src/
│   ├── fs.rs               # DirEntry、FsOps::list_dir（R-02）
│   ├── ui.rs               # PerfMark・Window::mark_perf、TreeProbe・QuickOpenProbe・WindowHandler::probe_tree／probe_quick_open、layout_owner::QUICK_OPEN_INPUT
│   └── fake.rs             # FakeFs：put_dir・deny_dir・put_link_dir・fail_dir・list_dir・list_calls（D01〜D06）
├── platform-win32/src/
│   ├── fs.rs               # list_dir（FindFirstFileExW、D07〜D12）
│   ├── window.rs           # mark_perf（次の EndPaint の QPC）
│   └── perf.rs             # probe の JSON に "tree"・"quick_open"・"marks"
├── ui/src/
│   ├── lib.rs              # pub mod tree_view、overlays::quick_open の再輸出
│   ├── tree_view.rs        # 新規：TreeView（R-08、TV01〜TV22）
│   ├── overlays/quick_open.rs  # 新規：QuickOpen（R-10、QO01〜QO17）
│   ├── overlays.rs         # QuickOpen を足す（単位 #7 の入れ物）
│   ├── shell.rs            # set_tree_hint（ワークスペースがあるときツリー領域を描かない）、tree_rect
│   ├── command.rs          # FileOpenFolder・FileQuickOpen を is_available に
│   └── messages.rs         # E-201・I-003・I-005・I-007、「（読み取り不可）」「読み込み中…」「{n} 件」「200 件以上…」「フォルダを開く」
├── ui/tests/keymap.rs      # K57〜K61
├── app/src/
│   ├── main.rs             # mod workspace_flow、ULIDE_PERF_WORKSPACE（READY があるときだけ：M-54）
│   ├── workspace_flow.rs   # 新規：open_folder・on_picked・on_dir_listed・expand・collapse・open_node・quick_open・on_index_chunk・query・note_created（R-01、R-11〜R-13、AW01〜AW22）
│   ├── controller.rs       # AppState.workspace・tree_view・quick_open、ctx() の workspace_open・tree_selection、key_down／char_input／ime／mouse／paint の振り分け（R-09）、dispatch(FileOpenFolder／FileQuickOpen)、on_save_finished の note_created、probe_tree／probe_quick_open
│   ├── file_flow.rs        # OpenFrom::Tree／QuickOpen、Effect::FocusEditor（R-11）
│   └── workers.rs          # Job::ListDir・IndexSlice・QueryIndex、Notify::DirListed・IndexChunk・QueryDone（Scan レーン、cancels の登録）
└── perf/src/
    ├── fixtures.rs         # ws_a・ws_b・ws_deny・ws_noaccess・ws_link・ws_100k・s2（M-037 §4.5）
    ├── e2e_tree.rs         # 新規：E134〜E158
    ├── treeperf.rs         # 新規：TP1〜TP5
    ├── probe.rs            # "tree"・"quick_open"・"marks" の読み取り
    ├── latency.rs・main.rs # --s2、--only tree、treeperf サブコマンド
    └── dialog.rs           # フォルダ選択の Enter の再送（R-14）
```

**Structure Decision**: 除外・並び順・ツリー・名前一覧の判定とデータ構造は core（M-011、OS なしでテスト）、ツリーとファイル名検索の画面は ui（M-031・M-033）、開く流れ・ワーカーとの往復・古い結果の破棄・キーとマウスの振り分けは app（M-002 の部分集合、`workspace_flow.rs` に分けて controller を太らせない）、OS の列挙と測定用の出力だけ platform-win32（00_Module_Common §2 の配置）。

## 実装の要点（tasks への申し送り）

1. **前提の単位**：単位 #5（クリップボード・IME）と #7（`TextInput`・`search::fold`・`overlays.rs`・`Lane::Scan` の初めての利用）が入ってから ui・app を書く。core（exclude・natural・tree・index）と platform の `list_dir`・`FakeFs` は単位 #2〜#4 のコードだけに依存するので先に書いて表（X・O・W・Q・D）を通せる。#7 の `fold` が未実装なら同じ関数を `ulide_core::text::fold` に置いて共有する（R-06）。
2. **表駆動を先に**：contracts の X・O・W・Q・D・TV・QO・K・AW をテストとして先に書き、core → platform → ui（TreeView → QuickOpen）→ app（workers → workspace_flow → controller）の順に通す。
3. **Scan レーンの共有（R-01）**：`IndexSlice` は 100 ms で必ず返す。UI は `Notify::IndexChunk` の `rev` が今のワークスペースと同じで `cursor` があるときだけ次のスライスを出す。`ListDir` と `IndexSlice` は `cancels` に登録し、置き換えで立てる。結果は `rev`（と `req`）が一致したときだけ反映（FR-005）。
4. **並べ替えはワーカー（R-04）**：ワーカーが 5,000 件の塊を `(file?, natural::cmp)` で並べて `DirListed` で送り、UI は `Tree::append_sorted` で既存の子とマージするだけ。表示行は変更のあったフォルダの範囲だけ作り直す（TV22）。
5. **入力の振り分け（R-09）**：`key_down` の先頭でファイル名検索（表示中）→ 単位 #7 の検索バー → `Shell::on_key_down` → `PassToView` で `Area::Tree` なら `TreeView::on_key`、`Area::Editor` なら従来。`char_input`・`ime` も同じ順。マウスは表示中のファイル名検索 → ツリー領域なら `TreeView::on_mouse` → 従来。ファイル名検索の外のクリックは閉じてから従来の経路へ（A-010）。
6. **描画の順（R-09）**：`paint_editor_base` → エディタ → `TreeView::paint`（ワークスペースがあるとき、ツリー領域を 1 DIP 内側に）→ `paint_chrome`（`set_tree_hint(false)` ならツリー領域を塗らない）→ 検索バー → `QuickOpen::paint`。フォーカス枠は `paint_chrome` が描く。
7. **開く・フォーカス（R-11）**：ツリー・候補からは `FlowIn::CmdOpenPath(path, OpenFrom::Tree|QuickOpen)`。`Effect::FocusEditor` で `shell.set_focus(Area::Editor)`。開いた後にエラーなら動かさない（AW15）。
8. **IDE 内の保存の反映（R-13）**：`on_save_finished` で `save_as` かつ `path` がルートの中なら `workspace_flow::note_created`。単位 #9 用に `Tree::reload_begin`・`node_by_path`・`NameIndex::insert/remove`・`TreeView::select/reveal/row_rect` を公開しておく。
9. **測定（R-14）**：probe に `tree`・`quick_open`・`marks` を足してから E134〜E158 を書く。`mark_perf(TreeListed)` は `DirListed` の反映後、`IndexDone` は `Complete` の反映後、`Candidates` は候補の更新後に呼ぶ。`ULIDE_PERF_WORKSPACE` は `ULIDE_PERF_READY` があるときだけ読む（M-54）。`ws_100k` の生成は初回だけ（ハッシュで再利用）。E151・E149 の ACL は `DenyGuard` で必ず戻す。
10. **設計書の注記（原則 VI）**：上の「設計書との差分」を M-003 §4、M-011 §4.2・§4.7・§5・§6、M-020 §5、M-028 §4.4、M-031 §4.2・§5、M-033 §4.1、M-037 §3・§4.5、SCR-001 §2.1、SCR-002 §1、00_Module_Common（M-54 の実装済み）、`ulide_platform::ui::layout_owner` の表に 1〜2 行ずつ追記する。
11. **完了の確認**：`cargo test --workspace`、`ulide-perf e2e`（E01〜E158）、`treeperf`、`idle --s2`、`latency --s2`、`startup`・`idle`・exe の大きさ（後退なし）、quickstart §4 の手動確認を行い、`specs/008-workspace-file-tree/e2e-report.md` に記録する。`quality-gate` を通す。

## Complexity Tracking

該当なし（Constitution Check に違反なし）。
