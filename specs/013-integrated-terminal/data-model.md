# Data Model: ターミナル（単位 #12）

型の名前は実装の目安。根拠は research.md の R 番号と設計書（M-017〜019・M-026・M-032）。

## 1. crate と依存の向き

```text
app ──► ui ──► core
 │      └────► term ──► platform（トレイトと型だけ）
 └──► platform-win32 ──► platform
```

- 新しい crate `ulide-term`（`crates/term`）：依存は `ulide-platform`（`Pty` 系のトレイト・`UiWaker`）、`vte`（no_std）、`unicode-width`（no_std）。OS・GUI に依存しない（ADR-001、原則 IV）。`#![forbid(unsafe_code)]`。
- `ulide-ui` に `ulide-term` を足す（表示・キーの変換・状態の参照）。
- `ulide-app` に `ulide-term` を足す（セッションの持ち主）。
- スレッド・ハンドル・ConPTY は `ulide-platform-win32`（R-01）。

## 2. term：画面のモデル

### 2.1 属性と色

```rust
pub enum Color { Default, Indexed(u8), Rgb(u8, u8, u8) }       // Indexed 0..=15 はテーマの term_ansi
pub struct Attr { pub fg: Color, pub bg: Color, pub bold: bool, pub underline: bool, pub inverse: bool }
pub struct PackedAttr(u64);   // fg: 種類 2 ビット＋24 ビット、bg: 同じ、bold・underline・inverse の 3 ビット
```

- `Attr::default()`：既定の前景・背景、装飾なし。
- 属性の表 `AttrTable`：`Vec<PackedAttr>`（番号 0＝既定）＋逆引き（`HashMap<PackedAttr, u16>`）。最大 4,096。満杯なら、画面のセルから参照されていない番号を回収（表示中のセルを 1 回走査）し、それでも無ければ既定（0）を返す（仮置き M-36、A-010）。

### 2.2 セルと行

```rust
pub struct Cell { pub ch: char, pub attr: u16, pub flags: u8 }    // 8 バイト。flags：WIDE_HEAD=1, WIDE_TAIL=2
pub struct Line {
    pub id: u64,                         // 通し番号（R-11）
    pub cells: Vec<Cell>,                // 長さ＝cols
    pub combining: Vec<(u16, Box<str>)>, // 結合文字（桁 → 文字列）。ほとんど空
    pub wrapped: bool,                   // 次の行へ自動で折り返した
}
// 実装の注記（T043 の測定で変更）：中身は行ごとの Box ではなく scrollback.rs の塊（64 KiB → 1 MiB）に詰め、
// 行の表（32 バイト：id・塊・位置・長さ・text の長さ・runs の数・印）から読む（PackedRef）。空いた塊はまるごと解放する。
pub struct PackedLine {
    pub id: u64,
    pub text: Box<str>,                   // 行末の空白を除く。全角の右半分は含めない
    pub runs: Box<[(u16, PackedAttr)]>,   // (開始の文字の位置, 属性)。最大 32（RUNS_MAX）
    pub cells: Box<[u8]>,                 // 全角・結合のある行だけ：文字ごとのセル数。ASCII だけの行は空
    pub wrapped: bool,
}
```

### 2.3 グリッド

```rust
pub struct Grid {
    pub cols: u16, pub rows: u16,          // cols 20..=1000、rows 2..=500（S-28、上限は異常値の防止）
    lines: Vec<Line>,                      // 表示中の rows 行
    scrollback: VecDeque<PackedLine>,      // 最大 SCROLLBACK_MAX = 10_000
    attrs: AttrTable,
    cursor: Cursor,                        // { row, col, visible, pending_wrap }
    saved: Option<Cursor>,
    cur_attr: Attr,
    next_id: u64,
    dirty: DirtyRows,                      // 変化のあった表示行の範囲（min..max）と「全体」フラグ
    view_offset: usize,                    // 0＝最新、n＝n 行さかのぼる（M-018 §4.3 で出力に追従して増やす）
    selection: Option<Selection>,
}
pub struct Selection { pub anchor: GridPos, pub head: GridPos }   // GridPos { line_id: u64, col: u16 }
```

