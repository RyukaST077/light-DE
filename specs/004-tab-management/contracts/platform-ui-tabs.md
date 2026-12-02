# Contract: OS 抽象（ulide-platform の ui 部分）への追加（マウスの離脱・ホバー）

単位 #1 の `specs/001-app-shell-skeleton/contracts/platform-ui.md`、単位 #2 の `platform-ui-ext.md`、単位 #3 の `platform-fs-dialogs.md` に **追加** する部分だけ。既存のメソッドは変えず、トレイトの新しいメソッドはデフォルト実装を持つ（後方互換）。

## 1. 型の追加（`ulide_platform::ui`）

```rust
pub enum MouseKind { Down, Up, Move, DoubleClick, Wheel { .. } /* 単位 #2 */, Leave, Hover }  // Leave・Hover を追加（R-09）
```

- `Leave`・`Hover` の `MouseEvent.button` は `Left`（意味を持たない）、`pos` は `Hover` では通知時の位置、`Leave` では最後の位置。

## 2. `Window` への追加

| メソッド | 契約 |
| -- | -- |
| `track_mouse(&self, hover: bool)` | `TrackMouseEvent`。`hover=false`：`TME_LEAVE` のみ。`hover=true`：`TME_HOVER | TME_LEAVE`、`dwHoverTime = HOVER_DEFAULT`（OS の既定のホバー時間）。ホバーの通知は 1 回で解除される（OS の仕様）。デフォルト実装は何もしない |

## 3. platform-win32 の処理（M-021 §4.3 に追加）

| メッセージ | 処理 |
| -- | -- |
| `WM_MOUSEMOVE` | 追跡中の印が無ければ `TrackMouseEvent(TME_LEAVE)` を呼んで印を立てる（ウィンドウに入った最初の移動の 1 回だけ）。既存の `mouse(Move)` はそのまま |
| `WM_MOUSELEAVE` | 印を下ろす → `mouse(Leave)` |
| `WM_MOUSEHOVER` | `lParam` をクライアント DIP に → `mouse(Hover)` |

- タイマーは使わない（ホバーの時間計測は OS）。`TrackMouseEvent` は user32（起動時から読み込み済み）。`windows` の feature は単位 #1 の `Win32_UI_Input_KeyboardAndMouse` で足りる（無ければ追加）。
- マウスキャプチャ中（分割線・エディタのドラッグ）は `Leave` が来ないことがある。ui はキャプチャ中のホバー表示を更新しない。

## 4. Fake（`ulide-platform` の `fake` feature）

- `FakeWindow`：`track_mouse` の呼び出しを `Vec<bool>` に記録する。テストは `mouse(Leave)`／`mouse(Hover)` を直接呼ぶ。
- `RecordingRenderer`：`fill_rect`・`draw_text`（既存）の記録で、タブの背景・`●`・`×`・矢印・ツールチップの描画を確かめる（contracts/core-tabs.md B18〜B20）。

## 5. 実装時の追加（feature-implement、2026-11-29）

| 追加 | 契約 |
| -- | -- |
| `TextShaper::forget_owner(&self, owner: u32)` | `owner` の整形結果（`LayoutKey.owner` が一致するもの）をキャッシュから捨てる。既定は何もしない。controller がタブを閉じた直後に呼ぶ（A-019） |
| `ulide_platform::ui::layout_owner` | `LayoutKey.owner` の割り当て表（`TEXT`・`NUMBER`・`IME`・`FIND_INPUT`・`REPLACE_INPUT`・`RESERVED_UI_BASE`・`text_owner(tab)`）。新しい用途はここに定数を足す（A-017） |
| `WindowHandler::probe_tabs(&self) -> Option<TabsProbe>` | 測定用（`ULIDE_PERF_READY` のときだけ使われる）。既定は None |
| `WM_MOUSEHOVER` の定数 | windows 0.61 では `Win32_UI_Controls`（`Win32_UI_Input_KeyboardAndMouse` は `TrackMouseEvent` 用。どちらも既に有効で feature の追加なし） |
