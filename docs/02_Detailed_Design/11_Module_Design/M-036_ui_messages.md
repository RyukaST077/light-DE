# M-036 ui_messages

← SCR-005、SCR-006、SCR-007、SCR-008、SCR-009、SCR-010、SCR-011、SCR-012、SCR-013、SCR-014、SCR-018、SCR-019、SCR-001（ステータスバー）、FNC-003、FNC-006、FNC-007、FNC-009、FNC-013、FNC-014、FNC-022、FNC-025、FNC-026、FNC-027、FNC-028、FNC-029、FNC-032、FNC-035、FR-009 ／ 画面 → [00_Screen_Common](../07_Screen_Design/00_Screen_Common.md) §3.2（メッセージ一覧・原因文・名前の理由）、§3.13 ／ IF → [00_Interface_Common](../08_Interface_Design/00_Interface_Common.md) §2.3 ／ → M-025、M-029、M-002

## 1. 概要
利用者に見せる文言を一か所に集める（03 §10.2「文言は ui が型から決める」）。
- 07 共通 §3.2.2 の全メッセージ（C-／E-／W-／I-）の ID、文言、表示方式、既定ボタン
- `CoreError` と操作の種類から E- メッセージ ID と原因文（§3.2.3）を決める変換
- 文言に埋め込む値（ファイル名・パス）の表示用の整形（制御文字のエスケープ：仮置き S-13）

## 2. パッケージ/配置
- **Package**: `ulide-ui`
- **File**: `crates/ui/src/messages.rs`（文言の表は `crates/ui/src/messages/ja.rs`）

## 3. 依存関係
- `ulide_core::CoreError`、`ulide_platform::ErrorKind`
- 文言は日本語のみ（07 共通 §3.11）。

## 4. 公開メソッド/関数定義
### 4.1 `MessageId` と表示方式
| 区分 | ID | 表示方式（M-025／M-029） |
| -- | -- | -- |
| 確認 | C-001、C-002、C-003、C-004、C-005、C-006、C-007、C-008、C-009 | TaskDialog（`TaskDialogSpec`） |
| 確認（バー） | C-010 | ConflictBar（M-033） |
| エラー | E-101、E-102、E-103、E-104、E-201、E-202、E-203、E-301、E-302、E-401、E-402、E-901 | TaskDialog（エラーアイコン、［OK］のみ）：SCR-018 |
| 警告 | W-001、W-002、W-101、W-102、W-103、W-104、W-201 | ステータスバー（消えない：仮置き S-02） |
| 情報 | I-001、I-002、I-003、I-004、I-005、I-006、I-007、I-008、I-009、I-301 | ステータスバー（5 秒：仮置き S-03。I-002・I-009 は完了まで）、I-003・I-005 は SCR-002 内、I-004 は SCR-003 内、I-301 はターミナルの最終行 |

- 文言・ボタン・既定ボタンは 07 共通 §3.2.2 の表の文字どおりとする（本書に再掲しない。変更は 07 を正とし、`ja.rs` を合わせる）。

### 4.2 `error_message`
#### 引数
| 引数名 | 型 | 必須 | 説明 |
| -- | -- | -- | -- |
| op | `Operation` | 〇 | 失敗した操作 |
| err | `&CoreError` | 〇 | エラー |
| subject | `Option<&Path>` | - | 対象（{name}・{path}） |

#### 返り値
| 型 | 説明 |
| -- | -- |
| `Message` | ID・埋め込み値・詳細（コード・kind・OS エラー） |

#### 処理フロー（変換表）
| Operation | CoreError | MessageId |
| -- | -- | -- |
| `Open` | `InvalidEncoding` | E-101 |
| `Open` | `TooLarge { size }` | E-102（{size} を 3 桁区切り） |
| `Open` | `Platform(_)` | E-103 |
| `Save`／`SaveAs` | すべて（`Cancelled` を除く） | E-104（バックアップは作らなくなったため補足は発生しない：PO 判断 2026-11-29、IF-009 §5） |
| `OpenFolder` | `Platform(_)` | E-201 |
| `CreateFile`／`CreateFolder`／`Rename` | `InvalidName(reason)` | E-202（{名前の理由}＝§4.3） |
| `CreateFile`／`CreateFolder`／`Rename`／`Delete` | `Platform(_)` | E-203（{作成／名前変更／削除}を操作から） |
| `SpawnShell` | `Platform(kind=Spawn \| Internal)` | E-301 |
| `ApplySettings` | `InvalidSetting { field, range }` | E-401（項目名と許容範囲は SCR-004 §4.1） |
| `SaveSettings` | すべて | E-402 |
| すべて | `Internal` | E-901 |

