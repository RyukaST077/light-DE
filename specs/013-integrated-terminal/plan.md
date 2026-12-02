# Implementation Plan: ターミナル（内蔵ターミナル）

**Branch**: `013-integrated-terminal` | **Date**: 2026-12-01 | **Spec**: [spec.md](spec.md)

**Input**: Feature specification from `specs/013-integrated-terminal/spec.md`（バックログの単位 #12。フォルダの番号は A-001）

## Summary

Ctrl+@／Ctrl+Shift+T（または［ターミナルを開く］）で、`cmd.exe` を ConPTY ＋ Job Object で起動し（ADR-008・IF-001）、出力を `vte` で解釈して自前のグリッド（10,000 行のスクロールバック）に反映し、
エディタの下のパネルに桁の格子で描く。キー・IME の確定文字列・貼り付けをシェルへ送り、選択・コピー、大きさの変更、シェルの終了の表示、実行中の確認つきの閉じる操作、
IDE の終了・異常終了でのシェルと子孫の確実な終了（3 秒＋強制終了）を行う。

軽さのための中心の決定：
- **開くまで何もしない**。`AppState.terminal` は最初に開くまで `None`。スレッド・ジョブ・パイプ・`term` のコードは最初の起動で初めて動く（R-16、SC-009）。
- **スレッドは開いている間の 2 本だけ**（platform-win32）：同期 `ReadFile` の読み取りと、`WaitForMultipleObjects` で「入力・閉じる合図・シェルのプロセス」を待つ制御。入力の書き込み・大きさの変更のまとめ（50 ms）・シェルの終了の検知・3 秒の終了手順・起動（パスの解決も）を制御スレッドで行う。3 本目のスレッドも OS のスレッドプールも使わない（R-01・R-04・R-06）。
- **知らせは UI の待ち行列に 1 つまで、描き直しは 16 ms に 1 回まで**。読み取り側は「未処理の知らせが無いときだけ」UI を起こし、UI は描き終えてから受け付け直す。間隔が詰まったときだけ一回限りのタイマー（ID 6）。出力が止まれば何も動かない（R-03、A-007）。
- **解釈は小分けのロック**（16 KiB ずつ）。UI の描画は行の写しの間だけロックを持つ（FR-022）。
- **描画は 1 行 1 レイアウト**、行の通し番号をキャッシュのキーにして、スクロールした行はキャッシュに当たる。全角・フォールバックの文字は、レイアウトを作るときに `SetCharacterSpacing` で桁の格子に合わせる（R-10・R-11）。
- **依存は `vte`（no_std：OSC のバッファを 1 KiB に制限）と `unicode-width`（no_std）だけ**、合計 ≈ +19 KB（R-07・R-08）。
- カーソルは点滅しない（A-004）。実行中の表示（子プロセスの監視）はしない（A-015）。

検証は表駆動テスト（VT・GR・KC・PS・SN・TC・PF・PW・TV・TF）、`ulide-perf e2e --only terminal`（**E243〜E264**）、`termperf`（TM1〜TM10、`--warm other` で判定）、`termbench`。

## Technical Context

**Language/Version**: Rust 1.100.0（edition 2024、`rust-toolchain.toml`：CON-001）

**Primary Dependencies**: 新しい crate `vte` 0.15（`default-features = false`、依存 `arrayvec`・`memchr`）と `unicode-width` 0.2（`default-features = false`）。どちらも ADR-008・03 §7 に挙がっている。判定記録（BP-102）を `docs/decisions/` に置く（A-019・A-020）。
`windows` の feature に `Win32_System_Console`・`Win32_System_JobObjects`・`Win32_System_Pipes` を足す（無ければ）。新しい DLL の読み込みなし（kernel32）。

**Storage**: なし（スクロールバックはメモリだけ、閉じたら捨てる。ファイルに書かない）

**Testing**: `cargo test -p ulide-term`（VT01〜30・GR01〜26・KC01〜16・PS01〜08・SN01〜22）、`-p ulide-core`（TC01〜08）、`-p ulide-platform --features fake`（PF01〜03）、
`-p ulide-platform-win32`（PW01〜16）、`-p ulide-ui`（TV01〜20）、`-p ulide-app`（TF01〜32）、`cargo clippy --workspace -- -D warnings`、
`ulide-perf e2e --only terminal`（E243〜E264）、`termperf`（TM1〜TM10）、`termbench`、`startup`・`idle`・`latency`（Release exe）

**Target Platform**: Windows 11 x86_64（`x86_64-pc-windows-msvc`、CRT 静的リンク）。`ClosePseudoConsole` がすぐ戻るのは 24H2（26100）以降（A-025）

