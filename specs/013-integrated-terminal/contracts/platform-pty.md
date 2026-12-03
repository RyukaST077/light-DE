# Contract: platform の追加（疑似コンソール・描画・測定）

対象：`crates/platform`（トレイト・型・Fake）と `crates/platform-win32`（実装）。既存のトレイトへの追加はすべて既定の実装つき（他の単位の作業を壊さない）。

## 1. `Pty`・`PtyControl`・`PtySink`（`crates/platform/src/pty.rs`、新規）

型は data-model.md §3。約束：

| # | 約束 |
| -- | -- |
| P1 | `Pty::start` は制御スレッドを 1 本作って直ちに戻る。UI スレッドでファイル・プロセスの操作をしない。スレッドを作れなければ `Err(Internal)` |
| P2 | 起動の結果は必ず 1 回 `PtySink::spawned` で届く。`Err` のとき、作った資源（パイプ・疑似コンソール・プロセス・スレッド）はすべて片付け済みで、続けて `ended` は来ない |
| P3 | `spawned(Ok)` の後、`output` は読み取りスレッドから 0 回以上、`ended` は最後に必ず 1 回。`ended` の後に呼び出しは来ない |
| P4 | `write` は待ち行列へ積むだけで戻る（FR-008）。起動前に積んだものは起動後に送る。`ended` の後は捨てる |
| P5 | `resize` は最後の値を 50 ms 落ち着いてから 1 回だけ OS へ渡す（20 × 2 に丸める：S-28） |
| P6 | `process_count` はジョブ内のプロセス数（シェル＋子孫、conhost を含まない）。取れなければ `None` |
| P7 | `close` は非同期：終了の要求 → 最大 3,000 ms → 強制終了。結果は `ended(Closed／ForceKilled)`。シェルが先に自ら終わっていれば `ended(Exited)` が既に来ている（2 回目は来ない） |
| P8 | `wait(ms)` は `ended` まで（スレッドの終了まで）最大 `ms` 待つ。IDE の終了のときだけ使う |
| P9 | `join` は `ended` の後に呼ぶ。そのときスレッドは終わっている（待たない） |
| P10 | シェルが自ら終わる（`exit`・異常終了・外部からの強制終了）と、1 秒以内に `ended(Exited, Some(code))` が来る |
| P11 | 読み取り・制御のスレッドのパニックは `catch_unwind` で受け、資源を片付けて `ended(Panic)`。IDE に波及しない（NFR-010） |
| P12 | 何もしていない間（出力なし・入力なし・保留の大きさの変更なし）、2 本のスレッドは OS の待ちで止まっていて CPU を使わない |

### 1.1 Fake（`fake` 機能）

- `FakePty::new()` → `(FakePty, FakePtyHandle)`。`start` は記録して、`handle.spawn_ok(pid)`／`spawn_err(e)`／`output(bytes)`／`end(reason, code)` を試験が呼ぶと、同じスレッドで `PtySink` を呼ぶ。
- `handle.writes()`・`resizes()`・`closes()`・`set_process_count(Option<usize>)`・`set_children(vec)`。

### 1.2 テスト（`cargo test -p ulide-platform --features fake`）

| ID | 内容 |
| -- | -- |
| PF01 | `FakePty` の start → spawn_ok → output → end の順に sink が呼ばれる |
| PF02 | spawn_err の後は end が来ない（P2） |
| PF03 | end の後の output・write は捨てられる（P3・P4） |

## 2. Win32 の実装（`crates/platform-win32/src/pty.rs`、`job.rs`）

手順は IF-001 §3.1（R-02 の `STARTF_USESTDHANDLES` を加える）、閉じる順序は R-04、待ちは R-01・R-06。`windows` の feature：`Win32_System_Console`、`Win32_System_JobObjects`、`Win32_System_Pipes`、`Win32_System_Threading`（既存）、`Win32_System_ProcessStatus` は使わない（名前は `QueryFullProcessImageNameW`）。不足分だけ足す。

### 2.1 シェルのパスの解決（`resolve_shell`）

IF-001 §3.1・M-026 §4.1。制御スレッドで行う。

### 2.2 テスト（`cargo test -p ulide-platform-win32`。実際の cmd.exe を使う。CI で動く）

| ID | 内容 |
| -- | -- |
| PW01 | `resolve_shell("cmd.exe")` がシステムのフォルダの cmd.exe。`"cmd"` も同じ（`.exe` を補う） |
| PW02 | `resolve_shell("no_such_shell_xyz.exe")` は `Spawn`（`ERROR_FILE_NOT_FOUND`）。相対・空の `PATH` の要素は飛ばす |
| PW03 | cmd.exe を起動して `echo PW03` を書き、5 秒以内に `PW03` を含む出力が来る |
| PW04 | `exit` を書くと 1 秒以内に `ended(Exited, Some(0))`（P10）。スレッドは終わっている |
| PW05 | `TerminateProcess` でシェルを止めると `ended(Exited, Some(1))` |
| PW06 | `ping -n 30 127.0.0.1` の実行中に `process_count() >= Some(2)`、`child_names(3)` に `PING.EXE`（大文字・小文字を区別しない） |
| PW07 | `ping -n 30 127.0.0.1` の実行中に `close` → 4 秒以内に `ended(Closed／ForceKilled)`、ジョブのプロセス 0。強制終了の経路は内部の `close_with_wait(0)`（テスト用、待ち時間 0）で `ended(ForceKilled)` になることを確かめる（終了要求を無視する子の実アプリでの確認は E264） |
| PW08 | 何もしていない状態で 2 秒間、2 本のスレッドの CPU 時間が増えない（P12、`GetThreadTimes`） |
| PW09 | `resize` を 10 ms ごとに 20 回 → `ResizePseudoConsole` の呼び出しは 1 回（内部の数え上げ）、値は最後の値 |
| PW10 | `fail_next` を立てて start → `spawned(Err(Spawn))`、子プロセス・スレッドが残らない |
| PW11 | IDE が標準ハンドルを持つ状態（テストの実行そのもの）でも、シェルの出力が疑似コンソール側に来る（FR-006） |
| PW12 | 存在しない `cwd` を渡すとホームフォルダで起動する（IF-001 §3.1 の備考） |

