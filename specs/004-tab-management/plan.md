# Implementation Plan: タブ管理

**Branch**: `004-tab-management` | **Date**: 2026-11-28 | **Spec**: [spec.md](spec.md)

**Input**: Feature specification from `specs/004-tab-management/spec.md`

## Summary

単位 #3 の単一の文書（`AppState.doc: Tab`）を、M-010 の `Tabs`（タブの一覧・アクティブ・採番）に置き換え、複数のファイルをタブで開いて切り替え、未保存の印を表示し、未保存のタブを閉じるときに C-004（SCR-008）で確認する。
一覧の規則（挿入位置、「無題-1」の置き換え、同じファイルの判定、次・前の折り返し、閉じた後のアクティブ、表示名の重複）は `ulide-core::tabs`、閉じる確認の決定表（BRL-006 のタブの部分）は `ulide-core::close_flow`（M-016 の `TabCloseFlow`）に OS なしで置き、表駆動テストで網羅する。
保存は単位 #3 の `FileFlow` をタブ単位にして再利用し（「保存して閉じる」も同じ経路）、置き換えの確認（C-004 の流用）を削除する。
タブバーは自前描画（M-029 の `shell/tabbar.rs`）で、配置・当たり判定・スクロールを純関数にする。ホバーの `×`・ツールチップは OS のマウス追跡（`TrackMouseEvent`）で、常時動くタイマーを持たない。
検証は core・ui・app の表駆動テスト、`ulide-perf e2e --only tab`（E60〜E79）、`latency --tab-switch`、`tabmem`、`idle --tabs 10 --dirty 3` で行う。

## Technical Context

**Language/Version**: Rust 1.100.0（edition 2024、`rust-toolchain.toml` で固定：CON-001。単位 #1〜#3 と同じ）

**Primary Dependencies**: 新しい crate は追加しない（ASSUMPTION A-013）。`windows` 0.61 の feature も原則追加しない（`TrackMouseEvent` は単位 #1 の `Win32_UI_Input_KeyboardAndMouse`。無ければその 1 つを足す）

**Storage**: なし（タブの並び・開いていたファイルは保存しない。保存は単位 #3 の原子的保存をそのまま使う）

**Testing**: `cargo test -p ulide-core`（T01〜T26、C01〜C09）、`cargo test -p ulide-ui`（B01〜B20、K48〜K51）、`cargo test -p ulide-app`（G01〜G16、H01〜H08）、`cargo clippy --workspace -- -D warnings`、`ulide-perf e2e --only tab`／`latency --tab-switch`／`tabmem`／`idle --tabs 10 --dirty 3`／`startup`／`idle`（Release exe）

**Target Platform**: Windows 11 x86_64（`x86_64-pc-windows-msvc`、CRT 静的リンク）

**Project Type**: desktop-app（Win32 ネイティブ、単一プロセス・単一 exe）

**Performance Goals**: タブの切り替え：キー入力から表示まで p95 ≤ 16.7 ms（NFR-005 を適用：A-007）。空の新規タブ 100 個で PWS +2 MB 以下、10 MB のファイルの開閉 10 回で PWS が増え続けない（SC-006）。未保存を含む 10 タブでアイドル CPU ≤ 0.1%（NFR-004）。NFR-001〜003 を後退させない

**Constraints**: タブの切り替え・追加・閉じるで、ディスク I/O・内容全体の再計算をしない（表示範囲の再描画だけ）。スレッド・常駐の処理・常時動くタイマーを足さない（ホバーは OS の追跡）。子ウィンドウを作らない（ADR-018：タブバー・ツールチップは 1 つのクライアント領域に描く）。`unsafe` は platform-win32 と perf のみ

**Scale/Scope**: タブの数に上限なし（数十〜数百を想定、線形探索）。決定表のテスト約 80 ケース、E2E 20 ステップ、測定 3 種

## Constitution Check

*GATE: Must pass before Phase 0 research. Re-check after Phase 1 design.*

