# Research: ツリーからのファイル操作（作成・名前変更・削除）

判断の基準は憲章 原則 I（軽いほう）。各項目は Decision／Rationale／Alternatives considered。
調査は設計書（IF-004、IF-009 §3.5、M-011 §4.4〜§4.6、M-028 §4.5・§4.8、I-12、I-13）と既存のコード（`crates/`）で
決められる範囲で行った。実機での振る舞いに依存する 2 点（R-12 のごみ箱を使えないドライブの作り方、R-02 の
STA スレッドのスタック）は、製品コードの前に試作で確かめる（憲章 CON-013：tasks の Phase 1）。

## R-01 削除の方式（ごみ箱）

- **Decision**: 設計書（IF-004、M-028 §4.8、I-12）どおり、シェルのファイル操作（`IFileOperation`）でごみ箱へ移動する。
  フラグは `FOFX_RECYCLEONDELETE | FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_SILENT | FOFX_EARLYFAILURE`。
  移動できないことは 2 段で検出する：(1) `SHQueryRecycleBinW(<ドライブのルート>)` の失敗 → 試さずに `CannotRecycle`
  (2) `IFileOperationProgressSink::PreDeleteItem` で `TSF_DELETE_RECYCLE_IF_POSSIBLE` が無ければ `ERROR_CANCELLED` を返して中止 → `CannotRecycle`。
  どちらも何も削除していない時点で止まる。完全削除はシェルを使わず `FsOps::delete_permanent`（I-13）。
- **Rationale**: ASM-017（PO 承認）がごみ箱を要求し、ASM-022・BRL-010 C3 が「確認なしの完全削除を起こさない」を要求する。
  2 段目の検出ができるのは進捗の通知を受けられる `IFileOperation` だけ。シェルの部品は単位 #3 のファイル選択で既に
  使っており（`Win32_UI_Shell`・`Win32_System_Com` は有効）、`#[implement]` も `crates/platform-win32/src/text.rs` で使用済み
  のため、新しい crate・feature は不要の見込み（ビルドで不足が分かったら feature の追加を BP-102 の判定記録に残す：T003）。
  COM の初期化とシェルの DLL の読み込みは最初の削除のときだけ起きる（起動・アイドルに影響しない）。
- **Alternatives considered**:
  - `SHFileOperationW`（`FOF_ALLOWUNDO`）：呼び出しは短いが、ごみ箱に入らない項目を黙って完全削除するか、
    `FOF_WANTNUKEWARNING` でシェル自身の確認を出すしかなく、SCR-013（IDE の再確認・文言 C-008）と FR-015 を満たせない。
    内部は同じコピーエンジンで、軽さの差も無い。
  - `$Recycle.Bin` へ自前で移動：形式が非公開で、OS のごみ箱から正しく戻せる保証が無い。
  - IDE 独自のごみ箱フォルダ：ASM-017（OS のごみ箱）に反し、書き込み先が増える（原則 V）。
  - RSK-101（シェルの機能のレジストリ書き込み）は PO 判定待ちの既存リスク。呼び出しを `Win32Recycle` の 1 か所に集め、
    差し替えられる形にする（A-014）。

## R-02 ごみ箱への移動を実行するスレッド

- **Decision**: M-028 §4.8 どおり、`Win32Recycle::move_to_recycle` が呼ばれるたびに STA のスレッドを 1 本作って
  `CoInitializeEx(COINIT_APARTMENTTHREADED)` → 操作 → `CoUninitialize` し、`join` して結果を返す（スレッドは終了する）。
  呼び出し元は Io レーンのワーカー（R-03）。スタックは既定より小さい 256 KiB を試し、試作（T002）で 10,000 ファイルの
  フォルダの移動が成功しなければ 1 MiB にする（予約だけで、使ったページしか確保されない）。
  - **T002 結果**：256 KiB で 10,000 ファイルのフォルダの移動が成功（1.3 秒、スタックの使用は最大 64 KiB）→ **256 KiB に決定**。
    初回の移動で PWS ＋約 1.6 MB（以後 20 回で＋0.3 MB）。自前のスレッドは join で消えるが、シェルのコピーエンジンが
    スレッドプールのワーカーを作り数十秒残る（初回後 ＋6、10,000 ファイル後 ＋15、65 秒で開始時＋2）。2 回目以降の呼び出しの
    前後では数は同じだった（`prototype/tree-ops/RESULTS.md`）。その後の実アプリでは慣らし後にもプロセス総数の揺れが出た。RB08 は STA 自体の終了、TO9 は IDE ワーカー数とシェルを含むプロセス全体の CPU 時間で判定する（A-036）。
    `GetAnyOperationsAborted` は sink が `ERROR_CANCELLED` を返しても false のため、`CannotRecycle` の判定は sink の `cannot` で行う。