- 操作（M-017 から呼ぶ）：`put_char(c, width)`、`newline()`、`carriage_return()`、`backspace()`、`tab()`、`move_to(row, col)`／相対移動、`erase_display(mode)`（0／1／2／3）、`erase_line(mode)`、`insert_chars(n)`・`delete_chars(n)`・`erase_chars(n)`・`insert_lines(n)`・`delete_lines(n)`、`save_cursor()`／`restore_cursor()`、`set_cursor_visible(b)`、`set_attr(Attr)`。
- `scroll_up()`：最上行を `PackedLine` にして `scrollback` の末尾へ。10,000 を超えたら先頭を捨てる（BRL-008、EX-027）。`view_offset > 0` なら 1 増やす（上限は scrollback の長さ）。捨てた行にかかる選択は解除。
- `resize(cols, rows)`：リフローしない（M-018 §4.4）。行が減ったら上の行をスクロールバックへ（カーソル行を残す）、増えたら下に空行。全体を dirty。
- `take_dirty() -> DirtyRows`。`visible_rows(view_offset)`：表示行ごとに `RowView`（id・文字列・セルの数の列・属性の区切り・折り返し）を返す。スクロールバックの行は表示のときだけ展開する。
- `selection_text() -> String`（M-018 §4.7）、`word_at(pos) -> (GridPos, GridPos)`（M-018 §4.8：区切りは空白・`()[]{}<>"'`・制御文字。`\ / . : - _` は単語の一部）。
- `clear()`（閉じる・開き直す）。

### 2.4 VT の解釈とモデル

```rust
pub struct Modes { pub app_cursor: bool, pub bracketed_paste: bool }
pub struct Model {
    pub grid: Grid,
    parser: vte::Parser,                   // no_std（OSC 1 KiB で切り詰め：R-07）
    pub modes: Modes,
    pub exited: Option<ExitInfo>,
}
impl Model {
    pub fn feed(&mut self, bytes: &[u8], reply: &mut Vec<u8>);  // M-017 §4.2 の表。問い合わせの応答を reply へ（I-08）
}
```

- `csi_dispatch`：`ignore` なら捨てる。`?1h`／`?1l` で `app_cursor`、`?2004h`／`?2004l` で `bracketed_paste`、`?25h`／`?25l` でカーソルの表示。代替画面（`?1049`・`?47`・`?1047`）・スクロール領域（`r`）・マウス報告（`?1000` 等）は捨てる（BRL-014 の対象外）。
- `osc_dispatch`・`hook`／`put`／`unhook`：何もしない（03 §3.4）。
- 1 回の `feed` で解釈するのは最大 16 KiB（呼び出し側が分ける：R-03）。

### 2.5 知らせの状態とイベント（UI との受け渡し）

```rust
pub enum Signal { Idle = 0, Posted = 1, Held = 2 }      // AtomicU8（R-03）
pub enum TermEvent {
    Spawned(Result<SpawnInfo, PlatformError>),          // SpawnInfo { shell_pid: u32, shell_name: String }
    Ended(PtyEnd),
}
pub struct Shared {
    pub model: Mutex<Model>,
    pub signal: AtomicU8,
    pub dirty: AtomicBool,                               // 解釈で変化があった（UI が描くと false）
    pub last_output_qpc: AtomicU64,                      // 測定用（R-14）
}
pub struct TermSink { shared: Arc<Shared>, events: Sender<TermEvent>, waker: Arc<dyn UiWaker> }
impl PtySink for TermSink { ... }                         // platform のスレッドから呼ばれる
```

- `output(bytes, reply)`：16 KiB ずつロックして `feed`。問い合わせの応答は `reply` に積む（platform の読み取りスレッドが書き込みの待ち行列へ入れる）。変化があれば `dirty = true`、`signal` が `Idle` なら `Posted` にして `wake()`。
- `spawned(r)`・`ended(e)`：イベントを積んで `wake()`。
- パニック（解釈の中）：platform のスレッドの `catch_unwind` が受けて `ended(PtyEnd { reason: Panic, .. })`（FR-030）。

### 2.6 セッション（UI スレッドが持つ状態機械）

```rust
pub enum State { NotStarted, Starting, Running, Exited(i64), Closing { reopen: bool } }
pub struct Session {
    state: State,
    shared: Arc<Shared>,
    ctl: Option<Box<dyn PtyControl>>,
    events: Receiver<TermEvent>,
    shell_name: String,                  // 見出し用：シェルのファイル名
}
```

| 現在 | きっかけ | 次 | 動作 |
| -- | -- | -- | -- |
| NotStarted | `open(req)`（Ctrl+@ で表示・［ターミナルを開く］） | Starting | `Pty::start(spec, sink)`（制御スレッドを作るだけ）。失敗（スレッドを作れない）は E-301 |
| Starting | `Spawned(Ok)` | Running | 見出しを「ターミナル — {名前}」 |
| Starting | `Spawned(Err)` | NotStarted | E-301（FR-004）、パネルを閉じる、`join`、ログ ERROR（A-018） |
| Running | キー・貼り付け | Running | `ctl.write(bytes)`、`view_offset = 0` |
| Running | `Ended(Exited(code)／ReadError／Panic)` | Exited(code) | I-301 を最終行に追記、見出しに「[終了済み]」（FR-029）、`join` |
| Running／Exited | `close()`（実行中なら確認の後） | Closing{reopen:false} | `ctl.close()`、パネルを閉じる、フォーカスをエディタへ（A-016） |
| Exited | `open()`（［ターミナルを開く］：S-26） | Starting | 古い内容を捨てて起動 |
| Closing | `Ended(_)` | NotStarted（`reopen` なら Starting） | `join`、モデルを空に、`forget_owner(TERMINAL)`、強制終了なら WARN（FR-032・033） |
| Closing | `open()` | Closing{reopen:true} | 終了の後に起動（SCR-014 §5） |
| 任意 | IDE の終了 | — | `ctl.close()` → ループの後で `ctl.wait(3_500)`（A-006） |