| # | 確認項目（憲章「開発フローと品質ゲート」） | 結果 | 根拠 |
| -- | -- | -- | -- |
| 1 | 使う性能予算の枠と見積もり（原則 I） | PASS | 起動：新しい初期化なし（`Tabs::with_startup` は単位 #3 の「無題-1」の `Tab` 1 つを `Vec` に入れるだけ。確保 1 回）。03 §6.2 の「起動〜最初の描画」の枠を増やさない。メモリ：「テキスト」の枠をタブの数だけ使う（空のタブは `Tab` ＋空の rope ＋空の Undo で 1 KB 程度、100 個で 0.2 MB 未満：SC-006 の 2 MB に余裕）。レイアウトのキャッシュは単位 #2 の LRU 上限 4 MB（M-11）を全タブで共有し増やさない。表示名の幅のキャッシュはタブ 1 つあたり名前＋f32。入力遅延：切り替えは 1 画面分の整形（単位 #2 のスクロールと同じ費用）で NFR-005 の枠内（R-07）。exe：+約 20〜40 KB（tabs・close_flow・tabbar） |
| 2 | 追加する依存と判定記録（原則 II） | PASS | 新しい外部 crate なし（`HashMap`・`slab` も使わず `Vec`：R-01）。`windows` の feature も追加しない見込み（必要なら同じ crate の `Win32_UI_Input_KeyboardAndMouse` のみ）。auto モードの規則で A-013 に「依存なし」を含む代替案を記録 |
| 3 | 起動時・アイドル時に新たに動くものがないこと（原則 III） | PASS | スレッド・タイマー・ポーリングを足さない。ホバーの時間計測は OS（`TME_HOVER`、1 回で解除）、離脱の追跡は `TME_LEAVE`（メッセージ駆動）。アイドル時は描画もしない（E79、`idle --tabs`）。複数の読み込みは既存の Io レーン（最初の依頼で作成：単位 #3 R-06）で直列に処理し、スレッドを増やさない |
| 4 | crate の依存方向と `unsafe` の位置（原則 IV） | PASS | `tabs`・`close_flow` は `ulide-core`（`ulide-platform` のトレイト `Paths` だけを使う：単位 #3 R-02）。タブバーは `ulide-ui`、流れは `ulide-app`、マウス追跡は `ulide-platform-win32`。`core`・`platform`・`ui` は `#![forbid(unsafe_code)]`。BRL-006（タブの部分）の決定表を全列テスト（contracts/core-tabs.md §3）。一覧の規則（§2）・FileFlow（§4）・タブバー（§7）も表駆動 |
| 5 | 通信・書き込み先・常駐物の追加がないこと（原則 V） | PASS | 通信なし。書き込みは利用者が「保存」「保存して閉じる」で選んだファイルだけ（単位 #3 の手順）。「保存せずに閉じる」はディスクに触れない。レジストリなし。probe はタブの表示名と状態だけを返し、パス・内容を返さない |
| 6 | 引用する設計書の ID（原則 VI） | PASS | FNC-022、FR-030・031・038、NFR-002・004・005・019、BRL-004（02 §7.3）・BRL-006、EX-012、EX-011、ASM-058・059、AC-038・039・049、M-002・010・016・020・021・029・034、SCR-001（§2.2・§4.3・§5・§6）・SCR-008、00_Screen_Common §3.3・§3.5・§3.6・§3.7・§5・C-004、仮置き S-04・S-05・S-16・S-21・S-31・M-22・M-23・M-32、ADR-018 |

**設計書との差分（原則 VI。要件と食い違うものは無い。実装と同じ変更で設計書に注記する）**：
- `Tabs` の内部を `order + HashMap` から `Vec<Tab>` へ（M-010 §5：R-01）。`Tab` に `ever_edited`（S-04 の「一度も編集されていない」の判定。M-010 §4.2 の「`revision==0` かつ一度も編集されていない」を 1 つの印に：data-model §1）。
- 読み込み中の新しい開く操作で前の読み込みを取り消さない（M-003 §4.2 の取り消しは使わない。単位 #3 FR-014 の置き換え：A-005、R-05）。
- `MouseKind::Leave`・`Hover` と `Window::track_mouse` を追加（M-020 §4.1、M-021 §4.3：R-09）。
- ツールチップをクライアント領域内に自前で描く（SCR-001 §2.2 No.8 の描き方の具体化、M-029：R-10）。
- `TabCloseFlow` の確認対象：M-016 §4.5 は「（未保存でない）ディスク上に無し → `CloseNow`」、M-010 §4.7・SCR-008・C-004（v1.1）は「ディスク上に無しも確認する」（M-22）で食い違う。新しい版（M-22）に従い、状態を加える単位 #10 で M-016 §4.5 を直す（この単位には「ディスク上に無し」の状態が無い：A-002）。

