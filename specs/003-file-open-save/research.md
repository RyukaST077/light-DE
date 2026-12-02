# Research: ファイルの新規・開く・保存と文字コードの維持（単位 #3）

Phase 0。spec の未決事項と、設計書（M-009、M-028、M-025、M-003、M-010、IF-007、IF-009）を単位 #1・#2 の合意済みの境界
（`specs/001-app-shell-skeleton/contracts/platform-ui.md`、`specs/002-text-editing-basics/contracts/*.md`）に載せるための決定。
番号は R-01〜。各項目は Decision／Rationale／Alternatives の順。

## R-01 文書の持ち方：単一の `Tab`（M-010 の部分集合）を AppState が持つ

- **Decision**: `crates/core/src/tabs.rs` に M-010 §5 の `Tab` のうちこの単位で使うフィールド（`path`、`final_path`、`untitled_no`、`editor`、`baseline`、`saved_state`、`confirm_on_next_save` は持たない）と、無題の採番 `UntitledCounter` を置く。`Tabs`（一覧・切り替え・閉じる）は作らない。app の `AppState` は単位 #2 の `editor: EditorState` を `doc: Tab`（`Tab.editor` が単位 #2 の `EditorState`）に置き換える。新規作成・開くは `doc` を置き換える（A-001）。
- **Rationale**: 単位 #4 は同じファイル・同じ型に `Tabs` を足し、`doc` を `tabs.active_mut()` に置き換えるだけで済む（M-010 の名前と形をそのまま使う）。タブ一覧を先取りしない（範囲を守る・軽い）。
- **Alternatives**: `Document` という別名の型を作る（単位 #4 で名前の付け替えが要る）／`Tabs` を先に作る（単位 #4 の範囲を侵す、未使用のコードが増える）。

## R-02 core から OS を使う経路：`ulide-platform` のトレイト（`FsOps`）

- **Decision**: `ulide-core` は `ulide-platform`（std のみ、`#![forbid(unsafe_code)]`、OS の機能を持たないトレイトと型だけの crate）に依存し、`FsOps` 越しにファイルを読み書きする（M-009 §3、00_Module_Common §1.2）。`ulide-core` は `windows` crate にも `ulide-platform-win32` にも依存しない。`cargo tree -p ulide-core` で確認する。
- **Rationale**: 原則 IV の「OS 機能は platform の trait 越しに使い、テストではフェイク実装に差し替える」の形そのもの。`platform` は OS に依存しないため、core の「OS・GUI に依存しない」を破らない。開く可否（BRL-001）・改行（BRL-002）の判定を `FakeFs` で表駆動テストできる。
- **Alternatives**: core に `std::fs` を直接使わせる（Win32 固有の判定 I-19 の読み取り専用・ロック・`ReplaceFileW` を表現できず、テストで失敗を注入できない）／判定を app に置く（core の判定ロジックのテストが GUI 層に散る）。

## R-03 FsOps はこの単位で使う 3 メソッドだけを定義する

- **Decision**: `ulide_platform::fs` に M-020 §5 の型（`ErrorKind` は既存、`FileStat`、`Baseline`、`FileRead`、`SaveOutcome`）と、`FsOps` の `read_file`・`stat`・`write_atomic` だけを定義する。`list_dir`・`create_file` などは使う単位（#8、#9、#11）がトレイトに足す（実装は `Win32Fs` と `FakeFs` の 2 つだけなので、足すときの影響は小さい）。`Paths`（`normalize`・`same_path`）も同じ crate に置き、この単位では `normalize`・`same_path` だけを使う。
- **Rationale**: 未使用のメソッドの空実装を書かない（コード量・exe サイズを増やさない）。M-020 のシグネチャはそのまま使うので、後から足しても既存の呼び出しは変わらない。
- **Alternatives**: M-020 の全メソッドを `unimplemented!()` で先に定義する（未使用コード、テストできない空実装が残る）。