## 3. 描画の追加（`crates/platform/src/ui.rs`・`crates/platform-win32/src/text.rs`）

### 3.1 `layout_owner::TERMINAL`

```rust
/// ターミナルの行（単位 #12）。下位 8 ビット 0x04、上位はセッションの番号（1 ウィンドウ 1 つなので 0）。
pub const TERMINAL: u32 = 0x04;
pub const fn terminal_owner(n: u32) -> u32 { TERMINAL | ((n % 0x00FF_FFFE) << 8) }
```

- 表（doc コメント）に `0x04`（ターミナルの行、`line` は行の通し番号）を足す。衝突しないことのテストに `TERMINAL` を足す（`text_owner` は下位 8 ビットが 0x01 なので重ならない、予約域 `0xFFFF_FF00..` より小さい）。

### 3.2 `TextShaper::shape_grid_line`

```rust
/// 桁の格子に合わせた 1 行（単位 #12）。`cells[i]` は `text` の i 番目の文字のセル数（0・1・2）、
/// `bold` は太字の範囲（UTF-8 のバイト位置）。既定の実装は `shape_line`。
fn shape_grid_line(&self, key: LayoutKey, text: &str, font: FontRole, cell_w: f32, cells: &[u8], bold: &[(u32, u32)]) -> ShapedLine {
    let _ = (cell_w, cells, bold);
    self.shape_line(key, text, font)
}
```

- Win32：`build_line_inner` の後、(1) `bold` を `SetFontWeight(DWRITE_FONT_WEIGHT_BOLD)`、(2) すべての文字が ASCII でなければ、`GetClusterMetrics` の幅と `cells × cell_w` の差を `IDWriteTextLayout1::SetCharacterSpacing(lead, trail, 0, range)` で埋める（前後に半分ずつ、広すぎるときは負）。`stops` は調整後の値。
- キャッシュの項目に「書式のハッシュ」（`cell_w` のビット・`cells`・`bold` の FNV-1a）を持たせ、当たりの判定は「枠・役割・テキスト・書式のハッシュ」。`shape_line` の項目は書式のハッシュ 0（既存の動きは変わらない）。

| ID | 内容 |
| -- | -- |
| PW13 | ASCII の行：`stops` の各間隔が `cell_w` に等しい（±0.01 DIP） |
| PW14 | 「aあb漢c」（cells 1,2,1,2,1）：各文字の開始の x が `col × cell_w`（±0.5 DIP） |
| PW15 | 同じキー・テキストで `bold` だけ違うと作り直す（キャッシュの項目が置き換わる）。同じなら当たる |
| PW16 | 既存の `shape_line` の結果が変わらない（単位 #2〜#16 のテストが全合格） |

## 4. 測定の入口（`crates/platform-win32/src/perf.rs`・`window.rs`）

- `WM_APP + 0x55`（`WM_PERF_TERM`）：`ULIDE_PERF_READY` のときだけ。wParam 1 → `WindowHandler::perf_term(1)` → app が `Win32Pty::fail_next_spawn()` を立てる（A-008）。
- `WindowHandler::probe_terminal() -> Option<TerminalProbe>`（既定 `None`）を probe の JSON に `"terminal": {...}` として足す。

```rust
pub struct TerminalProbe {
    pub state: &'static str,         // "none" | "starting" | "running" | "exited" | "closing"
    pub shell_pid: u32, pub cols: u16, pub rows: u16,
    pub cursor: (u16, u16), pub cursor_visible: bool,
    pub row_hash: Vec<u64>,          // 表示中の各行のテキスト（行末の空白を除く）の FNV-1a。内容は出さない
    pub scrollback: usize, pub view_offset: usize,
    pub top_line_hash: u64,          // 表示の先頭行のハッシュ（AC-070 の判定用）
    pub exit_code: Option<i64>,
    pub paints: u32, pub notifies: u32, pub frame_timer_fires: u32,
    pub last_output_qpc: u64, pub last_paint_qpc: u64,
    pub header_exited: bool, pub panel_visible: bool,
    pub body: (f32, f32, f32, f32),  // 本体の矩形（DIP）。E2E の画素の位置（E248・E251）
    pub cell: (f32, f32),            // セルの大きさ（DIP）
    pub focused: bool,               // フォーカスがターミナルにある（E244・E263）
}
```

- 実装の注記：`body`・`cell`・`focused` は E2E（画素の位置・F6 の判定）のために実装で足した。

- 内容・パスを出さない（FR-040）。行の比較は測定ツールが期待する文字列のハッシュを計算して行う。
