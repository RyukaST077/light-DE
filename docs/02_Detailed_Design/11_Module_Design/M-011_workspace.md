# M-011 workspace

← FNC-009、FNC-010、FNC-011、FNC-025、FNC-026、FNC-027、FNC-028、SCR-001、SCR-002、SCR-012、SCR-013、SCR-016、IF-002、IF-004、IF-009、FR-010〜014、FR-042〜048、BRL-009、BRL-010、BRL-011、ASM-042〜043、ASM-104 ／ → [M-028 win32_fs](M-028_win32_fs.md)、[M-027 win32_fswatch](M-027_win32_fswatch.md)、[M-031 ui_tree_view](M-031_ui_tree_view.md)、[M-033 ui_overlays](M-033_ui_overlays.md)、[M-012 external_change](M-012_external_change.md)

## 1. 概要
ワークスペース（SC-001）のツリーのモデル、除外規則、ファイル名検索の名前一覧（NAME_INDEX）、作成・名前変更・削除の判定（BRL-009、BRL-010）を持つ。OS への操作は `platform::FsOps`（IF-009、IF-004）に依頼し、列挙・名前一覧の作成はワーカー（M-003）で行う。状態は UI スレッドの `AppState` が所有する。

## 2. パッケージ/配置
- **Package**: `ulide-core`
- **File**: `crates/core/src/workspace.rs`（除外規則は `workspace/exclude.rs`、名前一覧は `workspace/index.rs`、名前の検証は `workspace/name.rs`）

## 3. 依存関係
- `platform::FsOps`：1 階層の列挙、状態の取得、作成・名前変更・完全削除、ごみ箱への移動（M-028）
- `platform::FsWatch`：ワークスペースのルートの監視の開始・停止（M-027）
- `settings::Settings`（M-013）：`workspace.exclude`
- `fileio`（M-009）：パスの比較（大文字小文字を区別しない、08 共通 §2.4）

## 4. 公開メソッド/関数定義
### 4.1 `Workspace::open(root, exclude) -> Job<Result<DirListing, CoreError>>`
#### 概要
フォルダをワークスペースとして開く（FR-010、`file.open_folder`）。
#### 引数
| 引数名 | 型 | 必須 | 説明 |
| -- | -- | -- | -- |
| root | `PathBuf` | 〇 | SCR-016 で選ばれたフォルダ |
| exclude | `&ExcludeRules` | 〇 | 設定から作った除外規則 |
#### 返り値
| 型 | 説明 |
| -- | -- |
| `Job<…>` | ワーカーで実行するジョブ。結果は `Notify::DirListed` |
| `CoreError` | ルートを列挙できない（NotFound／PermissionDenied／Io → E-201） |
#### 処理フロー
1. ワーカーでルートを 1 階層列挙する（IF-009 §3.4）。失敗なら `CoreError` を返し、現在のワークスペースを変えない（FR-011、EX-007）。
2. 成功したら UI スレッドで `AppState.workspace` を置き換える：ツリーを作り直し（ルート直下のみ展開）、名前一覧を破棄、`FsWatch` を張り替える（IF-002）。開いているタブは変えない（FR-010）。

### 4.2 `Workspace::expand(node) / collapse(node)`
1. 未読み込みのフォルダなら `Loading` にして列挙ジョブを出す（5,000 項目ごとに `DirListed`：仮置き I-20）。読み取り不可（`PermissionDenied`）は `Unreadable` にして展開しない（FR-014、EX-009）。
2. 子は「フォルダが先 → 名前の自然順（大文字小文字を区別しない）」で並べる（仮置き S-15）。
3. 折りたたみは表示だけを変え、子の情報は保持する（再展開時に再列挙しない。変更は IF-002 で反映）。

- 単位 #8 の注記（specs/008-workspace-file-tree、R-08、A-016）：入力の結果は `TreeAction`（展開・折りたたみ・開く・フォルダを開く）で受け、選択・スクロールは `TreeView` の中で処理する。読み込み済みのフォルダを開き直すと展開状態を保たない（FR-004）。

