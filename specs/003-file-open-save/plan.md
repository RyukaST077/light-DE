# Implementation Plan: ファイルの新規・開く・保存と文字コードの維持

**Branch**: `003-file-open-save` | **Date**: 2026-11-28 | **Spec**: [spec.md](spec.md)

**Input**: Feature specification from `specs/003-file-open-save/spec.md`

## Summary

単位 #2 のエディタ（`EditorState` 1 つ）を、ファイルと結び付いた 1 つの文書（M-010 の `Tab` の部分集合）にし、新規作成・開く・保存・別名保存を加える。
判定（BRL-001 開く可否、BRL-002 BOM・改行の維持）は `ulide-core::fileio`（M-009）に OS なしで書き、読み書きは `ulide-platform` の `FsOps` 越しに `ulide-platform-win32::fs`（M-028：IF-009 の原子的置換）で行う。
読み込み・保存は最初の依頼で作るワーカー（M-003）で行い、UI は応答し続ける。OS 標準のファイル選択・確認・エラーのダイアログ（M-025、IF-007）は「後回しの処理」として呼び、結果をイベントで受ける。
開く・保存の流れ（確認・ダイアログ・ワーカーの組み合わせ）は app の `FileFlow` 状態機械として表駆動テストする。
検証は core・platform-win32・app の表駆動テスト（BRL-001／002／003 の全列）、`ulide-perf e2e --only file`（E40〜E59）、`open`（NFR-007）、`savekill`（AC-044）、`latency --during-open`（NFR-009）で行う。

## Technical Context

**Language/Version**: Rust 1.100.0（edition 2024、`rust-toolchain.toml` で固定：CON-001。単位 #1・#2 と同じ）

**Primary Dependencies**: 新しい crate は追加しない（ASSUMPTION A-013）。`windows` 0.61 の feature を追加：`Win32_Storage_FileSystem`、`Win32_System_Com`、`Win32_UI_Shell`、`Win32_UI_Shell_Common`、`Win32_UI_Controls`、`Win32_Security_Cryptography`、`Win32_Globalization`、`Win32_System_IO`。`ulide-core` に `ulide-platform`（ワークスペース内、std のみ）への依存を追加（R-02）

**Storage**: 利用者のファイル（UTF-8、BOM 有無を維持）。原子的置換（一時ファイル → `FlushFileBuffers` → `MoveFileExW`（単一の名前変更。PO 判断 2026-11-29 で `ReplaceFileW` から変更）：ADR-009、IF-009 §3.3）。IDE データ領域への書き込みはこの単位では無い

**Testing**: `cargo test -p ulide-core`（L01〜L20、N01〜N12、P01〜P05：contracts/core-fileio.md）、`cargo test -p ulide-platform-win32`（S01〜S17 の `ScriptedSteps`、実ファイルでの `read_file`／`write_atomic` の統合テスト：一時フォルダ）、`cargo test -p ulide-app`（F01〜F24）、`cargo clippy --workspace -- -D warnings`、`ulide-perf e2e --only file`／`open`／`savekill`／`latency --during-open`／`startup`／`idle`（Release exe）

**Target Platform**: Windows 11 x86_64（`x86_64-pc-windows-msvc`、CRT 静的リンク）

**Project Type**: desktop-app（Win32 ネイティブ、単一プロセス・単一 exe）

**Performance Goals**: 10 MB を開くまで中央値 ≤ 500 ms（NFR-007。Phase 0 で 22.2 ms：基準機ではない PC）。50 MB の読み込み中の入力遅延 p95 ≤ 100 ms・「応答なし」0（NFR-009）。NFR-001〜005 を後退させない

**Constraints**: UI スレッドでディスク I/O をしない（読み込み・保存・別名保存の保存先の存在確認はすべてワーカー）。起動時・アイドル時にスレッド・COM・シェルを初期化しない。保存は常に原子的（直接上書きへのフォールバックなし：I-17）。ファイルの内容をエラー表示・測定記録に含めない。`unsafe` は platform-win32 と perf のみ

**Scale/Scope**: 文書 1 つ（タブ一覧は単位 #4）、ファイル ≤ 50,000,000 バイト、決定表のテスト約 80 ケース、E2E 20 ステップ、測定 3 種

## Constitution Check

*GATE: Must pass before Phase 0 research. Re-check after Phase 1 design.*