- `is_running() -> Option<bool>`：Running のときだけ `ctl.process_count().map(|n| n >= 2)`。それ以外は `Some(false)`。`None`（取得失敗）は呼び出し側が「実行中」とみなす。
- `running_children() -> Vec<String>`（最大 3：S-40）。
- 状態 Exited・NotStarted・Starting・Closing のキー入力は捨てる（FR-029）。

### 2.7 純粋な変換（表駆動テストの対象）

- `keys::encode(vk, ctrl, shift, alt, app_cursor) -> Option<Vec<u8>>`（M-032 §4.3 の表）。`None` はシェルへ送らない（F6・F10 など）。
- `paste::prepare(text, bracketed) -> Vec<u8>`（R-13）。
- `close_flow::terminal_close(state, running: Option<bool>) -> TermCloseStep { Nothing, CloseNow, Ask }`（core の `close_flow` に置く：M-016 §4.6、NFR-019 の BRL-006・BRL-015 の条件列を網羅）。
- `width::cells(c) -> u8`（R-08 の上書きの表を含む）。

## 3. platform：トレイト（`crates/platform/src/pty.rs`、新規）

```rust
pub struct PtySpec { pub shell: String, pub cwd: PathBuf, pub cols: u16, pub rows: u16 }
pub struct SpawnInfo { pub shell_pid: u32, pub shell_name: String }
pub enum EndReason { Exited, ForceKilled, Closed, ReadError, Panic }
pub struct PtyEnd { pub reason: EndReason, pub code: Option<u32> }

pub trait PtySink: Send {
    fn spawned(&mut self, r: Result<SpawnInfo, PlatformError>);
    fn output(&mut self, bytes: &[u8], reply: &mut Vec<u8>);   // reply は入力の待ち行列へ
    fn ended(&mut self, e: PtyEnd);
}
pub trait PtyControl: Send {
    fn write(&self, bytes: Vec<u8>);                 // 待ち行列へ積むだけ（FR-008）
    fn resize(&self, cols: u16, rows: u16);          // 50 ms のまとめは実装側（R-06）
    fn process_count(&self) -> Option<usize>;        // BRL-015 1
    fn child_names(&self, max: usize) -> Vec<String>;// S-40
    fn close(&self);                                  // 非同期（R-04）
    fn wait(&self, timeout_ms: u32) -> bool;          // IDE の終了のときだけ
    fn join(self: Box<Self>);                         // Ended の後（待たない）
}
pub trait Pty {
    fn start(&self, spec: PtySpec, sink: Box<dyn PtySink>) -> Result<Box<dyn PtyControl>, PlatformError>;
}
```

- `FakePty`（`fake` 機能）：`start` は同じスレッドで `spawned` を呼ぶか、試験のスクリプト（出力のバイト列・終了・失敗）を `FakePtyHandle` から流し込める。`write`・`resize`・`close` の呼び出しを記録する。
- `Window::pty(&self) -> Option<&dyn Pty>`（既定 `None`）か、`AppHandler::new` に `Arc<dyn Pty>` を渡す（既存の `FsOps` と同じ渡し方：contracts/platform-pty.md §1）。

## 4. platform-win32：実装（`pty.rs`、`job.rs`）

```rust
pub struct Win32Pty { job: OnceLock<WindowJob>, fail_next: AtomicBool /* 測定用 A-008 */ }
struct Ctl {                                     // PtyControl の実装（UI 側の取っ手）
    queue: Arc<Mutex<VecDeque<Vec<u8>>>>, ev_input: OwnedHandle, ev_close: OwnedHandle,
    resize: Arc<Mutex<Option<(u16, u16)>>>, job: HANDLE, process: Arc<OnceLock<OwnedHandle>>,
    shell_pid: Arc<AtomicU32>, done: OwnedHandle /* 手動リセットのイベント */, thread: Option<JoinHandle<()>>,
}
```

