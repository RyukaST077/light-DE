# Contract: OS 抽象（ulide-platform の ui 部分）と Win32 実装の境界

M-020 §4.1 の `Window`／`Renderer`／`Display` と、M-021 §5 の `WindowHandler` のうち、この単位で必要な部分。
`ulide-platform` は std のみに依存し `#![forbid(unsafe_code)]`。`ulide-platform-win32` が実装し、`ulide-ui`／`ulide-app` が使う。

## 1. 共通の型（`ulide_platform::ui`）

```rust
#[derive(Clone, Copy, Debug, PartialEq)] pub struct PointDip { pub x: f32, pub y: f32 }
#[derive(Clone, Copy, Debug, PartialEq)] pub struct SizeDip  { pub w: f32, pub h: f32 }
#[derive(Clone, Copy, Debug, PartialEq)] pub struct RectDip  { pub x: f32, pub y: f32, pub w: f32, pub h: f32 }
#[derive(Clone, Copy, Debug, PartialEq, Eq)] pub struct Color(pub u32);   // 0xRRGGBB（不透明のみ：ADR-019）

pub enum FontRole { Ui }            // Segoe UI 9 pt（S-01）。Editor／Terminal は単位 #2・#12 で追加

pub struct KeyEvent { pub vk: u16, pub ctrl: bool, pub shift: bool, pub alt: bool,
                      pub repeat: bool, pub composing: bool }
pub enum MouseKind { Down, Up, Move, DoubleClick }
pub struct MouseEvent { pub kind: MouseKind, pub button: MouseButton, pub pos: PointDip,
                        pub ctrl: bool, pub shift: bool }
pub enum CursorShape { Arrow, SizeWE, SizeNS }  // IBeam は単位 #2

pub struct PopupMenu { pub items: Vec<PopupEntry>, pub anchor: PointDip }  // anchor＝見出しの左下
pub enum PopupEntry { Item { id: u32, label: String, access: Option<char>,
                             shortcut: Option<String>, enabled: bool }, Separator }
pub struct MenuStyle { pub bg: Color, pub fg: Color, pub hover: Color, pub disabled: Color }
pub enum MenuOutcome { Selected(u32), Cancelled, MoveLeft, MoveRight }  // ←→ は MSGF_MENU フック
```

## 2. `Window`（ハンドラーの各呼び出しに `&dyn Window` で渡される）

| メソッド | 契約 |
| -- | -- |
| `invalidate(&self, rect: Option<RectDip>)` | None＝全体。`InvalidateRect(bErase=FALSE)`。すぐには描かない |
| `client_size(&self) -> SizeDip` | 現在のクライアント領域 |
| `dpi(&self) -> u32` | `GetDpiForWindow`（0 なら 96） |
| `set_title(&self, s: &str)` | 変化したときだけ呼ぶのは呼び出し側の責任 |
| `set_cursor(&self, c: CursorShape)` | `WM_SETCURSOR` の処理から使う |
| `capture(&self, on: bool)` | 分割線のドラッグ中だけ |
| `set_dark_titlebar(&self, dark: bool)` | 失敗は無視 |
| `popup_menu(&self, m: PopupMenu, style: MenuStyle)` | **後回しの処理**：ハンドラーから戻った後に `TrackPopupMenuEx` を実行し、結果を `WindowHandler::menu_result` で返す（research R-07） |
| `close(&self)` | 後回しの処理：ハンドラーから戻った後に `DestroyWindow` |

タイマー（`set_timer`／`kill_timer`）はこの単位では使わない（アイドル時のタイマー 0）。後続単位で追加する。

## 3. `Renderer`（`WindowHandler::paint` の間だけ有効）

| メソッド | 契約 |
| -- | -- |
| `fill_rect(&mut self, r: RectDip, c: Color)` | GDI の `FillRect`。ブラシは色ごとにキャッシュ |
| `draw_text(&mut self, s: &str, font: FontRole, origin: PointDip, c: Color)` | DirectWrite で整形して描く。行は 1 行（折り返しなし）。レイアウトは `(s, font)` でキャッシュ（上限 4 MB：M-11） |
| `measure_text(&mut self, s: &str, font: FontRole) -> SizeDip` | 同じキャッシュを使う。`paint` の外では呼べないため、Shell は描画時に測った値（メニュー見出し・タブの幅）を保持して当たり判定に使う |
| `draw_line(&mut self, a: PointDip, b: PointDip, c: Color, width: f32)` | アクセスキーの下線・分割線 |
| `stroke_rect(&mut self, r: RectDip, c: Color, width: f32)` | フォーカス枠（1 DIP）。枠は矩形 `r` の **内側** に引く（外へはみ出さない。Win32 実装は 4 辺を `FillRect` で塗る：ASSUMPTION A-026） |

