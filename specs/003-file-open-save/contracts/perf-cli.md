# Contract: ulide-perf への追加（ファイルの E2E・開く時間・保存中の強制終了・読み込み中の入力遅延）

単位 #1 の `specs/001-app-shell-skeleton/contracts/perf-cli.md` と単位 #2 の `specs/002-text-editing-basics/contracts/perf-cli.md` に追加する。
共通の約束（Release exe、1 行 JSON を標準出力、終了コード 0＝合格／1＝不合格／2＝測定失敗、測定中は触らない）は同じ。
テスト用のファイルは `target/ulide-perf/data/`、作業フォルダは `target/ulide-perf/work/<run>/` に作り、終了時に ACL・属性・ロックを必ず戻す（R-13）。管理者権限は使わない。

## 1. 準備ファイル（`ulide-perf` が生成）

| 名前 | 内容 |
| -- | -- |
| `utf8_ja.txt` | 「日本語のテキスト\nSecond line\n」（BOM なし、LF） |
| `sjis.txt` | 「日本語」の Shift_JIS（`93 FA 96 7B 8C EA 0D 0A`） |
| `binary.exe` | `ulide-perf.exe` 自身のコピー |
| `empty.txt` | 0 バイト |
| `max.txt` ／ `over.txt` | 50,000,000 ／ 50,000,001 バイト（ASCII の行、LF） |
| `s3_10mb.txt` | S3：10,000,000 バイト、LF、1 行約 50 バイト、1 行おきに日本語（M-037 §4.5、Phase 0 `measure5.ps1` と同じ規則） |
| `bom.txt` ／ `nobom.txt` ／ `crlf.txt` | BOM 付き 3 行 LF ／ BOM なし 3 行 LF ／ 全 3 行 CRLF |
| `mixed31.txt` ／ `mixed11.txt` | LF 3 行 ＋ CRLF 1 行 ／ LF 1 行 ＋ CRLF 1 行 |
| `run.bat` ／ `build.rs` | `@echo off\r\necho hi\r\n` ／ `fn main() {}\n` |
| `noread.txt` | `icacls /deny <user>:(RD)` を付ける（データの読み取りだけ拒否。`(R)` では選択ダイアログ自体が扱えない：ASSUMPTION A-024） |
| `ro.txt` | `FILE_ATTRIBUTE_READONLY` |
| `nocreate\target.txt` | フォルダ `nocreate` に `icacls /deny <user>:(WD,AD)`（継承なし） |
| `one_mb.txt` | 1,048,576 バイト、LF |

## 2. `ulide-perf e2e`（ステップの追加：`--only file`）

IDE を起動し直して次を順に行う。「開く(p)」＝ Ctrl+O → `#32770` のダイアログを待つ → `KEYEVENTF_UNICODE` で p のフルパス → Enter。「保存先(p)」＝ 保存ダイアログで同じ操作。
各ステップの後は probe（§4）が期待の状態になるまで最大 5 秒待つ。`children` ＝ IDE を親に持つプロセスの数（Toolhelp）。

