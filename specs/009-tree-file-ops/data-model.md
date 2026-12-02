# Data Model: ツリーからのファイル操作（作成・名前変更・削除）

型は計画の目安（名前・置き場所は research の R-番号に従う）。すべてメモリだけで、ディスクには利用者が指示した
ファイル・フォルダの作成・名前変更・削除以外は書かない（spec FR-030）。単位 #8 の型（`Tree`・`NameIndex`・`TreeView`・
`Workspace`）に足すものは「追加」と書く。

## 1. platform（`crates/platform/src/fs.rs`、`fake.rs`、`ui.rs`）

### 1.1 `FsOps` への追加（M-020 §5、M-028 §4.5、IF-009 §3.5）

```rust
fn create_file(&self, p: &Path) -> Result<(), PlatformError>;   // 新規作成のみ。既存なら AlreadyExists
fn create_dir(&self, p: &Path) -> Result<(), PlatformError>;    // 既存なら AlreadyExists
fn rename(&self, from: &Path, to: &Path) -> Result<(), PlatformError>;  // 置き換えない。大文字小文字だけの変更は成功
fn delete_permanent(&self, p: &Path) -> Result<(), PlatformError>;     // I-13。最初の失敗で止める
```

エラーの種類：`NotFound`／`PermissionDenied`／`Locked`／`AlreadyExists`／`InvalidName`／`DiskFull`／`Io`（`map_error`）。

### 1.2 `Recycle`（新規トレイト、M-020 §4.1・§5、IF-004）

```rust
pub enum RecycleOutcome { Recycled, CannotRecycle }
pub trait Recycle: Send + Sync {
    fn move_to_recycle(&self, p: &Path) -> Result<RecycleOutcome, PlatformError>;
}
```

- `CannotRecycle` は何も削除していないことを保証する（IF-004 §5）。
- 偽実装 `FakeRecycle`：パスごとに `Recycled`（`FakeFs` から項目を消し `recycled()` に記録）／`CannotRecycle`／
  `Err(kind)` を台本で返す。`calls()` で呼び出しを記録。

### 1.3 `FakeFs` への追加

`create_file`・`create_dir`・`rename`・`delete_permanent` の実装と、`set_readonly(p)`（`delete_permanent` が
`PermissionDenied` で止まる）、`lock(p)`（`rename`・`delete_permanent` が `Locked`）、`fail_op(p, op, kind)`。

### 1.4 測定用（`ULIDE_PERF_READY` のときだけ）

- `PerfMark::TreeOp`（追加）。
- `TreeProbe` に `op: &'static str`（`none|editing|confirm|running`）、`editing: Option<NameEditProbe>`、
  `TreeRowProbe.state` に `"deleting"` を足す。
  `NameEditProbe { kind: &'static str /* new_file|new_folder|rename */, chars: usize, sel: (usize, usize) /* 文字単位 */, y: f32 }`
  （名前の文字列そのものは返さない。E2E は画面の取り込みとディスクで確かめる）。
- `TabProbe` に `missing: bool`。
- `layout_owner::TREE_NAME_INPUT = 0xFFFF_FF04`（単位 #8 の予約を定数にする）。

## 2. core（`crates/core/src/workspace/{name,delete}.rs`、`tree.rs`・`index.rs` の追加、`tabs.rs` の追加）

### 2.1 `NameReason` と `validate`（R-05、BRL-009、M-011 §4.4、M-24）

```text
NameReason = Empty | InvalidChar | Reserved | Trailing | Duplicate | TooLong
validate(siblings: &dyn Fn(&mut dyn FnMut(&str)), name: &str, renaming_from: Option<&str>, parent_path_utf16: usize)
    -> Result<(), NameReason>
```

| 順 | 条件 | 理由 |
| -- | -- | -- |
| 1 | `name` が空 | `Empty` |
| 2 | `\ / : * ? " < > |` または U+0000〜001F・U+007F を含む | `InvalidChar` |
| 3 | 最初の `.` より前の部分（前後の空白を除く）が `CON` `PRN` `AUX` `NUL` `COM1`〜`COM9` `LPT1`〜`LPT9`（区別なし） | `Reserved` |
| 4 | 末尾がスペース（U+0020）またはピリオド | `Trailing` |
| 5 | `siblings` のどれかと `fold` が同じ（`renaming_from` と `fold` が同じなら除く） | `Duplicate` |
| 6 | `name` の UTF-16 の長さ > 255、または `parent_path_utf16 + 1 + 長さ > 32_767` | `TooLong` |

- 名前変更で `name == renaming_from`（完全一致）なら呼び出し側が検証の前に「変更なし」として閉じる（A-002）。
- 前後の空白は取り除かない（A-016）。

### 2.2 削除の計画（R-06、BRL-010）

```text
DeletePlan { name_display: String /* S-13 の置き換え済み */, path_display: String, is_dir: bool, unsaved_tabs: usize }
plan(target: &Path, is_dir: bool, tabs: &Tabs, paths: &dyn Paths) -> DeletePlan
DeleteStep = DoNothing | Recycle | AskPermanent        // decide(confirmed: bool, recyclable: Option<bool>)
```

