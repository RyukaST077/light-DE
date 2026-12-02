# Data Model: ファイルの新規・開く・保存と文字コードの維持（単位 #3）

永続化するのは利用者のファイルだけ（IDE データ領域への書き込みは無い：設定は単位 #13、退避・エラーログは単位 #11）。
以下はメモリ上の状態と、ワーカー・platform との受け渡しの値。位置は UTF-8 のバイトオフセット、サイズはバイト。

## 1. platform の型（`ulide_platform::fs`、M-020 §5 の部分集合：R-03）

| 型 | フィールド | 規則 |
| -- | -- | -- |
| `ErrorKind` | 既存（単位 #1）：`NotFound, PermissionDenied, Locked, DiskFull, InvalidName, AlreadyExists, TooLarge, InvalidEncoding, Format, Spawn, Io, Internal` | TBL-004 §2.1 |
| `PlatformError` | 既存：`kind`、`code: u32`、`path: Option<PathBuf>` に **`backup: Option<PathBuf>` を追加** | `backup` は常に `None`（PO 判断 2026-11-29 でバックアップを作らなくなったため。当初は 1177 でバックアップを戻せなかったときの E-104 の補足用。型には残す：M-028 §4.3 の 7） |
| `Baseline` | `mtime: u64`（FILETIME）、`size: u64` | 等しいかだけを比べる（大小は見ない） |
| `FileStat` | `exists`、`is_dir`、`readonly_attr`、`mtime`、`size` | `stat` は無いファイルをエラーにせず `exists=false` |
| `FileRead` | `bytes: Vec<u8>`（BOM を含む生のバイト列）、`read_only: bool`、`baseline`、`final_path: PathBuf` | `read_only` は属性 or 書き込みで開けない（共有違反は含めない：I-19） |
| `SaveOutcome` | `Saved(Baseline)` ／ `ExternallyModified(FileStat)` | 後者は何も書いていない |

`FsOps: Send + Sync`：`read_file(p, limit, progress: &dyn Fn(u64,u64))`、`stat(p)`、`write_atomic(p, bytes: &[u8], expected: Option<Baseline>)`。
`Paths`：`normalize(p) -> Result<PathBuf, PlatformError>`、`same_path(a, b) -> bool`。

## 2. Buffer の追加・確認（ulide-core `buffer.rs`、M-004：単位 #2 の型）

| 項目 | 内容 |
| -- | -- |
| `Buffer::from_loaded(text: String, bom, lf, crlf, new_file_eol)` | 単位 #2 の契約のまま使う。読み込んだ `Vec<u8>` は、BOM があれば先頭 3 バイトを `drain` してから `String::from_utf8`（検証は 1 回だけ）で所有権ごと渡し、rope を作った後に解放する（R-04）。`new_eol` は BRL-002 の決定表（§5.2） |
| `Buffer::bom()` | 開いたときの BOM の有無（新規は false） |
| `Buffer::eol_summary() -> EolSummary` | 単位 #2 で定義済み。ステータスバーに使う |
| `Buffer::snapshot() -> BufferSnapshot` | 単位 #2 で定義済み（rope の O(1) 複製、`bom`、`revision`） |
| `BufferSnapshot::to_bytes() -> Vec<u8>` | **この単位で追加**（M-004 §4.6）。`bom` なら `EF BB BF` ＋ rope のバイト列。既存の改行・編集していない部分は rope にそのまま入っているので変わらない（BRL-002 1〜2）。ワーカー上で呼ぶ |

## 3. UndoHistory の追加（ulide-core `undo.rs`、M-005：R-10）

| 項目 | 内容 |
| -- | -- |
| `Op.id: u64` | 作成時に `next_id` から振る（単調増加、1 始まり） |
| `base_id: u64` | 初期 0。上限超過で先頭の Op を捨てたら、その Op の `id` |
| `state_id() -> u64` | `undo` の最上段の `id`、空なら `base_id` |
| `clear()` | `base_id` を `next_id` にして進める（clear の前の状態と一致しないように） |

## 4. Tab（ulide-core `tabs.rs`、M-010 §5 の部分集合：R-01）

| フィールド | 型 | 新規 | 開いた後 | 別名保存の後 |
| -- | -- | -- | -- | -- |
| `path` | `Option<PathBuf>` | None | 開いたパス（`normalize` 済み） | 新しいパス |
| `final_path` | `Option<PathBuf>` | None | `FileRead.final_path` | 保存後の最終パス（= 新しいパス） |
| `untitled_no` | `Option<u32>` | `Some(n)` | None | None |
| `editor` | `EditorState`（単位 #2） | `new_untitled()`（`new_eol` = 設定値、既定 LF） | `from_loaded(buffer, read_only)` | 変えない（`read_only = false` にする） |
| `baseline` | `Option<Baseline>` | None | `FileRead.baseline` | 保存結果の `Baseline` |
| `saved_state` | u64 | `editor.undo.state_id()`（= 0） | 同左（= 0） | 保存したスナップショットの `state_id` |

導出値（`TabDisplay`、M-010 §4.6 の部分集合）：