## R-04 読み込みと判定（M-009 load、M-028 read_file）：依存を足さない

- **Decision**: Phase 0 の `prototype/phase0/src/open.rs` の手順（サイズ確認 → 1 MiB ずつ読み込み → UTF-8 検証・NUL 検査 → 改行の集計 → rope 構築 → 読み込み領域の解放）を、OS 部分（`Win32Fs::read_file`、IF-009 §3.2）と判定部分（`fileio::load`、M-009 §4.1）に分ける。Phase 0 で使った `memchr` は使わず std だけで書く：NUL は `<[u8]>::contains(&0)`（core の memchr 実装を使う）、UTF-8 は `std::str::from_utf8`、改行は 1 回の走査で `\n` を数え、直前が `\r` なら CRLF とする（`bytes.iter()` の単純なループ。LLVM のベクトル化が効く）。
  - NUL の検査を先に行い、BOM（EF BB BF）があれば `Vec::drain(..3)` してから `String::from_utf8(vec)`（UTF-8 の検証はこの 1 回だけ。コピーしない）で単位 #2 の `Buffer::from_loaded(text: String, …)` へ渡す。rope 構築の後に `String` を解放する（契約を変えない）。
  - 50 MB を超える場合の E-102 の「このファイル：{size} バイト」は、`read_file` が `TooLarge` を返したときだけ `fs.stat(path)` でサイズを取る（BRL-001 の判定順：読めないファイルは先に C1 で E-103）。
  - 取り消し（`cancel`）は `read_file` の後・検証の後・rope 構築の前に確かめる（M-020 の `read_file` は取り消しを受け取らない。50 MB の読み込みは Phase 0 で約 40 ms なので、読み込みの途中で止めなくても応答に影響しない）。controller は依頼の番号で古い結果を捨てる（M-003 §4.2、00_Module_Common §1.4）。
- **Rationale**: Phase 0 第 5 回で 10 MB は 22.2 ms（予算 500 ms の 4%）。memchr を足すと 00_Module_Common §1.1 の「配布物に入る外部依存」に無い crate が増え、BP-102 の判定記録が要る（vte の推移的依存として単位 #12 で入るが、この単位で先取りしない）。std の `contains`・`from_utf8` は SIMD 化済みで、改行の集計の差は 10 MB で数 ms 以内の見込み（基準機の計測で確認する：quickstart §4）（ASSUMPTION A-013）。
- **Alternatives**: `memchr` 2.x を使う（Phase 0 と同じ。依存追加の判定記録が要る）／`ropey` の行数から LF・CRLF を数える（`default-features = false` の rope は CRLF を区別しないため、CR の確認に別の走査が要る）。

## R-05 保存（M-009 save、M-028 write_atomic）：手順の論理を OS 呼び出しから分けてテストする

- **Decision**: `Win32Fs::write_atomic` の手順（IF-009 §3.3 の 1〜6 と §5 の後始末：一時ファイルの作成・書き込み・`FlushFileBuffers`・`ReplaceFileW`／`MoveFileExW`・1175／1176／1177 の扱い・バックアップの削除）を、`platform-win32/src/fs/atomic.rs` の **OS 非依存の手順関数** `atomic_save(ops: &mut impl AtomicSteps, …)` として書き、実際の Win32 呼び出しは `AtomicSteps` の実装（`fs/win32_steps.rs`、`unsafe` はここだけ）に置く。`#[cfg(test)]` の `ScriptedSteps` で各段階の失敗を注入し、「元のファイルは保存前か保存後の完全な内容」「一時ファイルは消す」「1177 ならバックアップを戻す」を BRL-003 の表（contracts/core-fileio.md §4）として網羅する。
  - 書き込む内容は M-020 どおり `&[u8]`（`BufferSnapshot::to_bytes()` をワーカー上で作る）。50 MB の文書の保存中は rope ＋ 同じ大きさの `Vec` が一時的に並ぶが、保存が終われば解放される。
  - 一時ファイル・バックアップ名の乱数は `BCryptGenRandom`（00_Data_Common §3.4、M-028 §5）。`bcrypt.dll` は遅延ロード（R-09）。
  - 外部変更の確認（手順 2）：`expected` があり、かつ保存先が **存在する** ときだけ比べる。存在しなければ新規として `MoveFileExW` で作る（開いた後に削除されたファイルは元のパスに作る：spec FR-022、FR-051 と同じ扱い）。
