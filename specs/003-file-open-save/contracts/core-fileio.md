# Contract: ファイルの判定・保存の API と表駆動テストの正（M-009、M-010 の部分集合、FileFlow）

SC-005（BRL-001／002／003 の決定表の全列）と FR-026 の正。各表の 1 行を 1 ケース以上のテストにする。
テストは `crates/core/src/fileio.rs`・`tabs.rs` の `#[cfg(test)]`（`FakeFs`）、`crates/platform-win32/src/fs/atomic.rs` の `#[cfg(test)]`（`ScriptedSteps`）、`crates/app/src/file_flow.rs` の `#[cfg(test)]`。

## 1. 公開 API（ulide-core）

```rust
// error.rs（00_Module_Common §1.3 の部分集合、手書き：M-02）
pub enum CoreError { Platform(PlatformError), TooLarge { size: u64 }, InvalidEncoding, Conflict, Cancelled, Internal }

// fileio.rs（M-009）
pub const OPEN_SIZE_LIMIT: u64 = 50_000_000;                 // BRL-008（10 進）
pub struct Loaded { pub buffer: Buffer, pub read_only: bool, pub baseline: Baseline, pub final_path: PathBuf }
pub fn load(fs: &dyn FsOps, path: &Path, new_file_eol: Eol,
            progress: &dyn Fn(u64, u64), cancel: &AtomicBool) -> Result<Loaded, CoreError>;
pub fn count_eols(bytes: &[u8]) -> (usize /*lf*/, usize /*crlf*/);   // 単独の CR は数えない
pub enum SaveTarget { Overwrite, SaveAs(PathBuf) }
pub enum SaveDecision { NeedPath, Ready(SaveJob) }
pub struct SaveJob { pub path: PathBuf, pub snapshot: BufferSnapshot, pub state_id: u64, pub expected: Option<Baseline> }
pub fn plan_save(tab: &mut Tab, target: SaveTarget, check_external: bool) -> SaveDecision; // Ready の前に editor.undo.seal()
pub fn save(fs: &dyn FsOps, job: &SaveJob) -> Result<SaveOutcome, CoreError>;           // to_bytes → write_atomic

// tabs.rs（M-010 の部分集合：data-model §4）
pub struct UntitledCounter { next: u32 }
impl UntitledCounter { pub fn new() -> Self; pub fn take(&mut self) -> u32; }
pub struct Tab { pub path, pub final_path, pub untitled_no, pub editor, pub baseline, pub saved_state }
impl Tab {
    pub fn new_untitled(no: u32, new_eol: Eol) -> Tab;
    pub fn from_loaded(path: PathBuf, l: Loaded) -> Tab;
    pub fn on_saved(&mut self, path: PathBuf, baseline: Baseline, state_id: u64, save_as: bool);
    pub fn display(&self) -> TabDisplay;   // name, is_dirty, is_pristine, read_only, title, encoding_label, eol_label
}

// editor.rs（単位 #2 への追加）
impl EditorState { pub fn from_loaded(buffer: Buffer, read_only: bool) -> EditorState; }
// undo.rs（単位 #2 への追加）
impl UndoHistory { pub fn state_id(&self) -> u64; }
// buffer.rs（単位 #2 への追加）
impl Buffer { pub fn bom(&self) -> bool; }
impl BufferSnapshot { pub fn to_bytes(&self) -> Vec<u8>; }
```

## 2. BRL-001：開く可否（`load` × `FakeFs`）

