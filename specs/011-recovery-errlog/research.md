# Research: 未保存内容の退避・復元とエラーログ

**Feature**: `specs/011-recovery-errlog` | **Date**: 2026-11-30

調査は既存のコード（単位 #1〜#7 の実装、単位 #8 の platform の部分）と設計書・単位 #8〜#10 の計画を読んで行った。外部の情報が要る未知の点は無かった（Win32 の API の振る舞いは単位 #3 の `fs/atomic.rs`・`win32_steps.rs`、単位 #1 の `window.rs` に実例がある）。
各項目は Decision／Rationale／Alternatives の順。ASSUMPTION の番号は [assumptions.md](assumptions.md)。

## 現状のコードの事実（計画の前提）

| 項目 | 事実（ファイル） | この単位への影響 |
| -- | -- | -- |
| タイマー ID | 1＝`AUTOSCROLL_TIMER`（`ui/editor_view.rs`）、2＝`NOTICE_TIMER`（`ui/shell.rs`）、3＝`TIMER_SYNTAX`、5＝`FIND_TIMER`（`ui/overlays.rs`）。単位 #8〜#10 の計画はタイマーを足さない | 退避は **4**（`TIMER_SNAPSHOT`）を使う |
| ダイアログの tag | 1〜3・5〜7（`file_flow.rs` の `DialogTag`）、8（`CLOSE_CONFIRM_TAG`）、9〜14（単位 #8・#9 の計画） | 復元確認 C-003 は **15**（`RESTORE_CONFIRM_TAG`） |
| ボタンの戻り値 | `messages.rs` に 101〜105 | C-003 は 121（復元する）・122（破棄する）。単位 #9・#10 の追加と衝突しない離れた番号 |
| `WM_APP` の番号 | 0x50 probe、0x51 DPI、0x52 IME（`platform-win32/src/perf.rs`）、0x53 単位 #10 | 試験用の内部エラーは **0x54** |
| 編集の入口 | `controller.rs` の `edit_tab_with` が全編集（入力・削除・貼り付け・置換・Undo/Redo・IME の確定）の唯一の通り道。`after != key` のとき `tabs.on_edited(id)` | ここに退避の「最後の編集の時刻の記録」を 1 行足す |
| 未保存の判定 | `Tab::is_dirty()`＝`undo.state_id() != saved_state` | 復元したタブは `saved_state` を到達しない値にして未保存にする（R-11） |
| 保存の反映 | `Effect::ApplySaved` → `Tab::on_saved` | 保存の成功で退避内容を削除（R-10） |
| タブを閉じる | `close_tab(id)`（C-004 の「保存せずに閉じる」もここ） | 閉じたタブの退避内容を削除 |
| 終了 | `close_requested` → `close()`：`workers.shutdown()`（最大 1 秒待つ）→ `win.close()`。未保存の確認は無い（単位 #14） | 終了の前に退避の後始末のジョブを出す（R-10、A-005） |
| パニック | ハンドラー呼び出しを `catch_unwind` → `std::process::abort()`（001 R-11、A-024）。ワーカーは `catch_unwind` で `CoreError::Internal`。パニックフック・ログは無い | パニックフックを足す（R-14） |
| 遅延ロード | `ole32`・`shell32`・`comctl32`・`bcrypt` は `/DELAYLOAD`（`app/build.rs`） | 起動時に `SHGetKnownFolderPath`（shell32）・`BCryptGenRandom` を呼ばない（R-05、R-06） |
| ハッシュ | `ulide_core::buffer::fnv1a`（FNV-1a 64）がある | 退避内容のハッシュに使う（増分計算の関数を足す） |
| 保存のバイト列 | `BufferSnapshot::to_bytes()` は BOM を付けて全体を 1 つの `Vec` に連結 | 退避は BOM なし・連結しない（R-07） |
| 原子的な書き込み | `FsOps::write_atomic(p, &[u8], expected)`、手順は `fs/atomic.rs`（一時ファイル → 書き込み → Flush → 属性の写し → `MoveFileExW`） | 部分の列を書く `write_atomic_parts` を同じ手順で足す（R-07） |
| 列挙 | `FsOps::list_dir`（単位 #8 で追加済み） | 走査に使う |
| 状態バーの通知 | `Shell::set_notice(Option<Notice>)`（W- は消えない：S-02）、I- は `show_notice_timed` | W-101〜W-104 は `set_notice`。消すのは「自分が出した W-10x が表示中のとき」だけ |
| 測定の起動 | `perf/src/proc.rs` の `launch_*` がすべての起動の入口 | 起動のたびに新しい `LOCALAPPDATA` を渡す（R-16） |