- **Rationale**: BRL-003 は例外承認の対象外（ASM-055）で NFR-019 の自動テスト対象。Win32 の失敗（1175〜1177、ディスク不足）は実機で起こしにくいので、手順の論理をフェイクで網羅し、実機では権限なし・強制終了（AC-043、AC-044）を確かめる。
- **Alternatives**: `write_atomic` を Win32 呼び出しと一体で書き、実機テストだけで確かめる（1177 などの経路が試験されない）／チャンクの反復子で書いて `Vec` のコピーをなくす（M-020 のシグネチャを変えることになり、設計書の改訂（PO の承認）が要る。節約は保存中だけの一時的なメモリ）。
  - **改訂（PO 判断 2026-11-29）**：上の Decision のうち「`ReplaceFileW`・1175／1176／1177 の扱い・バックアップの削除・1177 ならバックアップを戻す」は廃止した。`ulide-perf savekill`（Ctrl+S の 0〜20 ms 後に強制終了、開発 PC Windows 11 26200・NTFS）の実測で、`ReplaceFileW` は内部の 2 回の名前変更の間に強制終了されると保存先の名前が無くなり（バックアップ名ありで 5/120 回、なしで 2/120 回かつ元の内容も失う：AC-044 違反）、単一の名前変更 `MoveFileExW(MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH)` は 0/120 回だったため。バックアップ（`<名前>.bak-*`）は作らない。作成日時・属性（HIDDEN・SYSTEM・ARCHIVE・NOT_CONTENT_INDEXED・OFFLINE）・DACL（保護された DACL または明示的な ACE を持つときだけ）は IDE が名前変更の直前に最善努力で写す（失敗しても保存は成功）。所有者・SACL・代替データストリーム・圧縮／暗号化／スパース属性は引き継がない。置換の失敗は共有違反 → Locked、アクセス拒否 → PermissionDenied、その他 → Io（一時ファイル削除、内容は保存前）。以上の経緯は IF-009 §3.3・§5、ADR-009（改訂 2026-11-29）、M-028 §4.3（1.2）に反映済み。

## R-06 ワーカー（M-003）：Io レーンだけを最初の依頼で作る

- **Decision**: `crates/app/src/workers.rs` に M-003 の `Workers` を置く。レーンは `Io`・`Scan` の 2 種類を定義するが、スレッドは **レーンごとに最初の依頼で** 作る（この単位で依頼するのは `Io` だけなので、`Scan` のスレッドは単位 #8 まで作られない）。スタック 256 KiB、名前 `ulide-worker-io`。ジョブは `catch_unwind` で囲み、パニックは `CoreError::Internal`（E-901）。結果は `mpsc::Sender<Notify>` に送り `UiWaker::wake()`（`PostMessageW(WM_APP_NOTIFY)`）。UI 側は `WindowHandler::notified` でチャネルが空になるまで処理する（1 回 8 ms まで：M-16）。
  - ジョブ：`Load { req, path, new_file_eol }`、`Save { req, job: SaveJob }`。`req` は controller が振る通し番号で、取り消し・古い結果の破棄に使う。
  - 進み具合（I-002）：1 MB を超えるファイルは `read_file` の `progress` から 1 MiB ごとに `Notify::Progress { req, done, total }` を送る。UI は割合（%）が変わったときだけステータスバーの通知部分を無効化する。