| # | FakeFs の設定 | 期待 | 根拠 |
| -- | -- | -- | -- |
| L01 | 存在しない | `Platform(NotFound)` | C1、E-103 |
| L02 | 読み取り拒否 | `Platform(PermissionDenied)` | C1 |
| L03 | ロック中 | `Platform(Locked)` | C1 |
| L04 | フォルダ | `Platform(InvalidName)` | C1 |
| L05 | 読み取り拒否 かつ 60,000,000 バイト | `Platform(PermissionDenied)`（サイズより先） | 判定順 |
| L06 | 50,000,001 バイト | `TooLarge { size: 50_000_001 }`（stat でサイズ） | C2、AC-025 |
| L07 | 50,000,000 バイトの ASCII | 開く | 境界、AC-025 |
| L08 | Shift_JIS の「日本語」（`93 FA 96 7B 8C EA`） | `InvalidEncoding` | C3、AC-023 |
| L09 | `MZ` で始まり NUL を含む | `InvalidEncoding` | C3、AC-023 |
| L10 | 正しい UTF-8 だが途中に 0x00 | `InvalidEncoding` | ASM-035 |
| L11 | 不完全な UTF-8 で終わる（`E3 81`） | `InvalidEncoding` | C3 |
| L12 | 過長符号化（`C0 AF`）・サロゲート（`ED A0 80`） | `InvalidEncoding` | C3 |
| L13 | 0 バイト | 開く、`bom=false`、内容空、`new_eol`＝設定値 | AC-024 |
| L14 | `EF BB BF` だけ | 開く、`bom=true`、内容空 | Edge |
| L15 | `EF BB BF` ＋「あ\n」 | `bom=true`、内容「あ\n」 | AC-045 |
| L16 | 読み取り専用属性 | 開く、`read_only=true` | C4、AC-027 |
| L17 | 書き込みで開けない（ACL） | 開く、`read_only=true` | C4、I-19 |
| L18 | 通常 | 開く、`read_only=false`、`baseline`・`final_path` は FakeFs の値 | C5 |
| L19 | `cancel` が立っている | `Cancelled` | M-003 |
| L20 | 1,500,000 バイト | `progress` が 1 MiB ごとに呼ばれる（≥ 1 回）。1,000,000 バイトでは呼ばれない | I-002 |

## 3. BRL-002：改行・BOM の維持（`count_eols`、`from_loaded`、`to_bytes`）

| # | 内容（開いたとき） | 操作 | 期待 | 根拠 |
| -- | -- | -- | -- | -- |
| N01 | `a\nb\nc\nd\r\n`（LF 3、CRLF 1） | `new_eol` | LF | C1、AC-046 |
| N02 | `a\r\nb\r\nc\n` | `new_eol` | CRLF | C2 |
| N03 | `a\nb\r\n`（同数） | `new_eol`（設定 LF ／ CRLF） | 設定値 LF ／ CRLF | C3、AC-048 |
| N04 | `abc`（改行なし） | `new_eol`（設定 CRLF） | CRLF | C3 |
| N05 | 新規 | `new_eol`（設定 LF ／ CRLF） | LF ／ CRLF | BRL-002 4、AC-047 |
| N06 | `a\rb\n` | `count_eols` | (1, 0)（単独 CR は数えない） | Edge |
| N07 | `\r\n` で始まる・`\r` で終わる | `count_eols` | (0,1) ／ (0,0) | 境界 |
| N08 | BOM ＋ `x\r\ny\r\n` | 1 行目を `z` に変えて `to_bytes` | `EF BB BF z \r\n y \r\n` | AC-045 |
| N09 | BOM なし `x\ny\n` | 同上 | `z\ny\n`（BOM なし） | AC-045 |
| N10 | `a\nb\nc\nd\r\n` | 末尾で Newline ＋「e」→ `to_bytes` | `a\nb\nc\nd\r\ne`＋（末尾の改行は Newline の位置に LF） | AC-046 |
| N11 | 任意の内容（BOM 有無・LF・CRLF・混在・単独 CR・制御文字・絵文字） | 編集なしで `to_bytes` | 開いたときのバイト列と完全一致（性質テスト：100 例） | SC-006 |
| N12 | 新規・2 行入力 | `to_bytes`（設定 LF ／ CRLF） | `a\nb` ／ `a\r\nb`、BOM なし | AC-047 |

