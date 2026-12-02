# Contract: OS 抽象（ulide-platform の ui 部分）への追加

単位 #1 の `specs/001-app-shell-skeleton/contracts/platform-ui.md` に **追加・変更** する部分だけを書く（既存の契約はそのまま）。
単位 #1 の実装が終わってから、その上に足す（後方互換：既存のメソッドは変えず、トレイトの新しいメソッドはデフォルト実装を持つ）。

## 1. 型の追加（`ulide_platform::ui`）

```rust
pub enum FontRole { Ui, Editor }        // Editor を追加：Cascadia Mono 11 pt、無ければ Consolas（TBL-001、D-06、A-005）

pub enum MouseKind { Down, Up, Move, DoubleClick, Wheel { delta: i16, horizontal: bool } }  // Wheel を追加（R-09）
pub struct MouseEvent { /* 既存 */ pub time_ms: u32 }    // GetMessageTime を追加（クリック回数の判定）
pub enum CursorShape { Arrow, SizeWE, SizeNS, IBeam }    // IBeam を追加（FR-008）

pub type TimerId = u32;                 // 1 = エディタの自動スクロール（ui が割り当て）

pub struct FontMetrics { pub line_h: f32, pub ascent: f32, pub digit_w: f32, pub space_w: f32 }  // DIP。line_h は現在の DPI の物理ピクセルに丸めた値（R-07）

pub struct ShapedLine {
    pub handle: LayoutHandle,           // 描画用。`LayoutHandle { key, font, text }`：キャッシュから消えていたら draw_shaped が `text` から作り直し、同じ `key` で `text` が違えば作り直す（ASSUMPTION A-022）
    pub width: f32,                     // 行の幅（DIP）
    pub stops: Vec<(u32, f32)>,         // (表示テキストの UTF-8 オフセット, x DIP)。0 と末尾を含む、オフセット昇順。DirectWrite のクラスタ境界
}
#[derive(Clone, Copy, PartialEq, Eq, Hash)] pub struct LayoutKey { pub owner: u32, pub line: u64, pub revision: u64 }
pub struct ColorRun { pub from: u32, pub to: u32, pub color: Color }   // 表示テキストの UTF-8 範囲
```

## 2. `TextShaper`（新規。描画の外でも使える：R-05）

| メソッド | 契約 |
| -- | -- |
| `font_metrics(&self, font: FontRole) -> FontMetrics` | 現在の DPI での値。`dpi_changed` の後は新しい値 |
| `shape_line(&self, key: LayoutKey, text: &str, font: FontRole) -> ShapedLine` | 折り返しなし・タブ位置 4 × `space_w`（Editor のみ）。同じ `key`・同じ `text` ならキャッシュを返す（`text` が違えば作り直す）。キャッシュは推定 4 MB（M-11）を UI 文字列 1 MB・Editor 文字列 0.5 MB・行（`LayoutKey`）2.5 MB に分け、古い順に捨てる（FIFO。`&self` の窓口で LRU の更新を避ける：ASSUMPTION A-022）。`text` は 1 行（改行を含まない） |
| `measure(&self, text: &str, font: FontRole) -> SizeDip` | 単位 #1 の `Renderer::measure_text` と同じ値を描画の外で返す |

- `&self` で呼べる（実装は内部で `RefCell`）。UI スレッド専用（`!Send`）。
- 失敗（メモリ不足等）は空の `ShapedLine`（幅 0、stops は `[(0,0.0)]`）を返し、その行を空として描く（M-030 §6。エラーログは単位 #11）。

## 3. `Window` への追加

| メソッド | 契約 |
| -- | -- |
| `shaper(&self) -> &dyn TextShaper` | §2 |
| `set_timer(&self, id: TimerId, ms: u32)` ／ `kill_timer(&self, id: TimerId)` | `SetTimer`／`KillTimer`。エディタの自動スクロール中だけ使う（ASM-101） |
| `double_click_ms(&self) -> u32` | `GetDoubleClickTime` |
| `double_click_size(&self) -> SizeDip` | `SM_CXDOUBLECLK`／`SM_CYDOUBLECLK` を DIP に |
| `wheel_scroll_lines(&self) -> u32` | `SPI_GETWHEELSCROLLLINES`。失敗は 3、`WHEEL_PAGESCROLL`（0xFFFFFFFF）はそのまま返し ui が 1 画面として扱う |
| `dpi(&self) -> u32`（変更） | `WM_DPICHANGED` の `wParam` で更新した保持値を返す（R-07）。初期値は `GetDpiForWindow` |