- **Rationale**: 削除の間だけ存在し、終わればスレッドも COM の apartment も残らない（SC-013、原則 III）。
  Io レーンの上で待つので、UI スレッドは止まらない（NFR-009）。
- **Alternatives considered**:
  - Io レーンのスレッドで COM を初期化したままにする：スレッドを作る分（数十 µs）は省けるが、メッセージを回さない
    STA が常駐し、以後の読み込み・保存と同じスレッドに COM の状態が残る。削除は 1 日数回（BP-004）で、作る費用は無視できる。
  - UI スレッドで実行：大きなフォルダで「応答なし」になる（NFR-009 違反）。

## R-03 ディスクの操作の順序とレーン

- **Decision**: 作成・名前変更・ごみ箱への移動・完全削除は `Lane::Io`（読み込み・保存と同じ 1 本の FIFO）で実行する。
  結果の後の親フォルダの読み込み直しは単位 #8 の `Job::ListDir`（`Lane::Scan`）。名前変更・削除の実行中に対象（配下）の
  タブの保存が指示されたら、controller が `TreeOpState.deferred_saves` に積み、結果の反映の後に保存の計画からやり直す（A-006）。
- **Rationale**: 読み込み・保存と同じ順序で処理されるので、「指示の前に始まった読み込みは先に完了し、その後に名前変更の
  結果が反映される」（A-020）が特別な待ち合わせ無しで成り立つ（通知のチャネルも FIFO）。保存だけは指示の後に
  キューに入ると古いパスに書かれるので待たせる。スレッドを増やさない。
- **Alternatives considered**: `Lane::Scan` で実行（読み込み・保存との順序が保証されない）、専用のレーン（スレッドが増える）。

## R-04 操作の後のツリーの更新

- **Decision**: 成功・失敗のどちらでも、対象の親（作成なら作成先）を単位 #8 の `Tree::reload_begin` ＋ `Job::ListDir` で
  読み込み直し、ディスクの実際の状態を表示する（FR-047 の正しさを 1 つの経路で保つ）。名前変更の成功時だけ、読み込み直しの
  前に `Tree::rename_node(id, new_name)`（新規：項目の名前だけを付け替え、子・展開状態はそのまま）を呼ぶ。読み込み直しは
  名前（大文字小文字を区別しない）で項目を引き継ぐので、改名したフォルダの展開状態と読み込み済みの子が保たれる。
  作成・名前変更の後の選択は、読み込み直しの完了時に `node_by_path(新しいパス)` で引いて `TreeView::select`・`reveal`。
  削除の後は、削除の前に決めた「次の兄弟 → 前の兄弟 → 親」の名前を完了時に引く。
- **Rationale**: 1 フォルダの読み込み直しは小さなフォルダで 1 ms 未満、20,000 項目でも単位 #8 の測定で ≤ 500 ms
  （ワーカー、UI は止まらない）。成功時だけの局所的な書き換え（挿入・削除）の経路を別に持つとコードが倍になり、
  失敗時の経路と食い違う危険がある。
- **前提**：単位 #8 の `reload_begin` が「同じ名前の子は項目（と読み込み済みの子・展開状態）ごと引き継ぐ」こと（W12 の
  「展開状態を保つ」）。実装がそうでなければ T010 で引き継ぎを足す（W17）。
- **Alternatives considered**: 成功時は読み込み直さずに項目を挿入・削除・改名する（ディスクの列挙 1 回を省けるが、
  コードが増え、外部変更の反映（単位 #10）とも二重になる）。

## R-05 名前の検証（BRL-009）

