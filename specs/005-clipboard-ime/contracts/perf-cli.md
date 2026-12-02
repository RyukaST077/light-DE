# Contract: ulide-perf への追加（クリップボード・IME の E2E と IME の測定）

単位 #1〜#4 の `contracts/perf-cli.md` に追加する。共通の約束（Release exe、1 行 JSON を標準出力、終了コード 0＝合格／1＝不合格／2＝測定失敗・環境の不備、測定中は触らない、管理者権限を使わない、準備ファイルは `target/ulide-perf/data/`、作業フォルダは `target/ulide-perf/work/<run>/`）は同じ。
「開く(p)」・probe の待ち方（期待の状態まで最大 5 秒）は単位 #3・#4 と同じ。

## 1. perf のクリップボード操作（`crates/perf/src/clip.rs`、AC-030 の「他のアプリ」の役：A-016）

| 関数 | 内容 |
| -- | -- |
| `clip_set_text(&str)` | perf のメッセージ専用ウィンドウを所有者にして `CF_UNICODETEXT` を置く（改行はそのまま） |
| `clip_set_raw(&[u16])` | UTF-16 の列をそのまま置く（不正なサロゲート・途中の NUL の試験用） |
| `clip_get_text() -> Option<String>` | `CF_UNICODETEXT` を読む（最初の NUL まで） |
| `clip_empty()` | `EmptyClipboard`（テキストなしの状態） |
| `clip_seq() -> u32` | `GetClipboardSequenceNumber`（「変わっていない」の判定） |
| `clip_hold(ms)` | `OpenClipboard` したまま `ms` 保持する（別スレッド。IDE が開けない状態の試験） |

E2E の終了時に、開始前のクリップボードのテキストを戻す（利用者の環境を汚さない：原則 V）。

## 2. `ulide-perf e2e --only clip`（E80〜E90）

IDE を起動し直して順に行う。各ステップの後は probe が期待の状態になるまで最大 5 秒待つ。`h(s)` ＝ FNV-1a。

| ステップ | 操作 | 判定 | 対応 |
| -- | -- | -- | -- |
| E80 | 「日本語 abc 😀」Enter「line2」Enter「line3」（`KEYEVENTF_UNICODE`）→ Ctrl+A → Ctrl+C | `clip_get_text()`＝「日本語 abc 😀\r\nline2\r\nline3」、`hash` 不変 | AC-030 前半、FR-001、FR-002 |
| E81 | `clip_set_text("メモ帳から\r\n2行目\r\n")` → Ctrl+End → Ctrl+V | `hash`＝h(E80 の内容 ＋「メモ帳から\n2行目\n」)、カーソルが末尾（`line`＝6、`col`＝1）。画面：5 行目の本文に `fg` の画素 | AC-030 後半、FR-004、FR-005 |
| E82 | Ctrl+Home → Shift+End → Ctrl+X | クリップボード＝「日本語 abc 😀」、1 行目が空（`line_len`(1)＝0）。続けて Ctrl+Z → `hash`＝E81 の後 | AC-030 切り取り、FR-003、FR-007 |
| E83 | Ctrl+Home → Shift+→ ×3 → `clip_set_text("XY")` → Ctrl+V → Ctrl+Z | 貼り付け後：1 行目＝「XY abc 😀」。Ctrl+Z 1 回で E82 の Undo 後と同じ `hash` | US1-4、US1-5 |
| E84 | Ctrl+End → `clip_set_raw([0x61, 0xD800, 0x62, 0, 0x63])` → Ctrl+V | 末尾の行＝「a\u{FFFD}b」（`line_hash`）。「c」は入らない | FR-006 |
| E85 | `clip_hold(2000)` の間に Ctrl+V → probe | probe の応答が 200 ms 以内（UI が止まらない）、`hash` 不変、`notice` null。`clip_hold` 終了後に Ctrl+V → 貼り付けられる | FR-008、I-03 |
| E86 | `clip_empty()` → Ctrl+V ／ 選択なしで Ctrl+C | `hash` 不変 ／ `clip_seq()` 不変 | Edge |
| E87 | 開く(`ro.txt`) → Ctrl+A → Ctrl+C ／ Ctrl+X ／ `clip_set_text("z")` → Ctrl+V | Ctrl+C：クリップボード＝内容。Ctrl+X・Ctrl+V：`hash` 不変、`notice`＝I-006、Ctrl+X の後の `clip_seq()` 不変 | FR-010、A-002 |
| E88 | 新規タブ（Ctrl+N）に「abc」→ Ctrl+A → 本文を右クリック → `C` ／ Shift+F10 → `P`（`clip_set_text("Q")` の後）／ Alt+E → C | 右クリックの直後：probe `sel` 不変（カーソルが動かない）。C：クリップボード＝「abc」。P：内容＝「Q」。メニューバーの［編集］→［コピー］も同じ | FR-012、A-003、FR-011 |
| E89 | 開く(`tab_a.txt`) → タブを右クリック → `P` ／ 新規タブを右クリック → `P` → Esc | クリップボード＝`tab_a.txt` のフルパス ／ `clip_seq()` 不変（項目がグレー） | FR-013 |
| E90 | `clip_set_text(1 MB：日本語混じり 20,000 行、CRLF)` → Ctrl+N → Ctrl+V（QPC で時刻）→ probe の `lines`＝20,001 になるまで ／ Ctrl+A → Ctrl+C → `clip_seq()` が変わるまで | 貼り付け：≤ 500 ms、`hash`＝h(normalize_eol の結果)。コピー：≤ 500 ms、`clip_get_text()`＝元の CRLF の文字列 | SC-004、A-008 |

