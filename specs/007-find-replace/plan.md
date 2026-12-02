# Implementation Plan: ファイル内検索・置換

**Branch**: `007-find-replace` | **Date**: 2026-11-29 | **Spec**: [spec.md](spec.md)

**Input**: Feature specification from `specs/007-find-replace/spec.md`

## Summary

Ctrl+F／Ctrl+H でエディタ領域の右上に自前描画の検索・置換バー（SCR-003）を重ね、アクティブなタブの全体から検索語の完全一致を探して強調し、1 件ずつ・すべて置換する（FNC-021、FR-028、FR-029、BRL-012、AC-036、AC-037）。
一致の判定は外部の部品を使わない `ulide-core::search`（M-007）で、rope のチャンクを流しながらの KMP（区別なしは 1 文字→1 文字の単純な大文字小文字の変換）。1 MB 以下は UI スレッドで入力ごとに、超える場合は 150 ms のデバウンスの後に既存のワーカー（`Lane::Scan`）で探し、`(TabId, revision)` と依頼番号で古い結果を捨てる（S-18、NFR-005、NFR-009）。
置換と「次の一致を選ぶ」は `EditCmd::ReplaceRanges`／`EditCmd::Select` として既存の編集の経路（controller の `edit()`）に載せ、すべて置換は 1 つの Undo の操作にする（FR-029）。未保存の表示・タブ・構文ハイライト・行のキャッシュの後処理は既存のまま効く。
検索語・置換語の欄は M-033 の `TextInput`（IME・クリップボード対応、単位 #8・#9 でも使う）。検証は core・ui・app の表駆動テスト、`ulide-perf e2e --only find`（E115〜E133）、`ulide-perf findperf` で行う。

## Technical Context

**Language/Version**: Rust 1.100.0（edition 2024、`rust-toolchain.toml` で固定：CON-001。単位 #1〜#6 と同じ）

**Primary Dependencies**: 新しい crate は追加しない（`memchr`・`aho-corasick`・`regex` を検討して不採用：R-01、R-13、ASSUMPTION A-013）。`windows` の feature も追加しない（新しい OS の API を使わない。タイマー・クリップボード・IME は単位 #1・#5 のもの）

**Storage**: なし（検索語・置換語・一致はメモリだけ。ディスクに書かない：FR-026、A-005）

**Testing**: `cargo test -p ulide-core`（S01〜S30、N01〜N16、B01〜B17）、`cargo test -p ulide-ui`（T01〜T16、V01〜V12、M01〜M06）、`cargo test -p ulide-app`（K01〜K24、F01〜F22）、`cargo clippy --workspace -- -D warnings`、`ulide-perf e2e --only find`（E115〜E133）、`ulide-perf findperf`・`startup`・`idle`（Release exe）

**Target Platform**: Windows 11 x86_64（`x86_64-pc-windows-msvc`、CRT 静的リンク）

**Project Type**: desktop-app（Win32 ネイティブ、単一プロセス・単一 exe）

**Performance Goals**: 1 MB のファイルで検索語の入力の遅延 p95 ≤ 16.7 ms（NFR-005、SC-005）。10 MB で入力の p95 ≤ 100 ms・応答なし 0 回・入力が止まって 1 秒以内に結果（NFR-009、SC-006）。10 MB・10 万件以上のすべて置換が応答なしにならずに完了し、Undo 1 回で戻る（SC-007、時間は記録）。NFR-001〜004 を後退させない（SC-008）

**Constraints**: 同期の検索は 1,000,000 バイト以下だけ（S-18）。件数は 100,000 件で打ち切り（S-37）。検索語・置換語は 1,000 文字・改行なし（S-35）。起動時・アイドル時に動くものを足さない（タイマーはデバウンスの一度だけ）。スレッドを増やさない（既存の Scan レーン）。`unsafe` は platform-win32 のみ（この単位は platform-win32 の変更が probe の JSON だけ）

**Scale/Scope**: 対象はアクティブなタブ 1 つ（BRL-012）。〜50 MB のファイル（ASM-040）。表駆動テスト約 140 ケース＋ランダムの比較 2,500 通り、E2E 19 ステップ、測定 1 種（3 項目）

## Constitution Check

*GATE: Must pass before Phase 0 research. Re-check after Phase 1 design.*

