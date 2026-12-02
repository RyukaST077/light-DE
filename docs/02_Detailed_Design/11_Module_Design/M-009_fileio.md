# M-009 fileio

← FNC-013、FNC-014、FNC-015、FNC-028、FNC-036、FR-016〜020、FR-032〜037、FR-068、BRL-001、BRL-002、BRL-003、BRL-008、EX-010、EX-011、EX-014、EX-015、EX-035、ADR-009、ASM-109、IF-009、SCR-001、SCR-011、SCR-017、SCR-018、TBL-001、TBL-002、TBL-003 ／ → [M-004 buffer](M-004_buffer.md)、[M-010 tabs](M-010_tabs.md)、[M-013 settings](M-013_settings.md)、[M-014 recovery](M-014_recovery.md)、[M-020 platform](M-020_platform.md)、[M-028 win32_fs](M-028_win32_fs.md)

## 1. 概要
ファイルを開く・保存する処理の **判定ロジック**（OS 非依存）。開く可否（BRL-001）、BOM・改行の維持（BRL-002）、保存前の外部変更の確認（ASM-109）を実装し、実際の読み書きは `platform` の `FsOps`（IF-009：M-028）に任せる。原子的置換（BRL-003、ADR-009）は `FsOps::write_atomic` が保証する。IDE データ領域のファイル（TBL-001〜003）の書き込みも同じ関数を使う。ファイルを開く操作で実行・関連付け起動を行わない（FR-068）。すべてワーカー上で実行する（M-003）。

## 2. パッケージ/配置
- **Package**：`ulide-core`
- **File**：`crates/core/src/fileio.rs`

## 3. 依存関係 (Dependencies)
- `ulide_platform::FsOps`（M-020）：`read_file`（内容・読み取り専用・基準値・最終パスを `FileRead` で返す。進捗はコールバック）、`write_atomic`、`stat`。トレイトの正確な形は M-020 で定義する
- `buffer::{Buffer, BufferSnapshot, Eol}`（M-004）

## 4. 公開メソッド/関数定義
### 4.1 load
#### 概要
ファイルを開き、BRL-001 の決定表で判定してバッファを作る（`file.open_path`、競合の再読み込み、外部変更の自動再読み込み）。
#### 引数 (Arguments)
| 引数名 | 型 | 必須 | 説明 |
| -- | -- | -- | -- |
| fs | `&dyn FsOps` | 〇 | |
| path | `&Path` | 〇 | 開くファイル |
| new_file_eol | `Eol` | 〇 | 設定値（BRL-002 C3 用） |
| progress | `&mut dyn FnMut(u64, u64)` | 〇 | 読み込み済みバイト数・総バイト数（1 MB 超のとき 1 MiB ごとに I-002 を更新） |
| cancel | `&AtomicBool` | 〇 | タブが閉じられた等で中断 |
#### 返り値 (Return Values)
| 型 | 説明 |
| -- | -- |
| `Result<Loaded, CoreError>` | `Loaded { buffer, read_only, baseline, final_path }` |
| error | `Platform(kind=NotFound/PermissionDenied/Locked/Io)`（BRL-001 C1、E-103）、`TooLarge { size }`（C2、E-102）、`InvalidEncoding`（C3、E-101） |
#### 処理フロー/ロジック（BRL-001 の判定順）
1. **C1**：`fs.read_file(path, LIMIT, progress)` が失敗 → そのエラー。
2. **C2**：`size > 50_000_000`（10 進：BRL-008）→ `TooLarge`。読み込む前に判定する。
3. 全体を読み込む（1 MiB ずつ。読み込み中にサイズが変わったら最初からやり直し、3 回で `Io`：IF-009 §3.2）。
4. **C3**：先頭が `EF BB BF` なら `bom=true` として除く。残りを `std::str::from_utf8` で検証し、`memchr(0)` で NUL を探す。不正・NUL ありなら `InvalidEncoding`。空ファイル（0 バイト）は BOM なしの UTF-8 として開く。
5. 改行を数える：`\r\n` → CRLF、それ以外の `\n` → LF（`memchr` で `\n` を探し直前のバイトを見る）。
6. `Buffer::from_loaded(text, bom, lf, crlf, new_file_eol)`（新しい改行は BRL-002 の決定表：M-004 §4.1）。
7. **C4／C5**：`read_file` が返した読み取り専用の判定（属性、または書き込み用に開けない：仮置き I-19）をそのまま `read_only` にする。

- 実装の注記（単位 #3）：NUL の検査と改行の集計は `std` だけで行う（`memchr` は使わない：R-04、A-013）。`TooLarge { size }` のサイズは `fs.stat` で取る。

### 4.2 plan_save

