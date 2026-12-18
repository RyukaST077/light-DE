# Contract: `ulide-ui` / `ulide-app` 拡張（単位 #24）

## 1. 新規コマンド（6 件、`Command::ALL` 68 → 74 件）

| Command | 内部名 | ショートカット（対象領域） | 有効条件（`is_enabled`） |
| -- | -- | -- | -- |
| `GitFetch` | `git.fetch` | なし | `cx.workspace_open` |
| `GitPull` | `git.pull` | なし | `cx.workspace_open` |
| `GitPush` | `git.push` | なし | `cx.workspace_open` |
| `GitStash` | `git.stash` | なし | `cx.workspace_open` |
| `GitFileHistory` | `git.file_history` | `Ctrl+Alt+H`（`EditorOrTree`） | `cx.has_tabs` |
| `GitBlame` | `git.blame` | `Ctrl+Alt+B`（`EditorOrTree`） | `cx.has_tabs` |

- `Ctrl+Alt+H`・`Ctrl+Alt+B` は `Scope::EditorOrTree`（ターミナルおよび SCR-019 ではシェルへ渡す、IME 変換中は `PassToView`）。

## 2. ［Git(G)］メニュー構成（29 項目：23 コマンド + 6 区切り線）

1. `ソース管理を表示(S)` `Ctrl+Shift+G`
2. `ブランチの切替／作成(B)...` `Ctrl+Shift+B`
3. `状態の更新(R)`
4. `---`
5. `フェッチ(F)`
6. `プル(I)`
7. `プッシュ(O)`
8. `---`
9. `このファイルをステージ(A)`
10. `このファイルをアンステージ(U)`
11. `すべての変更をステージ(E)`
12. `すべての変更をアンステージ(L)`
13. `コミット(M)...`
14. `Stash の保存／一覧(T)...`
15. `---`
16. `差分を表示(D)` `Ctrl+Shift+D`
17. `このファイルの履歴を表示(H)` `Ctrl+Alt+H`
18. `このファイルの Blame を表示(W)` `Ctrl+Alt+B`
19. `次の変更箇所へ移動(N)` `Alt+F5`
20. `前の変更箇所へ移動(P)` `Shift+Alt+F5`
21. `---`
22. `次のコンフリクトへ移動(C)` `Alt+F7`
23. `前のコンフリクトへ移動(V)` `Shift+Alt+F7`
24. `現在の変更を採用(1)`
25. `取り込む変更を採用(2)`
26. `両方の変更を採用(3)`
27. `---`
28. `このファイルの変更を破棄(X)...`

（※項目数 28、区切り線位置 `&[3, 7, 14, 20, 26]`。全アクセスキーが一意：`S, B, R, F, I, O, A, U, E, L, M, T, D, H, W, N, P, C, V, 1, 2, 3, X`。）

## 3. メッセージ・ダイアログ（`crates/ui/src/messages.rs`）

- ダイアログ tag：`GIT_REMOTE_ERROR_TAG = 27`、`GIT_STASH_CONFIRM_TAG = 28`、`GIT_STASH_ERROR_TAG = 29`
- ボタン ID：`BTN_GIT_STASH_DROP = 152`（`削除する(&D)`）
- `C-012`（`c012_stash_drop_task(stash_ref, message)`）：警告アイコン、［削除する(&D)］［キャンセル］、既定＝キャンセル、Esc＝キャンセル。
- `E-407`（`e407_remote_task(op_label, cause)`）：エラーアイコン、［OK］のみ。
- `E-408`（`e408_stash_task(cause)`）：エラーアイコン、［OK］のみ。
- 通知 ID（5 秒情報通知）：
  - `I-423`（実行中：フェッチ／プル／プッシュ進行中）
  - `I-424`（フェッチ完了）
  - `I-425`（プル完了）
  - `I-426`（プッシュ完了）
  - `I-427`（Detached HEAD でプル／プッシュ不可）
  - `I-428`（初期コミット前でプッシュ不可）
  - `I-429`（Stash 保存完了）
  - `I-430`（Stash 適用完了）
  - `I-431`（Stash ポップ完了）
  - `I-432`（Stash 削除完了）
  - `I-433`（履歴なし／対象外）
  - `I-434`（Blame 不可／対象外）
  - `I-435`（コミット未確定行）

## 4. `StashPicker` オーバーレイ（`crates/ui/src/overlays/stash_picker.rs`）

- `Option<StashPicker>`（開いたとき生成、閉じたら即解放）。`layout_owner::STASH_PICKER_INPUT = 0xFFFF_FF08`。
- `StashPickerAction`：
  - `Save(Option<String>)`（現在変更を Stash に保存）
  - `Apply(String)`（`stash@{n}` を適用・非破壊）
  - `Pop(String)`（`stash@{n}` をポップ）
  - `Drop { stash_ref: String, message: String }`（確認ダイアログ `C-012` 経由で削除）
  - `Close` / `CloseAndPass`
- 行構成：
  - `can_save == true` のとき先頭（または末尾）に「`＋ 現在の変更を Stash に保存`（入力があればメッセージ表示）」行を配置（先頭に置くと開いてすぐ Enter で保存でき、↓ で既存 Stash へ移動できて直感的！）。
  - 続けて絞り込み済みの `stash@{n}  {date}  {message}` 行（各行右端にクリック用インライン操作 `[適用]`/`[Pop]`/`[×]` を備えつつ、キーボード `Enter`=Apply、`Shift+Enter`=Pop、`Delete`（入力欄が空のとき、または `Shift+Delete`）=Drop で完全キーボード操作）。
- 動的テキストはすべて `draw_transient_text` で描画（`INC-20261204-001` 対策）。

## 5. `SourceControlView` ヘッダー同期ボタン

- ヘッダー右端に `[↓]`（`ScAction::Pull`）・`[↑]`（`ScAction::Push`）を `Active` 状態のみ表示する（既存の `[↻]` Refresh・`[📁]` Explorer の左隣）。
- 非 `Active` 時または `busy == true` 時は押下を抑止（`busy` 時は app 側で `I-421` 通知）。

## 6. `app` 配線

- `Workers::GIT_REMOTE_TIMEOUT = Duration::from_secs(30)`（`Fetch` / `Pull` / `Push` のみ 30 秒、他は `GIT_TIMEOUT = 5` 秒）。
- `GitWriteOp` 拡張：`Fetch`, `Pull`, `Push`, `StashPush { message }`, `StashApply { stash_ref }`, `StashPop { stash_ref }`, `StashDrop { stash_ref }`。
- 新規 `Job` / `Notify`：`GitListStashes` / `GitStashes`、`GitFileHistory` / `GitFileHistory`、`GitBlame` / `GitBlame`、`GitShowCommitDiff` / `GitDiffUnified`（既存経路に合流！）。
- `controller.rs`：
  - `StashPicker` の開閉・キー・文字・IME・マウス・描画・カーソル・ワークスペース切替閉鎖（`BranchPicker` と排他：一方を開くと他方を閉じる）。
  - 履歴／Blame タブで `Enter` または左ダブルクリック → カーソル行の `line_oids[line]` から `open_commit_diff` 起動（空なら `I-435`）。
  - Blame タブ表示時は元ファイルのカーソル行（`target_line`）へ移動・スクロール。
  - Pull / StashPush / StashApply / StashPop 成功時は開いている仮想差分タブを自動クローズし、Git 状態を更新する。