## 3. `ulide-perf e2e --only ime`（E91〜E99）

前提：日本語 IME（キーボード配列 `0x0411`）があること（`GetKeyboardLayoutList`）。無ければ終了コード 2（`"error":"no Japanese IME"`）。最初に IDE へ `WM_APP + 0x52`（wParam 1）で IME をオンにさせ、最後に wParam 0 で元に戻す（A-017）。IME の予測入力の学習を避けるため、入力は「nihongo」とその変換に限る。`VK_OEM_3` は送らない（M-034 §4.2）。

| ステップ | 操作 | 判定 | 対応 |
| -- | -- | -- | -- |
| E91 | Ctrl+N →「ab」（IME オフで `KEYEVENTF_UNICODE`）→ Home → → →（「ab」の間）→ IME オン → n i h o n g o | probe `ime.composing` true、`comp_hash`＝h("にほんご")、`hash`＝h("ab")（不変）、`doc.dirty` 不変。画面：キャレットの行の「a」の右から本文の文字色の画素が続き、行の下端から 2〜3 px 上に `fg` の横線（下線）がある。IME 標準の変換ウィンドウ（クラス `MSCTFIME Composition` 等）が可視で存在しない | AC-050、FR-014、FR-016 |
| E92 | Space → Space（候補一覧）→ 画面取り込み → 1 → Enter | 候補：キャレットの行の下端から 64 px 以内に、`bg` と異なる明るい枠の画素の帯（phase0 `ime.rs` の判定）があり、キャレットの行の矩形の上端・下端の行は IDE の色か本文の文字色（キャレット・変換中の文字列と下線。A-010）だけ（行に重ならない。ASSUMPTION A-022）。確定後：`hash`＝h("a日本語b")、`ime.composing` false、カーソルが「日本語」の直後 | AC-050、FR-017、FR-019 |
| E93 | BackSpace ×3 → Shift+→（「b」を選択）→ n i h o n g o → Space → Enter | `hash`＝h("a日本語")（選択が置き換わる）、確定が 1 回だけ | US2-6、A-005 |
| E94 | Enter →「x」（IME オフ）→ ↑ → IME オン → n i h o n g o（変換中）→ 2 行目の本文をクリック | probe：1 行目に「にほんご」が元の位置に確定、カーソルが 2 行目のクリック位置、`ime.composing` false | FR-020、I-22 |
| E95 | 開く(`tab_a.txt`) → 新規タブへ戻る → n i h o n g o（変換中）→ `tab_a` のタブをクリック | 新規タブの内容に「にほんご」が入り、`active`＝tab_a、tab_a の `hash` 不変 | FR-020、US3-2 |
| E96 | n i h o n g o → Esc（必要なら 2 回）| `ime.composing` false、`hash` 不変 | US2-5 |
| E97 | n i h o n g o（変換中）→ perf が自分の可視のウィンドウを `SetForegroundWindow` → 1 秒 → IDE を前面に戻す | 新規タブに「にほんご」が確定、`ime.composing` false、IDE の画面に変換中の表示が残らない | FR-020、A-004 |
| E98 | 開く(`ro.txt`) → n i h o n g o → Enter | `hash` 不変、`notice`＝I-006 | FR-022、A-002 |
| E99 | F6（ツリーへ）→ probe ／ F6（エディタへ）→ probe ／ すべてのタブを閉じる（確認は Alt+N）→ probe ／ Ctrl+N → probe | `ime.enabled`：false ／ true ／ false ／ true | FR-023、A-009 |

