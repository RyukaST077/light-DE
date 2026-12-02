# Contract: OS 抽象（ulide-platform の ui 部分）への追加：クリップボード・IME・フォーカス

単位 #1 の `contracts/platform-ui.md`、単位 #2 の `contracts/platform-ui-ext.md`、単位 #4 の `contracts/platform-ui-tabs.md` に **追加** する部分だけを書く。
後方互換：既存のメソッドは変えず、トレイトの新しいメソッドはデフォルト実装を持つ。

## 1. 型の追加（`ulide_platform::ui`）

```rust
pub struct Clause { pub range: std::ops::Range<usize>, pub target: bool }
pub struct Composition { pub text: String, pub clauses: Vec<Clause>, pub cursor: usize }
pub enum ImeEvent { Composition(Composition), Commit(String), End }

pub trait Clipboard {
    /// `CF_UNICODETEXT` が無ければ Ok(None)。最初の NUL まで、不正なサロゲートは U+FFFD。改行は変換しない（M-44）。
    fn get_text(&self) -> Result<Option<String>, PlatformError>;
    /// LF・CRLF を CRLF にそろえて置く（単独の CR はそのまま：M-44）。開けない → `Locked`、確保失敗 → `Internal`。
    fn set_text(&self, s: &str) -> Result<(), PlatformError>;
}

pub trait ImeControl {
    /// キャレットの矩形と、その行の本文の矩形（候補の除外範囲）。DIP、クライアント座標。変換中でなければ保持だけ。
    fn set_caret(&self, caret: RectDip, line: RectDip);
    /// 変換中なら確定させる。後回しの処理（ハンドラーから戻った後に実行。結果は `ime(Commit)` で届く）。
    fn complete(&self);
    /// 文字入力を受け付ける領域か。前回と同じ値なら何もしない。
    fn enable(&self, on: bool);
}
```

## 2. `Window` への追加（既定の実装付き）

| メソッド | 既定 | 契約 |
| -- | -- | -- |
| `clipboard(&self) -> &dyn Clipboard` | `NoClipboard`（get → Ok(None)、set → Err(Internal)） | 所有ウィンドウはこのウィンドウ。UI スレッドから同期で呼ぶ。開いたら必ず閉じる（パニック時を含む） |
| `ime(&self) -> &dyn ImeControl` | `NoIme`（何もしない） | §1 |

## 3. `WindowHandler` への追加（既定は何もしない）

```rust
fn ime(&mut self, win: &dyn Window, ev: ImeEvent) {}
/// IMR_QUERYCHARPOSITION：変換中の文字列のバイト位置 `byte` の文字の矩形（DIP、クライアント座標）。無ければ None。
/// 再整形してはならない（保持した整形結果を引くだけ：FR-027）。
fn ime_char_rect(&self, byte: usize) -> Option<RectDip> { None }
/// WM_SETFOCUS（true）／WM_KILLFOCUS（false）。false の前に、変換中なら platform が確定を済ませている。
fn focus_changed(&mut self, win: &dyn Window, focused: bool) {}
```

`KeyEvent.composing` は、platform-win32 が `WM_IME_STARTCOMPOSITION` 〜 `WM_IME_ENDCOMPOSITION` の間 true にする。

## 4. platform-win32 の処理順（M-021 §4.3・M-023・M-024 に対応）

| メッセージ | 処理 |
| -- | -- |
| `WM_IME_SETCONTEXT` | `lParam &= !ISC_SHOWUICOMPOSITIONWINDOW` → `DefWindowProcW` |
| `WM_IME_STARTCOMPOSITION` | `composing = true` → 保持したキャレットで `ImmSetCompositionWindow(CFS_POINT, キャレット左上)`・`ImmSetCandidateWindow(CFS_EXCLUDE, ptCurrentPos = キャレット左下, rcArea = 行の矩形)` → 0（既定処理に渡さない） |
| `WM_IME_COMPOSITION` | `GCS_RESULTSTR` → `ime(Commit)`。`GCS_COMPSTR` → `ime(Composition)`（UTF-16 → UTF-8 の位置変換、`last_comp` を更新）→ 位置合わせを再実行。負の値の項目は捨てる。0 を返す（`DefWindowProcW` に渡さない：二重入力の防止） |
| `WM_IME_ENDCOMPOSITION` | `composing = false`、`last_comp` を空に → `ime(End)` → 0 |
| `WM_IME_NOTIFY` | `DefWindowProcW` |
| `WM_IME_REQUEST` | `IMR_QUERYCHARPOSITION`：`dwCharPos`（UTF-16）→ `last_comp` で UTF-8 のバイト位置 → `ime_char_rect` → 物理ピクセル → `ClientToScreen` で `pt`、`cLineHeight`、`rcDocument`（クライアント全体のスクリーン座標）→ 1（答えが無ければ 0）。`IMR_RECONVERTSTRING` → 0。その他 → `DefWindowProcW` |
| `WM_LBUTTONDOWN`／`WM_RBUTTONDOWN`／`WM_MBUTTONDOWN`（各 `DBLCLK` を含む） | `composing` なら **ハンドラーを呼ぶ前に** `ImmNotifyIME(NI_COMPOSITIONSTR, CPS_COMPLETE)`（I-22、R-07）→ 既存の `mouse` |
| `WM_KILLFOCUS` | `composing` なら同上 → `focus_changed(false)` |
| `WM_SETFOCUS` | `focus_changed(true)` |
| 後回しの処理（`run_deferred`） | `ime_complete` の印があり `composing` なら `CPS_COMPLETE`（popup・close より前） |
| `WM_APP + 0x52`（`ULIDE_PERF_READY` があるときだけ） | `wParam` = 1：元の状態を保存して `ImmSetOpenStatus(true)`・`ImmSetConversionStatus(NATIVE|FULLSHAPE|ROMAN)`（← phase0 `ime_open`）。0：保存した状態に戻す。戻り値 1＝成功 |

- `ImmGetContext` は各処理の中で取り、`Drop` で `ImmReleaseContext`（← phase0 `ImeContext`）。NULL なら何もしない（IF-005 §4）。
- `set_caret` は DIP → 物理ピクセル（`round(v × dpi / 96)`）で保持し、`composing` のときだけ `ImmSetCompositionWindow`／`ImmSetCandidateWindow` を呼ぶ。
- `enable(on)`：`enabled` と違うときだけ `ImmAssociateContextEx(hwnd, HIMC::default(), if on { IACE_DEFAULT } else { 0 })`。

## 5. Fake（`fake` feature）への追加

- `FakeClipboard`：`text: RefCell<Option<String>>`、注入する失敗（`get_err`／`set_err: Option<ErrorKind>`）、呼び出しの記録（`set_calls`）。`set_text` は M-44 の変換を **しない**（受け取った文字列をそのまま記録：変換は platform-win32 の単体テストで確かめる）。
- `FakeIme`：`set_caret`・`complete`・`enable` の呼び出しを記録。
- `FakeWindow::clipboard()`／`ime()` はそれぞれを返す。
