# M-024 win32_clipboard

← FNC-017、FNC-031、SCR-001、IF-003、FR-023、FR-056、仮置き I-03、I-11 ／ → [M-020](M-020_platform.md)、M-030、M-032、M-033

## 1. 概要
IF-003 のクリップボード（`CF_UNICODETEXT`）を実装する（`Clipboard` トレイト）。開けない場合はエラーを返すが、呼び出し側は利用者に表示しない（IF-003 §5）。

## 2. パッケージ/配置
- **Package**：`ulide-platform-win32`
- **File**：`crates/platform-win32/src/clipboard.rs`

## 3. 依存関係 (Dependencies)
- `windows`（`Win32_System_DataExchange`、`Win32_System_Memory`、`Win32_System_Ole`（`CF_UNICODETEXT`））
- M-021（`HWND`：所有ウィンドウ）

## 4. 公開メソッド/関数定義
### 4.1 `set_text`
#### 概要
文字列をクリップボードへ置く（コピー・切り取り）。
#### 引数
| 引数名 | 型 | 必須 | 説明 |
| -- | -- | -- | -- |
| text | `&str` | 〇 | 置く文字列（UTF-8） |
#### 返り値
| 型 | 説明 |
| -- | -- |
| `Result<(), PlatformError>` | 失敗時は呼び出し側が何もしない（切り取りなら削除しない：IF-003 §3） |
#### 処理フロー
1. LF・CRLF を CRLF にそろえながら UTF-16 に変換し、末尾に NUL を付ける（仮置き M-44: I-11 の変換を、呼び出し元ごとに書かずこの関数に集める。CR 単独はそのまま）。
2. `GlobalAlloc(GMEM_MOVEABLE, バイト数)` → `GlobalLock` → コピー → `GlobalUnlock`。
3. `open_with_retry()` → `EmptyClipboard` → `SetClipboardData(CF_UNICODETEXT, hmem)`（成功したらメモリの所有権は OS へ移る。失敗したら `GlobalFree`）→ `CloseClipboard`。

### 4.2 `get_text`
#### 返り値
| 型 | 説明 |
| -- | -- |
| `Result<Option<String>, PlatformError>` | テキストが無ければ `None` |
#### 処理フロー
1. `IsClipboardFormatAvailable(CF_UNICODETEXT)` が偽なら `Ok(None)`。
2. `open_with_retry()` → `GetClipboardData` → `GlobalLock` → `GlobalSize` の範囲内で最初の NUL までを読む → `GlobalUnlock` → `CloseClipboard`。
3. UTF-16 → UTF-8（対になっていないサロゲートは U+FFFD）。改行は変換せずに返す（貼り付け先ごとの変換は呼び出し側：エディタは BRL-002 の改行、1 行入力は最初の改行まで、ターミナルは CR：IF-003 §4、IF-001 §3.2）。

### 4.3 `open_with_retry`（内部）
- `OpenClipboard(hwnd)` を最大 3 回、失敗したら `Sleep(10)` を挟む（I-03）。3 回とも失敗したら `Locked`（code は `GetLastError`）。
- 開いている間は `ClipboardGuard` が保持し、`Drop` で必ず `CloseClipboard`（パニック時を含む：IF-003 §5）。

## 5. 内部構造 (Struct/Member)
```rust
pub struct Win32Clipboard { hwnd: HWND }

struct ClipboardGuard;               // Drop で CloseClipboard
impl Drop for ClipboardGuard { fn drop(&mut self) { unsafe { let _ = CloseClipboard(); } } }

pub(crate) fn to_crlf_utf16(s: &str) -> Vec<u16>;   // 単体テスト対象（LF / CRLF / CR / 混在）
```

## 6. エラーハンドリング
- 開けない：`Locked`。メモリ確保の失敗：`Internal`（TBL-004 に WARN。1 分以内の同じ記録は抑止：TBL-004）。
- テキストが無い：エラーではなく `None`。