- `Cancelled` は表示しない（`None` を返す）。
- 原因文 {cause} は `ErrorKind` から 07 共通 §3.2.3 の表で決める（NotFound、PermissionDenied、Locked、DiskFull、InvalidName、AlreadyExists、Spawn、Internal、Io／その他）。Io は `code` を 8 桁 16 進で埋め込む。

### 4.3 `name_reason_text`
| NameReason（BRL-009） | 文言 |
| -- | -- |
| `Empty`、`InvalidChar`、`Reserved`、`TrailingDotOrSpace`、`Duplicate` | 07 共通 §3.2.4 の 5 行 |
- 制御文字を含む場合も `InvalidChar` とする（BRL-009 2）。

### 4.4 `display_name` ／ `display_path`
- 文言に埋め込むファイル名・パスの C0／C1 制御文字と双方向制御文字（U+202A〜202E、U+2066〜2069）を `\u{XXXX}` に置き換える（仮置き S-13）。`\\?\` プレフィックスは除く（08 共通 §2.4）。
- ファイルの内容は埋め込まない（07 共通 §3.2.1、FR-009）。

### 4.5 `TaskDialogSpec`
- C-／E- メッセージから M-025 に渡す仕様を作る：主文、補足（Content）、詳細（ExpandedInformation：E- は `コード: E-xxx ／ 種別: {kind} ／ OS エラー: 0x{code}`）、アイコン（警告／エラー／情報）、ボタン（表示名・アクセスキー・戻り値）、既定ボタン、Esc で返す値（C-003 は「後で確認する」：仮置き S-43）。
- C-001 の未保存タブの一覧は最大 10 件、超過は「ほか {n} 件」。C-002・C-009 の子プロセス名は最大 3 件（仮置き S-40）。

## 5. 内部構造
```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MessageId { C001, C002, /* … */ C010, E101, E102, E103, E104, E201, E202, E203, E301, E302, E401, E402, E901,
                     W001, W002, W101, W102, W103, W104, W201,
                     I001, I002, I003, I004, I005, I006, I007, I008, I009, I301 }
pub enum Display { Dialog, Bar, Status { sticky: bool }, InOverlay, TerminalLine }
pub struct Message { pub id: MessageId, pub args: Vec<(&'static str, String)>, pub detail: Option<String> }
pub enum Operation { Open, Save, SaveAs, OpenFolder, CreateFile, CreateFolder, Rename, Delete,
                     SpawnShell, ApplySettings, SaveSettings, Restore, Snapshot }
```
- `Message::text()` は `{name}` 等の差し込みを行い、未定義の差し込みは空文字にする。

- 単位 #20 の注記（specs/020-terminal-window、contracts/launch.md §3）：
  - **E-302**（新しいターミナルウィンドウを開けない）：`e302_task(kind, code)` が M-025 に渡す仕様を作る。主文「新しいターミナルウィンドウを開けませんでした。」、補足に原因文（§4.2 の {cause}。起動の失敗は `Spawn`）、詳細に `コード: E-302 ／ 種別: {kind} ／ OS エラー: 0x{code}`、［OK］だけ。作業フォルダ・コマンドは載せない。`Operation` の変換表には載せず、app が起動の失敗（`PlatformError` の `kind`・`code`）から直接作る（M-002 §4.6）。ダイアログの tag は `LAUNCH_ERROR_TAG = 21`（既存の 16〜20 と重ならない。E-301 と同じく、OK を押した後の処理は無い）。
  - `term_window_title(front, folder)`：専用ウィンドウのタイトル。「{番号}: {シェル} — {フォルダ名} — ターミナル — Ultra Lightweight IDE」。フォルダ名が取れないときはその区切りを省き、ターミナルが 1 つも無いときは「ターミナル — Ultra Lightweight IDE」。表示する名前の制御文字は §4.4 と同じ置き換え。ドライブの直下（`C:\`）はパスをそのまま使う。
  - `TERM_WINDOW_MENU_LABELS`：専用ウィンドウのメニューバーの見出し（［ターミナル(T)］の 1 つだけ）。

## 6. エラーハンドリング
- 変換表に無い組み合わせは E-901 にする（落とさない）。単体テストで `Operation × ErrorKind` の全組み合わせが何らかの ID になることを確認する。
- `Restore` の失敗は W-104、`Snapshot` の失敗は W-104（SCR-007 §5、TBL-003 §4）。