| 決定表 | confirmed | recyclable | 結果 |
| -- | -- | -- | -- |
| C1 | false | — | `DoNothing` |
| C2 | true | true（`Recycled`） | 完了（ツリーから除く・タブを「無し」） |
| C3 | true | false（`CannotRecycle`） | `AskPermanent`（SCR-013。承認でだけ `delete_permanent`） |

- 配下の判定：`target` と同じ、または `target` ＋ 区切り文字で始まる（`same_path` の規則）。`src2\x.rs` は `src` の配下でない。
- `unsaved_tabs` は配下のパスを持ち `is_dirty()` のタブの数（「ディスク上に無し」で未編集のタブは数えない：C-007 の文言は「保存されていない変更」）。

### 2.3 `Tab`・`Tabs` への追加（R-08、M-010 §4.7・§4.9、M-22）

| 追加 | 型 | 説明 |
| -- | -- | -- |
| `Tab.missing` | `bool` | ディスク上に無い（EX-019）。`on_saved` で `false` |
| `TabDisplay.missing` | `bool` | タブバー・probe 用 |
| `Tabs::on_path_renamed(old, new, paths)` | `-> Vec<TabId>` | 同じ・配下のタブの `path`／`final_path` を置き換える |
| `Tabs::tabs_under(p, paths)` | `-> Vec<TabId>` | 同じ・配下のタブ |
| `Tabs::mark_missing(ids)`／`clear_missing(id)` | | |
| `Tab::needs_close_confirm` | | `is_dirty() || missing`（M-22） |

### 2.4 `Tree` への追加（R-04）

| 操作 | 内容 |
| -- | -- |
| `rename_node(id, new_name)` | 名前だけ付け替える（`names` に追記、古い名前は `garbage` に数える）。子・状態・展開はそのまま。親の子の並びを並べ直す |
| `set_deleting(id, bool)` | 「削除中…」の表示の印（`Node` の 1 ビット。`flags` を使う） |
| `sibling_after_removal(id) -> Option<NodeId>` | 次の兄弟 → 前の兄弟 → 親（SCR-012 §4） |
| `reload_begin`（単位 #8） | 同じ名前（`fold`）の子は項目ごと（読み込み済みの子・展開状態）引き継ぐことをテストで固定する（W17） |

### 2.5 `NameIndex` への追加（R-07）

| 操作 | 内容 |
| -- | -- |
| `rename_dir(old_rel, new_rel)` | 各塊の相対フォルダ表で `old_rel` と一致・`old_rel/` で始まるものを書き換える（`Arc::make_mut`） |
| `remove_dir(rel)` | 相対フォルダが `rel` と一致・`rel/` で始まる項目を墓標（`name_len = 0`）にする |
| `insert`／`remove`（単位 #8） | ファイルの作成・名前変更・削除 |

`Building` のときのフォルダの操作は呼び出し側が一覧を捨てる（A-010）。

## 3. ui（`crates/ui/src/tree_view.rs` の追加、`shell` のメニュー、`command.rs`、`messages.rs`）

### 3.1 `TreeView` への追加（R-09、M-031 §5）

```text
editing: Option<NameEdit>
NameEdit { target: EditTarget, input: TextInput }
EditTarget = NewFile { parent: u32 } | NewFolder { parent: u32 } | Rename { node: u32 }
RowRef.flags に EDIT_ROW（新規の仮の行）
```

| メソッド | 内容 |
| -- | -- |
| `begin_new(parent, kind, &Tree)` | 対象フォルダの子の先頭に仮の行を差し込み、空の `TextInput`（255 文字） |
| `begin_rename(node, &Tree)` | 現在の名前を入れ、最後の `.` の前まで（先頭の `.` だけ・フォルダは全体）を選択（A-003） |
| `on_key`／`on_char`／`on_ime`／`on_mouse`（名前入力中） | `TextInput` へ。Enter → `TreeAction::CommitName { target, name }`、Esc → `CancelName` |
| `commit_on_blur() -> Option<TreeAction>` | 空（新規）・未変更（名前変更）なら `CancelName`、それ以外は `CommitName`（A-002） |
| `restore_edit(target, text)` | E-202 の後に入力を保ったまま戻す |
| `end_edit()` | 仮の行を外す |
| `context_menu_at(pos, &Tree) -> Option<(PointDip, TreeMenuState)>` | 右クリックの行を選択（行が無ければルート：A-007） |
| `paint` | 名前入力の行に `TextInput::paint`、削除中の行に「削除中…」 |

`TreeAction` に `CommitName { target, name: String }`・`CancelName`・`ContextMenu(PointDip)` を足す。

### 3.2 `Command`・`CommandContext`（`command.rs`）