## R-01 退避の契機とタイマー

- **Decision**: タブごとに「最後の編集の時刻」（`Instant`）と「前回の退避以降に変わったか」を持つ。編集のときは時刻を記録するだけで、ウィンドウのワンショットタイマー `TIMER_SNAPSHOT`（ID 4）が **動いていなければ** 5,000 ms で 1 回だけ設定する。
  発火したら（`kill_timer` してから）、期限（最後の編集＋5 秒）を過ぎたタブを退避し、期限前のタブが残っていれば最も早い期限までの残り時間で設定し直す。対象が無ければ設定しない。
  入力が 5 秒未満の間隔で続く間は、5 秒ごとに 1 回発火して残り時間で張り直すだけ（書き込みなし）。`SNAPSHOT_DELAY = 5 s`、`SNAPSHOT_MAX_WAIT: Option<Duration> = None`（→ PO 判断で `Some(5 s)`：data-model §2.1 が現行）（A-001 で PO が最大待ち時間を求めたら値を入れるだけで切り替わる）。
  発火の判定は 16 ms の許容（`WM_TIMER` の分解能）を持つ：期限まで 16 ms 未満なら期限を過ぎたものとして扱う。
- **Rationale**: BRL-007 1・ASM-039 のデバウンスそのもの（A-001）。M-014 §4.2 は編集のたびに `SetTimer` を張り直すが、毎キーのシステムコールを避けても結果は同じ（期限＝最後の編集＋5 秒）。アイドルではタイマーが無い（NFR-004、ADR-011）。判定は `core::recovery::schedule` の純関数で、`Instant` を引数で渡して表駆動テストにする（原則 IV）。
- **Alternatives**: 編集のたびに張り直す（M-014 §4.2、同じ結果で毎キー `SetTimer`）。タブごとのタイマー（ID の消費とタイマー数の増加）。一定間隔（ADR-011 で不採用）。

## R-02 退避の状態の置き場所と I/O の順序

- **Decision**: 2 つに分ける。
  - **UI 側** `core::recovery::Schedule`（純粋な状態機械）：タブごとの `TabSnap`（最後の編集・変わったか・書き込み中の版・エントリの有無・失敗の回数と次の再試行）とタイマーの状態。controller からだけ触る。
  - **ワーカー側** `core::recovery::Store`（`Arc<Mutex<Store>>`）：データ領域・自分のフォルダ・ロック・**目録の正本**・確保した他のフォルダ。退避・削除・走査・読み込み・破棄のジョブはすべて `Lane::Io` に出し、Io のワーカーだけが `Store` を触る（例外は OS のシャットダウンの同期の退避：R-13）。
  1 回の発火で期限を過ぎた複数のタブは 1 つのジョブ（`SnapshotBatch`）にまとめ、内容を全部書いてから目録を 1 回だけ書く。