## 4. BRL-003：保存の安全性（`atomic_save` × `ScriptedSteps`、platform-win32 内）

`ScriptedSteps` はメモリ上の「フォルダ」（名前 → 内容・属性）を持ち、指定した段階で指定したエラーを返す。各ケースの後に **不変条件**：保存先の名前の内容が「保存前」か「保存後」のどちらかに完全一致、`.tmp-*` が残っていない（削除が失敗する設定のケースを除く）。

| # | 状況 | 期待 | 根拠 |
| -- | -- | -- | -- |
| S01 | 既存あり・すべて成功 | `Saved(新 baseline)`、内容＝保存後、`.bak-*` なし、属性・作成日時は元のまま | IF-009 §3.3 |
| S02 | 既存なし・成功 | `MoveFileExW` 経路で作成 | §3.3 手順 5 |
| S03 | `expected` あり・現在の値が違う | `ExternallyModified`、何も書かない（一時ファイルも作らない） | ASM-109、A-004 |
| S04 | `expected` あり・保存先が存在しない | 新規として作成（比べない） | FR-022 |
| S05 | 一時ファイルの作成が `ERROR_ACCESS_DENIED` | `PermissionDenied`、直接上書きしない、内容＝保存前 | I-17、AC-043 |
| S06 | 一時ファイル名が 2 回衝突 → 3 回目で成功 | 成功 | M-028 §4.3 の 3 |
| S07 | 一時ファイル名が 3 回とも衝突 | `AlreadyExists`、内容＝保存前 | 同上 |
| S08 | 書き込みが `ERROR_DISK_FULL` | `DiskFull`、一時ファイル削除、内容＝保存前 | AC-043、A-006 |
| S09 | `FlushFileBuffers` 失敗 | `Io`、一時ファイル削除、内容＝保存前 | §5 |
| S10 | 置換（`MoveFileExW`）が共有違反 | `Locked`、一時ファイル削除、内容＝保存前 | §5（PO 判断 2026-11-29） |
| S11 | 置換（`MoveFileExW`）がアクセス拒否 | `PermissionDenied`、一時ファイル削除、内容＝保存前 | §5 |
| S12 | 属性・作成日時・DACL の引き継ぎが失敗 | `Saved`（成功扱い） | §3.3 手順 5 |
| S13 | 保存先が読み取り専用 | `PermissionDenied`、内容＝保存前 | §5、I-19 |
| S14 | 成功後に `.bak-*` が無い | バックアップを作らない（`PlatformError.backup` は常に `None`） | §3.3 手順 5（PO 判断 2026-11-29） |
| S15 | 一時ファイルの削除自体が失敗（S08 の後） | 元のエラー（`DiskFull`）を返す、`.tmp-*` は残る | §5 |
| S16 | 保存先のフォルダが無い | `NotFound`、フォルダを作らない | §3.3 手順 5 |
| S17 | 各段階の直後でプロセスが止まった（段階ごとに打ち切る） | どの打ち切り点でも、保存先の名前の内容は保存前 or 保存後（無い・途中・空にならない） | BRL-003、AC-044 |

## 5. plan_save と FileFlow（`file_flow.rs`、FakeDialogs・FakeWorkers）

### 5.1 plan_save

| # | Tab | target | 期待 |
| -- | -- | -- | -- |
| P01 | 新規 | Overwrite | `NeedPath` |
| P02 | 読み取り専用 | Overwrite | `NeedPath`（M-21） |
| P03 | パスあり | Overwrite | `Ready { expected: Some(baseline) }`、`undo` が seal 済み |
| P04 | 任意 | SaveAs(p) | `Ready { path: p, expected: None }` |
| P05 | パスあり | Overwrite、`check_external=false`（C-006 で上書き） | `Ready { expected: None }` |

### 5.2 FileFlow（入力の列 → 出力の列。`Effect` の順序まで比べる）