| 値 | 規則 |
| -- | -- |
| `name` | `path` のファイル名（`file_name()` を文字列化。非 UTF-16 の名前は `to_string_lossy`）／`無題-{n}` |
| `is_dirty` | `editor.undo.state_id() != saved_state`（A-010） |
| `is_pristine` | 新規 かつ `!is_dirty` かつ 内容が空（S-04 の「未編集の無題」） |
| `read_only` | `editor.read_only` |
| `title` | `{name}{is_dirty ? "●" : ""} — Ultra Lightweight IDE` |
| `encoding_label` | `bom ? "UTF-8 (BOM)" : "UTF-8"` |
| `eol_label` | `EolSummary::Lf → "LF"`、`CrLf → "CRLF"`、`Mixed(Lf) → "混在 (LF)"`、`Mixed(CrLf) → "混在 (CRLF)"`、`None → new_eol の "LF"／"CRLF"` |

`UntitledCounter { next: u32 }`：初期 1。起動時の「無題-1」で 1 を使い、`file.new` のたびに次の番号（再利用しない：M-010 §4.1）。

## 5. fileio（ulide-core `fileio.rs`、M-009）

### 5.1 load の結果

`Loaded { buffer: Buffer, read_only: bool, baseline: Baseline, final_path: PathBuf }`。
エラー：`CoreError::Platform(e)`（C1：E-103）、`TooLarge { size }`（C2：E-102）、`InvalidEncoding`（C3：E-101）、`Cancelled`（表示しない）。

### 5.2 BRL-001・BRL-002（決定表。contracts/core-fileio.md §2・§3 が表駆動テストの正）

| BRL-001 | C1 | C2 | C3 | C4 | C5 |
| -- | -- | -- | -- | -- | -- |
| 読める（権限・ロック・存在・ファイルである） | N | Y | Y | Y | Y |
| サイズ ≤ 50,000,000 | — | N | Y | Y | Y |
| BOM を除いて UTF-8 として正しく NUL なし（0 バイトは Y） | — | — | N | Y | Y |
| 読み取り専用属性 or 書き込みで開けない | — | — | — | Y | N |
| 結果 | E-103 | E-102 | E-101 | 読み取り専用で開く | 編集可能で開く |

| BRL-002（新しい改行） | C1 | C2 | C3 |
| -- | -- | -- | -- |
| 開いたときの LF・CRLF の行数 | LF ＞ CRLF | LF ＜ CRLF | 同数（0 を含む）・新規 |
| `new_eol` | LF | CRLF | 設定値（既定 LF） |

### 5.3 保存の手順の判断（M-009 §4.2 `plan_save`）

`SaveTarget = Overwrite | SaveAs(PathBuf)`。`SaveDecision = NeedPath | Ready(SaveJob)`（`NeedConfirmExternal` は「競合を保持した後」の印を持つ単位 #10 で使う。この単位では保存の結果 `Conflict` から C-006 を出す）。

| 条件 | 結果 |
| -- | -- |
| `Overwrite` かつ `read_only` | `NeedPath`（M-21） |
| `Overwrite` かつ `path` なし（新規） | `NeedPath` |
| `Overwrite` かつ `path` あり | `Ready { path, snapshot, expected: baseline }` |
| `SaveAs(p)` | `Ready { path: p, snapshot, expected: None }` |
| C-006 で「上書きする」 | `Ready { path, snapshot（今の内容で取り直す）, expected: None }` |

`SaveJob { path, snapshot: BufferSnapshot, state_id: u64, expected: Option<Baseline> }`（`state_id` は保存結果の反映で `saved_state` にする値）。

## 6. FileFlow（ulide-app `file_flow.rs`：R-08）

### 6.1 状態

| フィールド | 型 | 意味 |
| -- | -- | -- |
| `loading` | `Option<LoadReq { req: u64, path: PathBuf }>` | 読み込み中（I-002 の表示対象） |
| `saving` | `Option<SaveReq { req: u64, job_state: u64, target: SaveTargetKind, then: AfterSave }>` | 保存中（同時に 1 つ：A-011） |
| `save_again` | bool | 保存中に保存が指示された（完了後に 1 回：A-011） |
| `pending_replace` | `Option<Replace>` | 置き換え待ち：`New` ／ `Loaded(Loaded, PathBuf)`。保存中・確認中に保持（A-008、A-012） |
| `dialog` | `Option<DialogTag>` | 表示中・要求中のダイアログ（1 つ） |
| `next_req` | u64 | 依頼の通し番号 |

`AfterSave = Nothing | Replace`（「保存して閉じる」の後に `pending_replace` を実行）。
`DialogTag = PickOpen | PickSave { then: AfterSave } | ConfirmReplace /*C-004*/ | ConfirmOverwrite { path, then } /*C-005。then は A-019*/ | ConfirmExternal /*C-006*/ | Error`。

### 6.2 入力と出力