出力は単位 #1 と同じ形式（`steps` に E80〜E99 を追加）。

## 4. `ulide-perf ime [--cycles 30] [--shots <dir>] [--exe <path>]`（← phase0 `src/bin/ime.rs`）

1. `ULIDE_PERF_READY` と `ULIDE_PERF_INPUT_LOG` を付けて起動、READY を待つ。PWS を記録（`m0`）。
2. IME オン（`WM_APP + 0x52`）。各回：n i h o n g o → Space → Space → 画面取り込み（候補の判定）→ 1 → Enter → probe（「日本語」が 1 回だけ）→ BackSpace ×3 → probe（元に戻る）。
3. 全回の後に 3 秒待って PWS（`m1`）、続けて 10 秒のアイドル CPU（単位 #1 の `idle` と同じ計算）。
4. IME を元に戻し、`WM_CLOSE` → 入力ログから `kind = 1`（`WM_IME_COMPOSITION` の受信 → 描画完了）の組を読む。
5. 出力：`{"kind":"ime","cycles":30,"commit_ok":30,"double_insert":0,"candidate_below_line":30,"ime_latency_ms":{"p50":..,"p95":..,"max":..},"pws_mb":{"before":..,"after":..,"delta":..},"idle_cpu_pct":..,"dpi":..,"pass":..}`
   - 合否：`commit_ok == cycles`、`double_insert == 0`、`candidate_below_line == cycles`（SC-002）、`ime_latency_ms.p95 ≤ 16.7`（SC-003）、`pws_mb.delta ≤ 1.0` かつ `idle_cpu_pct ≤ 0.1`（SC-005）。
   - `--shots` で 1 回目の各段階の画面を BMP で保存する。

## 5. EditorProbe の追加

```json
{"…単位 #2〜#4 のフィールド…",
 "ime":{"composing":false,"comp_len":0,"comp_hash":"0000000000000000","cursor":0,
        "caret":[x,y,w,h],"line":[x,y,w,h],"enabled":true}}
```

| フィールド | 内容 |
| -- | -- |
| `comp_len` ／ `comp_hash` ／ `cursor` | 変換中の文字列のバイト数・FNV-1a・変換中のカーソル（バイト）。文字列そのものは返さない（原則 V） |
| `caret` ／ `line` | `set_caret` に最後に渡した矩形（物理ピクセル、クライアント座標） |
| `enabled` | `ImeControl::enable` の現在の値 |

## 6. 設計書への反映（原則 VI。タスクに含める）

M-037 §3 に `--only clip`／`--only ime`・`ime` サブコマンド・`WM_APP + 0x52` を、M-021 §4.3 のメッセージの表に `WM_APP + 0x52` を追記する。