- **Rationale**: 目録の各エントリの大きさ・ハッシュはワーカーで計算するので、目録の写しを UI からジョブに入れる形（M-014 §4.4）では、2 つのジョブが続いたとき後のジョブの写しに前のジョブの結果が無く、古い目録で上書きする（M-014 の仮置き M-29 が心配していた問題）。正本をワーカー側に置けば、Io の FIFO（単位 #3 の保存と同じ）だけで順序が保たれ、保存 → 削除、退避 → 削除の順も自然に守られる。まとめると目録の書き込み回数が減る。
- **Alternatives**: 目録の写しをジョブに入れる（上の競合）、退避専用のスレッド（スレッドが増える。M-003 は退避を Io と決めている）。

## R-03 自分のフォルダとロックを作る時期（A-002）と他のウィンドウとの競合

- **Decision**: 最初の `SnapshotBatch` の中で `Store::ensure_dir` が (1) `instance_id` を作る (2) `recovery\<id>\` を `create_dir`（`recovery\`・データ領域が無ければ先に作る）(3) `lock` を `create_lock`（`CREATE_NEW`・共有なし。内容 `pid=<PID> started=<UTC>`）。(2)・(3) が失敗したら、作りかけのフォルダを消して 1 回だけ作り直し、それでも失敗なら `DirFailed`（W-101、A-008）。
  他のウィンドウの走査（R-09）が、(2) と (3) の間のフォルダ（ロックが無い・目録が無い）を見つけた場合は「空のフォルダ」として削除しようとするだけで、ロックを作ってから消すことはしない（M-028 §4.7 の「無ければ作って `Claimed`」は、**目録があるときだけ**行う）。削除と (3) が重なると (3) が `NotFound` で失敗し、作り直しで解決する。
- **Rationale**: 一度も編集しない起動でデータ領域に書かない（SC-008）。ロックは「守るべき内容があること」を他に知らせるしるしなので、内容が無い間は不要。競合の窓は「目録が無い」状態に限られ、目録が無いフォルダは消してもデータを失わない。
- **Alternatives**: 起動時に作る（M-001 §4.1 手順 4。毎回 0.3〜1 ms と終了時の削除）、一時の名前で作って名前変更（手順が増える）。

## R-04 起動時の退避の跡の探し方（A-003）

- **Decision**: 最初の描画の後（`fire_perf_open` と同じ位置）に 1 回だけ、UI スレッドで `Paths::data_dir()` の解決（R-05）と `FsOps::stat(<data>\recovery)` を行い、フォルダがあるときだけ `Job::Recovery(Scan)` を `Lane::Io` に出す。無ければ何もしない（ワーカーのスレッドも作らない）。
  正常終了で自分のフォルダを消した後、`recovery\` が空なら `remove_dir`（他のウィンドウのフォルダがあれば失敗するだけ）。
- **Rationale**: ASM-108 は走査をワーカーで行うと決めている。跡の無い普通の起動でワーカーのスレッド（256 KiB の予約）を作るのを避ける。属性の取得 1 回（数十 µs）は入力の処理の前、NFR-001 の終点の後。原則 III の「入力経路で I/O をしない」に当たらない。
- **Alternatives**: 毎回ワーカーで走査（スレッドを作る）、起動前（NFR-001 の区間に入る）。

## R-05 データ領域のパスの解決

- **Decision**: `Paths::data_dir() -> Option<PathBuf>` を足す（M-020）。Win32 の実装は、環境変数 `LOCALAPPDATA`（`GetEnvironmentVariableW`。kernel32 のみ）が絶対パスならそれに `\UltraLightIDE` を付ける。無い・相対なら `SHGetKnownFolderPath(FOLDERID_LocalAppData)`（shell32 の遅延ロード）。結果は `OnceLock` に保持する。作成はしない（00_Data_Common §2.1）。
  測定・試験は IDE を起動するときに `LOCALAPPDATA` を一時のフォルダにして渡す（R-16。A-011 の 1 を置き換え：A-018）。
- **Rationale**: ADR-013 の場所（`%LOCALAPPDATA%\<製品名>\`）は同じ。`SHGetKnownFolderPath` を最初の描画の後に呼ぶと、遅延ロードしている shell32（大きな DLL）を毎回の起動で読み込むことになる（R-04 の確認のため）。環境変数はサインインの時に同じ既知フォルダから設定される。ADR-013 の「1 モジュールに集約」は `Win32Paths` に置くことで守る。試験用の特別な入口（`ULIDE_PERF_DATA_DIR`）も要らなくなる。
- **Alternatives**: 常に `SHGetKnownFolderPath`（起動ごとに shell32 を読み込む）、試験専用の環境変数（コードが増える）。

## R-06 `instance_id` の乱数

- **Decision**: `instance_id = <起動時刻 UTC yyyyMMddTHHmmssZ>-<PID>-<乱数 8 桁 16 進>`（00_Data_Common §3.4）。乱数は `std::hash::RandomState::new()` のハッシャーに PID と時刻を入れた結果の下位 32 ビット（std が OS の暗号論的乱数で種を作る）。作るのは R-03 の最初の退避のとき（ワーカー）。
- **Rationale**: 依存も新しい OS 呼び出しも増えない。`BCryptGenRandom`（D-05）は遅延ロードの bcrypt を読み込む（単位 #3 の保存も使うので致命的ではないが、使わずに済む）。衝突を避ける目的（同じ秒・同じ PID の再利用）には十分。
- **Alternatives**: `BCryptGenRandom`（D-05 どおり）、時刻と PID だけ（PID の再利用で衝突しうる）。

## R-07 退避内容の書き込み：全体の複製を作らない

- **Decision**: `FsOps::write_atomic_parts(p, parts: &[&[u8]]) -> Result<(), PlatformError>` を足す。Win32 の実装は `fs/atomic.rs` の手順（`create_temp` → 各部分を `write_all` → `flush` → `copy_metadata` → `replace`）をそのまま使う（`expected` なし）。退避のジョブはワーカーで `BufferSnapshot` の rope のチャンク（BOM なし）を `Vec<&[u8]>` に集め、ハッシュ（FNV-1a 64）も同じチャンクの順に増分で計算する。
  - **実装での変更**：Win32 の書き込みは利用者のファイルの保存と同じ手順をやめ、専用の `atomic_replace_parts`（一時ファイル → 全部分 → `flush` → 閉じる → `MoveFileExW(REPLACE_EXISTING | WRITE_THROUGH)`、リンクの解決・stat・作成日時・属性・ACL の複写なし）にした（deviations.md #24）。また本体を `FsOps::write_atomic_stream(p, &mut dyn Iterator<Item = &[u8]>)` にし、チャンクを `Vec<&[u8]>` に集めずにイテレータで渡して、書きながらハッシュ・長さを数える（`write_atomic_parts` はこれを呼ぶ提供メソッド。RP6 のメモリの増加 +0.48 MB → +0.01 MB：deviations.md #25）。
  10 MB のタブでチャンクの参照の配列は約 10,000 × 16 バイト＝160 KB。`BufferSnapshot` の複製は O(1)（ropey の共有）。
- **Rationale**: `to_bytes()` で全体を連結すると 10 MB のタブで 10 MB、50 MB で 50 MB の一時的な確保になり、NFR-002 の 30 MB を一時的に超える（SC-012）。書き込みの手順・原子性（ADR-009／ADR-011）は単位 #3 と同じものを使う。
- **Alternatives**: `to_bytes()`（全体の複製）、チャンクごとに `write_atomic` を呼ぶ（原子性を失う）。

## R-08 目録（manifest.toml）の読み書き

- **Decision**: `toml` crate を入れず、`core::recovery::manifest` に TBL-002 の形だけを扱う小さな書き出しと読み込みを書く。
  - 書き出し：決まった順のキー、文字列は `"` で囲み `\`・`"`・制御文字（U+0000〜U+001F、U+007F）を `\\`・`\"`・`\uXXXX` にする、整数は 10 進、真偽は `true/false`、エントリは `[[snapshot]]`。
  - 読み込み：1 行ずつ。空行・`#` のコメントを飛ばし、`[[snapshot]]` で新しいエントリ、`key = value` の値は上の 3 種類だけ（エスケープは `\\`・`\"`・`\uXXXX`・`\n`・`\t`・`\r`）。知らないキーは無視、必須のキーが欠けた・型が違うエントリは無効（W-103 の数に入る）、ルートが壊れていれば目録全体が無効。上限 1 MiB、エントリ 1,000 件。