- **Rationale**: M-03（最初の依頼時に起動、起動予算を使わない）をレーン単位に細かくしただけで、設計の意図（Io と Scan が互いを待たない）は変わらない。アイドル時のスレッドはチャネルの受信で止まっているだけ（CPU 0）。
- **Alternatives**: 2 本を同時に作る（M-003 の文面どおり。使わないスレッドとスタック 256 KiB を持つ）／依頼ごとにスレッドを作る（作成コストが毎回かかり、保存の直列化を別に作る必要がある）。

## R-07 モーダルなダイアログ（TaskDialog・ファイル選択）の呼び出し方：後回しの処理

- **Decision**: 単位 #1 の `Window::popup_menu`（ハンドラーから戻った後に `TrackPopupMenuEx` を実行し、結果を `WindowHandler::menu_result` で返す：単位 #1 research R-07）と同じ形で、`Window::request_dialog(req: DialogRequest)` を足す。ハンドラーから戻った後に platform-win32 が `Dialogs::task`／`Dialogs::pick`（M-025）を実行し、結果を `WindowHandler::dialog_done(win, tag, DialogResult)` で返す。待ち行列は 1 件ずつ実行する（SCR-018 の S-49 の順番待ちもこの待ち行列で実現する）。
  - モーダルの間も、ダイアログのメッセージループが `WM_PAINT`・`WM_APP_NOTIFY`・測定用の `WM_APP + 0x50` を配送する。ハンドラーは借用されていないので、描画・ワーカーの結果の受け取り・probe に応答できる（オーナーのメインウィンドウは無効化され、キー・マウスは届かない）。
  - COM は最初のダイアログ表示の直前に UI スレッドで `CoInitializeEx(COINIT_APARTMENTTHREADED)`（I-04）。起動時には初期化しない。
  - `TaskDialogIndirect` が使えない場合は M-025 §6 の `MessageBoxW` への縮退。
- **Rationale**: ハンドラーの中でモーダルループを回すと、ループ中の `WM_PAINT` 等でハンドラー（`&mut self`）に再入して Rust の借用規則に反する（単位 #1 のメニューと同じ問題）。結果をイベントとして返す形なら、controller のファイル操作の流れ（R-08）を状態機械として書け、`FakeWindow` で台本どおりに結果を返してテストできる。
- **Alternatives**: ハンドラー内で同期に呼ぶ（再入の問題）／ダイアログを別スレッドで出す（オーナーの無効化・フォーカスの扱いが崩れ、COM のアパートメントも別になる）。

## R-08 ファイル操作の流れ：app の `FileFlow` 状態機械

- **Decision**: `crates/app/src/file_flow.rs` に、開く・新規作成・保存・別名保存の流れを **入力（コマンド・ダイアログの結果・ワーカーの結果）→ 出力（`Effect` の列）** の純粋な状態機械として書く。`Effect` は「ダイアログを要求する」「ワーカーへ依頼する」「文書を置き換える」「保存結果を反映する」「エラーを表示する」「通知を出す・消す」など。controller は `Effect` を実行するだけにし、状態機械は OS なしで表駆動テストする（contracts/core-fileio.md §5）。
  - 規則（spec と clarify の決定）：置き換えの確認（C-004）は読み込み成功の後（A-008）。保存は同時に 1 つ、実行中の保存の指示は完了後に 1 回にまとめる（A-011）。保存中の置き換えは保存結果の確定まで待たせる（A-012）。読み込み中の新しい開く・新規作成は前の読み込みを取り消す（FR-014）。「保存して閉じる」で保存が失敗・キャンセルされたら、置き換え操作全体を中止する（S-21）。
  - 単位 #4 では、置き換えが「タブを開く」に、置き換えの確認が「タブを閉じる確認」（M-016 `TabCloseFlow`）に分かれる。`FileFlow` の保存の部分（`SaveFlow`）はそのまま `TabCloseFlow`・`ExitFlow` から呼べる形にしておく（タブを `TabId` でなく「今の文書」として扱う部分だけが差し替わる）。