| # | 確認項目（憲章「開発フローと品質ゲート」） | 結果 | 根拠 |
| -- | -- | -- | -- |
| 1 | 使う性能予算の枠と見積もり（原則 I） | PASS | 起動：新しい初期化なし（ワーカー・COM・ダイアログはすべて初回の操作時。ole32・shell32・comctl32・bcrypt は遅延ロード：R-09）。「プロセス生成〜main 25 ms」の枠を増やさない。メモリ：03 §6.2「テキスト」の枠を開いたファイルの大きさ分使う（rope ≒ ファイルの大きさ：Phase 0 第 5 回。S3 の 10 MB で PWS 約 14 MB。NFR-002 の対象は S1・S2）。読み込みの一時領域は rope 構築後に解放。保存は 1 回分の `Vec`（文書の大きさ）を保存中だけ。ワーカー 1 本のスタック 256 KiB（初回の操作後のみ）。NFR-007：Phase 0 の内訳（読み込み 7.4 ms、検証 2.6 ms、改行 1.3 ms、rope 6.4 ms、描画 4 ms）で予算の 5% 未満。exe：+約 60〜120 KB（fileio・fs・ダイアログ・FileFlow） |
| 2 | 追加する依存と判定記録（原則 II） | PASS | 新しい外部 crate なし（memchr は使わず std：R-04、A-013）。`windows` の feature 追加のみ（同じ crate）。ワークスペース内の `ulide-core → ulide-platform` は既存の層の内側。auto モードの規則で A-013 に「依存なし」を含む代替案を記録 |
| 3 | 起動時・アイドル時に新たに動くものがないこと（原則 III） | PASS | ワーカーは最初の開く・保存の依頼で作る（`Scan` レーンはこの単位では作られない：R-06）。アイドル時はチャネル待ちで CPU 0。タイマーは I-006 の表示中（5 秒）だけ。進み具合の通知は読み込み中だけ。起動時にファイルを読まない（`ULIDE_PERF_OPEN` は測定時のみ：M-54） |
| 4 | crate の依存方向と `unsafe` の位置（原則 IV） | PASS | `app → ui → core`、`app → core`、`core → platform`（トレイトのみ、std のみ）、`ui → platform`、`app → platform-win32 → platform`。`core`・`platform` は `#![forbid(unsafe_code)]`。`unsafe` は `platform-win32`（fs/win32_steps.rs、dialogs.rs、error.rs）と `perf` のみ。BRL-001・002・003 は決定表の全列をテスト（contracts/core-fileio.md §2〜§4。BRL-003 は Win32 の手順の論理を `ScriptedSteps` で） |
| 5 | 通信・書き込み先・常駐物の追加がないこと（原則 V） | PASS | 通信なし。書き込み先は利用者が保存操作で選んだファイル（と同じフォルダの一時ファイル・バックアップ：失敗時に消せなければ残る）だけ。レジストリへの書き込みなし（`SetClientGuid` を呼ばない、`FOS_DONTADDTORECENT`。OS ダイアログ自身の書き込みは RSK-101 で PO 判定待ち：spec Assumptions）。常駐物なし。エラー表示・probe に内容を含めない |
| 6 | 引用する設計書の ID（原則 VI） | PASS | FNC-012〜015・036、FR-015〜020・032〜037・068、NFR-007・009・017、BRL-001〜003・008・017、EX-010・011・013〜015・035、ASM-016・035〜037・040・055・058・067・075・109、ADR-009・015、AC-021〜027・040〜048・081・092・094、M-002・003・004・005・009・010・020・025・028・036・037、IF-007・009、SCR-001・009・011・015・017・018、00_Screen_Common §3.2・§3.3・§3.5、仮置き S-04・S-21・S-27・S-44・S-46〜49・M-03・M-16・M-21・M-54・I-04・I-17〜I-19、TBD-005（I-17 で解消済み） |

**設計書との差分（原則 VI。要件と食い違うものは無い。実装と同じ変更で設計書に注記する）**：
- 未保存の判定を `revision` の一致から Undo の状態番号の一致へ（M-005 に `state_id`、M-010 §5 の `saved_rev` → `saved_state`：R-10、A-010）。
- ダイアログを「後回しの処理」で呼び、結果を `WindowHandler::dialog_done` で返す（M-020 §4.1 の `Dialogs` の呼び出し方、M-021：R-07）。
- ワーカーのスレッドをレーンごとに最初の依頼で作る（M-003 §4.1 の手順 1：R-06）。
- 遅延ロードの DLL に `comctl32.dll`・`bcrypt.dll` を追加（M-001 §2 のリンカ設定：R-09）。
- `PlatformError` に `backup` を追加（M-020 §5。M-028 §4.3 の 7 で「バックアップのパスを返す」とあったものの型。PO 判断 2026-11-29 でバックアップを作らなくなったため常に `None`）。
- 改行の集計・NUL の検査を std で行う（M-009 §4.1 の 4〜5 の `memchr`：R-04）。
- タブ一覧より前の単一文書の置き換え確認（C-004 の流用：A-001）は単位 #4 で「タブを閉じる確認」に移るため、設計書は変えない（spec Assumptions に記録）。

