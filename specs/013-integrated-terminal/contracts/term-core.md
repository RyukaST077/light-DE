# Contract: `ulide-term`（画面のモデル）と core の閉じる判定

対象：新しい crate `crates/term`（OS・GUI なし）と `crates/core/src/close_flow.rs` の追加。`cargo test -p ulide-term`、`cargo test -p ulide-core`。テストはすべて表駆動（原則 IV、FR-041）。

## 1. 公開する面

| モジュール | 公開 | 根拠 |
| -- | -- | -- |
| `model` | `Model::new(cols, rows)`、`feed(bytes, reply)`、`grid()`、`modes()` | M-017 |
| `grid` | `Grid`（data-model §2.3 の操作）、`RowView`、`GridPos`、`Selection`、`DirtyRows` | M-018 |
| `width` | `cells(c) -> u8` | R-08 |
| `keys` | `encode(vk, ctrl, shift, alt, app_cursor) -> Option<Vec<u8>>` | M-032 §4.3 |
| `paste` | `prepare(text, bracketed) -> Vec<u8>` | R-13 |
| `session` | `Session`、`State`、`TermSink`、`Shared`、`Signal`、`TermEvent` | M-019、R-03 |

## 2. VT の解釈（VT01〜VT30）

決まったバイト列を `feed` して、グリッドのテキスト（行ごと）・属性・カーソル・モード・応答を比べる。

| ID | 入力 | 期待 |
| -- | -- | -- |
| VT01 | `hello\r\nworld` | 行 0 `hello`、行 1 `world`、カーソル (1,5) |
| VT02 | `abc\rX` | 行 0 `Xbc`（同じ行の書き換え） |
| VT03 | `50%\r\x1b[K100%` | 行 0 `100%`（進捗の書き換え：AC-066） |
| VT04 | `\x1b[31mR\x1b[0m` | `R` の前景 Indexed(1)、次の文字は既定 |
| VT05 | `\x1b[38;5;208mX` / `\x1b[38:5:208mX` | Indexed(208) |
| VT06 | `\x1b[38;2;1;2;3mX` / `\x1b[38:2::1:2:3mX` | Rgb(1,2,3) |
| VT07 | `\x1b[48;2;9;9;9m` `\x1b[101m` | 背景 Rgb、明るい背景 Indexed(9) |
| VT08 | `\x1b[1;4;7mX\x1b[22;24;27mY` | X は太字・下線・反転、Y は解除 |
| VT09 | `\x1b[2;3mX` | 淡色・斜体は無視（属性は既定） |
| VT10 | `\x1b[5;10H*` | (4,9) に `*` |
| VT11 | `\x1b[A\x1b[B\x1b[C\x1b[D\x1b[E\x1b[F\x1b[G\x1b[d` の範囲外 | 端で止まる |
| VT12 | `\x1b[2J` / `\x1b[1J` / `\x1b[0J` | 画面の消去（範囲） |
| VT13 | `\x1b[3J` | スクロールバックが空 |
| VT14 | `\x1b[K` 0／1／2 | 行の消去 |
| VT15 | `\x1b[2@` `\x1b[2P` `\x1b[2X` `\x1b[L` `\x1b[M` | 挿入・削除・消去（M-33） |
| VT16 | `\x1b7`…`\x1b8`、`\x1b[s`…`\x1b[u` | カーソルの保存・復元 |
| VT17 | `\x1b[?25l` / `\x1b[?25h` | カーソルの表示 |
| VT18 | `\x1b[?1h` / `\x1b[?1l` | `app_cursor` |
| VT19 | `\x1b[?2004h` | `bracketed_paste` |
| VT20 | `\x1b[6n`（カーソル (2,3)） | reply `\x1b[3;4R` |
| VT21 | `\x1b[c`・`\x1b[0c` | reply `\x1b[?1;0c` |
| VT22 | `\x1b[?1049hOK`、`\x1b[?1000hOK`、`\x1b[1;5rOK`、`\x1b]0;title\x07OK`、`\x1b]52;c;YWJj\x07OK`、`\x1bPq#0\x1b\\OK` | どれも `OK` だけが表示され、グリッドの他の変化・reply なし（AC-067、03 §3.4） |
| VT23 | 終端の無い `\x1b]52;` ＋ 1 MiB の `A` の後に `\x07OK` | メモリの増加 ≤ 4 KiB（OSC は 1 KiB で切り詰め：R-07）、`OK` が表示 |
| VT24 | 引数 40 個の CSI | 捨てられる（`ignore`）、パニックしない |
| VT25 | `\x1b[99999999H` | 値は丸められ、端で止まる |
| VT26 | 不正な UTF-8 `\xff\xfe` | U+FFFD が表示され、続きも表示 |
| VT27 | `\t` | 次の 8 の倍数の桁 |
| VT28 | `\x07`（ベル） | 何もしない |
| VT29 | 長い行（cols + 5 文字） | 行 0 が `wrapped=true`、残りが行 1 |
| VT30 | 記録した `cargo build`・`git diff --color`・`dir` の出力（`tests/data/*.bin`） | 期待のテキスト（`*.txt`）と色の位置に一致（M-017 §6） |