- `Command::TreeOpen`、`Command::TreeCopyPath` を足す（`ALL` は 39）。`TreeNewFile`・`TreeNewFolder`・`TreeRename`・
  `TreeDelete`・`TreeOpen`・`TreeCopyPath` を `is_available` に。
- `CommandContext.tree_busy: bool`（`true` なら作成・名前変更・削除を無効：A-001）、`tree_selection_is_file: bool`（`TreeOpen` 用）。

| コマンド | 有効の条件 |
| -- | -- |
| `TreeNewFile`／`TreeNewFolder` | `workspace_open && tree_selection != None && !tree_busy` |
| `TreeRename`／`TreeDelete` | `workspace_open && tree_selection == Item && !tree_busy` |
| `TreeOpen` | `tree_selection == Item && tree_selection_is_file` |
| `TreeCopyPath` | `tree_selection != None` |

### 3.3 文言（`messages.rs`、00_Screen_Common）

| ID | 関数・定数 | 内容 |
| -- | -- | -- |
| E-202 | `e202(name, reason)` | 「「{name}」は使えません。」＋ §3.2.4 の理由（`TooLong`＝「名前が長すぎます。」） |
| E-203 | `e203(name, op, kind, code)` | 「「{name}」を{作成／名前変更／削除}できませんでした。」＋ §3.2.3 の原因文 |
| C-007 | `c007(&DeletePlan) -> (main, content)` | 主文＋（フォルダ）＋（未保存 n）＋フルパス |
| C-008 | `c008(&DeletePlan)` | 主文＋「この操作は元に戻せません。」＋（フォルダ）＋フルパス |
| — | `TREE_DELETING`「削除中…」、`TAB_MISSING`「[ディスク上に無し]」、メニューの 6 項目 | |

## 4. app（`crates/app/src/tree_ops.rs`（新規）、`workers.rs`、`controller.rs`、`file_flow.rs`）

### 4.1 ジョブと通知（`Lane::Io`：R-03）

| Job | Notify |
| -- | -- |
| `CreateEntry { req, path, kind: File｜Dir }` | `OpDone { req, result: Result<(), CoreError>, affected: Vec<(PathBuf, bool /* 実在 */)> }` |
| `RenameEntry { req, from, to }` | 同上 |
| `RecycleEntry { req, path, check: Vec<PathBuf> }` | `RecycleDone { req, result: Result<RecycleOutcome, CoreError>, affected }` |
| `DeletePermanent { req, path, check }` | `OpDone { … }` |

- `check` は対象配下のタブと先行する読み込みのパス。ワーカーは操作後に `stat` で実在を確かめて `affected` に入れる。完了時点のタブとパスで照合するので、先行する読み込みで開いたタブにも反映でき、別名保存で移動したタブには古いパスの結果を適用しない（A-011・A-020）。
- `Workers` は `Arc<dyn Recycle>` を持つ（`new` の引数に足す。テストは `FakeRecycle`）。
- パニックは既存の `catch_unwind` で `CoreError::Internal`（E-901）。

### 4.2 `TreeOpState`（`AppState.tree_op: Option<TreeOpState>`）

| フィールド | 型 | 説明 |
| -- | -- | -- |
| `rev` | `u64` | 開始時のワークスペースの版（置き換えられたらツリーへの反映を捨てる） |
| `phase` | `Editing { target } ｜ ConfirmDelete { node, plan } ｜ ConfirmPermanent { node, plan } ｜ Running { req, kind, node, parent, select_after: Option<PathBuf> }` | |
| `deferred_saves` | `Vec<TabId>` | 実行中に指示された対象（配下）のタブの保存（A-006） |
| `pending_edit_error` | `Option<(EditTarget, String)>` | E-202 の OK の後に戻す入力 |

状態遷移：`None --F2/Ctrl+Alt+N--> Editing --Enter(検証 OK)--> Running --OpDone--> None`、
`Editing --検証 NG--> (E-202 表示) --OK--> Editing`、`Editing --Esc/空のフォーカス喪失--> None`、
`None --Delete--> ConfirmDelete --キャンセル--> None`、`ConfirmDelete --承認--> Running(Recycle) --Recycled/Err--> None`、
`Running(Recycle) --CannotRecycle--> ConfirmPermanent --承認--> Running(Permanent) --OpDone--> None`、`ConfirmPermanent --キャンセル--> None`。

### 4.3 ダイアログのタグ（R-13）

`NAME_ERROR_TAG = 11`（E-202）、`DELETE_CONFIRM_TAG = 12`（C-007）、`PERMANENT_CONFIRM_TAG = 13`（C-008）、`OP_ERROR_TAG = 14`（E-203／E-901）。

### 4.4 保存との関係（A-006）

`dispatch(FileSave)`（とタブの保存）で、`tree_op` が `Running` かつ対象のタブが操作の対象の配下なら `deferred_saves` に積んで
戻る。`OpDone`／`RecycleDone` の反映（タブのパスの付け替え・「無し」）の後に、積んだタブの保存を順に `save_plan` から行う。