| ステップ | 操作 | 判定 | 対応 |
| -- | -- | -- | -- |
| E40 | Ctrl+N | probe `doc.name`＝「無題-2」、`dirty` false、`len` 0 | AC-021、A-009 |
| E41 | 「a」Enter「b」→ Ctrl+S → 保存先(`work/new1.txt`) | ファイルのバイト列＝`a\nb`。`doc.name`＝`new1.txt`、`dirty` false、タイトルに「●」なし | AC-040、AC-047 |
| E42 | 開く(`utf8_ja.txt`) | probe `hash`＝ファイル内容の FNV-1a、`doc.name`。画面：本文 1 行目に `fg` の画素 | AC-022 |
| E43 | End →「x」→ タイトルを `GetWindowTextW` → Ctrl+S | 保存前：`dirty` true、タイトル「utf8_ja.txt● — …」、`doc` の表示に「● 未保存」。保存後：ファイル＝期待のバイト列、`dirty` false | AC-040、FR-027〜029 |
| E44 | 「y」→ Ctrl+Shift+S → 保存先(`work/copy.txt`) | `copy.txt`＝内容、`utf8_ja.txt` のハッシュが E43 の後と同じ、`doc.name`＝`copy.txt` | AC-041 |
| E45 | Ctrl+Shift+S → 保存先(`work/new1.txt`) → probe `dialog`＝C-005 → Esc ／ もう一度 → Alt+O | Esc：`new1.txt` のハッシュ不変。Alt+O：`new1.txt`＝内容 | AC-042 |
| E46 | 開く(`sjis.txt`) → `dialog`＝E-101 → Enter ／ 開く(`binary.exe`) → E-101 → Enter | 両ファイルのハッシュ不変、`children` 0、文書は E45 のまま | AC-023、AC-081 |
| E47 | 開く(`empty.txt`) | `len` 0、`doc.enc`＝UTF-8 | AC-024 |
| E48 | 開く(`max.txt`) ／ 開く(`over.txt`) | max：`doc.name`＝max.txt。over：`dialog`＝E-102 | AC-025 |
| E49 | 開く(`noread.txt`) ／ perf が `locked.txt` を共有 0 で開いたまま開く(`locked.txt`) | どちらも `dialog`＝E-103、`dialog_kind`＝PermissionDenied ／ Locked | AC-026 |
| E50 | 開く(`ro.txt`) →「z」→ BackSpace | `doc.ro` true、`hash` 不変、`notice`＝I-006。Ctrl+S → 保存ダイアログが出る（M-21）→ 保存先(`work/ro_copy.txt`) → `doc.ro` false、`ro.txt` のハッシュ不変 | AC-027 |
| E51 | `bom.txt`・`nobom.txt`・`crlf.txt` のそれぞれ：開く → Ctrl+Home → End →「!」→ Ctrl+S | BOM の有無が同じ、1 行目以外のバイト列が同じ、1 行目は「…!」＋元の改行 | AC-045 |
| E52 | 開く(`mixed31.txt`) → Ctrl+End → Enter →「e」→ Ctrl+S | 追加した改行が LF、CRLF の行はそのまま。`doc.eol`＝「混在 (LF)」 | AC-046 |
| E53 | 開く(`mixed11.txt`) → Ctrl+End → Enter →「e」→ Ctrl+S | 追加した改行が LF（設定の既定値） | AC-048 |
| E54 | 各準備ファイル（bom・nobom・crlf・mixed・utf8_ja）を開く → 編集せず Ctrl+S | 保存後のバイト列が保存前と完全一致 | SC-006 |
| E55 | 開く(`nocreate/target.txt`) →「q」→ Ctrl+S | `dialog`＝E-104（PermissionDenied）、`dirty` true、ハッシュ不変 | AC-043 |
| E56 | 開く(`utf8_ja.txt`) → perf がファイルに追記 →「w」→ Ctrl+S → C-006 → Esc ／ Ctrl+S → C-006 → Alt+O | Esc：ディスクは perf の追記後のまま。Alt+O：ディスク＝IDE の内容 | A-004 |
| E57 | 「v」（dirty）→ 開く(`run.bat`) → C-004 → Esc ／ もう一度 → Alt+N | Esc：文書・内容が変わらない。Alt+N：`doc.name`＝run.bat、内容＝ファイル | A-001、A-008 |
| E58 | 開く(`build.rs`) | 内容が表示される、`children` 0、E57 以降に新しいプロセス（run.bat・cmd.exe）が起動していない | AC-081 |
| E59 | Ctrl+O → Esc | 文書・`dialog` null、何も変わらない | FR-003 |

出力は単位 #1 と同じ形式（`steps` に E40〜E59 を追加）。`--only file` で E40〜E59 だけ。

## 3. 追加のサブコマンド