## 3. グリッド・スクロールバック・選択（GR01〜GR26）

| ID | 内容 |
| -- | -- |
| GR01 | 全角 `あ` は 2 セル（HEAD・TAIL）、カーソル +2 |
| GR02 | 行末の 1 セルに全角 → 空白を置いて次の行へ |
| GR03 | 結合文字 `e` + U+0301 は 1 セルで、テキストに残る |
| GR04 | 全角の右半分への上書きで左半分も空白になる |
| GR05 | 15,000 行の出力の後、スクロールバックは 10,000 行、最古の行は `5001 − rows`（行 1〜15,000 の連番、表示は最後の rows 行：AC-070。実装の注記：スクロールバックは画面の行とは別に 10,000 行を持つ。画面から押し出された行だけが入るので、最古の行は `15,000 − 10,000 − rows + 1`） |
| GR06 | スクロールバックの行を展開すると元のテキスト・属性・折り返しに戻る |
| GR07 | 1 文字ごとに色が変わる 120 桁の行：`runs` は 32 個まで、テキストは完全 |
| GR08 | 属性の表が満杯（4,097 種目）→ 参照されていない番号を回収、それも無ければ既定（パニックしない） |
| GR09 | `view_offset = 100` の状態で 1 行出力 → `view_offset = 101`（表示している行が動かない） |
| GR10 | `resize` で桁を減らす → 切り詰め、増やす → 空白。行を減らす → 上の行がスクロールバックへ、カーソル行が残る |
| GR11 | `resize(10, 1)` は 20 × 2 に丸める（S-28） |
| GR12 | `take_dirty` は変化のあった行だけ、2 回目は空 |
| GR13 | スクロールすると全体が dirty |
| GR14 | `selection_text`：行末の空白を除き、行は LF、`wrapped` の行はつなぐ |
| GR15 | 全角を含む選択で文字が欠けない・重ならない |
| GR16 | `word_at`：`C:\work\src\main.rs:12:5` がひとまとまり、`(foo)` の `foo` |
| GR17 | 選択中に出力でスクロール → 選択は同じ行（番号）を指す。捨てられた行にかかる選択は解除 |
| GR18 | 行の番号は単調増加、表示行・スクロールバックで一意 |
| GR19 | `clear` の後はスクロールバック 0、番号は続きから |
| GR20 | 10,000 行（120 桁・色付き：`flood` の生成器）でのスクロールバックの使用量の見積もり（`approx_bytes()`）≤ 3 MB |
| GR21 | 1 文字ごとに色の 120 桁 × 10,000 行の `approx_bytes()` ≤ 10 MB |
| GR22 | `cells()`：`a`=1、`あ`=2、U+0301=0、U+2500=1、U+4DC0=1、絵文字 U+1F600=2、曖昧幅 U+00B1=1 |
| GR23 | `visible_rows(view_offset)` の境界（0、最大、超過は丸め） |
| GR24 | カーソルの `pending_wrap`：最終桁に書いた後の `\r\n` で空行が増えない |
| GR25 | 消去・挿入は現在の背景色で埋める |
| GR26 | 解釈 10 MB（`flood` の生成器）が debug でもパニックせず、release の `termbench` で中央値 ≤ 500 ms（SC-005） |

## 4. キー・貼り付け（KC01〜KC16、PS01〜PS08）