| # | 確認項目（憲章「開発フローと品質ゲート」） | 結果 | 根拠 |
| -- | -- | -- | -- |
| 1 | 使う性能予算の枠と見積もり（原則 I） | PASS | 起動：0（`AppState.find` は `None`、`FindMemory` は空の `String` 2 つ。03 §6.2 の起動予算を使わない）。入力経路（03 §6.2）：検索語の 1 文字で 1 MB の同期検索 1〜7 ms ＋ 入力欄 1 行の整形 ＋ 表示行の強調（R-01、R-14）。1 MB 超は入力経路で探さない。メモリ：一致 100,000 件で 0.8 MB（`MatchRange` 8 バイト：A-012）を「UI 状態」2 MB と予備の枠で、バーを閉じたら解放。すべて置換の Undo は一致 1 件 ≈ 100 バイトを「テキスト」の枠（文書に付随）。exe：+40〜80 KB の見積もり。すべて quickstart §3 で実測して記録する |
| 2 | 追加する依存と判定記録（原則 II） | PASS | 新しい外部 crate なし（`memchr`・`aho-corasick`・`regex` は不採用：R-01、A-013）。`windows` の feature の追加もなし。判定記録（`docs/decisions/`）は追加する依存が無いので不要 |
| 3 | 起動時・アイドル時に新たに動くものがないこと（原則 III） | PASS | バー・入力欄・一致の一覧は Ctrl+F まで作らない。タイマーは 1 MB 超の入力中の 150 ms の一度だけ（満了で `kill_timer`）。ワーカーの依頼は検索語・内容の変化のときだけ。バーを開いたままの放置で処理・描画 0（FR-025、F22、E133）。新しいスレッド・常駐物なし |
| 4 | crate の依存方向と `unsafe` の位置（原則 IV） | PASS | `search` は `ulide-core`（std と `buffer`・`editor` だけ。OS・GUI に依存しない）。`TextInput`・`FindBar`・強調の描画は `ulide-ui`（platform のトレイト越し）、流れは `ulide-app`、probe の JSON だけ `ulide-platform-win32`。依存の向きは `app → ui → core`、`app → platform-win32 → platform` のまま。BRL-012 の判定（一致・区別・重ならない一致・打ち切り・1 件置換の条件・すべて置換の 1 操作化・読み取り専用の拒否）は contracts/core-search.md の全条件を表駆動テストで網羅し、ランダムな比較で素朴な探索と一致を確かめる（FR-027、SC-004） |
| 5 | 通信・書き込み先・常駐物の追加がないこと（原則 V） | PASS | 通信なし、ファイル・レジストリへの書き込みなし（検索語・置換語は保存しない：A-005）、常駐物なし。probe の `find` は件数・状態・矩形だけで、検索語・置換語・本文を返さない（contracts/perf-cli.md §4）。E2E はクリップボード・読み取り専用属性を終了時に元へ戻す |
| 6 | 引用する設計書の ID（原則 VI） | PASS | FNC-021、FR-028、FR-029、BRL-012、ASM-044、AC-036、AC-037、NFR-001〜005・009、ASM-040・067・075・082、CON-004・005、FG-05、03 §6.2、SCR-003、SCR-001、M-002（§4.3）・003・004・005・006・007・030（§4.1）・033（§4.2・§4.4）・034・036・037、00_Screen_Common §3.10・I-004・I-008・S-12・S-18・S-19・S-33〜S-37、00_Module_Common M-18・M-19 |

**設計書との差分（原則 VI。要件と食い違うものは無い。実装と同じ変更で各設計書に注記する）**：
- 置換・選択の移動は `EditCmd::ReplaceRanges`／`EditCmd::Select` として `EditorState::apply` を通す（M-007 §4.3・§4.4 の `replace_one(ed, …)`／`replace_all` が `EditorState` を直接変える形の代わり。M-006 §3 の `EditCmd` に追記）。`search` は計画（`plan_replace_one`・`next`／`prev`）と一致の算出だけを持つ（R-04、A-011）。`Buffer::replace`・`Buffer::chunks` を足す（M-004）。
- `find_all` は rope ではなくチャンクの列を受け取る（ワーカーは `BufferSnapshot::chunks`）。一致は `Range<usize>` ではなく `MatchRange { u32, u32 }`（M-007 §4.1・§5：R-01、R-02、A-012）。`Matches.revision` の代わりに `FindState.key = (TabId, revision)`（R-03）。
- 境界をまたぐ一致は KMP の状態の持ち越しで扱う（M-007 §4.1 手順 2 の「境界の前後をつなぐ」の代わり：R-01）。
- フォーカスは `Area` を増やさず `Area::Editor` の中の副フォーカス（M-033・M-029 に注記：R-07、A-016）。閉じているときの F3 は何もしない（A-002）、エディタにフォーカスがあるときの Esc はバーを閉じる（A-007）。
- 一致の背景の「selection 色を 50% 不透明」は行の背景との 1:1 の混色で塗る。現在の一致の枠の色は `focus_border`（SCR-003 §1：R-09、A-014、A-015）。スクロールバーの目印は溝の区間ごとの二分探索（R-10）。
- 1 MB 超の 1 件置換の後は手元の一覧をずらして次の一致を選び、ワーカーで再検索（M-007 §4.3 手順 2 の具体化：R-06、A-018）。
- デバウンスのタイマーは `FIND_TIMER = 5`（M-030・M-033 のタイマーの用途に追加：A-020）。入力欄の `LayoutKey.owner` は `0xFFFF_FF01`／`0xFFFF_FF02`（A-021）。
- probe に `find` を足し、E2E は E115〜E133、測定は `findperf`（M-037 §3：A-019）。