- 上の新しいメソッドは既定の実装を持つ：`shaper()`＝`MonoShaper`（1 文字 8 DIP の等幅）、`set_timer`／`kill_timer`＝何もしない、`double_click_ms`＝500、`double_click_size`＝4 × 4 DIP、`wheel_scroll_lines`＝3。

## 4. `Renderer` への追加

| メソッド | 契約 |
| -- | -- |
| `draw_shaped(&mut self, line: &ShapedLine, origin: PointDip, default: Color, runs: &[ColorRun])` | `IDWriteTextLayout::Draw`（カラー絵文字は単位 #1 の GdiTextRenderer）。`runs` は `SetDrawingEffect` で色を付ける予定だが、**この単位では無視する**（常に空。実装は単位 #6：ASSUMPTION A-023） |
| `fill_rect` 等（既存） | 変更なし。現在行・選択・キャレット・スクロールバーは `fill_rect` で描く |

## 5. `WindowHandler` への追加（デフォルト実装は何もしない）

```rust
fn char_input(&mut self, win: &dyn Window, text: &str) {}     // WM_CHAR（サロゲート結合済み、0x20 未満・0x7F は渡さない：R-08）
fn dpi_changed(&mut self, win: &dyn Window, dpi: u32) {}      // WM_DPICHANGED の手順 (4)（R-07）
fn timer(&mut self, win: &dyn Window, id: TimerId) {}         // WM_TIMER
fn capture_lost(&mut self, win: &dyn Window) {}               // WM_CAPTURECHANGED（ドラッグ・自動スクロールの解除）
fn probe(&self, line: usize) -> Option<EditorProbe> { None }  // 測定時だけ（contracts/perf-cli.md §3）。line＝要求の lParam の行（1 始まり、0＝なし）。dpi は platform-win32 が埋める（ASSUMPTION A-021）
```

- `key_down` の `KeyEvent` で `vk == VK_PROCESSKEY (0xE5)` のものは、platform-win32 が渡さない（IME が処理中：R-08。key-up も渡さない：ASSUMPTION A-029）。

## 6. platform-win32 の処理順（M-021 §4.3 に対応）

| メッセージ | 処理 |
| -- | -- |
| `WM_CHAR` | 上位サロゲートを保持 → 下位サロゲートで結合 → 0x20 未満・0x7F を捨てる → `char_input` |
| `WM_DPICHANGED` | 保持 DPI を更新 → 推奨矩形へ `SetWindowPos(SWP_NOZORDER|SWP_NOACTIVATE)` → `GdiRenderer::set_dpi` と TextShaper のキャッシュを空に → `dpi_changed` → 全体を無効化 |
| `WM_MOUSEWHEEL`／`WM_MOUSEHWHEEL` | 画面座標 → クライアント DIP。Shift＋縦は `horizontal: true` |
| `WM_TIMER` | `timer(id)` |
| `WM_CAPTURECHANGED` | 自分以外へ移った場合：左ボタンの `Up` を合成して `mouse` に渡した後、`capture_lost` |
| `WM_KEYDOWN`／`WM_PAINT`（測定時） | 入力ログ（R-11） |
| `WM_APP + 0x50`（測定時） | `probe(line)` → `WM_COPYDATA` で `wParam` のウィンドウへ返す。`EditorProbe` は §3 の項目に `text_left`・`text_top`・`line_h`（DIP）を加える（contracts/perf-cli.md §3、ASSUMPTION A-021） |
| `WM_APP + 0x51`（測定時） | DPI 変更の模擬：wParam＝DPI（96〜960）、lParam＝推奨矩形（left・top・right・bottom を下位から i16 × 4）。`WM_DPICHANGED` と同じ処理を IDE の中で呼ぶ（WM_DPICHANGED は別プロセスから送れないため。ASSUMPTION A-032） |

## 7. Fake（`ulide-platform` の `fake` feature）への追加

- `FakeShaper`：半角 8 DIP、全角（U+1100 以上の CJK・かな・全角記号）と絵文字の書記素 16 DIP、`line_h` 20、`digit_w` 8、`space_w` 8。`stops` は書記素境界ごと。タブは次の 32 DIP の倍数まで。
- `FakeWindow`：`set_timer`／`kill_timer` の記録、`double_click_ms` = 500、`wheel_scroll_lines` = 3、`shaper()` は `FakeShaper`。
- `RecordingRenderer`：`draw_shaped` を `(origin, text の長さ)` として記録。