- 座標はクライアント座標の DIP。帯（128 px）への分割と原点のずらしは実装側の責任で、呼び出し側は帯を意識しない（帯の矩形は `paint` の `dirty` 引数で渡され、描く範囲の絞り込みに使ってよい）。

## 4. `Display`

| メソッド | 契約 |
| -- | -- |
| `apps_use_light_theme(&self) -> Option<bool>` | `RegGetValueW(HKCU\...\Themes\Personalize, AppsUseLightTheme)` の読み取りのみ（I-02）。失敗は None（→ライト） |

## 5. `WindowHandler`（ui／app が実装）

```rust
pub trait WindowHandler {
    fn paint(&mut self, win: &dyn Window, r: &mut dyn Renderer, dirty: RectDip);
    fn resized(&mut self, win: &dyn Window, size: SizeDip);
    fn key_down(&mut self, win: &dyn Window, e: KeyEvent) -> bool;  // true＝処理済み（DefWindowProc に渡さない）
    fn key_up(&mut self, win: &dyn Window, e: KeyEvent) -> bool;    // Alt 単独の判定に使う
    fn mouse(&mut self, win: &dyn Window, e: MouseEvent);
    fn cursor_at(&self, p: PointDip) -> CursorShape;
    fn menu_result(&mut self, win: &dyn Window, r: MenuOutcome);
    fn close_requested(&mut self, win: &dyn Window);               // WM_CLOSE（×・Alt+F4 の既定処理）
}
```

- `text`／`ime`／`focus`／`timer`／`notified`／`dpi_changed`／`session_ending` は後続単位で追加する（デフォルト実装で何もしない形にしてよい）。
- `WM_SYSKEYDOWN` の Alt+F4・Alt+Space は `key_down` が false を返したら `DefWindowProcW` へ（M-021 §4.4）。F10 は `WM_SYSKEYDOWN` で来るので `key_down` に渡す。
- ハンドラーの呼び出しは `catch_unwind` で囲み、パニック時は `abort`（research R-11）。

## 6. 起動の手順（`ulide_platform_win32` の公開関数）

| 関数 | 契約 |
| -- | -- |
| `init_process()` | `SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32)`（I-01）。main の最初に呼ぶ |
| `Win32Window::create(handler: Box<dyn WindowHandler>, dark: bool) -> Result<Win32Window, PlatformError>` | M-021 §4.1。非表示で作成。作業領域の 80%（最大 1,600×1,000 DIP）を中央に。最小 480×320 DIP。描画器（M-022 §4.1）も作る。`SetPropW("ULIDE.RenderBackend", 1)` |
| `Win32Window::show_and_first_paint(&mut self)` | prerender の前に最初のクライアントサイズを `WindowHandler::resized` で通知し、M-021 §4.2 の手順 1〜6（prerender → TRANSITIONS_FORCEDISABLED → `ShowWindow(SW_SHOWNORMAL)` → `UpdateWindow` → 最初の `EndPaint` の直後に `ULIDE_PERF_READY` のイベントを `SetEvent` → TRANSITIONS を戻す） |
| `Win32Window::run_message_loop(self) -> i32` | `GetMessageW` で待つだけ。`WM_QUIT` で戻る。戻る前に COM オブジェクトを解放する（Phase 0 L2066〜2069 の注意） |
| `Win32Display` | `Display` の実装（ウィンドウ作成前に呼べる） |
| `fatal_message_box(text: &str)` | 初期化失敗時の E-901 表示（I-23） |

## 7. 測定用の外部契約（perf ⇔ IDE）

| 名前 | 方向 | 内容 |
| -- | -- | -- |
| 環境変数 `ULIDE_PERF_READY` | perf → IDE | 名前付きイベントの名前。IDE は最初の `WM_PAINT` の `EndPaint` 直後に `OpenEventW(EVENT_MODIFY_STATE)` → `SetEvent` → `CloseHandle`。変数が無ければ何もしない。開けなければ無視（M-06、M-001 §6） |
| ウィンドウのプロパティ `ULIDE.RenderBackend` | IDE → perf | `1`＝dwrite_gdi（M-40） |
| ウィンドウクラス名 `ULIDE.Main` | IDE → perf | perf が PID と合わせてウィンドウを探す（`EnumWindows` ＋ `GetWindowThreadProcessId`） |
