# Contract: platform／platform-win32 の追加（色の範囲の描画・入力待ちの確認）

単位 #2 の `specs/002-text-editing-basics/contracts/platform-ui-ext.md` に追加する。トレイトの追加は既定の実装付き（既存の実装・フェイクを壊さない）。

## 1. `Renderer::draw_shaped` の `runs`（意味の確定）

```rust
fn draw_shaped(&mut self, line: &ShapedLine, origin: PointDip, default: Color, runs: &[ColorRun]);
```

| 項目 | 約束 |
| -- | -- |
| `runs` の位置 | `line.handle.text`（表示用テキスト）の UTF-8 のバイト位置。`from < to`、昇順、重ならない、文字境界。範囲外は `text.len()` に切り詰める |
| 範囲の外 | `default` の色 |
| 空の `runs` | 単位 #2 と同じ結果（色の設定をしない。前に色を設定したキャッシュのレイアウトなら、色をすべて外してから描く） |
| 色の変化だけ | 同じキー・同じテキストで `runs` だけが違う呼び出しは、レイアウトを作り直さずに色だけを設定し直す |
| カラー絵文字 | 層の色を使い、`paletteIndex == 0xFFFF` の層だけ範囲の色（無ければ `default`） |
| 下線・取り消し線 | 描かない（単位 #2 と同じ） |

### 1.1 platform-win32 の実装（M-022 §4.3・§4.3.1、R-08）

1. `runs` の FNV-1a を求め、キャッシュ項目の `runs_hash` と同じなら 4 へ。
2. 違えば `SetDrawingEffect(None, {0, 全長})`（前の色を外す）→ 各範囲を UTF-16 の位置に直して（テキストを 1 回走査）`SetDrawingEffect(色オブジェクト, 範囲)`。
3. `runs_hash` を更新。
4. `Draw`。`DrawGlyphRun` は `effect` を `IColorEffect` に `cast` できればその色、できなければ `draw_context` の色。
- 色オブジェクトは `COLORREF` ごとに 1 つ（`GdiRenderer.effects`、線形探索）。`SetDrawingEffect` は参照を持つので、オブジェクトは `GdiRenderer` が破棄されるまで解放しない。
- `SetDrawingEffect` の失敗は無視して既定の色で描く（`debug_out` に 1 行）。途中で失敗しても新しい `runs_hash` は記録する（その行は `runs` が変わるまで設定し直さない。毎回の描画でやり直さない：A-021）。

### 1.2 FakeRenderer（`ulide-platform` の `fake`）

`draw_shaped` の記録 `(text, bytes, origin, default)` に `runs: Vec<ColorRun>` を足す（contracts/core-syntax.md §5 の V10〜V14・V20 で使う）。

## 2. `Window::input_pending`（新設）

```rust
/// 入力メッセージ（キー・マウス）がキューに待っているか。既定 false。
fn input_pending(&self) -> bool { false }
```

| 実装 | 内容 |
| -- | -- |
| platform-win32 | `GetQueueStatus(QS_INPUT)` の上位 16 ビット（キューにある種類）が 0 でなければ true。`Win32_UI_WindowsAndMessaging` は既に有効（feature の追加なし） |
| FakeWindow | テストから設定できる値を返す（V18） |

## 3. タイマー ID

`ulide-ui` に `pub const TIMER_SYNTAX: TimerId`（自動スクロールのタイマーと別の値）。一度だけ使う（`timer` の処理の最初に `kill_timer`）。常時動かさない（ASM-101 の「タイマーは自動スクロール中だけ」に「続きの解析の入力待ちの間だけ」を足す：plan の設計書との差分）。

## 4. 続きの予約（`UiWaker`）

新しいメッセージは足さない。単位 #3 の `Window::waker()`（`PostMessageW(WM_APP_NOTIFY)`）→ `WindowHandler::notified` を使う。`notified` はワーカーの結果の処理（単位 #3）の後に `EditorView::continue_syntax` を呼ぶ。チャネルが空でも続きの処理は行う（`notified` を「起こされた」の意味で使う）。