競合または保持後のタブを上書きするときは `NeedConfirmExternal` を返す。C-006 への応答が承認の場合に上書きを依頼する。
#### 概要
保存の手順を決める（UI スレッド。M-010 の `save_plan` から呼ぶ）。
#### 引数 (Arguments)
| 引数名 | 型 | 必須 | 説明 |
| -- | -- | -- | -- |
| tab | `&TabMeta` | 〇 | パス・基準値・状態（BRL-004）・「次の保存で上書き確認」の印 |
| target | `SaveTarget` | 〇 | `Overwrite`（上書き保存）／`SaveAs(path)`（SCR-017 で選んだパス） |
#### 返り値 (Return Values)
| 型 | 説明 |
| -- | -- |
| `SaveDecision` | `NeedPath`（新規タブ：SCR-017）、`NeedConfirmExternal`（競合を保持した後：SCR-011）、`Ready(SaveJob)` |
#### 処理フロー/ロジック
1. 読み取り専用のタブで `Overwrite` → `NeedPath`（上書きはせず、名前を付けて保存へ回す）（仮置き M-21: FR-020 は読み取り専用のタブの別名保存を認めている。Ctrl+S で何も起きないより、保存できる唯一の手段へ案内する方が分かりやすい）。
2. パスが無い（新規タブ）で `Overwrite` → `NeedPath`。
3. `confirm_on_save` の印がある → `NeedConfirmExternal`。
4. それ以外 → `Ready(SaveJob { path, snapshot, expected })`。`expected` は上書き保存なら基準値、`SaveAs` と「ディスク上に無し」状態なら `None`（存在確認だけを行う）。

### 4.3 save
#### 概要
ワーカー上で保存する。
#### 引数 (Arguments)
| 引数名 | 型 | 必須 | 説明 |
| -- | -- | -- | -- |
| fs | `&dyn FsOps` | 〇 | |
| job | `SaveJob` | 〇 | パス、`BufferSnapshot`、`expected` |
#### 返り値 (Return Values)
| 型 | 説明 |
| -- | -- |
| `Result<Baseline, CoreError>` | 新しい基準値（更新日時・サイズ）。`Conflict`：保存直前の値が `expected` と違う（書いていない → SCR-011：ASM-109）。`Platform(...)`：E-104 |
#### 処理フロー/ロジック
1. `bytes = snapshot.to_bytes()`（BOM と既存の改行を維持：BRL-002 1〜2）。
2. `fs.write_atomic(path, &bytes, expected)`：IF-009 §3.3 の手順（リンクの解決、外部変更の確認、一時ファイル、`FlushFileBuffers`、置換）。外部変更があれば何も書かずに `Conflict` を返す。
3. 成功したら基準値を返す。

### 4.4 write_data_file / read_data_file
#### 概要
IDE データ領域のファイル（TBL-001、TBL-002、TBL-003）用。`write_data_file(fs, path, bytes)` は `write_atomic(path, bytes, None)`。`read_data_file(fs, path, limit)` は `limit`（TBL ごとのサイズ上限：00_Data_Common §3.3）を超えたら `Format` を返す。

## 5. 内部構造 (Struct/Member)
```rust
pub const OPEN_SIZE_LIMIT: u64 = 50_000_000;     // BRL-008（10 進）

pub struct Loaded {
    pub buffer: Buffer,
    pub read_only: bool,
    pub baseline: Baseline,
    pub final_path: PathBuf,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Baseline { pub mtime: u64 /* FILETIME */, pub size: u64 }

pub enum SaveTarget { Overwrite, SaveAs(PathBuf) }

pub enum SaveDecision { NeedPath, NeedConfirmExternal, Ready(SaveJob) }

pub struct SaveJob {
    pub path: PathBuf,
    pub snapshot: BufferSnapshot,
    pub expected: Option<Baseline>,   // None = 外部変更の確認をしない
}
```

## 6. エラーハンドリング
| 状況 | 返すエラー | 画面 |
| -- | -- | -- |
| 開けない（権限・ロック・無い） | `Platform(kind)` | E-103（EX-015） |
| 50 MB 超 | `TooLarge { size }` | E-102（EX-014） |
| UTF-8 でない・NUL | `InvalidEncoding` | E-101（EX-010） |
| 保存直前の外部変更 | `Conflict` | SCR-011（C-006） |
| 保存の失敗 | `Platform(kind)` | E-104（EX-011）。元のファイルは保存前のまま（BRL-003） |
| 中断（`cancel`） | `Cancelled` | 表示しない |

## 改訂履歴
| バージョン | 日付 | 変更内容 | 承認者 |
| -- | -- | -- | -- |
| 1.1 | 2026-11-28 | 単位 #3（003-file-open-save）の実装に合わせて注記（NUL・改行の集計は std で行う R-04・A-013、TooLarge のサイズは stat） | — |