**Project Type**: desktop-app（Win32 ネイティブ、単一プロセス・単一 exe）

**Performance Goals**（測り方は [contracts/perf-cli.md](contracts/perf-cli.md)。描き直しの速さは `--warm other` で判定し、冷えた値は参考：PO 判断 2026-12-01、M-037 §4.2）:

| 対象 | 基準 | NFR／SC | 測り方 | 見積もり |
| -- | -- | -- | -- | -- |
| 開かない場合 | 起動 +1 ms 以内・≤ 100 ms、PWS +0.2 MB 以内、CPU ≤ 0.1%、スレッド数同じ、子 0 | NFR-001・002・004、SC-009 | TM9、E243 | 何も動かない（`Option` が `None`）。exe の増加でロードの時間がわずかに増える程度（≈ +0.1 ms 未満） |
| エコー | WM_KEYDOWN → エコーの転送完了 p95 ≤ 50 ms、出力の受信 → 転送完了 p95 ≤ 16.7 ms | SC-002、A-009 | TM1 | IDE の中：書き込みの合図 ≈ 10 µs、解釈 ≈ 10 µs、無効化 → 1 行の描画 ≈ 0.3〜1 ms、転送 ≈ 0.5 ms。conhost の処理は数 ms〜約 16 ms（調査、R-18） |
| 大量の出力中の入力 | 応答なし 0、入力 p95 ≤ 100 ms | NFR-009、AC-094、SC-003 | TM2（H2） | UI は知らせ 1 つ・16 ms に 1 回の描き直し（40 行で ≈ 2〜4 ms、スクロールした行はキャッシュに当たる）。解釈は読み取りスレッド |
| 大量の出力 | 応答なし 0、終了後 1 秒以内に最終行一致、描き直し ≤ 時間 / 16 ms + 2 | SC-004 | TM3 | conhost が律速（IDE の解釈は ≥ 20 MB/s） |
| 解釈の速さ | 10 MB の流し込み 中央値 ≤ 500 ms | SC-005 | `termbench` | vte ≈ 100〜300 MB/s、グリッドの更新とスクロール（行の圧縮）≈ 30〜60 MB/s |
| S4 のメモリ | 増加 ≤ 10 MB（目安 2 MB） | NFR-008、AC-093、SC-006 | TM4 | Phase 0 第 5 回の実測 0.09 MB ＋ セル 96 KB ＋ スタック 2 × 64 KiB の使った分 ＋ 読み取りのバッファ 64 KiB ＋ 行のレイアウト 40 個（≈ 0.1 MB、既存の 4 MB のキャッシュの枠の中） |
| アイドル（プロンプト待機） | CPU ≤ 0.1%、描き直し・知らせ・タイマー 0 | NFR-004、CON-004、SC-008 | TM5、TF19、PW08 | 2 本のスレッドは OS の待ちで停止。UI のタイマーなし |
| スクロールバック | 120 桁・色付き 10,000 行 ≤ 3 MB、1 文字ごとの色 ≤ 12 MB、閉じた後 +0.5 MB 以内 | SC-007、A-010 | TM6、GR20・21 | ≈ 2.3 MB ／ 6〜8 MB（R-09） |
| 信頼性 | 強制終了 100 回で異常終了 0、PWS の増加 ≤ 1 MB | NFR-010、AC-095、SC-010 | TM7 | スレッドのパニックは捕捉、閉じたらモデル・レイアウトを捨てる |
| 残存 | 閉じる・終了・強制終了の 4 秒後に子孫 0 | FR-005、AC-007・071・103、SC-011 | TM8、E261・E264 | ジョブ（KILL_ON_JOB_CLOSE）＋ 3 秒＋ `TerminateJobObject` |
| 入力の後退 | エディタの入力 p95 の差 ≤ 1.0 ms（未起動・待機中） | NFR-005、SC-014 | TM10 | エディタの経路は変えない。待機中は UI に何も来ない |
| exe | 増加 ≤ 200 KiB、合計 ≤ 10 MB | NFR-003、SC-013 | `idle` の `exe_bytes` | ≈ 105〜145 KB（R-17） |

**Constraints**: 起動時・ターミナルを開くまでスレッド・ジョブ・タイマーを作らない（CON-005・006）。UI スレッドでファイルの存在確認・プロセスの起動・3 秒の待ちをしない（制御スレッドで行う：原則 III）。
シェルの出力・入力をログ・probe・測定記録に出さない（FR-040）。OSC 52・タイトル・リンクに作用しない（03 §3.4）。`unsafe` は platform-win32 だけ（`ulide-term` は `#![forbid(unsafe_code)]`）。