**Post-design re-check（Phase 1 後）**：data-model・contracts・quickstart の内容で 1〜6 を再確認し、すべて PASS。新しい常駐物・起動時の処理・通信・書き込み先・外部依存は増えていない。Complexity Tracking は不要。

## Project Structure

### Documentation (this feature)

```text
specs/003-file-open-save/
├── spec.md
├── plan.md              # このファイル
├── research.md          # Phase 0（R-01〜R-14）
├── data-model.md        # Phase 1
├── quickstart.md        # Phase 1（確認手順）
├── contracts/
│   ├── core-fileio.md          # ulide-core の fileio・tabs の API と決定表（L・N・S・P・F：表駆動テストの正）
│   ├── platform-fs-dialogs.md  # FsOps・Paths・ダイアログ・ワーカーの通知・.opened・遅延ロード
│   └── perf-cli.md             # ulide-perf への追加（e2e E40〜E59、open、savekill、latency --during-open、probe の追加）
├── assumptions.md
├── checklists/requirements.md
└── tasks.md             # /feature-tasks で作成
```

### Source Code (repository root)

単位 #1・#2 の構成（各 plan.md）に、次を **追加・変更** する。

```text
crates/
├── core/
│   ├── Cargo.toml            # ulide-platform を追加
│   └── src/
│       ├── lib.rs            # mod error, fileio, tabs
│       ├── error.rs          # CoreError（R-11）
│       ├── fileio.rs         # M-009：load、count_eols、plan_save、save（contracts/core-fileio.md §1〜§3、§5.1）
│       ├── tabs.rs           # M-010 の部分集合：Tab、UntitledCounter、TabDisplay（data-model §4）
│       ├── buffer.rs         # bom()、BufferSnapshot::to_bytes()（単位 #2 への追加）
│       ├── undo.rs           # Op.id、base_id、state_id()（R-10）
│       └── editor.rs         # EditorState::from_loaded
├── platform/src/
│   ├── lib.rs                # PlatformError.backup
│   ├── fs.rs                 # 新規：FileStat、Baseline、FileRead、SaveOutcome、FsOps、Paths
│   ├── ui.rs                 # TaskSpec、PickSpec、DialogRequest／Result、UiWaker、Window::request_dialog／waker／signal_opened、
│   │                         # WindowHandler::dialog_done／notified
│   └── fake.rs               # FakeFs、FakePaths、FakeWindow のダイアログ・waker の記録
├── platform-win32/src/
│   ├── fs.rs                 # Win32Fs（read_file、stat、write_atomic）
│   ├── fs/atomic.rs          # atomic_save（OS 非依存の手順）＋ ScriptedSteps のテスト（S01〜S17）
│   ├── fs/win32_steps.rs     # AtomicSteps の Win32 実装（CreateFileW／WriteFile／FlushFileBuffers／MoveFileExW／SetFileTime／SetFileAttributesW／GetNamedSecurityInfoW／SetNamedSecurityInfoW／BCryptGenRandom）
│   ├── paths.rs              # Win32Paths（normalize、same_path）
│   ├── error.rs              # map_error（R-11）
│   ├── dialogs.rs            # M-025：task（TaskDialogIndirect、MessageBoxW への縮退）、pick（IFileOpenDialog／IFileSaveDialog）、COM の初回初期化
│   ├── window.rs             # 後回しのダイアログの待ち行列、WM_APP_NOTIFY → notified、signal_opened
│   └── perf.rs               # probe の doc／dialog／notice、.opened イベント
├── ui/src/
│   ├── messages.rs           # E-101〜104、E-901、C-004〜006、I-002、I-006、I-009、原因文、TaskSpec の組み立て
│   ├── shell.rs              # ステータスバーの右側の項目と通知、タブの表示名、タイトル、I-006 のタイマー（TimerId 2）
│   └── command.rs            # FileNew／FileOpen／FileSave／FileSaveAs を is_available に追加
├── app/
│   ├── build.rs              # /DELAYLOAD（ole32、shell32、comctl32、bcrypt）＋ delayimp.lib
│   └── src/
│       ├── main.rs           # ULIDE_PERF_OPEN（M-54）
│       ├── workers.rs        # M-003（R-06）
│       ├── file_flow.rs      # FileFlow 状態機械（R-08、contracts/core-fileio.md §5.2）
│       └── controller.rs     # AppState.doc: Tab、untitled、flow、workers。Effect の実行、notified・dialog_done の処理
└── perf/src/
    ├── fixtures.rs           # 準備ファイルの生成、icacls・属性・ロックの設定と後始末
    ├── dialog.rs             # #32770 のダイアログを待ってパスを入力
    ├── e2e_file.rs           # E40〜E59
    ├── open.rs               # open サブコマンド（NFR-007）
    ├── savekill.rs           # savekill サブコマンド（AC-044）
    └── latency.rs            # --during-open を追加（NFR-009）
```

