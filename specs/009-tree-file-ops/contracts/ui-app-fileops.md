# Contract: ツリーの名前入力・メニュー・確認と app の流れ（ui・app）

表駆動テストの正。ui は `FakeWindow`・`RecordingRenderer`、app は `FakeFs`・`FakeRecycle`・`FakeWindow` と controller のテストの補助で確かめる。

## 1. キー対応表（`crates/ui/tests/keymap.rs`、表は変えない。単位 #8 の K57〜K61 に続ける）

| ID | キー | 修飾 | 領域 | 期待 |
| -- | -- | -- | -- | -- |
| K62 | F2 | — | Tree | Run(TreeRename) |
| K63 | Delete | — | Tree | Run(TreeDelete) |
| K64 | N | CA | Tree | Run(TreeNewFile) |
| K65 | N | CAS | Tree | Run(TreeNewFolder) |
| K66 | Delete | — | Editor | PassToView（文字の削除のまま） |
| K67 | F2 | — | Editor | 割り当てなし（PassToView） |

## 2. コマンドとメニュー（`command.rs`、`keymap.rs` の `WORKSPACE_ITEMS`、`shell` のポップアップ）

| ID | 準備 | 期待 |
| -- | -- | -- |
| CM01 | `workspace_open`、`tree_selection = Item`、`!tree_busy` | 作成 2・名前変更・削除が有効 |
| CM02 | `tree_selection = Root` | 作成 2 が有効、名前変更・削除・`TreeOpen` が無効 |
| CM03 | `tree_busy = true` | 作成 2・名前変更・削除が無効（A-001） |
| CM04 | ワークスペースなし | 4 つとも無効、`TreeCopyPath` 無効 |
| CM05 | メニュー［ワークスペース］ | 4 項目の有効・無効が CM01〜CM04 と同じ |
| CM06 | ツリーのポップアップ（ファイル） | 6 項目（開く・新しいファイル・新しいフォルダ・名前の変更・削除・パスのコピー）、区切りは「開く」の後と「名前の変更」の前、すべて有効 |
| CM07 | ツリーのポップアップ（フォルダ／ルート） | フォルダは「開く」だけ無効、ルートは「開く」「名前の変更」「削除」が無効 |
| CM08 | ポップアップの結果 ID 6 | `TreeCopyPath`。ID 1 は `TreeOpen` |
| CM09 | `Command::ALL` | 39 個、名前が重複しない（`tree.open`・`tree.copy_path`） |

## 3. `TreeView` の名前入力・メニュー・削除中（`tree_view.rs`、R-09・R-10）

モデルは小さな `Tree`（ルート `ws`、子 `src/`（子 `lib.rs`・`main.rs`）、`b.txt`、`.gitignore`、`a.tar.gz`）。

| ID | 準備 | 入力 | 期待 |
| -- | -- | -- | -- |
| TN01 | `src` 展開済み | `begin_new(src, File)` | `src` の行の直後に仮の行（depth 2）、空の入力、`probe.editing.kind = new_file` |
| TN02 | TN01 | `new.rs` → Enter | `CommitName { NewFile{src}, "new.rs" }`、入力は表示したまま（結果で閉じる） |
| TN03 | TN01 | Esc | `CancelName`、仮の行が消える |
| TN04 | `main.rs` | `begin_rename` | 入力 `main.rs`、選択 (0,4)（A-003） |
| TN05 | `a.tar.gz`／`.gitignore`／`src` | `begin_rename` | 選択 (0,5)／全体／全体 |
| TN06 | TN04 | `commit_on_blur`（未変更） | `CancelName`（A-002） |
| TN07 | TN01（空） | `commit_on_blur` | `CancelName` |
| TN08 | TN01 に `x` | `commit_on_blur` | `CommitName(…, "x")` |
| TN09 | 名前入力中 | ←・Enter（フォルダ以外の行）・▸ のクリック・ダブルクリック | 折りたたみ・展開・開くを返さない（A-001）。← は入力欄のキャレットの移動 |
| TN10 | 名前入力中 | 256 文字の貼り付け | 255 文字 |
| TN11 | 名前入力中 | IME の変換中に Enter | 入力欄が処理（確定しない） |
| TN12 | `restore_edit(Rename{main.rs}, "a:b")` | — | 入力が `a:b`、フォーカスが入力 |
| TN13 | 名前入力中 | `paint` | 入力の行に `TextInput::paint`（枠 `focus_border`）、他の行は従来どおり |
| TN14 | `set_deleting(src)` | `paint` | `src` の行に「削除中…」 |
| TN15 | ファイルの行 | 右クリック | その行を選択し `ContextMenu(マウスの位置)` |
| TN16 | 行の無い位置 | 右クリック | ルートを選択し `ContextMenu`（A-007） |
| TN17 | `main.rs` を選択 | Shift+F10・アプリケーションキー | `ContextMenu(row_rect の左下)` |
| TN18 | 名前入力中 | 右クリック（入力の上） | 入力欄の処理（メニューを出さない） |
| TN19 | 名前入力の行が表示域の外 | `begin_new`／`begin_rename` | `reveal` で見える位置へスクロール |
| TN20 | 名前入力中 | `ime_char_rect` | 入力欄の文字の矩形（IME の候補の位置） |