### 4.3 `ExcludeRules::from_settings(list) -> ExcludeRules` / `is_excluded(rel_path, is_dir) -> bool`
- `.git` を常に先頭に加える（BRL-011 1）。各要素は TBL-001 §5 の文法：`/` を含まない要素は名前一致、含む要素はルートからの相対パス一致、`*` は 1 階層内の 0 文字以上。比較は大文字小文字を区別しない。不正な要素は設定の読み込み時点で除かれている（M-013）。
- 判定は列挙時（M-028 に規則を渡す）と変更通知の事前除外（仮置き I-10）で使う。

### 4.4 `name::validate(parent_children, name, renaming_from) -> Result<(), NameReason>`
BRL-009 の 5 条件を順に判定する（共通 §3.2.4）。
1. 空 → `Empty`
2. `\ / : * ? " < > |` または制御文字（U+0000〜001F、U+007F）を含む → `InvalidChar`
3. 拡張子を除いた部分（最初の `.` まで、前後の空白を除く）が `CON` `PRN` `AUX` `NUL` `COM1`〜`COM9` `LPT1`〜`LPT9`（大文字小文字を区別しない）→ `Reserved`
4. 末尾がスペースまたは `.` → `Trailing`
5. 親フォルダの列挙結果に大文字小文字を区別せず同じ名前がある → `Duplicate`。ただし `renaming_from` と大文字小文字だけが違う場合は許可
- 長さ：1〜255（UTF-16 単位）とフルパス 32,767 文字以下（SCR-001 §2.1）。超過は `TooLong`（E-202 の理由は「名前が長すぎます。」）（仮置き M-24: OS の上限を事前に判定し、E-203 ではなく E-202 で理由を示す）
- 単位 #9 の `name::validate` には正規化した親パスの長さを渡し、入力された名前と合わせてパスの長さを判定する。名前変更で現名と完全一致した場合は呼び出し側で入力を閉じる（A-002）。

### 4.5 `create(parent, name, kind) / rename(node, new_name) -> Job<Result<NodeRef, CoreError>>`
1. `name::validate` → 不正なら `CoreError::InvalidName(reason)`（E-202、OS へは渡さない）。
2. ワーカーで `FsOps::create_file`／`create_dir`／`rename`（IF-009 §3.5）。失敗は E-203。
3. 成功後、親フォルダを再列挙してディスクの実際の状態を表示する（FR-047）。名前変更の対象を開いているタブは M-010 `on_path_renamed` でパスを更新する（FR-043）。
- 単位 #9 では成功・失敗とも親を `reload_begin` で読み込み直す。名前変更が成功したら先に `Tree::rename_node` を呼び、読み込み直しでも子と展開状態を引き継ぐ（R-04、A-024）。

### 4.6 `delete_plan(node, tabs) -> DeletePlan` / `delete(node, permanent) -> Job<Result<DeleteOutcome, CoreError>>`
BRL-010 の決定表を実装する。
1. `delete_plan`：対象がフォルダか、対象（配下）のパスを持つ未保存・競合タブの数を数える（パスの前方一致は区切り文字まで）。SCR-012 の表示に使う。
2. 承認後（C2／C3）：STA ワーカーで `Recycle::move_to_recycle`（M-020、IF-004）。結果 `Recycled` → ツリーから除き、対象のタブを M-010 で「ディスク上に無し」。`NotRecyclable` → SCR-013 を出させる（C3）。
3. SCR-013 で承認されたら `delete(node, permanent=true)`（IF-009 §3.5 の再帰削除：仮置き I-13）。最初の失敗で止まる。完了・中断のどちらでも親を再列挙（FR-047）。
4. ルート（ワークスペースのフォルダ自体）は対象にしない（メニュー無効：SCR-012）。
- 単位 #9 ではごみ箱への移動後も親を再列挙する。`CannotRecycle` のときは C-008 を表示し、承認後に完全削除する。完全削除が途中で失敗した場合は、対象のうち実際にディスクから消えたファイルのタブに `missing` を立てる（A-011）。

### 4.7 `NameIndex::build(root, exclude) -> Job` / `query(term, limit) -> Vec<Candidate>`
1. 初回の `file.quick_open` でワーカーに作成を依頼する（ASM-104）。幅優先で列挙し、再解析ポイントの中へ進まない（仮置き I-20）。100 ms ごとに `IndexProgress`（I-005）。1,000,000 件で打ち切る（仮置き M-10）。
2. `query`：ファイル名（パスを含まない）に検索語が大文字小文字を区別せずに含まれるものを候補とする（BRL-011 3）。並び順は 前方一致 → 名前の短い順 → 相対パスの辞書順、上位 200 件（仮置き S-17）。件数が 100,000 以下なら UI スレッドで、超えるならワーカーで行う（仮置き S-32）。0 件は I-003（EX-008）。
3. 名前は「小文字化した名前」と相対パスを 1 本の文字列領域にまとめて持ち、1 件あたりのメモリを抑える（仮置き M-25: 10 万件で数 MB に収め、メモリ予算 03 §6.2 を超えない）。