**Scale/Scope**: 1 ウィンドウに 1 ターミナル（ASM-110）。表示は最大 1,000 桁 × 500 行（A-027）、スクロールバック 10,000 行。表駆動テスト約 230 ケース、E2E 22 ステップ、測定 10 項目＋解釈のベンチマーク。

## Constitution Check

*GATE: Must pass before Phase 0 research. Re-check after Phase 1 design.*

| # | 確認項目（憲章「開発フローと品質ゲート」） | 結果 | 根拠 |
| -- | -- | -- | -- |
| 1 | 使う性能予算の枠と見積もり（原則 I） | PASS | 起動予算：使わない（開くまで何も動かない。R-16）。メモリ：開いた後の増加は NFR-008 の枠（≤ 10 MB）で、見積もり ≈ 0.5〜1 MB（S4）＋スクロールバック ≤ 3 MB（通常）。行のレイアウトは既存の「フォント・テキストレイアウトのキャッシュ 4 MB」の上限の中（新しい上限を作らない）。スレッド 2 本（64 KiB × 2）は開いている間だけ「プロセス基盤」の枠。入力経路：エディタの経路は変えない。exe +105〜145 KB（≤ 200 KiB）。すべて TM1〜TM10・`termbench`・`idle` で実測して記録 |
| 2 | 追加する依存と判定記録（原則 II） | PASS | `vte`（Apache-2.0 OR MIT、依存 `arrayvec` MIT OR Apache-2.0・`memchr` Unlicense OR MIT）と `unicode-width`（MIT OR Apache-2.0）。いずれも許可のライセンス。ADR-008・03 §7 で採用済みの候補。OS で足りない理由（VT の解釈・Unicode の幅の表は OS に無い）と大きさ（+10.2 KB・+8.7 KB の実測）を BP-102 の判定記録に書く（T001）。非同期ランタイム・GUI・ネットワーク系なし。A-019・A-020 に「依存なし」を含む代案 |
| 3 | 起動時・アイドル時に新たに動くものがないこと（原則 III） | PASS | 起動時：何もしない（`terminal: None`）。シェル・ConPTY・ジョブ・スレッドは利用者が開いたときだけ（CON-006）、閉じたら解放。アイドル（プロンプト待機）：2 本のスレッドは OS の待ちで停止、UI のタイマー・知らせ 0。タイマー ID 6 は出力が続いて間隔が詰まったときだけの一回限り。カーソルは点滅しない（A-004）、子プロセスの監視なし（A-015）。重い処理（解釈・プロセスの起動・3 秒の待ち）は UI の外（NFR-009）。E243・TM5・TF01・TF19・PW08 で確かめる |
| 4 | crate の依存方向と `unsafe` の位置（原則 IV） | PASS | 新しい `ulide-term` は OS・GUI に依存しない（依存は `ulide-platform` のトレイトと `vte`・`unicode-width`）。向きは `app → ui → core / term`、`term → platform`、`app → platform-win32 → platform`（03 §3.3 のまま）。`unsafe` は platform-win32 の `pty.rs`・`job.rs`・`text.rs` だけ。BRL-015 1（実行中の判定）・BRL-006（閉じるときの確認）は core の `close_flow` の表駆動テスト（TC01〜08）、BRL-008・BRL-014 は `ulide-term` の表駆動テスト（GR・VT）で網羅 |
| 5 | 通信・書き込み先・常駐物の追加がないこと（原則 V） | PASS | 通信なし（利用者がシェルで実行するものは NFR-013 の対象外）。書き込み先の追加なし（スクロールバックはメモリだけ）。常駐物なし：シェルと子孫はジョブ（KILL_ON_JOB_CLOSE）に入れ、閉じる・終了で 3 秒＋強制終了、IDE の異常終了でも OS が終了させる（NFR-018）。シェルの出力は信頼しない入力として扱い、OSC 52・タイトル・リンクを無視し、OSC のバッファは 1 KiB に制限（R-07）。ログ・probe に入出力を出さない（FR-040、A-018）。測定の入口は `ULIDE_PERF_READY` のときだけで、任意のプログラムを起動させる口を作らない（A-008） |
| 6 | 引用する設計書の ID（原則 VI） | PASS | FNC-004・029〜032、FR-001・002・004・005・052〜060・062、AC-001・005〜007・063〜073・093〜095・097・103、NFR-001〜005・008〜010・012・013・018、BRL-006・008・013〜015、EX-004・005・024〜027、ASM-010・019・041・045〜050・059・072・075・082・101・110、CON-004〜006、ADR-005・008・015・019、SCR-001 §2.4・§4.5、SCR-014、SCR-006、00_Screen_Common E-301・I-301・C-009・S-07・S-14・S-22・S-26・S-28・S-40、IF-001、IF-003、IF-005、M-001・M-003・M-016 §4.6・M-017〜M-020・M-026・M-029・M-032・M-034 §4.3・M-035・M-037、TBL-005 §2.6・§2.7、仮置き I-06〜I-08・I-11・I-21・M-08・M-33〜M-37・M-52 |