- 制御スレッドの待ち：`[ev_input, ev_close, process]`、待ち時間は保留中の大きさの変更があれば残り時間、無ければ `INFINITE`。
- 書き込み：待ち行列から取り出して 4 KiB ずつ `WriteFile`。`ERROR_BROKEN_PIPE`・`ERROR_NO_DATA` は捨てる（IF-001 §4）。
- 測定用：`fail_next` が立っていれば、起動の手順の最初で `PlatformError { kind: Spawn, code: ERROR_FILE_NOT_FOUND }` を返して片付ける。

## 5. ui：表示（`crates/ui/src/terminal_view.rs`、新規）

```rust
pub struct TerminalView {
    cell_w: f32, cell_h: f32, ascent: f32,   // FontRole::Editor のメトリクス（A-003）
    cols: u16, rows: u16,
    drag: Option<DragKind>,                  // 選択・スクロールバーのつまみ
    last_paint: Option<Instant>,             // 16 ms の間隔（R-03）
    ime: Option<ImeView>,                    // 変換中の文字列（R-12）
    paints: u32, frame_timer_fires: u32,     // 測定用
}
pub const TERMINAL_FRAME_TIMER: TimerId = 6;
```

- `grid_size(body) -> (u16, u16)`：floor(幅 ÷ cell_w)、floor(高さ ÷ cell_h)、最小 20 × 2（S-28）、スクロールバーの幅（エディタと同じ）を除く。
- `paint(r, shaper, model, body, dirty, theme, focused)`：行ごとに背景の連続を塗る → `shape_grid_line` → `draw_shaped`（文字色の `ColorRun`）→ 下線 → カーソル → 選択（`selection` 色、行単位）→ IME → スクロールバー。
- `on_mouse`：ドラッグで選択、ダブルクリックで単語、ホイール（3 行／ノッチ、OS の設定）、つまみのドラッグ、右クリックメニュー［コピー］［貼り付け］。
- `scroll(delta)`：`view_offset` を 0..=scrollback の長さに。

## 6. app：配線（`crates/app/src/terminal_flow.rs`、新規）

- `AppState.terminal: Option<TerminalState>`（最初に開くまで `None`：SC-009）。`TerminalState { session: Session, view: TerminalView }`。
- `Command::ViewToggleTerminal`：表示へ切り替えるとき状態が NotStarted なら `open`（Shell のパネルの状態は既存のまま）。
- `Command::TerminalOpen`／`TerminalClose`／`TerminalCopy`／`TerminalPaste` を `is_available()` に加え、`CommandContext.terminal_running`（＝ Running または Exited のセッションがある）で有効・無効。
- 作業フォルダ：ワークスペースのルート（存在しなければ `Paths::home_dir`）を起動の時点で求めて `PtySpec.cwd` に入れる（BRL-013 2、A-014）。存在の確認はディスク I/O なので制御スレッドが行う（`cwd` が無ければホームへ：IF-001 §3.1 の備考）。
- `notified`：`session.poll_events()` → 状態の遷移。`signal == Posted` → 無効化（または 16 ms のタイマー）。
- `timer(6)`：`kill_timer(6)` → ターミナルの変化のあった行を無効化。
- `paint`：ターミナルの矩形が無効領域にあれば描き、描き終えたら `signal = Idle`、`dirty` が残っていれば再び処理（R-03）。
- `dialog_done(16)`：`BTN_TERM_CLOSE` → `close()`、それ以外は何もしない。`dialog_done(17)`：何もしない（E-301 の OK）。
- `close`（ウィンドウを閉じる）：Running なら `ctl.close()`、`main.rs` のループの後で `wait(3_500)`（A-006）。

## 7. 定数

| 名前 | 値 | 根拠 |
| -- | -- | -- |
| `SCROLLBACK_MAX` | 10,000 行 | BRL-008 |
| `RUNS_MAX` | 32（1 行の属性の切り替え） | A-010 |
| `ATTRS_MAX` | 4,096 | 仮置き M-36 |
| `FEED_SLICE` | 16 KiB | R-03、FR-022 |
| `READ_BUF` | 64 KiB | IF-001 §4 |
| `WRITE_CHUNK` | 4 KiB | R-01 |
| `RESIZE_SETTLE` | 50 ms | IF-001 §3.3 |
| `FRAME_MIN` | 16 ms | 03 §6.2 |
| `TERMINATE_WAIT` | 3,000 ms | BRL-015 2 |
| `EXIT_WAIT` | 3,500 ms（IDE の終了時） | A-006 |
| `PASTE_MAX` | 1,048,576 バイト | I-21 |
| スレッドのスタック | 64 KiB × 2 | Phase 0 第 5 回 |
| `COLS` の範囲 | 20〜1,000 | S-28 |
| `ROWS` の範囲 | 2〜500 | S-28 |
