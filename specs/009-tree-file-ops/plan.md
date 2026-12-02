# Implementation Plan: ツリーからのファイル操作：作成・名前変更・削除

**Branch**: `009-tree-file-ops` | **Date**: 2026-11-29 | **Spec**: [spec.md](spec.md)

**Input**: Feature specification from `specs/009-tree-file-ops/spec.md`

## Summary

単位 #8 のツリー（`Tree`・`TreeView`・`NameIndex`）に、作成・名前変更・削除（FNC-025〜027）を足す。名前は単位 #7 の `TextInput` を
ツリーの行に重ねて入力し（`layout_owner` の予約 `0xFFFF_FF04`）、確定時に core の `name::validate`（BRL-009 の 6 条件、表駆動）で
検証する。ディスクの操作（`FsOps::create_file`／`create_dir`／`rename`／`delete_permanent`、`Recycle::move_to_recycle`）は
既存の `Lane::Io`（読み込み・保存と同じ FIFO）で行い、結果の後は単位 #8 の `Tree::reload_begin`＋`ListDir` で親を読み込み直して
ディスクの実際の状態を表示する（FR-047 を 1 つの経路で満たす）。削除は設計書（IF-004、I-12）どおりシェルの `IFileOperation` で
ごみ箱へ移し、`SHQueryRecycleBinW` と `PreDeleteItem` の 2 段で「ごみ箱へ移動できない」を検出して SCR-013 の再確認へ回す
（確認なしの完全削除を起こさない）。シェルの操作は削除のたびに作って終わる STA スレッドで行い、何も常駐させない。
開いているタブは名前変更に追従し（`Tabs::on_path_renamed`）、削除で消えたファイルのタブは「[ディスク上に無し]」（`Tab.missing`）
になる。新しい外部の部品・常駐スレッド・起動時の処理は無い。検証は表駆動テスト（NV・DL・TT・W・Q・FX・RB・K・CM・TN・WF）、
`ulide-perf e2e --only ops`（**E159〜E183**）、`treeopperf`（TO1〜TO9）。

## Technical Context

**Language/Version**: Rust 1.100.0（edition 2024、`rust-toolchain.toml` で固定：CON-001。単位 #1〜#8 と同じ）

**Primary Dependencies**: 新しい crate は追加しない。`windows` の既存の feature（`Win32_UI_Shell`・`Win32_UI_Shell_Common`・
`Win32_System_Com`・`Win32_Storage_FileSystem`）と `windows-core` の `#[implement]`（`text.rs` で使用済み）で足りる見込み。
ビルドで feature の不足が分かった場合だけ、既存 crate の feature の追加として BP-102 の判定記録（`docs/decisions/`）を残す（T003）

**Storage**: なし（利用者が指示したファイル・フォルダの作成・名前変更・削除だけ。設定・ログ・測定記録に名前・パスを書かない：FR-030）

**Testing**: `cargo test -p ulide-core`（NV01〜NV26、DL01〜DL12、TT01〜TT12、W17〜W20、Q23〜Q27）、`cargo test -p ulide-platform --features fake`
（FX01〜FX06、RB01〜RB03）、`cargo test -p ulide-platform-win32`（FX07〜FX14、RB04〜RB08）、`cargo test -p ulide-ui`（K62〜K67、CM01〜CM09、
TN01〜TN20）、`cargo test -p ulide-app`（WF01〜WF28）、`cargo clippy --workspace -- -D warnings`、`ulide-perf e2e --only ops`（E159〜E183）、
`ulide-perf treeopperf`・`startup`・`idle`・`idle --s2`・`latency --s2`（Release exe）

**Target Platform**: Windows 11 x86_64（`x86_64-pc-windows-msvc`、CRT 静的リンク）

**Project Type**: desktop-app（Win32 ネイティブ、単一プロセス・単一 exe）