## 4. app の流れ（`crates/app/src/tree_ops.rs`、controller。`FakeFs` のワークスペース `C:\ws`：`src\main.rs`、`src\lib.rs`、`b.txt`）

| ID | 手順 | 期待 |
| -- | -- | -- |
| WF01 | `src` を選択 → Ctrl+Alt+N | `src` が読み込み済みなら `begin_new`、未読み込みなら `ListDir` の完了後に `begin_new`（A-008）。`tree_op = Editing` |
| WF02 | WF01 → `new.rs` → Enter | `Job::CreateEntry(C:\ws\src\new.rs, File)`（Io） → `OpDone(Ok)` → `src` の読み込み直し → 完了で `new.rs` を選択・`reveal`、`CmdOpenPath(_, Tree)` → タブ、フォーカス Editor（A-004、S-30）、`tree_op = None` |
| WF03 | ルート → Ctrl+Alt+Shift+N → `newdir` → Enter | `CreateEntry(Dir)` → 読み込み直し → `newdir` を選択、フォーカス Tree |
| WF04 | WF01 → `CON` → Enter | Job を出さない、E-202（tag 11、理由 Reserved）→ OK → `restore_edit`（入力 `CON`） |
| WF05 | 新規で `Main.rs`（`main.rs` がある） | E-202（Duplicate） |
| WF06 | `main.rs` を F2 → `Main.rs` → Enter | `RenameEntry(main.rs, Main.rs)` → 成功 |
| WF07 | `a.rs` を開いて編集（未保存）→ F2 → `b.rs` | `RenameEntry` → `OpDone(Ok)` → `rename_node` → タブの `path` が `b.rs`・未保存のまま → 読み込み直し（AC-054） |
| WF08 | `src` を `source` に（`src\main.rs` のタブあり） | タブのパスが `source\main.rs`、名前一覧（作成済み）に `rename_dir`、作成中なら `index = None`（A-010） |
| WF09 | `src` を選択 → Delete | C-007（tag 12、フォルダの文言、未保存の数）、`tree_op = ConfirmDelete` |
| WF10 | WF09 → キャンセル | Job を出さない、何も変わらない（C1） |
| WF11 | WF09 → 承認（FakeRecycle：`Recycled`） | `set_deleting(src)` → `RecycleEntry` → `RecycleDone(Recycled)` → 読み込み直し → `src` が消え、選択が `b.txt`（次の兄弟）、`src\main.rs` のタブが `missing`（C2） |
| WF12 | WF09 → 承認（`CannotRecycle`） | C-008（tag 13）。何も消えていない。キャンセル → 何も変わらない（C3） |
| WF13 | WF12 → 承認 | `DeletePermanent` → `OpDone(Ok)` → 消える、タブ `missing` |
| WF14 | WF13 で途中の失敗（`set_readonly`） | E-203（tag 14、削除、PermissionDenied）、親の読み込み直しで残った項目だけ表示、残ったファイルのタブは `missing` にしない（A-011） |
| WF15 | `RenameEntry` が `Locked` | E-203（名前変更・Locked）、タブ・ツリーは操作前、親の読み込み直し（FR-047） |
| WF16 | `RenameEntry` が `NotFound` | E-203、読み込み直しで項目が消え、選択が親（M-031 §6） |
| WF17 | 実行中（Running）に F2・Delete・Ctrl+Alt+N | 無効（`tree_busy`）。↓・展開・Enter（開く）は動く（A-001） |
| WF18 | `RenameEntry(a.rs → b.rs)` 実行中に `a.rs` のタブで Ctrl+S | 保存は `deferred_saves` に積まれ、`OpDone` の後に `b.rs` へ保存（`a.rs` を作らない：A-006） |
| WF19 | `Load(a.rs)` を出した直後に `a.rs` を名前変更 | `Loaded` → タブ（`a.rs`）→ `OpDone` → タブが `b.rs`（A-020） |
| WF20 | 名前入力中にエディタをクリック | `commit_on_blur` の結果で確定／取り消し。`focus_changed(false)`（ウィンドウの非アクティブ化）では何もしない（A-002） |
| WF21 | ツリーを非表示（Ctrl+B）・フォーカス Editor でメニュー［ワークスペース］→［名前の変更］ | ツリーが表示され、フォーカス Tree、`begin_rename`（A-019） |
| WF22 | コンテキストメニュー［パスのコピー］ | `clipboard.set_text("C:\ws\src\main.rs")`（`\\?\` なし） |
| WF23 | ［開く］ | `CmdOpenPath(_, Tree)` |
| WF24 | 「無し」のタブと同じパスに新しいファイルを作成 | 既存のタブを表示し `clear_missing`（A-013） |
| WF25 | 実行中にワークスペースを置き換える（テストで直接） | `OpDone` のツリーへの反映は捨て、タブへの反映は行う |
| WF26 | 操作の完了後 | `tree_op = None`、Io レーン以外のスレッドが増えていない、タイマー・無効化の追加なし（FR-029） |
| WF27 | E-202・E-203・確認を閉じた後 | フォーカスが Tree（E-202 は名前入力）（FR-020） |
| WF28 | ツリーにフォーカスがあるときの Ctrl+Z | ツリーの操作に何もしない（A-017） |