- **Rationale**: 確認・ダイアログ・ワーカーが入り組む流れは、実機の E2E だけでは組み合わせを網羅できない。M-016 の close_flow（`Step` を返して応答を `on_answer` で受ける）と同じ設計の型にそろえる。
- **Alternatives**: controller の中にコールバックで直接書く（テストに Win32 が要る）／core に置く（ダイアログ・ワーカーの概念は app の関心で、core の判定（M-009）と混ざる）。

## R-09 DLL の遅延ロード（03 §6.2、ADR-015、M-001）

- **Decision**: この単位で初めて使う DLL（`ole32.dll`：`CoInitializeEx`・`CoCreateInstance`・`CoTaskMemFree`、`shell32.dll`：`SHCreateItemFromParsingName`、`comctl32.dll`：`TaskDialogIndirect`、`bcrypt.dll`：`BCryptGenRandom`）を `crates/app/build.rs` で `/DELAYLOAD:` 指定し、`delayimp.lib` をリンクする。`ReplaceFileW` などのファイル API は既に読み込まれている `kernel32.dll`（`kernelbase.dll`）なので対象外。実装後に `dumpbin /imports`（または `ulide-perf` の PE 検査）で、起動時の静的インポートに 4 つの DLL が無いことを確かめ、コールド起動（NFR-001）が後退しないことを `ulide-perf startup` で確認する。
  - `windows` 0.61 は `raw-dylib` でインポートを生成する。`raw-dylib` のインポートにも `/DELAYLOAD` が効くことを実装の最初のタスクで確認し、効かない場合は該当の 4 関数だけを `LoadLibraryExW(LOAD_LIBRARY_SEARCH_SYSTEM32)`＋`GetProcAddress` で初回に解決する（I-01 の安全な検索）（ASSUMPTION A-014）。
- **Rationale**: 起動予算の「プロセス生成〜main（DLL ロードを含む）25 ms」を使わない。ダイアログを使うまで COM もシェルも読み込まない（原則 III）。
- **Alternatives**: 静的リンクのまま（shell32 の読み込みは数 ms〜十数 ms：Phase 0 のコールド起動で予算を圧迫する）／`GetOpenFileNameW`（comdlg32 の旧式ダイアログ。IF-007 の指定と違い、`FOS_DONTADDTORECENT` 相当がない）。

## R-10 「未保存」の判定：Undo 履歴の状態番号（A-010）

- **Decision**: `UndoHistory`（単位 #2、M-005）に `state_id() -> u64` を足す。各 `Op` に作成時の通し番号（単調増加）を付け、`state_id` は「undo の最上段の Op の番号（空なら `base_id`）」とする。上限超過で先頭の Op を捨てたら `base_id` をその Op の番号にする。`Tab.saved_state` に保存時の `state_id` を記録し、`is_dirty = editor.undo.state_id() != saved_state`。保存の依頼の直前に `undo.seal()` を呼ぶ（保存後の入力が保存時の Op にまとめられないように）。
  - M-010 §5 の `saved_rev`（`revision` との一致）を置き換える。`Buffer::revision` は Undo・Redo でも増えるため、Undo で保存時の内容に戻ったことを判定できない。
  - 保存結果の反映（M-002 §4.3 の 1）は「保存したスナップショットの `state_id` を `saved_state` にする」で同じ意味になる（保存中に入力しても、今の `state_id` は違うので未保存のまま：FR-023）。
- **Rationale**: 内容の比較・ハッシュを使わず、整数の比較だけで判定できる（入力経路に負担がない）。
- **Alternatives**: `revision` の一致（M-010 の文面。Undo で戻っても未保存のまま：A-010 と異なる）／内容のハッシュの比較（入力ごとに全体の走査が要る）。