| ID | 入力 | 期待 |
| -- | -- | -- |
| KC01 | Enter／BackSpace／Tab／Esc | `\r`／`0x7F`／`\t`／`0x1B` |
| KC02 | Ctrl+A … Ctrl+Z | `0x01`…`0x1A`（Ctrl+C は `0x03`） |
| KC03 | Ctrl+[ ／ Ctrl+\ ／ Ctrl+] | `0x1B`／`0x1C`／`0x1D` |
| KC04 | ↑↓→←（通常） | `ESC[A`〜`ESC[D` |
| KC05 | ↑↓→←（app_cursor） | `ESC O A`〜`ESC O D` |
| KC06 | Home／End | `ESC[H`／`ESC[F` |
| KC07 | Insert／Delete／PageUp／PageDown | `ESC[2~`／`ESC[3~`／`ESC[5~`／`ESC[6~` |
| KC08 | F1〜F4 | `ESC O P`〜`ESC O S` |
| KC09 | F5〜F9、F11、F12 | `ESC[15~`、`ESC[17~`〜`ESC[20~`、`ESC[23~`、`ESC[24~`（F6 は単位 #20 で追加。IDE の F6・Shift+F6 は表が先に処理する） |
| KC10 | F10 | `None` |
| KC11 | Shift+↑ ／ Ctrl+→ | `ESC[1;2A` ／ `ESC[1;5C` |
| KC12 | 修飾キー単独（Shift・Ctrl・Alt） | `None` |
| KC13 | 文字キー（修飾なし） | `None`（`WM_CHAR` で送る：R-12） |
| KC14 | Shift+PageUp ／ Shift+PageDown | `None`（スクロールバックの操作：view が処理） |
| KC15 | Ctrl+Shift+英字（束縛の無いもの） | Ctrl＋英字と同じ制御文字 |
| KC16 | 数字・記号の Ctrl（Ctrl+1 など） | `None` |
| PS01 | `a\r\nb\nc` | `a\rb\rc` |
| PS02 | bracketed、`x` | `ESC[200~x ESC[201~` |
| PS03 | bracketed、本文に `ESC[201~` | 本文から取り除かれる（A-011） |
| PS04 | 1 MiB + 10 バイト | 1,048,576 バイト以下で、UTF-8 の文字の途中で切れない |
| PS05 | 空文字列 | 空（送らない） |
| PS06 | 全角の文字列 | UTF-8 のまま |
| PS07 | 非 bracketed で ESC を含む | そのまま（変換しない） |
| PS08 | CR だけ | そのまま |

## 5. セッション（SN01〜SN22、`FakePty`）

| ID | 内容 |
| -- | -- |
| SN01 | `Session::new` は何もしない（`Pty::start` を呼ばない） |
| SN02 | `open` → Starting、`spawned(Ok)` → Running、見出し名 `cmd.exe` |
| SN03 | `spawned(Err(Spawn))` → NotStarted、E-301 の要求が 1 つ |
| SN04 | Running の `input` → `write` に同じバイト列、`view_offset = 0` |
| SN05 | Exited／Starting／Closing の `input` は捨てる |
| SN06 | `output` 1 回目で `wake` 1 回、`signal = Posted`。続けて 100 回の `output` で `wake` は増えない（R-03） |
| SN07 | UI が描き終えて `Idle` に戻した後の `output` で再び `wake` 1 回 |
| SN08 | `Held`（パネル非表示）の間は何回 `output` しても `wake` 0 |
| SN09 | `ended(Exited, 0)` → Exited(0)、最終行に I-301「[プロセスは終了しました（終了コード 0）]」、`wake` 1 |
| SN10 | `ended(Panic)` → Exited、終了コードは表示用に -1（I-301 の {code}） |
| SN11 | `close`（Running）→ Closing、`PtyControl::close` 1 回 |
| SN12 | Closing で `ended(Closed)` → NotStarted、モデルが空、`forget_owner` の要求 |
| SN13 | Closing で `open` → `reopen`、`ended` の後に `Pty::start` 2 回目 |
| SN14 | Exited で `open` → スクロールバックを捨てて Starting（S-26） |
| SN15 | `is_running`：`process_count` 2 → Some(true)、1 → Some(false)、`None` → None |
| SN16 | `running_children` は最大 3 |
| SN17 | `ended(ForceKilled)` → WARN `terminal.force_kill` の記録の要求 1 回（A-018） |
| SN18 | 問い合わせ `ESC[6n` の `output` → reply が書き込みの待ち行列へ |
| SN19 | `resize` → グリッドが直ちに変わり、`PtyControl::resize` に値が渡る |
| SN20 | 16 KiB を超える `output` はロックを分けて解釈する（`feed` の呼び出しが複数） |
| SN21 | 状態の表（data-model §2.6）の全遷移を 1 行ずつ |
| SN22 | `Ended` の後の `join` を 1 回だけ呼ぶ |

## 6. core：閉じる判定（TC01〜TC08、`close_flow.rs`）

`terminal_close(state, running: Option<bool>) -> TermCloseStep`（M-016 §4.6、BRL-006・BRL-015 の条件列）。

| ID | 状態 | running | 期待 |
| -- | -- | -- | -- |
| TC01 | NotStarted | — | Nothing |
| TC02 | Starting | — | CloseNow（起動を取り消して閉じる） |
| TC03 | Running | Some(false) | CloseNow |
| TC04 | Running | Some(true) | Ask（SCR-014） |
| TC05 | Running | None | Ask（判定の失敗は安全側） |
| TC06 | Exited | — | CloseNow |
| TC07 | Closing | — | Nothing |
| TC08 | Ask の後の「閉じる」の時点で既に Exited | — | CloseNow（再判定はしない） |