| # | 前提 | 入力の列 | 期待（Effect と結果） | 根拠 |
| -- | -- | -- | -- | -- |
| F01 | 無題-1（未編集） | CmdOpen → Picked(p) → Loaded(ok) | ShowPick → SubmitLoad → ReplaceWithLoaded（確認なし） | S-04 |
| F02 | 任意 | CmdOpen → Picked(None) | ShowPick のみ、状態不変 | FR-003 |
| F03 | 文書のパス＝p（大小文字違い） | CmdOpenPath(p) | 何もしない | FR-012 |
| F04 | dirty | CmdOpenPath(p) → Loaded(ok) → Answer(キャンセル) | SubmitLoad → ShowTask(C-004) → 何もしない（読み込み結果を捨てる） | A-008 |
| F05 | dirty | … → Answer(保存せずに閉じる) | ReplaceWithLoaded | FR-011 |
| F06 | dirty・パスあり | … → Answer(保存して閉じる) → Saved(ok) | SubmitSave → ApplySaved → ReplaceWithLoaded | FR-011 |
| F07 | dirty・新規 | … → Answer(保存して閉じる) → Picked(None) | ShowPick(save) → 置き換え中止、読み込み結果を捨てる | S-21 |
| F08 | dirty・パスあり | … → Answer(保存して閉じる) → Saved(err) | ShowError(E-104) → 置き換え中止 | S-21、FR-020 |
| F09 | dirty | CmdOpenPath(p) → Loaded(err InvalidEncoding) | ShowError(E-101)。C-004 は出ない | A-008 |
| F10 | 読み込み中(req=1) | CmdOpenPath(q) | CancelLoad(1) → SubmitLoad(req=2)。後から届いた Loaded(1) は捨てる | FR-014 |
| F11 | 読み込み中 | CmdNew | CancelLoad → ReplaceWithNew（未保存なら C-004） | FR-014、A-009 |
| F12 | 未編集 or 保存済み | CmdNew | ReplaceWithNew（無題-(n+1)） | A-009 |
| F13 | 保存中 | CmdSave ×3 → Saved(ok) | SubmitSave は完了後に 1 回だけ追加 | A-011 |
| F14 | 保存中 | CmdOpenPath(p) → Loaded(ok) → Saved(ok, dirty でなくなった) | Loaded は保存の確定まで保持 → 確定後 ReplaceWithLoaded（確認なし） | A-012 |
| F15 | 保存中 | 同上で Saved(err) | ShowError(E-104) → 文書は dirty → ShowTask(C-004) | A-012 |
| F16 | パスあり | CmdSave → Saved(ExternallyModified) → Answer(キャンセル) | ShowTask(C-006) → 何もしない | A-004 |
| F17 | 同上 | … → Answer(上書きする) | SubmitSave(expected None) | A-004 |
| F18 | 任意 | CmdSaveAs → Picked(p) → TargetStat(存在・自分以外) → Answer(キャンセル) | ShowTask(C-005) → 何もしない | AC-042 |
| F19 | 同上 | … → Answer(上書きする) → Saved(ok) | SubmitSave → ApplySaved(save_as=true、read_only 解除) | AC-042、FR-018 |
| F20 | パス＝p | CmdSaveAs → Picked(P（大小文字違い）) → TargetStat(存在) | C-005 を出さず SubmitSave | SCR-009 §4 |
| F21 | 任意 | CmdSaveAs → Picked(p) → TargetStat(フォルダ) | ShowError(E-104 AlreadyExists) | SCR-009 §4 |
| F22 | 読み込み 1.5 MB | Progress(1 MiB/1.5 MB) | SetNotice(I-002 69%)。完了で SetNotice(None) | I-002 |
| F23 | 1.5 MB の文書 | CmdSave | SetNotice(I-009) → Saved → SetNotice(None) | I-009 |
| F24 | OpenFrom::Perf | CmdOpenPath(p, Perf) → Loaded(ok) | ReplaceWithLoaded → SignalOpened | M-54 |