**Post-design re-check（Phase 1 後）**：data-model・contracts・quickstart の内容で 1〜6 を再確認し、すべて PASS。新しい常駐物・起動時の処理・通信・書き込み先・外部依存は増えていない。Complexity Tracking は不要。

## Project Structure

### Documentation (this feature)

```text
specs/004-tab-management/
├── spec.md
├── plan.md              # このファイル
├── research.md          # Phase 0（R-01〜R-14）
├── data-model.md        # Phase 1
├── quickstart.md        # Phase 1（確認手順）
├── contracts/
│   ├── core-tabs.md          # Tabs・TabCloseFlow・FileFlow の変更・controller・キー・タブバーの表（表駆動テストの正）
│   ├── platform-ui-tabs.md   # MouseKind::Leave/Hover、Window::track_mouse
│   └── perf-cli.md           # ulide-perf への追加（e2e E60〜E79、latency --tab-switch、tabmem、idle --tabs、probe）
├── assumptions.md
├── checklists/requirements.md
└── tasks.md             # /feature-tasks で作成
```

### Source Code (repository root)

単位 #1〜#3 の構成（各 plan.md）に、次を **追加・変更** する。

```text
crates/
├── core/src/
│   ├── lib.rs            # mod close_flow
│   ├── tabs.rs           # TabId、TabView、Tab.id／view／ever_edited、Tabs（R-01、data-model §1〜§3）
│   └── close_flow.rs     # 新規：TabCloseFlow・Step・Answer（M-016 の部分集合：R-03）
├── platform/src/
│   ├── ui.rs             # MouseKind::Leave／Hover、Window::track_mouse（デフォルト実装）
│   └── fake.rs           # FakeWindow の track_mouse の記録
├── platform-win32/src/
│   ├── input.rs          # WM_MOUSELEAVE／WM_MOUSEHOVER → MouseEvent
│   ├── window.rs         # TrackMouseEvent（追跡の印、track_mouse）
│   └── perf.rs           # probe の tabs／active／tabbar／hover／tooltip／dialog_target
├── ui/src/
│   ├── command.rs        # TabActivate／TabCloseId／TabSaveId／TabSaveAsId／TabCopyPath、is_available・is_enabled、CommandContext.tab_count
│   ├── keymap.rs         # K48〜K51 のテスト、メニューの有効項目
│   ├── shell.rs          # タブバーの入力の振り分け、popup_owner、ステータスバー・タイトルの空状態
│   ├── shell/tabbar.rs   # 新規：layout・hit・ensure_visible・step・描画・ホバー・ツールチップ（R-08〜R-10）
│   ├── editor_view.rs    # 空状態の案内、TabView の書き戻し・読み込み（R-06）
│   └── messages.rs       # C-004 の組み立て（単位 #3 のものを tab の名前とパスで）、空状態の案内文
├── app/src/
│   ├── controller.rs     # AppState.tabs、close_flow、TabClose*／TabActivate／TabNext／TabPrev、Effect の実行
│   └── file_flow.rs      # タブ単位の保存、複数の読み込み、置き換えの削除（R-02、R-04、R-05）
└── perf/src/
    ├── fixtures.rs       # tab_a〜c、lines100、lines1000_a/b、dup\a|b\main.rs
    ├── e2e_tab.rs        # 新規：E60〜E79
    ├── latency.rs        # --tab-switch
    ├── tabmem.rs         # 新規：tabmem
    └── idle.rs           # --tabs／--dirty
```