**Structure Decision**: 判定は core（M-009・M-010 の部分集合）、OS の手順は platform-win32（M-028・M-025）、流れの制御は app（M-002・M-003 と `FileFlow`）に分ける（00_Module_Common §2 の配置）。単位 #4 は `core/src/tabs.rs` に `Tabs` を足し、`AppState.doc` を `tabs` に置き換え、`FileFlow` の置き換え部分を「タブを開く／閉じる確認」に差し替える（R-01、R-08）。

## 実装の要点（tasks への申し送り）

1. **単位 #1・#2 の完了を待つ**：platform・ui・app・perf は単位 #1 が作成中、core と editor_view は単位 #2 が次に作る。この単位の core（fileio の判定・`count_eols`）と platform-win32 の `atomic_save`（OS 非依存の手順）・`map_error` は先に作れるが、`Buffer`／`EditorState`／`UndoHistory` への追加は単位 #2 の完了後に行う。トレイトの追加はデフォルト実装付きで後方互換にする。
2. **表駆動を先に**：contracts/core-fileio.md の L・N・S・P・F をテストとして先に書き、fileio → atomic_save → file_flow の順に通す。`FakeFs` は失敗の注入と「保存前 or 保存後」の不変条件の記録を持つ。
3. **遅延ロードの確認を最初に（R-09）**：`/DELAYLOAD` と `raw-dylib` の組み合わせが効くかを、ダイアログ実装の前に小さな呼び出しで確かめる。効かなければ `LoadLibraryExW`＋`GetProcAddress`（A-014）。`ulide-perf startup` で後退がないことを確認。
4. **Win32Fs（R-05）**：単一の名前変更 `MoveFileExW(MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH)`・メタデータ（作成日時・属性・DACL）の最善努力の引き継ぎ・失敗時の後始末（共有違反 → Locked、アクセス拒否 → PermissionDenied、その他 → Io、一時ファイル削除）は `atomic_save` の手順どおり（PO 判断 2026-11-29。バックアップは作らず、1175〜1177 の扱いは廃止）。一時ファイルの名前は `<名前>.tmp-<8 桁>`。実ファイルの統合テストは `std::env::temp_dir()` の下で、読み取り専用属性・共有 0 のロック・ACL 拒否（`icacls`）を確かめる（シンボリックリンクは作成に権限が要るため `#[ignore]` で手動）。
5. **ダイアログ（R-07）**：`request_dialog` の待ち行列は `RefCell<VecDeque>`。ハンドラーから戻った直後（各メッセージ処理の最後）に 1 件取り出して実行。COM はその直前に 1 回だけ初期化。`IFileDialog` の文字列は UTF-16 にし、`GetDisplayName` の戻りは `CoTaskMemFree`。
6. **FileFlow（R-08）**：`Effect` を返すだけで副作用を持たない。controller は `Effect` を順に実行し、ダイアログの `tag`・ワーカーの `req` で結果を照合する。保存の前に `plan_save` が `undo.seal()` する。保存の結果は `state_id` で反映（R-10）。
7. **表示（R-12）**：ステータスバーの項目は文字列が変わったときだけ無効化。タイトルは変わったときだけ `set_title`。I-006 は 5 秒のワンショット（表示中だけタイマー）。読み込みの進み具合は % が変わったときだけ。
8. **測定（R-13）**：`.opened` は置き換え後の最初の `EndPaint` の直後。`ULIDE_PERF_READY` が無いときは `ULIDE_PERF_OPEN` を読まず、probe も応答しない。perf のテスト用ファイルの ACL・属性・ロックは `Drop` で必ず戻す。
9. **設計書の注記（原則 VI）**：上の「設計書との差分」の 6 点を、M-005 §5、M-010 §5、M-020 §4.1・§5、M-021、M-003 §4.1、M-001 §2、M-009 §4.1、M-037 §3（`open`・`savekill`・`latency --during-open`・probe の追加）に 1〜2 行ずつ追記する。
10. **完了の確認**：`cargo test --workspace`、`ulide-perf e2e`（E01〜E59）、`open`（p50 ≤ 500 ms）、`savekill`（corrupt 0）、`latency --during-open`（p95 ≤ 100 ms）、`startup`・`idle`（後退なし）を実行し、結果を `specs/003-file-open-save/e2e-report.md` に記録する。`quality-gate` を通す。

## Complexity Tracking

該当なし（Constitution Check に違反なし）。