### 3.1 `ulide-perf open [--runs 20] [--file <path>] [--exe <path>]`（NFR-007、AC-092）

1. `--file` が無ければ `s3_10mb.txt` を使う（無ければ生成）。
2. 各回：名前付きイベント `X` と `X.opened` を作り、`ULIDE_PERF_READY=X`、`ULIDE_PERF_OPEN=<file>` で IDE を起動 → `X` を待って QPC `t0` → `X.opened` を待って `t1`（タイムアウト 10 秒で失敗 1 回）→ `WM_CLOSE` → 終了を待つ（5 秒、過ぎたら `TerminateProcess`）。
3. 出力：`{"kind":"open","file_bytes":10000000,"runs":20,"open_ms":{"p50":..,"p95":..,"max":..},"failures":k,"budget_ms":500,"pass":p50<=500 && failures==0}`（ASM-067：中央値で判定）。

### 3.2 `ulide-perf savekill [--runs 20] [--exe <path>]`（AC-044、SC-004）

1. 各回：`one_mb.txt` を作り直し（保存前のハッシュ H0）、`ULIDE_PERF_OPEN` で開いて `.opened` を待つ → Ctrl+End →「k」→ 保存後の期待ハッシュ H1 を計算 → Ctrl+S → 0〜20 ms の乱数待ち → `TerminateProcess`。
2. ファイルのハッシュが H0 か H1 であることを確かめる。同じフォルダの `*.tmp-*`・`*.bak-*` の残りは数えて記録する（失敗ではない：IF-009 §5）。`*.bak-*` は PO 判断 2026-11-29 以降は作られないが、念のため数える。
3. 出力：`{"kind":"savekill","runs":20,"before":a,"after":b,"corrupt":0,"leftover_tmp":t,"pass":corrupt==0}`。

### 3.3 `ulide-perf latency --during-open <path> [--samples 100]`（NFR-009、AC-094 のファイル部分）

1. 各回：`ULIDE_PERF_READY`・`ULIDE_PERF_OPEN=<path>`・`ULIDE_PERF_INPUT_LOG` で起動 → READY の直後から 10 ms 間隔で「a」を送る → `.opened` が立つか C-004 が出たら送るのを止める。C-004 には Alt+N で答え、`.opened` を待つ。50 ms ごとに `IsHungAppWindow`。
2. 終了後に入力ログを読み、受信時刻が READY と読み込み完了（IDE の記録する `load_done`）の間の標本だけを採る。100 個たまるまで起動を繰り返す（最大 200 回）。
3. 出力：`{"kind":"latency_during_open","file_bytes":..,"samples":100,"input_latency_ms":{"p50":..,"p95":..,"max":..},"hung":false,"launches":n,"budget_ms":100,"pass":p95<=100 && !hung}`。

## 4. EditorProbe の追加（単位 #2 の §3 の JSON にフィールドを足す）

```json
{"…単位 #2 のフィールド…",
 "doc":{"name":"utf8_ja.txt","dirty":false,"ro":false,"enc":"UTF-8","eol":"LF","loading":false,"saving":false},
 "dialog":"E-101","dialog_kind":"InvalidEncoding","notice":"I-006","load_done_qpc":123456789}
```

| フィールド | 内容 |
| -- | -- |
| `doc.name` | 表示名（パスは含めない） |
| `doc.eol` ／ `doc.enc` | ステータスバーの表示文字列と同じ |
| `dialog` ／ `dialog_kind` | 表示中の C-／E- の ID と、E- の場合は `ErrorKind`。無ければ null |
| `notice` | ステータスバーの I- の ID。無ければ null |
| `load_done_qpc` | 最後の読み込みの結果を UI が受け取った時刻（QPC）。§3.3 の標本の区切り |

内容の文字列・パスは返さない（原則 V）。`ULIDE_PERF_READY` が無いときは応答しない（単位 #2 と同じ）。