入力 `FlowIn`（実装では `SaveNeedsPath(req)` を追加：controller の `plan_save` が NeedPath を返したとき。ダイアログの結果は `FileFlow::on_dialog_done(tag, DialogResult)` で受ける：ASSUMPTION A-019）：`CmdNew`、`CmdOpen`、`CmdOpenPath(PathBuf, OpenFrom)`、`CmdSave`、`CmdSaveAs`、`Picked(Option<PathBuf>)`、`Answer(ButtonId)`、`Loaded(req, Result<Loaded, CoreError>)`、`Progress(req, done, total)`、`Saved(req, Result<SaveOutcome, CoreError>)`、`TargetStat(FileStat)`（別名保存の保存先の存在確認）。
出力 `Effect`：`ShowPick(PickSpec)`、`ShowTask(TaskSpec, DialogTag)`、`SubmitLoad{req,path}`、`CancelLoad(req)`、`SubmitSave(SaveJob, req)`、`StatTarget(path)`、`ReplaceWithNew`、`ReplaceWithLoaded(Loaded, path)`、`ApplySaved{path, baseline, state_id, save_as: bool}`、`ShowError(CoreError, name)`、`SetNotice(Option<Notice>)`、`SignalOpened`（`OpenFrom::Perf` のとき、置き換え後の最初の描画の後）。

### 6.3 状態遷移の要点（contracts/core-fileio.md §5 の表が正）

```text
CmdOpen ──► ShowPick(open) ──Picked(None)──► 何もしない
                         └─Picked(p)──► 同じファイル? ─Yes─► 何もしない（FR-012）
                                                    └─No──► [loading あり→CancelLoad] SubmitLoad
Loaded(ok) ──► saving中? ─Yes─► pending_replace に保持（保存結果の確定後に再判定：A-012）
            └─No─► dirty? ─No─► ReplaceWithLoaded
                         └─Yes─► ShowTask(C-004) ─保存して閉じる─► 保存の流れ（then=Replace）─成功─► Replace
                                               │                                         └失敗・キャンセル─► 中止（S-21）
                                               ├─保存せずに閉じる─► Replace
                                               └─キャンセル─► 破棄
Loaded(err) ──► ShowError（今の文書は変えない。確認は出さない：A-008）
CmdSave ──► saving中? ─Yes─► save_again = true
         └─No─► plan_save ─NeedPath─► ShowPick(save) ─Picked(p)─► StatTarget(p) ─存在し自分以外─► C-005
                         │                                                    ├─フォルダ─► E-104(AlreadyExists)
                         │                                                    └─その他─► SubmitSave
                         └─Ready─► SubmitSave
Saved(ok Saved) ──► ApplySaved → save_again? → もう一度 CmdSave → pending_replace を再判定
Saved(ok ExternallyModified) ──► C-006 ─上書きする─► SubmitSave(expected None) ／ キャンセル─► 何もしない
Saved(err) ──► ShowError(E-104)、文書は未保存のまま、then=Replace なら中止（S-21）
```

## 7. ワーカー（ulide-app `workers.rs`、M-003 の部分集合：R-06）

| 型 | 内容 |
| -- | -- |
| `Job` | `Load { req, path, new_file_eol }` ／ `Save { req, job: SaveJob }` ／ `Stat { req, path }`（別名保存の保存先の存在確認）／ `Shutdown` |
| `Notify` | `Progress { req, done, total }` ／ `Loaded { req, result: Result<Loaded, CoreError> }` ／ `Saved { req, result: Result<SaveOutcome, CoreError>, state_id }` ／ `Stat { req, result: Result<FileStat, CoreError> }` |
| `Lane` | `Io`（この単位）／`Scan`（定義のみ、スレッドは単位 #8 まで作られない） |
| 取り消し | `Arc<AtomicBool>`。`load` が区切りで確認（R-04）。controller は `req` が `loading` と違う結果を捨てる |

## 8. 表示の状態（ulide-ui `shell.rs`）

| 項目 | 型 | 規則 |
| -- | -- | -- |
| `status_doc` | `StatusDoc { read_only: bool, dirty: bool, eol: &'static str, enc: &'static str }` | 前回と違う項目の矩形だけ無効化 |
| `notice` | `Option<Notice { id: MsgId, text: String, until: Option<Timer> }>` | I-002（%）・I-009 はタイマーなし、I-006 は 5 秒（`TimerId` 2） |
| `tab_label` | String | タブバーの 1 つのタブに描く表示名 |
| `title` | String | 変わったときだけ `Window::set_title` |

## 9. 測定用（`ULIDE_PERF_READY` があるときだけ）

| 名前 | 内容 |
| -- | -- |
| `ULIDE_PERF_OPEN` | 起動後に開くファイル（M-54）。`OpenFrom::Perf` で `CmdOpenPath` を投げる |
| `<READY>.opened` | 名前付きイベント。`OpenFrom::Perf` の読み込みで文書を置き換えた後、最初の `WM_PAINT` の `EndPaint` の直後に `SetEvent`（失敗・エラーのときは立てない） |
| EditorProbe の追加 | `doc`・`dialog`・`notice`（contracts/perf-cli.md §4） |