- 単位 #8 の注記（specs/008-workspace-file-tree、R-01、R-07、A-009、A-013）：`build` は 1 つのジョブではなく `scan_slice`（100 ms ずつ、取り消しフラグ付き）を UI が出し直す。初回の Ctrl+P で作り始め、画面を閉じても完了まで続け、完了後は何もしない。10 万件以下の `query` は UI スレッドで同期、超えたら `Job::QueryIndex`。

### 4.8 `apply_fs_changes(changes)`

折りたたみを含む読み込み済みのフォルダを対象とし、再列挙はフォルダごとに実行中 1 件・追加 1 件までとする。名前一覧は冪等な差分を適用し、あふれ、2,000 件超、構築中の構成変更では再構築する（A-004・A-009・A-018）。
IF-002 の `FsChanged` のうちフォルダ構成の変化（BRL-005 C4）を受け、展開済みの該当フォルダだけを再列挙する。名前一覧があれば差分を反映する（作成・削除・名前変更）。あふれ（`Overflow`）なら展開済みのフォルダすべてを再列挙し、名前一覧を作り直す（IF-002 §5）。

## 5. 内部構造
```rust
pub struct Workspace {
    root: PathBuf,
    nodes: Vec<Node>,              // 0 がルート。NodeId = 添字
    exclude: ExcludeRules,
    index: Option<NameIndex>,      // 初回検索時に作成
    revision: u64,                 // 古い列挙結果を捨てるための版（00_Module_Common §1.4）
}
pub struct Node {
    name: OsString,
    parent: Option<NodeId>,
    kind: NodeKind,                // File / Dir / DirLink（再解析ポイント）
    state: DirState,               // NotLoaded / Loading / Loaded / Unreadable
    children: Vec<NodeId>,
    expanded: bool,
}
pub enum NameReason { Empty, InvalidChar, Reserved, Trailing, Duplicate, TooLong }
pub struct NameIndex { names_lower: String, entries: Vec<IndexEntry>, complete: bool }
pub struct IndexEntry { name_off: u32, name_len: u16, rel_off: u32, rel_len: u16 }
pub enum DeleteOutcome { Recycled, NotRecyclable, Deleted }
```

- 単位 #8 の注記（specs/008-workspace-file-tree、R-05、R-07、A-014）：ツリーの項目は名前を 1 本の領域に持つ `Node { name_off, name_len, parent, kind, state, expanded, children }`（実測 36.0 B/項目）、名前一覧は塊ごとのフォルダ表で相対フォルダを共有する（実測 40.2 B/件）。`Tree::finish_load` は詰め直したときの番号の対応表を返す。
- 単位 #9 の注記（R-07、A-010）：作成済みの名前一覧ではフォルダの名前変更・削除を `NameIndex::rename_dir`／`remove_dir` で配下まで反映する。処理時点で作成中の一覧は破棄する。

## 6. エラーハンドリング

- 単位 #8 の注記（specs/008-workspace-file-tree、A-005）：子フォルダの列挙の失敗は理由（権限・消えていた・入出力）によらず「（読み取り不可）」で展開しない。ルートの失敗だけ E-201（tag 10）で、ワークスペースは前のまま。
- ルートの列挙失敗：`CoreError::Platform`（NotFound／PermissionDenied／Io）→ E-201、ワークスペースを維持。
- 子フォルダの読み取り不可：エラーにせず `Unreadable`（FR-014）。
- 名前の不正：`CoreError::InvalidName(NameReason)` → E-202。
- 作成・名前変更・削除の OS 拒否：`CoreError::Platform` → E-203、親を再列挙。
- ごみ箱 COM の失敗：Internal → E-901。
- 列挙ジョブの結果が古い（`revision` 不一致：ワークスペースを置き換えた後に届いた）場合は捨てる。