**Performance Goals**（測り方は contracts/perf-cli.md §3）:
- 名前入力の表示・入力：p95 ≤ 16.7 ms（SC-008、NFR-005、TO1・TO2）
- 小さなフォルダでの作成・名前変更：Enter → ツリーの表示の中央値 ≤ 100 ms・p95 ≤ 200 ms（SC-009、TO3）
- 20,000 項目のフォルダでの作成：中央値 ≤ 500 ms、入力 p95 ≤ 100 ms、応答なし 0（SC-010、NFR-009、TO4）
- ごみ箱への移動：1 ファイルの中央値 ≤ 1,000 ms（2 回目以降）、10,000 ファイルの間の入力 p95 ≤ 100 ms・応答なし 0、1,000 ファイルの完全削除の応答なし 0（SC-011、NFR-009、TO5〜TO7）
- メモリ：初回のごみ箱移動 +3 MiB 以下、初回後から追加 20 回で +2 MiB 以下・追加 80 回で +3 MiB 以下。追加 40 回後から 60・80 回後の高い方まで +0.75 MiB 以下。続く作成・名前変更 100 回は +0.5 MiB 以下、最終 PWS は 30 MiB 以下（SC-012、NFR-002、TO8）。
- 後始末：操作の前後で IDE ワーカー数が同じ、操作用 STA は終了済み、プロセス全体の 5 秒の CPU 時間 ≤ 5 ms（SC-013、NFR-004、TO9・E181・E183）。
- 後退なし：コールド起動 ≤ 100 ms、S1・S2 のアイドル、入力 p95、exe ≤ 10 MB（SC-014、NFR-001〜005）

**Constraints**: 起動時にこの機能の準備をしない（COM の初期化・シェルの DLL の読み込みは最初の削除のとき）。UI スレッドでディスク I/O を
しない（原則 III）。常駐のスレッド・タイマーを足さない（STA スレッドは削除の間だけ）。確認なしの完全削除を起こさない（ASM-022）。
操作は同時に 1 つ。`unsafe` は platform-win32 だけ

**Scale/Scope**: 1 ワークスペース、単一選択（S-45）。表駆動テスト約 170 ケース、E2E 25 ステップ、測定 1 種（9 項目）

## Constitution Check

*GATE: Must pass before Phase 0 research. Re-check after Phase 1 design.*

| # | 確認項目（憲章「開発フローと品質ゲート」） | 結果 | 根拠 |
| -- | -- | -- | -- |
| 1 | 使う性能予算の枠と見積もり（原則 I） | PASS | 起動予算：0（`tree_op` は `None`、COM・シェルは初回の削除まで触らない）。メモリ：名前入力・確認の状態は「UI 状態」2 MB の枠で数 KB。シェルのコピーエンジン（初回の削除で読み込まれる DLL と作業領域）は「予備」13 MB の枠で +3 MB 以下を目標に実測する（TO8）。入力経路：名前入力は 1 行の整形と描画だけ（単位 #7 の検索語の欄と同じ）。読み込み直しはワーカーで、UI は単位 #8 のマージだけ。exe：+40〜80 KB の見積もり（R-15）。すべて quickstart §3 で実測して記録 |
| 2 | 追加する依存と判定記録（原則 II） | PASS | 新しい crate なし。`windows` の既存の feature と `windows-core::implement`（使用済み）。不足した場合の feature の追加だけ判定記録を残す（T003）。`SHFileOperationW`・自前のごみ箱を検討して不採用（R-01） |
| 3 | 起動時・アイドル時に新たに動くものがないこと（原則 III） | PASS | 起動時の処理なし。ディスクの操作は既存の Io レーン（最初の依頼で作られる既存の仕組み）。ごみ箱への移動の STA スレッドは操作の間だけ存在し `join` で終わる（RB08・E181・TO9 で確かめる）。タイマー・ポーリング・定期の描画を足さない。操作の後は何もしない（E183） |
| 4 | crate の依存方向と `unsafe` の位置（原則 IV） | PASS | 名前の検証・削除の計画・タブの追従・ツリーと名前一覧の更新は `ulide-core`（std と `ulide-platform` のトレイトだけ）。名前入力・メニュー・文言は `ulide-ui`、流れ（状態・ジョブ・保存の待ち合わせ）は `ulide-app` の `tree_ops.rs`、OS の操作（`CreateFileW`・`MoveFileExW`・`IFileOperation`）は `ulide-platform-win32`。依存の向きは `app → ui → core`、`app → platform-win32 → platform` のまま。`unsafe` は platform-win32 だけ。BRL-009（NFR-019 の対象）と BRL-010 は contracts/core-fileops.md §1・§2 の全条件を表駆動テストで網羅（FR-031、SC-007） |
| 5 | 通信・書き込み先・常駐物の追加がないこと（原則 V） | PASS | 通信なし。書き込み先は利用者が指示した作成・名前変更・削除の対象と OS のごみ箱だけ（ASM-017）。レジストリへの書き込みは IDE からはしない（シェルの仕組みが行う分は既存の RSK-101 の範囲、PO 判定待ち：A-014）。常駐物なし。エラーログに名前・パスを書かない。E2E のごみ箱の項目・`subst`・ACL・ロックは道具が必ず戻し、残っていないことを記録する（contracts/perf-cli.md §4） |
| 6 | 引用する設計書の ID（原則 VI） | PASS | FNC-025〜027、FR-042〜047・068、AC-053〜058、BRL-009・010、EX-019〜023、ASM-017・022・082、NFR-001〜005・009・017・019、BP-004、IF-004、IF-009 §3.5、SCR-001 §2.1・§4.2・§5、SCR-012、SCR-013、SCR-018、M-002 §4.2、M-010 §4.7・§4.9、M-011 §4.4〜§4.6、M-020、M-028 §4.5・§4.8、M-031、M-034、00_Screen_Common C-007・C-008・E-202・E-203・E-901・§3.2.3・§3.2.4・S-13・S-30・S-31・S-45・S-47、00_Module_Common M-22・M-24、00_Interface_Common I-12・I-13、RSK-101 |

