# M-023 win32_ime

← FNC-023、SCR-001、SCR-002、SCR-003、IF-005、FR-039、FR-040、AC-050、ADR-004、仮置き I-14、I-22 ／ → [M-020](M-020_platform.md)、[M-021](M-021_win32_window.md)、M-030、M-032、M-033

## 1. 概要
IF-005 の IMM32 連携を実装する。`WM_IME_*` を `ImeEvent`（変換中・確定・終了）に変換して `WindowHandler::ime` へ渡し、`ImeControl`（候補ウィンドウの位置・確定・有効／無効）を提供する。変換中文字列の描画は ui（M-030 等）が行う。

## 2. パッケージ/配置
- **Package**：`ulide-platform-win32`
- **File**：`crates/platform-win32/src/ime.rs`

## 3. 依存関係 (Dependencies)
- `windows`（`Win32_UI_Input_Ime`、`Win32_Globalization`）
- M-021（ウィンドウプロシージャからの委譲、`HWND`、DPI）

## 4. 公開メソッド/関数定義
### 4.1 `ImeState::handle_message`
#### 概要
ウィンドウプロシージャから `WM_IME_SETCONTEXT`／`STARTCOMPOSITION`／`COMPOSITION`／`ENDCOMPOSITION`／`NOTIFY`／`REQUEST` を受け取る。
#### 引数
| 引数名 | 型 | 必須 | 説明 |
| -- | -- | -- | -- |
| hwnd, msg, wparam, lparam | Win32 の値 | 〇 | |
| out | `&mut dyn FnMut(ImeEvent)` | 〇 | `WindowHandler::ime` への転送 |
#### 返り値
| 型 | 説明 |
| -- | -- |
| `Option<LRESULT>` | `Some` なら処理済み（`DefWindowProcW` へ渡さない）、`None` なら渡す |
#### 処理フロー（IF-005 §3、§4）
1. `WM_IME_SETCONTEXT`：`lparam` から `ISC_SHOWUICOMPOSITIONWINDOW` を外して `None`（既定処理へ）。
2. `WM_IME_STARTCOMPOSITION`：保持しているキャレット矩形で `ImmSetCompositionWindow`／`ImmSetCandidateWindow` を呼び、`Some(0)`。
3. `WM_IME_COMPOSITION`：
   - `GCS_RESULTSTR` があれば `ImmGetCompositionStringW` で確定文字列を取り、`ImeEvent::Commit(String)`。
   - `GCS_COMPSTR` があれば変換中文字列・`GCS_COMPATTR`・`GCS_COMPCLAUSE`・`GCS_CURSORPOS` を取り、UTF-16 の位置を UTF-8 のバイト位置へ変換して `ImeEvent::Composition(Composition)`。
   - どちらでも `Some(0)`（`WM_IME_CHAR`／`WM_CHAR` の二重入力を防ぐ）。
4. `WM_IME_ENDCOMPOSITION`：`ImeEvent::End` → `Some(0)`。
5. `WM_IME_NOTIFY`：`None`（候補ウィンドウは IME が描く）。
6. `WM_IME_REQUEST`：`IMR_QUERYCHARPOSITION` は `handler` から指定文字の位置（DIP → 物理ピクセル、スクリーン座標）を得て `IMECHARPOSITION` を埋め `Some(1)`。`IMR_RECONVERTSTRING` は `Some(0)`（I-14）。その他は `None`。
   - Windows 11 標準の日本語 IME は、候補一覧の位置をこの答え（`dwCharPos` = 0、変換中の文字列の先頭）で決める。`ImmSetCandidateWindow` で渡した位置より優先される。
   - 変換中の文字列が 1 回変わるたびに、平均 約 9.5 回問い合わせてくる。答えを求めるときは、キャレット行のテキストレイアウト（行＋変換中の文字列）を 1 回の更新の間は使い回し、問い合わせのたびに作り直さない（Phase 0 第 4 回：作り直す試作では、アプリ内の遅延の p95 が普通のキー入力の 1.3 ms に対して 7.1 ms だった）。

### 4.2 `ImeControl` の実装
| メソッド | 概要 | 実装 |
| -- | -- | -- |
| `set_caret(rect_dip)` | 候補ウィンドウの位置合わせ | 矩形を物理ピクセルへ変換して保持。変換中なら `ImmSetCompositionWindow(CFS_POINT)`、`ImmSetCandidateWindow(CFS_EXCLUDE, ptCurrentPos=左下, rcArea=行の矩形)` を直ちに呼ぶ |
| `complete()` | 変換中の文字列を確定させる（I-22） | `ImmNotifyIME(himc, NI_COMPOSITIONSTR, CPS_COMPLETE, 0)`。結果は通常の `WM_IME_COMPOSITION(GCS_RESULTSTR)` で届く |
| `enable(bool)` | 入力を受け付けない領域で IME を外す | `ImmAssociateContextEx(hwnd, None, if on { IACE_DEFAULT } else { 0 })` |

- `ImmGetContext` で得たコンテキストは各呼び出しの終わりに `ImmReleaseContext` する（RAII のガード型）。
- 実装の注記（単位 #5：specs/005-clipboard-ime）：
  - `complete()` は後回し処理（M-021 §4.3 の `run_deferred` の最初に実行する）。変換中の文字列の確定は platform が、マウスの押下・フォーカスの喪失の**前**に行う（A-015：controller が `complete()` を呼ぶ形ではない）。
  - `set_caret` は矩形を物理ピクセルで保持し、`ImmSetCompositionWindow`／`ImmSetCandidateWindow` は変換中（`composing`）の間だけ呼ぶ。`enable(bool)` は状態が変わったときだけ `ImmAssociateContextEx` を呼ぶ。
  - R-07 の確認結果は specs/005-clipboard-ime/e2e-report.md「R-07 の確認」を参照。

## 5. 内部構造 (Struct/Member)
```rust
pub struct ImeState {
    caret_px: RECT,                // 最後に設定されたキャレット矩形（クライアント座標）
    line_px: RECT,                 // 現在行の矩形（候補ウィンドウの除外範囲）
    composing: bool,
}

pub enum ImeEvent {
    Composition(Composition),
    Commit(String),
    End,
}

pub struct Composition {
    pub text: String,              // 変換中文字列（UTF-8）
    pub clauses: Vec<Clause>,      // 文節（バイト範囲）
    pub cursor: usize,             // 変換中のカーソル（バイト位置）
}
pub struct Clause { pub range: Range<usize>, pub target: bool }  // target: ATTR_TARGET_* → 太線
```

## 6. エラーハンドリング
- `ImmGetContext` が NULL：何もしない（IF-005 §4）。
- `ImmGetCompositionStringW` が負の値：その通知を捨てる。
- UTF-16 の不正（対になっていないサロゲート）は U+FFFD に置き換える。

## 改訂履歴
| バージョン | 日付 | 変更内容 | 承認者 |
| -- | -- | -- | -- |
| 1.0 | 2026-11-27 | ゲート4合意 | PO |
| 1.1 | 2026-11-28 | Phase 0 第 4 回の結果を §4.1 の手順 6（`IMR_QUERYCHARPOSITION`）に追記 | PO |
| 1.2 | 2026-11-29 | 単位 #5（specs/005-clipboard-ime）の実装に合わせて注記（`complete()` の後回しと platform での確定 A-015、`set_caret`・`enable` の呼び方、R-07 の確認結果の参照先） | — |