- **Rationale**: 書くのも読むのも自分の作った形だけ（TOML として正しい部分集合）。依存を増やさない（原則 II、exe の増加は数 KB）。単位 #13 で設定のために `toml` を入れることになったら、そのとき置き換えを検討する（ADR-012）。
- **Alternatives**: `toml` crate（ADR-012 が設定のために想定。いま入れると判定記録と exe の増加。単位 #13 の判断を先取りする）、JSON・独自形式（TBL-002 の TOML に反する）。

## R-09 走査（異常終了の判定）

- **Decision**: `Store::scan(own_id)`：`recovery\` を `list_dir` し、自分以外のフォルダごとに (1) `try_claim_lock(lock)`：`InUse`（共有違反）→ 実行中で対象外（AC-011）。`Claimed` → ハンドルを保持（他のウィンドウから二重に復元されない）。ロックが無い → 目録があるときだけ `CREATE_NEW` で作って `Claimed`、目録も無ければフォルダを `delete_permanent`（空のフォルダの後始末）。
  (2) `manifest.toml` を `read_file(limit 1 MiB)` → R-08 の読み込み → `instance_id` とフォルダ名の一致 → 各エントリの `tab-<id>.bin` を `stat`（存在・大きさ）。合わないエントリは除いて数える（W-103。ファイルは消さない）。ハッシュはここでは確かめない（A-007）。
  (3) 有効なエントリが 0 件で無効も 0 件のフォルダは削除。(4) 全フォルダの有効なエントリを `saved_at` の古い順に並べて返す（`Notify::Recovery(Found { entries, invalid, invalid_dir })`）。0 件なら確保したロックを閉じる。
- **Rationale**: TBL-002 §4・M-014 §4.7 のとおり（ハッシュの時期だけ A-007）。
- **Alternatives**: PID の生存確認（ADR-011 で不採用）。

## R-10 削除の契機と終了

- **Decision**:
  - 保存の成功（`ApplySaved`）・タブを閉じる（`close_tab`）：`Schedule::forget(tab)`。エントリがあれば（書き込み中を含む）`Job::Recovery(Remove { tabs })`（目録を書く → `tab-<id>.bin` を `delete_file`）。書き込み中のジョブの後に並ぶので順序は FIFO で守られる。
  - 未保存でなくなった（Undo で保存済みへ）：その時点では何もせず、退避の時刻（最後の編集＋5 秒）に `Schedule` が「書かずに削除」を選ぶ（A-004）。
  - 終了（`close()`）：`workers.shutdown()` の前に `Job::Recovery(Finish { keep })` を出す。`keep = 未保存のタブがある`。`keep=false` → ロックを閉じてフォルダを削除し、`recovery\` が空なら削除。`keep=true` → まだ退避していない未保存のタブを先に `SnapshotBatch` で出してから `Finish{keep:true}`（ロックを閉じるだけ）（A-005）。`shutdown` は既存の最大 1 秒の待ちの中で終わる。間に合わなければプロセスの終了でロックが外れ、次の起動で走査の対象になる（安全側）。
- **Rationale**: BRL-007 3、ADR-011（正常終了で削除）、UI スレッドで I/O をしない。
- **Alternatives**: 終了時に UI スレッドで同期に削除（I/O を UI で行う）。

## R-11 復元の流れ（SCR-007、D-10、S-42、S-43）

- **Decision**: `Found` を受けたら `RecoveryFlow` が候補を持ち、1 件目の C-003（tag 15、ボタン 121／122、既定 121、Esc → 「後で確認する」）を出す。
  - 「復元する」：`Job::Recovery(ReadEntry { idx, cand })`（実装：候補を運ぶ。deviations.md #10）（`read_file(limit = byte_len)` → 大きさとハッシュの確認 → UTF-8 の検証）→ `Notify::Recovery(EntryRead { idx, result })` → UI でタブを作る：`Buffer::from_restored(text, bom, new_eol)`（改行の集計は内容から数え直し、新しい改行は目録の `new_eol`：A-019）、`path`＝`original_path`（同じパスのタブがあれば `None` で表示名「{display_name}（復元）」：S-42）、新規なら新しい無題の番号、`read_only`、`baseline`＝`disk_mtime`／`disk_size`（無ければ `None`）、`saved_state = u64::MAX`（到達しない値で未保存にする。Undo 履歴は空：A-014）。元のパスが無ければ単位 #9 の `missing` を立てる（あれば）。続けて直ちに `SnapshotBatch`（そのタブだけ）を出し、`Done` が成功なら `Job::Recovery(Discard { idx })`（目録 → 内容の順）。失敗なら元を残し W-104（SCR-007 §5）。次のエントリの確認は、タブを作った直後に出す（自分の側への退避の完了は待たない）。
  - ハッシュが合わない・読めない：タブを作らず W-103（件数 1、フォルダ）、ファイルは残す。次のエントリへ。
  - 「破棄する」：`Discard { idx }`、次へ。
  - Esc・×：残りを処理せず `Job::Recovery(Release)`（確保したロックを閉じる）。
  - 全件の後：`Release`（空になったフォルダを削除してロックを閉じる）、復元したタブがあれば最後のものをアクティブにし、起動時の未編集の「無題-1」を閉じる（`is_replaceable_startup`）。
- **Rationale**: SCR-007 §4・TBL-002 §4 のとおり。読み込みはワーカー（10 MB でも UI を止めない）。`saved_state` の番兵は `Tab` の構造を変えずに未保存を表す。
- **Alternatives**: 復元のときに Undo 履歴を作る（A-014 で不採用）。

## R-12 失敗の扱い・通知

- **Decision**: `SnapshotBatch` の結果はタブごとの `Ok { rev }`／`Err { kind, code }` と、全体の `DirFailed`。
  - 成功：`rev` が今の版と同じなら「変わったか」を false。W-104・W-101 を自分が出していれば消す。
  - 失敗：W-104（`cause_text(kind, code)`）、そのタブの再試行を 5→10→20→40→60 秒（A-006）、編集があれば通常の 5 秒。ログに `recovery snapshot_failed`（重複抑止で 1 分に 1 回）。
  - `DirFailed`：W-101、同じ間隔で作り直しを試みる（A-008）。ログ `recovery dir_failed`。
  - 件数の上限：目録のエントリが 1,000 件のとき新しいタブは退避しない（`Schedule` はそのタブを「上限」とし、W-102）。
  - W- の表示は状態バーの 1 つの枠を使う（S-02）。他の通知に置き換えられた後は、次の失敗のときにまた出す。
- **Rationale**: FR-008・EX-006・TBL-003 §4。
- **Alternatives**: 5 秒ごとの再試行（M-12）。

## R-13 OS のシャットダウン（S-29、M-014 §4.9、M-021）

- **Decision**: `Handler::session_ending(&mut self, win)` を足し（既定は何もしない）、`Win32Window` が `WM_QUERYENDSESSION` で呼んでから `TRUE` を返す。controller は「変わったか」が true の未保存のタブを、**UI スレッドで同期に** `Store::snapshot_batch` を呼んで書く（`Store` のロックを取る。Io のワーカーが書き込み中ならその終わりを待つ。最大でも 1 タブ分）。`WM_ENDSESSION(TRUE)` では何もしない（ロックはプロセスの終了で外れ、フォルダは残る）。
- **Rationale**: 設計書のとおり（同期の退避はシャットダウンのときだけ許される例外）。
- **Alternatives**: ワーカーへ出して待つ（同じ待ち時間で経路が増える）。

## R-14 エラーログ（M-015、TBL-004、ADR-017）

- **Decision**: `core::errlog`：
  - `ErrLog::new(fs, dir_fn)` は待ち行列を作るだけ（当初はチャネル。実装は `Mutex<VecDeque<Record>>`＋`std::thread::park`／`unpark`、`mpsc` は使わない：deviations.md #27）。最初の `record` でログ専用のスレッド `ulide-errlog`（スタック 64 KiB）を作る。アプリ全体で 1 つ（`app/src/diag.rs` の `OnceLock`）。
  - `record(rec)`：`Detail` は `&'static str` と数値だけ（任意の文字列を入れられない型）。重複抑止（`module`・`event`・`kind`・`path` が 1 分以内に同じなら捨てる。表は 256 件、古い順に忘れる）。待ち行列に足して `unpark` するだけ（ブロックしない。当初の案はチャネルの送信：deviations.md #27）。
  - スレッド：`format_record` で 1 行にする（パスのエスケープと 1,024 バイトの切り詰め、全体 2,048 バイトの切り詰めと ` truncated=1`）→ `FsOps::append_locked(<logs>\error.log, rotate: size + len > 500_000, rotated: error.1.log, line, mutex "Local\UltraLightIDE.ErrorLog", wait 200 ms)`。すべての失敗を捨てる。本体は `catch_unwind`。
  - `write_sync(rec)`：画面の処理のパニックのとき、呼んだスレッドで同じ手順を行う。
  - `flush(200 ms)`：正常終了のとき、待ち行列に残った記録を書き切る。`ErrLog` の `Drop` は `closed` を立ててスレッドを起こし、スレッドは残りを書いてから終わる（deviations.md #27）。
  - `append_locked` の Win32 の実装：M-028 §4.6（`CreateMutexW` → `WaitForSingleObject(200)` → 大きさを見て `MoveFileExW(error.log → error.1.log, REPLACE_EXISTING)` → `CreateFileW(FILE_APPEND_DATA, 共有 R/W/D, OPEN_ALWAYS)` → 1 回の `WriteFile` → 閉じる → `ReleaseMutex`）。`logs\` が無ければ作る。
- **Rationale**: 設計書どおり。エラーが一度も起きなければスレッドもファイルも作らない（SC-014）。合計は 2 × 500,000 ＝ 1,000,000 バイト以下（BRL-008）。
- **Alternatives**: Io のワーカーで書く（大きな保存の後ろで待つ。ワーカーのパニックの記録が同じレーンに入る）、`log` crate（依存の追加、ADR-017 で不採用）。

## R-15 パニックフックとスタックの位置

- **Decision**: `main` の最初（`init_process` の後、ウィンドウの作成の前）に `std::panic::set_hook`。フックは (1) ログのスレッド自身なら何もしない（再帰の防止） (2) `ulide_platform_win32::capture_frames(skip=2, max=64)`（`RtlCaptureStackBackTrace` ＋ 各アドレスの `GetModuleHandleExW(FROM_ADDRESS | UNCHANGED_REFCOUNT)` ＋ `GetModuleFileNameW` のファイル名だけ → `(モジュール名, オフセット)`）(3) スレッド名が UI（メイン）なら `write_sync`、それ以外は `record`（非同期）。記録は `module=panic`、`event=ui_panic|worker_panic`、`kind=Internal`、`detail=Text("thread=ulide-worker-io")` のように **固定の名前だけ**。パニックの文言・場所の文字列は書かない（A-009）。既定のフック（標準エラーへの出力）は呼ばない（`windows_subsystem = "windows"` で出力先が無い）。
  UI のパニックのあとは既存の `catch_unwind` → `abort()` で終了し、退避内容は次の起動で復元される（ADR-015）。ワーカーのパニックは既存どおり `Internal`（E-901）として操作のエラーを出す。
- **Rationale**: `std::backtrace` は記号の解決（dbghelp）のコードを引き込み、strip した exe では名前が出ない。TBL-004 の形（`<モジュール名>+0x<オフセット>`）は OS の 3 つの呼び出しで直接作れる。`windows` の feature は既存（`Win32_System_Diagnostics_Debug`・`Win32_System_LibraryLoader`）。
- **Alternatives**: `std::backtrace::Backtrace`（大きい、名前が出ない）、ミニダンプ（ADR-017 で不採用）。

## R-16 試験の入口と測定の道具の分離（A-011、A-018）

- **Decision**: `ulide-perf` の `proc.rs` の起動の入口で、呼び出し側が指定しなければ毎回 `target\ulide-perf\data\appdata-<乱数 8 桁>\` を作って `LOCALAPPDATA` として渡し、道具の終わりに消す。復元の試験は同じフォルダを続けて渡す。内部エラーは `WM_APP + 0x54`（`ULIDE_PERF_READY` があるときだけ。wParam 1＝UI のハンドラーの中で `panic!`、2＝Io のワーカーで `panic!` するジョブを出す）。
- **Rationale**: 単位 #1〜#10 の E2E が IDE を強制終了しても、残った退避内容が次の起動の確認になって他の試験を壊さない。利用者の本物のデータ領域を読まない・消さない。
- **Alternatives**: M-56 の退避・復元（途中で止まると利用者のデータが残る）、`ULIDE_PERF_DATA_DIR`（A-011 の当初案。R-05 で不要に）。

## R-17 現地時刻の表示（SCR-007 の退避日時）

- **Decision**: `ulide_platform::clock::Clock` トレイト（`now_unix_ms`・`local_parts(unix_ms) -> DateParts`）を足し、既定の `UtcClock`（std のみ）と、`Win32Clock`（`FileTimeToLocalFileTime`（`Win32_Storage_FileSystem`、既存）→ 自前の暦の計算）。`AppHandler::with_clock` で渡す（テストは UTC）。表示は `yyyy/MM/dd HH:mm:ss`。目録の `saved_at` は UTC の ISO 8601（ミリ秒、`Z`）を core が std の `SystemTime` から自前の暦の計算で作る。
- **Rationale**: `Win32_System_Time` の feature を足さない。`FileTimeToLocalFileTime` は現在のバイアスを使うが、退避日時は最近の時刻なので十分（夏時間の境界の 1 時間のずれは表示だけ）。
- **Alternatives**: `SystemTimeToTzSpecificLocalTime`（feature の追加）、`chrono` crate（依存）。

## R-18 性能の測り方

- **Decision**: `ulide-perf recoveryperf`（RP1〜RP9）と `ulide-perf recoverykill --runs 20`（AC-096）を足す（[contracts/perf-cli.md](contracts/perf-cli.md)）。IDE 内の区間は probe の `recovery`（タイマーの発火回数、退避の回数、最後の退避の UI 側の時間・ワーカーの時間、キーの受信から結果の受信まで）と `errlog`（記録の依頼の最大時間、書き込みの最大時間、スレッドの有無）で取り、外側の時間（起動、確認の表示、復元のタブの表示）は既存の `ULIDE_PERF_READY` のイベント・probe・ウィンドウの列挙で取る。入力の遅延は単位 #1 の `ULIDE_PERF_INPUT_LOG`（M-05：受信 → 転送完了）を使う。メモリは 10 ms ごとの `GetProcessMemoryInfo`（PWS）。
- **Rationale**: 既存の測り方（M-05、M-06、`idle`、`startup`）をそのまま使い、NFR の値と比べられる。
- **Alternatives**: ETW（自動判定に向かない）。