## R-11 エラーとメッセージ（M-036、00_Screen_Common §3.2）

- **Decision**: `ulide-core` に `CoreError { Platform(PlatformError), TooLarge { size: u64 }, InvalidEncoding, Conflict, Cancelled, Internal }`（00_Module_Common §1.3 のうちこの単位で使うもの。手書き：M-02）。`ulide-ui::messages` に E-101〜E-104・E-901・C-004〜C-006・I-002・I-006・I-009 の文言と、`ErrorKind` → 原因文（§3.2.3）を足し、`TaskSpec`（主文・補足・詳細「コード: E-xxx ／ 種別: {kind} ／ OS エラー: 0x{code}」）を作る。ファイルの内容はどこにも入れない（原則 V）。
  - Win32 のエラー → `ErrorKind` は `platform-win32/src/error.rs` の `map_error` 1 か所（M-028 §4.10、08 共通 §2.3）。`ERROR_SHARING_VIOLATION`・`ERROR_LOCK_VIOLATION` → `Locked`、`ERROR_ACCESS_DENIED` → `PermissionDenied`、`ERROR_FILE_NOT_FOUND`・`ERROR_PATH_NOT_FOUND` → `NotFound`、`ERROR_DISK_FULL`・`ERROR_HANDLE_DISK_FULL` → `DiskFull`、`ERROR_INVALID_NAME`・フォルダ → `InvalidName`、`ERROR_FILE_EXISTS`・`ERROR_ALREADY_EXISTS` → `AlreadyExists`、その他 → `Io`。
- **Rationale**: 設計書の対応表をそのまま実装し、文言を 1 か所に集める（M-036）。
- **Alternatives**: `thiserror`（M-02 で不採用）。

## R-12 ステータスバー・タイトルバー・通知

- **Decision**: 単位 #2 のステータスバー（カーソル位置）に、右から「カーソル位置 → 文字コード → 改行コード → 未保存 → 読み取り専用」（00_Screen_Common §3.3 の右寄せ項目の順）と、左端の通知（I-002・I-006・I-009）を足す。文字列が変わったときだけ、その項目の矩形を無効化する。I-006 はワンショットのタイマー（5 秒、`TimerId` 2）で消し、表示中だけタイマーが動く（S-03）。I-002・I-009 は完了まで表示（タイマーなし）。タイトルバーは「{表示名}{●} — Ultra Lightweight IDE」を、文字列が変わったときだけ `set_title`。タブバーの「無題-1」の位置に表示名を描く（状態の記号は単位 #4）。
  - 改行コードの表示は `Buffer::eol_summary()`（単位 #2 で定義済み、M-004 §4.6）：`Lf` → `LF`、`CrLf` → `CRLF`、`Mixed(e)` → `混在 (LF)`／`混在 (CRLF)`、`None`（改行なし）→ 新しい改行のコード（`LF`／`CRLF`）。
- **Rationale**: 00_Screen_Common §3.3 どおり。部分の無効化で入力経路の描画量を増やさない（入力のたびに未保存の表示が変わるのは最初の 1 回だけ）。
- **Alternatives**: ステータスバー全体を毎回描き直す（入力ごとの描画量が増える）。

## R-13 測定と E2E（M-037、M-54、A-007）