**設計書との差分（原則 VI。要件（FR／AC／NFR／BRL）と食い違うものは無い。実装と同じ変更で各設計書に注記する：T060。PO の確認を推奨するものは assumptions の Status で確認する）**：
- 読み取りスレッドを `term`（M-019 §4.1 手順 3）ではなく platform-win32 に置き、制御スレッドを足す。`Pty` のトレイトを「`start(spec, sink)` → `PtyControl`」にする（M-019 §3・M-020・M-026 §4.2 の `PtyParts { reader, writer, control }` の代わり：A-021・A-022）。
- シェルの終了の検知はプロセスのハンドルの待ち（IF-001 §4 の「EOF、またはシェルのプロセスの終了」の後者を主にする。ConPTY は Close まで EOF を出さない：R-01）。
- 16 ms のまとめの「16 ms 後に送る」（M-019 §4.1 手順 4）は、UI 側の一回限りのタイマー（ID 6）で行う（A-024）。
- `STARTF_USESTDHANDLES` と空の標準ハンドルを明示（M-026 §4.2 手順 5。Phase 0 第 5 回で PO の承認待ちとされた追記：A-028）。
- `vte` は no_std（M-017 §3 に注記：R-07）。`unicode-width` は 0.2（03 §7）。ConPTY と合わせた幅の上書きの表（R-08）。
- セルの表現（8 バイト、結合文字は行ごとの表）、行の通し番号、属性の切り替えの上限 32（M-018 §5、仮置き M-36 の具体化：A-010）。表示の上限 1,000 桁 × 500 行（M-018 §4.1 に上限の追記：A-027）。
- 描画：`TextShaper::shape_grid_line`（M-020・M-022 に追加）、`layout_owner::TERMINAL = 0x04`（M-030 の owner の表）、下線は `fill_rect`（M-032 §4.1 の具体化：A-023）。
- 番号：タイマー 6、ダイアログの tag 16・17、ボタン 131、`WM_APP + 0x55`、E243〜E264（A-026）。

**Post-design re-check（Phase 1 後）**：data-model・contracts・quickstart の内容で 1〜6 を再確認し、すべて PASS。起動時に動くものは無い。常駐物は無く、ターミナルが開いている間だけ
スレッド 2 本と子プロセス（シェル・conhost）がある。通信・書き込み先の追加・アイドル時のタイマーは無い。新しい依存は 2 つ（判定記録あり）。Complexity Tracking は不要。

## Project Structure

### Documentation (this feature)

```text
specs/013-integrated-terminal/
├── spec.md
├── plan.md               # このファイル
├── research.md           # R-01〜R-18
├── data-model.md         # 型・状態遷移・定数
├── quickstart.md
├── assumptions.md
├── checklists/requirements.md
├── contracts/
│   ├── platform-pty.md       # Pty／PtyControl／PtySink、Win32 の実装、shape_grid_line、layout_owner、WM_APP+0x55、TerminalProbe（PF・PW）
│   ├── term-core.md          # ulide-term の公開面、VT・GR・KC・PS・SN、core の TC
│   ├── ui-app-terminal.md    # 文言・番号、TV・TF、既存テストへの影響
│   └── perf-cli.md           # termchild、E243〜E264、termperf（TM1〜TM10）、termbench、exe
└── tasks.md              # /feature-tasks の出力
```

### Source Code (repository root)