**Structure Decision**: 一覧と閉じる確認の判定は core（M-010・M-016 の部分集合）、タブバーの配置・当たり判定・描画は ui（M-029 `shell/tabbar.rs`）、流れの制御は app（M-002 と単位 #3 の `FileFlow`）、マウス追跡は platform-win32（M-021）に分ける（00_Module_Common §2 の配置）。単位 #14 の `ExitFlow` は `close_flow.rs` に足し、`SaveTab` の経路（`FileFlow` の `then`）を共有する。

## 実装の要点（tasks への申し送り）

1. **単位 #1〜#3 の完了を待つ**：この単位は単位 #3 の `Tab`・`FileFlow`・controller を書き換える。単位 #3 の E2E（E40〜E59）が通った状態から始める。core の `Tabs`・`TabCloseFlow` と ui の `tabbar::layout` は純粋なので先に書けるが、`Tab` の定義（単位 #3）の上に足す。
2. **表駆動を先に**：contracts/core-tabs.md の T・C・G・H・K・B をテストとして先に書き、tabs → close_flow → file_flow → controller → tabbar の順に通す。
3. **単位 #3 の E2E の修正**：E57（置き換えの C-004）は「新しいタブが開き、確認が出ない」に変わる。E40（Ctrl+N で「無題-2」）・E42 以降の「文書」の判定は `active` のタブに読み替える。E57 の期待値をこの単位で更新し、単位 #3 の contracts/perf-cli.md は変えず、この単位の e2e-report.md に記録する（他の specs は編集しない：ASSUMPTION A-016）。
4. **切り替え（R-07）**：`Tabs::activate` → `EditorView` の書き戻し・読み込み → ドラッグ・自動スクロールのタイマー（単位 #2 の TimerId 1）を止める → 無効化はタブバー・エディタ・ステータスバー。タイトルは文字列が変わったときだけ `set_title`。`LayoutKey.owner` に `TabId` を使う。
5. **閉じる（R-03、R-13）**：`TabCloseFlow` は controller に 1 つ。`AskTabClose` は C-004（name＝表示名、path＝フルパス、新規はパスなし）を `request_dialog` で出し、`dialog_target` に記録。`SaveTab` は `FileFlow::CmdSave(tab, AfterSave::CloseFlow)`。`CloseNow` で `Tabs::close` の戻り値をその場で drop し、タブバーの表示値を作り直す。
6. **タブバー（R-08〜R-11）**：表示名の幅は名前が変わったタブだけ測る。`●`／`×` の切り替えはホバーの変化でそのタブの矩形だけ無効化。ツールチップは `Hover` で表示・`Leave` 等で消す（矩形だけ無効化）。右クリックは `popup_owner` で `menu_result` を振り分ける。
7. **マウス追跡（R-09）**：`WM_MOUSEMOVE` で追跡の印が無ければ `TrackMouseEvent(TME_LEAVE)`。ui の `track_mouse(true)` は別のタブに入ったときだけ。キャプチャ中はホバーを更新しない。
8. **空状態（A-006）**：`CommandContext.has_tabs`・`tab_count` を controller が毎回作る。エディタの描画は `tabs.active()` が None なら案内だけ。
9. **測定（R-14）**：probe に `tabs` 等を足す。`latency --tab-switch` は単位 #2 の Desktop Duplication の監視を流用し、監視領域だけを変える。`tabmem` は `PrivateWorkingSetSize`。
10. **設計書の注記（原則 VI）**：上の「設計書との差分」を M-010 §4.2・§5、M-003 §4.2、M-020 §4.1、M-021 §4.3、M-029 §4.2、M-037 §3（`latency --tab-switch`・`tabmem`・`idle --tabs`・probe の追加）に 1〜2 行ずつ追記する。
11. **完了の確認**：`cargo test --workspace`、`ulide-perf e2e`（E01〜E79）、`latency --tab-switch`（p95 ≤ 16.7 ms）、`tabmem`、`idle --tabs 10 --dirty 3`、`startup`・`idle`・exe サイズ（後退なし）を実行し、結果を `specs/004-tab-management/e2e-report.md` に記録する。`quality-gate` を通す。

## Complexity Tracking

該当なし（Constitution Check に違反なし）。