**Post-design re-check（Phase 1 後）**：data-model・contracts・quickstart の内容で 1〜6 を再確認し、すべて PASS。新しい常駐物・起動時の処理・通信・書き込み先・外部依存は増えていない。Complexity Tracking は不要。

## Project Structure

### Documentation (this feature)

```text
specs/007-find-replace/
├── spec.md
├── plan.md              # このファイル
├── research.md          # Phase 0（R-01〜R-14）
├── data-model.md        # Phase 1
├── quickstart.md        # Phase 1（確認手順）
├── contracts/
│   ├── core-search.md   # find_all・FindState・Buffer::replace・EditCmd の表（S・N・B：表駆動テストの正）
│   ├── ui-findbar.md    # キーの振り分け・TextInput・検索の流れ・表示・マウス（K・T・F・V・M）
│   └── perf-cli.md      # ulide-perf への追加（e2e E115〜E133、findperf、probe の find）
├── assumptions.md
├── checklists/requirements.md
└── tasks.md             # /feature-tasks で作成
```

### Source Code (repository root)

単位 #1〜#6 の構成（各 plan.md）に、次を **追加・変更** する。

```text
crates/
├── core/src/
│   ├── lib.rs            # pub mod search
│   ├── search.rs         # 新規：Query・MatchRange・Matches・fold・find_all（KMP）・FindState・ReplaceStep（M-007、R-01〜R-03、R-06）
│   ├── buffer.rs         # Buffer::chunks、Buffer::replace（R-04）
│   └── editor.rs         # EditCmd::Select・EditCmd::ReplaceRanges（R-04、B01〜B14）
├── platform/src/
│   ├── ui.rs             # FindProbe、WindowHandler::probe_find（既定 None）
│   └── fake.rs           # （変更なし。FakeClipboard・FakeIme は単位 #5）
├── platform-win32/src/
│   └── perf.rs           # probe の JSON に "find"（contracts/perf-cli.md §4）
├── ui/src/
│   ├── lib.rs            # pub mod overlays、再輸出
│   ├── overlays.rs       # 新規：Overlays の入れ物、FIND_TIMER、FindHighlights
│   ├── overlays/text_input.rs  # 新規：TextInput（M-033 §4.4、R-08、T01〜T16）
│   ├── overlays/find_bar.rs    # 新規：FindBar（配置・キー・マウス・描画・probe：R-07、R-09、K・V・M）
│   ├── editor_view.rs    # paint の find 引数：一致の背景・現在の一致の枠・スクロールバーの目印（R-09、R-10）
│   ├── command.rs        # EditFind／EditReplace を is_available に
│   ├── theme.rs          # Theme::find_match_bg（混色）
│   └── messages.rs       # I-004・I-008・NOTICE_I008・「検索中…」・「100,000+」
├── app/src/
│   ├── main.rs           # mod find_flow
│   ├── find_flow.rs      # 新規：open・run・sync・search_now・on_found・on_timer・replace_one・replace_all・close（R-03〜R-06、R-11、F01〜F22）
│   ├── controller.rs     # AppState.find・find_memory、key_down／char_input／ime／ime_char_rect／mouse／timer／paint／notified の振り分け、dispatch(EditFind／EditReplace)、edit() の後の find_flow::sync、probe_find
│   └── workers.rs        # Job::Find・Notify::Found（Scan レーン、取り消しの登録）
└── perf/src/
    ├── fixtures.rs       # ac036・ac037・ro_find・find_ja・find_1mb・find_10mb・find_lines・find_tab2
    ├── e2e_find.rs       # 新規：E115〜E133
    ├── findperf.rs       # 新規：findperf
    ├── probe.rs          # "find" の読み取り
    └── main.rs           # --only find、findperf サブコマンド
```