- **Decision**: `ulide_core::workspace::name::validate(siblings, name, renaming_from, parent_path_len) -> Result<(), NameReason>`
  を M-011 §4.4 の順（空 → 使えない文字 → 予約名 → 末尾 → 重複 → 長さ）で実装する。重複は親の読み込み済みの子の名前と
  `search::fold`（単位 #7、無ければ単位 #8 R-06 の置き場所）で比べ、`renaming_from` と fold が同じなら許す。長さは
  `name.encode_utf16().count() > 255`、フルパスは `parent_path_len + 1 + 名前の UTF-16 の長さ > 32_767`
  （`parent_path_len` は表示用のパスの UTF-16 の長さ。呼び出し側が渡す）。前後の空白は取り除かない（A-016）。
  `\\?\` 付きの API 用のパスは `Paths::normalize` が作る（単位 #3）。
- **Rationale**: BRL-009 は NFR-019 の対象（憲章 原則 IV）で、OS なしの表駆動テスト（NV01〜NV26）で全条件を網羅できる。
  検証を OS に任せると「重複」「末尾のピリオド」が OS では成功・別の意味になる（`abc.` は `abc` として作られる）。
- **Alternatives considered**: OS の結果だけで判定（AC-055 を満たせない）、`Paths::normalize` での予約名の判定に任せる
  （理由の区別ができない）。

## R-06 削除の計画と確認の文言（BRL-010）

- **Decision**: `ulide_core::workspace::delete::plan(target_display_path, is_dir, tabs) -> DeletePlan`（未保存のタブの数を
  区切り文字までのパスの前方一致で数える）と、`decide(confirmed, recyclable) -> DeleteStep`（C1〜C3）を core の純関数にし、
  確認・再確認の文言（C-007・C-008）は `ulide_ui::messages` の関数で `DeletePlan` から組み立てる。
- **Rationale**: BRL-010 の決定表と文言の組み合わせ（フォルダ／未保存あり）を表駆動テスト（DL01〜DL12）で網羅できる。
- **Alternatives considered**: controller の中で直接判定する（OS なしのテストが書きにくい）。

## R-07 ファイル名の一覧への反映

- **Decision**: 作成済み（`Complete`／`Truncated`）の一覧には差分を反映：ファイルの作成 `insert`、ファイルの名前変更
  `remove`＋`insert`、ファイルの削除 `remove`（単位 #8 の API）、フォルダの名前変更 `rename_dir(old_rel, new_rel)`
  （新規：各塊の相対フォルダ表のうち `old_rel` と一致・`old_rel/` で始まるものを書き換える。項目は触らない）、フォルダの
  削除 `remove_dir(rel)`（新規：相対フォルダが一致・配下の項目を墓標にする）。作成中（`Building`）の一覧は、フォルダの
  名前変更・削除で捨てる（`index = None`、次の Ctrl+P で作り直す：A-010）。ファイル単位の操作は作成中でも `insert`・`remove`。
- **Rationale**: フォルダの名前変更は相対フォルダの表（塊ごと、フォルダ数ぶん）の書き換えだけで済み、10 万件でも
  項目を走査しない。削除は O(件数) の走査（10 万件で約 1 ms）。作成中の一覧は列挙の待ち行列に古いパスを持つため、
  差分を当てるより捨てるほうが単純。
- **Alternatives considered**: 毎回一覧を捨てる（次の Ctrl+P で 10 万件なら約 2 秒待たされる）、作成中の待ち行列も
  書き換える（コードが増える）。

## R-08 タブの追従と「ディスク上に無し」

- **Decision**: `ulide_core::tabs` に次を足す。
  - `Tabs::on_path_renamed(old, new, paths: &dyn Paths) -> Vec<TabId>`：`path`（と `final_path`）が `old` と同じ、または
    `old` の配下（区切り文字までの前方一致、`same_path` の規則）のタブを、`new` ＋ 残りの部分に置き換える（M-010 §4.9）。
    内容・`saved_state`・`baseline`・Undo は変えない（名前変更は更新日時を変えない）。
  - `Tab.missing: bool`（data-model §2.3）。`Tabs::tabs_under(path)`、`mark_missing(ids)`、`clear_missing(id)`。
    `on_saved` で `false`。`needs_close_confirm` は `is_dirty() || missing`（M-22）。`TabDisplay.missing` を足し、
    タブバーは表示名の前に `[ディスク上に無し]`、表示名に 1 DIP の取り消し線（`draw_line`）を描く。
  - 保存で元のパスに作り直す動きは単位 #3 の `write_atomic`（保存先が無ければ作る：`atomic.rs` の s04）のまま。
- **Rationale**: 状態は 1 ビット。単位 #10 は同じ `missing` を外部要因で立てるだけで済む（A-005）。
- **Alternatives considered**: 単位 #10 の `DiskState` 列挙を先取りして作る（使わない状態が増える）。

## R-09 名前入力（ツリーの行に重ねる 1 行入力）

- **Decision**: `TreeView` に `editing: Option<NameEdit { target: EditTarget, input: TextInput }>` を持たせる。
  `TextInput` は単位 #7 の部品（`owner = layout_owner::TREE_NAME_INPUT = 0xFFFF_FF04`、単位 #8 で予約済み、`max_chars = 255`）。
  新規の名前入力は、対象フォルダの表示行の直後に「仮の行」（`RowRef` の `flags` に `EDIT_ROW`）を 1 行差し込む。
  名前変更は対象の行の名前の位置（字下げ・▸ の右）に重ねる。名前入力の間のキー・文字・IME・マウスは `TreeView` が
  最初に `TextInput` へ渡す（Enter／Esc はツリーが受ける）。フォーカスは `Area::Tree` のまま（副フォーカス：単位 #7 の
  検索バー・単位 #8 の R-09 と同じ）。`Shell` のフォーカスが `Tree` 以外へ移ったら controller が確定を呼ぶ（A-002）。
  `focus_changed(false)`（ウィンドウの非アクティブ化）では何もしない。
- **Rationale**: 部品を増やさず、描画は行 1 本分。仮の行は表示行の配列に 1 要素足すだけ。
- **Alternatives considered**: Win32 の EDIT コントロールを子ウィンドウで重ねる（IME・テーマ・DPI の扱いが別系統になり、
  `ulide-ui` に OS 依存が入る）。

## R-10 コンテキストメニュー・パスのコピー

- **Decision**: 単位 #4・#5 のポップアップ（`PopupOwner`）に `PopupOwner::Tree` を足し、項目 ID 1〜6
  （開く／新しいファイル／新しいフォルダ／名前の変更／削除／パスのコピー、2 と 4 の前に区切り）を返す。
  `Command` に `TreeOpen`・`TreeCopyPath` を足す（`ALL` は 39 個）。右クリックは行を選択してから（行が無ければルート）、
  Shift+F10・アプリケーションキーは `TreeView::row_rect(selected)` の左下を位置にする。パスのコピーは
  `Window::clipboard().set_text(表示用のフルパス)`（単位 #5）。
- **Rationale**: 既存のポップアップの仕組みをそのまま使う（単位 #5 のエディタのメニューと同じ形）。
- **Alternatives considered**: `TrackPopupMenu` の OS 標準メニュー（自前描画のメニューと見た目・テーマが揃わない）。

## R-11 同時に 1 つの操作と有効・無効

- **Decision**: `AppState.tree_op: Option<TreeOpState>`（data-model §4.2）。`Some` の間（名前入力・確認の表示・実行中）は
  `CommandContext.tree_busy = true` とし、`Command::is_enabled` で `TreeNewFile`・`TreeNewFolder`・`TreeRename`・`TreeDelete`
  を無効にする。展開・選択・開くは `TreeAction` の経路なので影響しない。名前入力の間の折りたたみ（←・クリック・Enter）は
  `TreeView` が受け付けない（A-001）。
- **Rationale**: 状態 1 つで A-001・A-018 を満たす。
- **Alternatives considered**: 操作の待ち行列（状態が増える）。

## R-12 E2E の環境：ごみ箱の確認・復元、ごみ箱を使えないドライブ、使用中のファイル

- **Decision**:
  - ごみ箱への移動の確認と後始末：測定の道具（`ulide-perf`、`unsafe` 可）がシェルのごみ箱フォルダ
    （`FOLDERID_RecycleBinFolder`）を列挙し、元の場所（`PKEY` の元の場所の列）が試験用のフォルダ
    （`target\ulide-perf\data\ops-<乱数>\…`）のものを探す。AC-056 の「元に戻せる」は、その項目に「元に戻す」
    （`undelete` の動詞）を実行して元の場所に戻ったことで確かめ、試験の終わりに試験用のフォルダごと完全に消す。
    試験の途中で失敗しても、`RecycleGuard` の `Drop` で試験用の項目をごみ箱から消す（利用者のごみ箱に痕跡を残さない）。
  - ごみ箱を使えないドライブ（AC-057）：管理者権限なしで作れる `subst <空きドライブ>: target\ulide-perf\data\norecycle`
    で試す（T002 の試作で `SHQueryRecycleBinW` の失敗、または `PreDeleteItem` の検出のどちらかで `CannotRecycle` に
    なることを確かめる）。`subst` で再現できなければ、E172・E173 は「環境なし（SKIP）」として記録し、app のテスト
    （`FakeRecycle` の `CannotRecycle`：WF11〜WF13）と quickstart §4 の手動確認（USB メモリ等）で代える。
    製品に試験用の切り替えは足さない（原則 V）。`subst` は終了時に `subst /d` で外す（`SubstGuard`）。
  - 使用中のファイル（AC-058）：道具のプロセスが `CreateFileW(共有なし)` で開いたまま保持する（`LockGuard`）。
  - **T002 結果**（`prototype/tree-ops/RESULTS.md`）：
    - `subst` のドライブでは `SHQueryRecycleBinW("X:\")` が `0x80070003` で失敗し、`PreDeleteItem` の flags にも
      `TSF_DELETE_RECYCLE_IF_POSSIBLE` が無い（`0x202`。通常は `0x282`）。sink が `ERROR_CANCELLED` を返すと何も消えない
      （`PerformOperations`＝`0x800704C7`）。→ **E172・E173・RB07 は `subst` で実施する（SKIP にしない）**。
    - ごみ箱の確認と後始末は、シェルの列挙の代わりに **`<ドライブ>:\$Recycle.Bin\<SID>\$I*` を読む**方式に決定
      （COM・シェルの feature が不要で 3 ms。シェルの列挙（`PKEY_Recycle_DeletedFrom`）と 42/42 一致を確認）。
      `$I`（版 2）の 28 バイト目から元の完全なパス、同じ接尾辞の `$R` が実体。「元に戻す」は `MoveFileExW($R, 元のパス)` ＋
      `$I` の削除（シェルの一覧からも消える）。`undelete` の動詞は画面の恐れがあるため使わない。シェルの `MoveItem` で
      ごみ箱から出すと `$I` が残るため使わない。完全な削除は `$R`（フォルダなら再帰）と `$I` を消す。
- **Rationale**: 利用者のごみ箱・ドライブ文字に痕跡を残さず、管理者権限を求めない（原則 V、NFR-015）。
- **Alternatives considered**: VHD の作成（管理者権限）、ネットワーク共有の作成（管理者権限）、製品の環境変数で
  `CannotRecycle` を強制する（測定用の経路が製品の判定に入り、検証の意味が薄れる）。

## R-13 ダイアログと文言

- **Decision**: タグ `11`＝E-202、`12`＝C-007（SCR-012）、`13`＝C-008（SCR-013）、`14`＝E-203／E-901（単位 #8 の 9・10 の次）。
  確認のボタン ID は `ごみ箱へ移動(&D)`＝1、`完全に削除する(&D)`＝1、`キャンセル`＝2（既定・`on_cancel`）。
  確認は `TaskIcon::Warning`、E-202／E-203 は `Error`。主文は 00_Screen_Common の C-007・C-008・E-202・E-203、
  原因文は §3.2.3、名前の理由は §3.2.4（長さは M-24 の「名前が長すぎます。」）。名前は S-13 の置き換え後。
- **Rationale**: 既存の `request_dialog`（FIFO）と `dialog_done` の仕組みのまま（単位 #3）。

## R-14 測定

- **Decision**: 単位 #8 の `PerfMark::TreeListed`（読み込み直しの反映後）を操作の完了の印に使い、`PerfMark::TreeOp`
  （操作の結果を受けた直後の描画。削除の「削除中…」の解除）を足す。probe の `tree` に `editing`（種類・文字数・選択範囲・
  行の y）・`op`（`none|editing|confirm|running`）・行の `state` に `deleting` を足し、タブの probe に `missing` を足す。
  スレッドの数は道具が `CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD)` で数える。PWS・CPU 時間・応答なし
  （`SendMessageTimeout(WM_NULL, 100 ms)`）・入力の遅延（`ULIDE_PERF_INPUT_LOG`）は既存の測り方。
  新しいサブコマンド `ulide-perf treeopperf`（TO1〜TO9：contracts/perf-cli.md §3）。
- **Rationale**: 既存の測定の窓口の延長で、製品に足すのは `ULIDE_PERF_READY` のときだけ動く数行。

## R-15 実行ファイルの大きさ

- **Decision**: 見積もり +40〜80 KB（名前の検証・削除の計画・名前入力・メニュー・`IFileOperation` の呼び出しと
  進捗の受け取り）。quickstart §3 で測って記録する（NFR-003：≤ 10 MB）。