```text
Cargo.toml                    # workspace.dependencies に vte・unicode-width・ulide-term
docs/decisions/               # 新規：BP-102 の判定記録（vte・unicode-width）
crates/
├── term/                     # 新規 crate ulide-term（#![forbid(unsafe_code)]）
│   ├── Cargo.toml
│   ├── src/lib.rs
│   ├── src/attr.rs           # Color・Attr・PackedAttr・AttrTable
│   ├── src/grid.rs           # Grid・Line・Cell・PackedLine・スクロールバック・選択・word_at
│   ├── src/model.rs          # Model（vte::Perform の実装：M-017 の表）
│   ├── src/width.rs          # cells()（unicode-width ＋ 上書きの表）
│   ├── src/keys.rs           # encode()（M-032 §4.3）
│   ├── src/paste.rs          # prepare()（R-13）
│   ├── src/session.rs        # Session・State・Shared・Signal・TermSink・TermEvent
│   └── tests/data/           # 記録した cargo build・git diff・dir の出力（VT30）
├── platform/src/
│   ├── pty.rs                # 新規：PtySpec・SpawnInfo・PtyEnd・Pty・PtyControl・PtySink
│   ├── ui.rs                 # layout_owner::TERMINAL、TextShaper::shape_grid_line、WindowHandler::perf_term・probe_terminal、TerminalProbe
│   └── fake.rs               # FakePty・FakePtyHandle、FakeShaper の shape_grid_line
├── platform-win32/src/
│   ├── pty.rs                # 新規：Win32Pty（制御スレッド・読み取りスレッド・resolve_shell・閉じる順序）
│   ├── job.rs                # 新規：WindowJob（KILL_ON_JOB_CLOSE、プロセスの一覧・名前）
│   ├── text.rs               # shape_grid_line（SetFontWeight・SetCharacterSpacing・書式のハッシュ）
│   ├── window.rs / perf.rs   # WM_APP+0x55、probe の terminal
│   └── lib.rs
├── core/src/close_flow.rs    # terminal_close()（TC01〜08）
├── ui/src/
│   ├── terminal_view.rs      # 新規：TerminalView（描画・選択・スクロール・IME・右クリック）
│   ├── shell.rs              # ターミナルの本体の描画を TerminalView へ委ねる（案内文を外す）、見出しの名前・[終了済み]
│   ├── command.rs            # TerminalOpen 等を is_available に
│   ├── keymap.rs             # （変更なし。PassToShell は既存）
│   └── messages.rs           # 見出し・I-301・E-301・C-009・ボタン 131・右クリックメニュー
├── app/src/
│   ├── terminal_flow.rs      # 新規：開く・閉じる・知らせ・タイマー 6・ダイアログ 16／17・IME・入力の配線
│   ├── controller.rs         # dispatch・key_down（PassToShell）・char_input・ime・notified・timer・paint・dialog_done・close・sync_ime の分岐
│   └── main.rs               # Win32Pty を渡す、ループの後の shutdown_terminal（wait 3,500 ms）
└── perf/src/
    ├── termchild.rs          # 新規：試験用の子プログラム
    ├── e2e_term.rs           # 新規：E243〜E264
    ├── termperf.rs           # 新規：TM1〜TM10、termbench
    ├── e2e.rs                # E04・E05 の期待の変更、--only terminal
    └── main.rs               # termchild・termperf・termbench
```

**Structure Decision**: crate を 1 つ（`ulide-term`）足す（03 §3.3 の計画どおり）。その他は既存の crate の中の新しいモジュール。

## 実装の要点（順序と注意）

1. **最初に試作で 2 点を確かめる**（R-18）：`SetCharacterSpacing` で CJK・絵文字が格子に合うこと（PW14 を先に書く）、基準機で `ClosePseudoConsole` がすぐ戻り制御スレッドの手順で EOF が来ること（PW04・PW07）。合わなければ R-10 の (b) か R-04 の代案に切り替え、plan を直してから先へ進む。
2. `ulide-term` は OS なしで完結させ、表駆動テスト（VT・GR・KC・PS・SN）を先に書く。`Model::feed` の 16 KiB の区切りは `TermSink` 側。
3. platform のトレイトの追加はすべて既定の実装つき（単位 #9 を実装中の別の作業を壊さない）。`Window`・`WindowHandler` への追加も既定の実装つき。
4. controller.rs は大きいので、判断は `terminal_flow.rs` に置き、controller は呼ぶだけにする（単位 #11 の `recovery_flow` と同じ）。
5. `sync_ime` の分岐の順序：ファイル名検索 → ターミナル（フォーカスがターミナル）→ エディタ。IME の確定文字列の行き先もフォーカスで決める。
6. 既存の E04・E05 と `TERMINAL_HINT` を確かめているテストを、プロンプト（未起動の本体は背景だけ）に合わせて直す。
7. 単位 #11（エラーログ）が未実装なら、記録の呼び出しは単位 #11 の入口ができたときに有効になる形（`diag::errlog()` が無ければ何もしない関数）にする。単位 #14 のための `Session::is_running`・`running_children`・`close`・`wait` は公開しておく。
8. 番号が既存と衝突しないことをテストで確かめる（タイマー 6、tag 16・17、ボタン 131、`WM_APP+0x55`、owner 0x04）。

## Complexity Tracking

違反なし（記入不要）。