**Structure Decision**: 一致の判定・1 件置換の計画・Undo の 1 操作化は core（M-007・M-004・M-006、OS なしでテスト）、入力欄・バーの配置と描画・強調の描画は ui（M-033・M-030）、検索の実行（同期／ワーカー）・古い結果の破棄・置換の流れ・フォーカスの振り分けは app（M-002 の部分集合、`find_flow.rs` に分けて controller を太らせない）、測定用の出力だけ platform-win32（00_Module_Common §2 の配置）。`TextInput` は単位 #8（ファイル名検索）・#9（ツリーの名前入力）が使える汎用の部品として ui に置く。

## 実装の要点（tasks への申し送り）

1. **単位 #4〜#6 の完了を待つ（core は先に書ける）**：`search.rs`・`Buffer::replace`・`EditCmd` の追加は単位 #2 のコードだけに依存するので先に書いて表（S・N・B）を通せる。controller・ui は単位 #4（`Tabs`・`TabId`・アクティブなタブ）・#5（`Window::clipboard`・`ImeEvent`・`WindowHandler::ime`）・#6（`EditorView::paint` の `Highlighter` 引数）が入ってから。`AppState.doc` のままなら `doc` を、`tabs` が入っていれば `tabs.active_mut()` を対象にする。
2. **表駆動を先に**：contracts/core-search.md の S・N・B、ui-findbar.md の T・V・M・K・F をテストとして先に書き、core → ui（TextInput → FindBar → EditorView の強調）→ app（find_flow → controller）の順に通す。
3. **編集の経路を 1 つに（R-04）**：置換・選択は必ず controller の `edit()` を通す（未保存・`Tabs::on_edited`・構文ハイライトの `after_edit`・I-006 の扱いを共有）。`edit()` の最後で `find_flow::sync` を呼ぶ。読み取り専用で `ReplaceRanges` が拒否されても I-006 は出さない（部品が無効の表示で分かる：F21）。
4. **キーの振り分け（R-07）**：`key_down` の先頭（`Shell::on_key_down` より前）でバーへ。`composing` のキーは渡さない。バーが処理しなかったキーは従来の経路へ（Ctrl+Z の入力欄→エディタの順はこれで成り立つ：K17〜K19）。`char_input`・`ime`・`ime_char_rect`・`set_caret` もバーのフォーカスで振り分ける。
5. **古い結果（R-03）**：`Job::Find` は `Workers::submit(Lane::Scan, …)` で、`cancels` に `req` を登録する（今は `Load` だけ登録している）。`try_recv` で `Found` の `req` を `cancels` から外す。結果は `req` と `(TabId, revision)` の両方が一致したときだけ反映。
6. **描画（R-09、R-10）**：`EditorView::paint` に `find: Option<FindHighlights>` を足す（単位 #6 の `Highlighter` の引数と並べる）。強調は「現在行の背景 → 一致の背景 → 選択 → 本文 → 現在の一致の枠」。`None` のときは単位 #2 の命令列と同じ（既存のテストが変わらないこと：V05）。バーは `view.paint` の後・`shell.paint_chrome` の前に描く。
7. **TextInput（R-08）**：整形は内容が変わったときだけ（`serial`）。`ime_char_rect` は保持した整形結果から答え、再整形しない。貼り付けは最初の改行の前まで・1,000 文字まで。
8. **E2E と測定（R-12）**：probe に `find` を足してから E115〜E133 を書く。E124 は `ReadOnlyGuard`、E130 は単位 #5 の `clip.rs` の保存と復元、E131 は単位 #5 の IME の開始・終了（`WM_APP + 0x52`（0x51 は DPI の試験用メッセージ。ASSUMPTION A-027））を使う。
9. **設計書の注記（原則 VI）**：上の「設計書との差分」を M-004、M-006 §3、M-007 §4・§5、M-030 §4.1、M-033 §4.2・§4.4・§5、M-003 §4、M-037 §3、SCR-003 §1 に 1〜2 行ずつ追記する。
10. **完了の確認**：`cargo test --workspace`、`ulide-perf e2e`（E01〜E133）、`findperf`、`startup`・`idle`・exe の大きさ（後退なし）、quickstart §4 の手動確認を行い、`specs/007-find-replace/e2e-report.md` に記録する。`quality-gate` を通す。

## Complexity Tracking

該当なし（Constitution Check に違反なし）。