**設計書との差分（原則 VI。要件と食い違うものは無い。実装と同じ変更で各設計書に注記する）**：
- 操作の後は成功・失敗とも親を読み込み直す（M-011 §4.5 の「成功後に再列挙」を失敗時にも。R-04）。名前変更は先に `Tree::rename_node` で付け替える。
- ディスクの操作は `Lane::Io`（M-003 のレーンの割り当ての具体化：R-03）。ごみ箱への移動は Io レーンのジョブの中で STA スレッドを作って待つ（M-028 §4.8 の「専用の STA スレッド」の具体化、スタック 256 KiB：R-02）。
- `Tab.missing`（M-010 §5 の状態の最小限。単位 #10 が外部要因で使う：R-08、A-005）。`needs_close_confirm` に含める（M-22 の実装）。
- `TreeView` の入力は単位 #8 の `TreeAction` に `CommitName`・`CancelName`・`ContextMenu` を足す（M-031 §4.2 の `Vec<Command>` の代わり。単位 #8 の R-08 と同じ）。
- `Command::TreeOpen`・`TreeCopyPath`、`CommandContext.tree_busy`・`tree_selection_is_file`（M-034 §5・§4.5 の具体化：R-10、R-11）。
- `NameIndex::rename_dir`・`remove_dir`（M-011 §4.8 の差分の反映の先取り：R-07）。
- 名前入力のフォーカス喪失・未変更・空の扱い（SCR-001 §2.1 No.6・§4.2 の具体化：A-002）、操作は同時に 1 つ（SCR-012 §4 の拡張：A-001）。
- ダイアログのタグ 11〜14、`layout_owner::TREE_NAME_INPUT = 0xFFFF_FF04`（単位 #8 の予約の定数化）。
- 測定の窓口に `PerfMark::TreeOp`・probe の `tree.op`・`editing`・`tabs[].missing`・`popup`、`treeopperf`（M-037 §3）。

**Post-design re-check（Phase 1 後）**：data-model・contracts・quickstart の内容で 1〜6 を再確認し、すべて PASS。新しい常駐物・起動時の処理・
通信・外部依存・常駐スレッドは増えていない（STA スレッドは操作の間だけで、RB08・TO9 で確かめる）。Complexity Tracking は不要。

## Project Structure

### Documentation (this feature)