- **Decision**:
  - **NFR-007**：`ulide-perf open --runs 20`。S3 のファイル（10,000,000 バイト、LF、1 行約 50 バイト、1 行おきに日本語：M-037 §4.5、Phase 0 `measure5.ps1` と同じ生成規則）を `target/ulide-perf/data/` に作り、`ULIDE_PERF_READY`・`ULIDE_PERF_OPEN` を付けて IDE を 20 回起動し、READY のイベントから `<READY>.opened` のイベントまでの時間（perf 側の QPC）の中央値を判定する（M-037 S3）。IDE は `ULIDE_PERF_READY` が無ければ `ULIDE_PERF_OPEN` を読まない（M-54）。
  - **NFR-009（AC-094 のファイル部分）**：`ulide-perf latency --during-open <50 MB のファイル>`。IDE を `ULIDE_PERF_OPEN`＋`ULIDE_PERF_INPUT_LOG` 付きで起動し、READY の直後から 10 ms 間隔で文字を送り、`.opened` までの間に受信した入力の記録だけを標本とする。置き換えの確認（C-004：入力で「無題-1」が未保存になるため）には「保存せずに閉じる」（Alt+N）で答える。標本が 100 個たまるまで起動を繰り返す。`IsHungAppWindow` を 50 ms ごとに調べ、一度でも真なら不合格。
  - **AC-044**：`ulide-perf savekill --runs 20`。1 MB のファイルを `ULIDE_PERF_OPEN` で開き、1 文字入力して Ctrl+S を送り、0〜20 ms の乱数の後に `TerminateProcess`。ファイルのハッシュが保存前か保存後のどちらかであることを毎回確かめ、どちらだったかの内訳も出す。
  - **E2E**：`ulide-perf e2e --only file`（E40〜E59：contracts/perf-cli.md）。ファイル選択・保存のダイアログは、IDE のプロセスが持つ `#32770` クラスの最前面のウィンドウを待ち、ファイル名欄（初期フォーカス）へ `KEYEVENTF_UNICODE` でフルパスを入力して Enter を送る（A-007）。確認・エラーの TaskDialog は、probe の `dialog`（表示中のメッセージ ID）で判定し、アクセスキー（Alt+O／Alt+N）・Enter・Esc で答える。
  - **EditorProbe の拡張**：単位 #2 の probe の JSON に `doc`（表示名・読み取り専用・未保存・BOM・改行の表示・読み込み中・保存中）と `dialog`（表示中の C-／E- の ID、無ければ null）と `notice`（ステータスバーの I- の ID）を足す。パスやファイルの内容は入れない（原則 V）。
  - **権限・ロックの準備**：読み取り不可は `icacls <file> /deny <user>:(R)`、作成不可のフォルダは `icacls <dir> /deny <user>:(WD,AD)`（継承なし）、排他ロックは perf 自身が `CreateFileW(GENERIC_READ, 共有 0)` で保持、読み取り専用は `FILE_ATTRIBUTE_READONLY`。終了時に必ず元に戻す。管理者権限は使わない（NFR-015）。
- **Rationale**: 設計書にあるダイアログの迂回路は M-54 の測定用だけで、E2E は本番と同じダイアログを通す（A-007）。TaskDialog の中身は DirectUI で `GetWindowText` できないため、表示中の ID を probe で返す。
- **Alternatives**: UI Automation でダイアログを操作（依存・複雑さが増える）／ダイアログを迂回する環境変数（設計書に無い経路を足す）。

## R-14 パスの扱い（00_Interface_Common §2.4、M-028 §4.1）

- **Decision**: `Win32Paths::normalize`（`GetFullPathNameW` → デバイスパス・予約名なら `InvalidName` → 260 文字以上なら `\\?\` を付けた API 用のパス）を、ダイアログから受け取ったパスと `ULIDE_PERF_OPEN` に適用する。表示用（表示名・E- の {name}）はプレフィックスなしのファイル名。同じファイルの判定（FR-012）は `Paths::same_path`（`CompareStringOrdinal(…, TRUE)`）で、文書の `path` と `final_path` の両方と比べる。初期フォルダは文書のファイルのフォルダ、無ければ指定しない（OS の既定：ワークスペースは単位 #8）。
- **Rationale**: 設計書どおり。長いパス・大文字小文字の違いで別の文書として開かない。
- **Alternatives**: `std::fs::canonicalize`（`\\?\` 付きを常に返し、ファイルが存在しないと失敗する。保存先には使えない）。