```text
specs/009-tree-file-ops/
├── spec.md
├── plan.md              # このファイル
├── research.md          # Phase 0（R-01〜R-15）
├── data-model.md        # Phase 1
├── quickstart.md        # Phase 1（確認手順）
├── contracts/
│   ├── core-fileops.md              # 名前の検証・削除の計画・タブ・ツリー・名前一覧（NV・DL・TT・W17〜W20・Q23〜Q27）
│   ├── platform-fileops-recycle.md  # FsOps の 4 メソッド・Recycle（FX・RB）
│   ├── ui-app-fileops.md            # キー・コマンド・名前入力・メニュー・app の流れ（K62〜K67・CM・TN・WF）
│   └── perf-cli.md                  # ulide-perf への追加（e2e E159〜E183、treeopperf、probe）
├── assumptions.md
├── checklists/requirements.md
└── tasks.md             # /feature-tasks で作成
```

### Source Code (repository root)

単位 #1〜#8 の構成（各 plan.md）に、次を **追加・変更** する。

```text
crates/
├── core/src/
│   ├── workspace/name.rs     # 新規：NameReason・validate（R-05、NV01〜NV26）
│   ├── workspace/delete.rs   # 新規：DeletePlan・plan・decide（R-06、DL01〜DL08）
│   ├── workspace/tree.rs     # rename_node・set_deleting・sibling_after_removal（R-04、W17〜W20）
│   ├── workspace/index.rs    # rename_dir・remove_dir（R-07、Q23〜Q27）
│   └── tabs.rs               # Tab.missing・on_path_renamed・tabs_under・mark_missing・clear_missing（R-08、TT01〜TT12）
├── platform/src/
│   ├── fs.rs                 # FsOps::create_file・create_dir・rename・delete_permanent、Recycle・RecycleOutcome
│   ├── fake.rs               # FakeFs の 4 メソッド・set_readonly・lock・fail_op、FakeRecycle（FX01〜FX06、RB01〜RB03）
│   └── ui.rs                 # PerfMark::TreeOp、TreeProbe.op／editing、TabProbe.missing、layout_owner::TREE_NAME_INPUT
├── platform-win32/src/
│   ├── fs.rs                 # 4 メソッド（FX07〜FX14）
│   ├── recycle.rs            # 新規：Win32Recycle・ProgressSink（R-01・R-02、RB04〜RB08）
│   ├── error.rs              # map_error に COPYENGINE_E_* と AlreadyExists 系
│   └── perf.rs               # probe の JSON の追加
├── ui/src/
│   ├── tree_view.rs          # 名前入力（NameEdit・仮の行）、削除中、右クリック・Shift+F10（R-09、TN01〜TN20）
│   ├── shell.rs・shell/menu.rs  # PopupOwner::Tree とツリーのメニュー（R-10）
│   ├── shell/tabbar.rs       # 「[ディスク上に無し]」と取り消し線
│   ├── command.rs            # TreeOpen・TreeCopyPath、tree_busy・tree_selection_is_file、is_available（CM01〜CM09）
│   └── messages.rs           # E-202・E-203・C-007・C-008・「削除中…」・「[ディスク上に無し]」・メニューの項目
├── ui/tests/keymap.rs        # K62〜K67
├── app/src/
│   ├── tree_ops.rs           # 新規：begin_create・begin_rename・commit_name・begin_delete・on_confirm・on_op_done・on_recycle_done・deferred_saves（WF01〜WF28）
│   ├── workers.rs            # Job::CreateEntry・RenameEntry・RecycleEntry・DeletePermanent、Notify::OpDone・RecycleDone、Arc<dyn Recycle>
│   ├── controller.rs         # AppState.tree_op、ctx() の tree_busy・tree_selection_is_file、dispatch(Tree*)、dialog_done の tag 11〜14、フォーカス喪失で確定、保存の待ち合わせ
│   └── main.rs               # Win32Recycle を Workers に渡す
└── perf/src/
    ├── fixtures.rs           # ops・ops_big・norecycle（subst）、RecycleGuard・SubstGuard・LockGuard
    ├── recyclebin.rs         # 新規：ごみ箱フォルダの列挙・元に戻す・後始末（R-12）
    ├── e2e_ops.rs            # 新規：E159〜E183
    ├── treeopperf.rs         # 新規：TO1〜TO9
    ├── probe.rs              # tree.op・editing・tabs[].missing・popup・marks.treeop の読み取り
    └── main.rs               # e2e --only ops、treeopperf
```

**Structure Decision**: 判定（名前・削除の決定表）とデータの更新（タブ・ツリー・名前一覧）は core（OS なしでテスト）、名前入力・メニュー・文言は ui、
操作の状態・ジョブの往復・保存の待ち合わせは app（`tree_ops.rs` に分けて controller を太らせない）、OS の操作は platform-win32（00_Module_Common §2 の配置）。

## 実装の要点（tasks への申し送り）

1. **前提の単位と試作**：単位 #7（`TextInput`）と #8（`Tree`・`TreeView`・`NameIndex`・`TreeAction`・`Lane::Scan` の `ListDir`・`ULIDE_PERF_WORKSPACE`）が
   入ってから ui・app を書く。core の `name`・`delete`・`tabs` と platform の 4 メソッド・`FakeRecycle` は単位 #2〜#4 のコードだけに依存するので先に書いてよい。
   製品コードの前に、ごみ箱を使えないドライブの再現（`subst`）と STA スレッドのスタック（256 KiB で 10,000 ファイル）を `prototype/` で試す（CON-013、R-02・R-12）。
2. **表駆動を先に**：contracts の NV・DL・TT・W・Q・FX・RB・K・CM・TN・WF をテストとして先に書き、core → platform → ui → app の順に通す。
3. **確認なしの完全削除を起こさない**：`Win32Recycle` は `SHQueryRecycleBinW` の失敗と `PreDeleteItem` の検出のどちらでも何もせずに `CannotRecycle` を返す。
   `delete_permanent` を呼ぶのは `PERMANENT_CONFIRM_TAG` の承認の後だけ（WF12・WF13、E172）。コードレビューの観点に入れる。
4. **順序（R-03）**：作成・名前変更・削除は `Lane::Io`。保存の指示は `tree_op` が `Running` かつ対象の配下なら `deferred_saves` に積む。
   結果の反映の順：`rename_node`／タブの付け替え・「無し」 → 名前一覧の差分 → 親の `reload_begin`＋`ListDir` → `tree_op = None` → 積んだ保存 → 読み込み直しの完了で選択・`reveal`。
5. **読み込み直しの引き継ぎ（R-04）**：単位 #8 の `reload_begin` が同じ名前の項目を子・展開状態ごと引き継ぐことを W17 で固定する。そうでなければ引き継ぎを足す。
6. **名前入力（R-09）**：`key_down`・`char_input`・`ime`・`mouse` で、`TreeView` が名前入力中なら最初に名前入力へ（単位 #8 の振り分けの「ツリー」の枝の先頭）。
   `Shell` のフォーカスが `Tree` から離れたら `commit_on_blur`。`focus_changed(false)` では何もしない。
7. **確認・エラー（R-13）**：タグ 11〜14。E-202 の OK で `restore_edit`、E-203 の OK でフォーカスをツリーへ。名前は S-13 の置き換え後。
8. **測定（R-14）**：probe の追加を先に入れてから E159〜E183 を書く。`RecycleGuard`・`SubstGuard`・`LockGuard`・`DenyGuard` は `Drop` で必ず戻す。
9. **設計書の注記（原則 VI）**：上の「設計書との差分」を M-003 §4、M-010 §4.9・§5、M-011 §4.4〜§4.6・§5、M-020 §4.1・§5、M-028 §4.5・§4.8、M-031 §4.2・§5、
   M-034 §4.5・§5、M-037 §3、SCR-001 §2.1・§4.2、`ulide_platform::ui::layout_owner` の表に 1〜2 行ずつ追記する。
10. **完了の確認**：`cargo test --workspace`、`ulide-perf e2e`（E01〜E183）、`treeopperf`、後退なしの測定、quickstart §4 の手動確認を行い、
    `specs/009-tree-file-ops/e2e-report.md` に記録する。`quality-gate` を通す。

## Complexity Tracking

該当なし（Constitution Check に違反なし）。
