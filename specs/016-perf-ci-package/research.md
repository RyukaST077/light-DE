# Research: 性能の自動測定・CI 品質ゲート・配布パッケージ（単位 #15）

調べた結果と決定。各項目は Decision / Rationale / Alternatives considered。

## 開始時点

- 配布する `ulide.exe`（Release）：単位 #14 の完了時点のビルド。比較用は `baseline/unit15/release/ulide.exe` に作る（`/target` の読み取りは権限設定で禁止のため）。
- リポジトリ：`origin` は GitHub の非公開リポジトリ（TBD-007）。`.github/`・`xtask/`・`deny.toml`・`about.toml`・`LICENSE` は無い。
- `docs/decisions/` は BP-102 の判定記録 1 件（`BP-102_term-vte-unicode-width.md`）だけで、`DEC-*.md` は 0 件。
- 外部ツール：cargo-deny・cargo-about は未導入（A-006 で導入する）。

## R-01 自動測定の組み立て方（既存のサブコマンドを子プロセスで呼ぶ）

- **Decision**: `ulide-perf run` は、自分自身の実行ファイル（`std::env::current_exe()`）を既存のサブコマンド（`startup`・`idle`・`latency --s2`・`open`・`latency --during-open`・`termperf --only tm2,tm4`）の引数で子プロセスとして順に起動し、標準出力の 1 行の JSON から値を取り出して `RawMetric` にする。子の終了コード 2（測定できなかった）・JSON の欠け・プロセスの異常終了は、その子が受け持つ指標の失敗として数える（n は予定の試行数、failures は n）。
- **Rationale**: 既存の測定手順（単位 #1〜#14 で受入済み）をそのまま使え、出力の形式も変えずに済む（A-009）。子プロセスに分けると、1 つのシナリオの失敗（パニック・ハング）が他のシナリオや記録の作成を巻き込まない（FR-004）。コードの追加は対応表と JSON の取り出しだけで最小。
- **Alternatives considered**: 各モジュールを値を返す関数に作り直して同じプロセスで呼ぶ（変更が広く、既存の受入をやり直す必要がある）／シェルスクリプト（PowerShell）で組み立てる（判定・記録を Rust のテストで網羅できない）。

## R-02 指標とシナリオの対応

| 指標（TBL-005 §2.6） | シナリオ | 子のコマンド | 取り出す値 |
| -- | -- | -- | -- |
| startup_cold_ms | S1 | `startup --runs N --cold` | median・p95・max（failures） |
| startup_warm_ms | S1 | `startup --runs N` | 同上（記録のみ） |
| idle_private_ws_mb・idle_commit_mb・gpu_mem_mb・idle_cpu_pct・total_mem_mb | S1 | `idle` | `pws_max_mb`・`commit_max_mb`（MiB → 10^6 の MB に換算）・`gpu_*`・`cpu_avg_pct`・PWS＋子の合計 |
| 同上 | S2 | `idle --s2` | 同上 |
| idle_cpu_pct | S2D | `idle --s2d`（新規：S2 で 1 文字入力 → 6 秒 → 測定） | `cpu_avg_pct` |
| input_latency_ms・input_latency_e2e_ms | S2 | `latency --s2 --samples N` | `input_latency_ms.p50/p95/max`・`input_latency_e2e_ms.p50/p95`・failures |
| open_10mb_ms | S3 | `open --runs N`（既定で 10 MB の S3） | `p50`・`p95`・`max`・failures |
| terminal_mem_delta_mb・shell_mem_mb・total_mem_mb | S4 | `termperf --only tm4` | `s4_delta_mb`・`shell_mem_mb`・合計（新規の項目 `s4_total_mb`） |
| heavy_input_latency_ms・not_responding_count | H1 | `latency --during-open <50 MB> --samples N` | `input_latency_ms`・`hung`（0/1） |
| 同上 | H2 | `termperf --only tm2` | `h2_input_p95_ms`・`h2_hangs` |
| exe_size_bytes・install_size_bytes | - | （子なし） | `--exe` のサイズ、`--package` のフォルダの合計 |
| soak_mem_ratio | L1 | `soak --minutes M`（新規） | `ratio` |

- **Decision**: 上表のとおり。メモリは TBL-005 の定義（MB ＝ 10^6 バイト）に換算する。既存のサブコマンドの出力（MiB）は変えない。`idle` は S1 でも GPU メモリ（内訳）を出すように足す（項目の追加だけ）。`termperf` の TM4 の出力に `s4_total_mb`（IDE＋子孫の PWS 合計）を足す。
- **Rationale**: 既存の項目の意味を変えずに、足りないもの（S2D、S1 の GPU、S4 の合計）だけを足す。
- **注記（設計書との差分）**: H1 の入力遅延は M-037 §4.3 では SendInput → 画面表示（e2e）だが、既存の `latency --during-open` と `termperf` の TM2 は IDE の入力ログの区間（受信 → 転送完了）で測っている（単位 #3・#12 の受入）。この単位では既存の値を使い、M-037 に注記する。e2e への変更は今後の課題として記録する。

## R-03 コールドスタート（スタンバイリストの破棄）

- **Decision**: `startup --cold` を新設し、各試行の前に `NtSetSystemInformation(SystemMemoryListInformation = 80, MemoryPurgeStandbyList = 4)` を呼ぶ。事前に `SeProfileSingleProcessPrivilege` を `AdjustTokenPrivileges` で有効にする。権限が無い・呼び出しが失敗したら「測定できなかった」（終了コード 2）とし、`run` はその指標を失敗（判定不能）にする（A-007）。既存の `--rammap <path>`（Sysinternals の RAMMap）は残す。
- **Rationale**: M-037 §4.3 のとおり。外部の実行ファイル（RAMMap）に頼らない。実装では `ntdll` から直接宣言して呼ぶ（`crates/perf/src/coldstart.rs`、A-021。perf だけで、配布物は変わらない）。
- **Alternatives considered**: RAMMap を前提にする（CI のランナーに別途の導入が要る）／OS の再起動（自動化できない）。

## R-04 データ領域の扱い

- **Decision**: 開発者の `%LOCALAPPDATA%\UltraLightIDE` を移動しない。既存の仕組み（各起動に使い捨ての `LOCALAPPDATA` を渡す `DataArea`／`AppDataDir`、`settings_guard`）で、測定ごとに空のデータ領域を使う。
- **Rationale**: M-037 §4.1 の「退避用フォルダへ移して戻す」より安全（途中で落ちても開発者のデータは動かない）で、同じ効果（空の状態での測定：FR-005）を得られる。既存のサブコマンドはすでにこの方式。
- **注記（設計書との差分）**: M-037 §4.1 手順 1 を「使い捨ての `LOCALAPPDATA` を渡す」に読み替える。M-037 に注記する。

## R-05 統計と判定（BRL-018）の置き場所

- **Decision**: `crates/perf/src/verdict.rs` に `stats`（中央値・最近傍順位の p95・最大・平均、小数 3 桁）、`METRICS`（16 行）、`judge_metric`、`overall`、`select_baseline` を純粋関数で置き、表駆動の単体テスト（V01〜）で BRL-018 の条件列を網羅する（NFR-019）。
- **Rationale**: M-038 §4・§6 のとおり。OS に触れないので速くテストできる。
- **Alternatives considered**: `ulide-core` に置く（配布物の crate に開発用のロジックを入れることになる：ASM-066 に反する）。

## R-06 JSON の読み書き（依存を増やさない）

- **Decision**: 書くのは既存の `report::json_str`／`json_num` で組み立てる。読むのは小さな JSON の値の解析器（`crates/perf/src/json.rs`：null・真偽・数値・文字列・配列・オブジェクト、入れ子 64 まで、どんな入力でも panic しない）を新しく書き、`xtask` からも `#[path]` で同じファイルを使う。
- **Rationale**: `serde_json` を入れない（憲章 原則 II。M-038 §3 は「開発用のみ」で許すが、測定記録の読み取り・`cargo metadata` の読み取りは小さな解析器で足りる）。1 つのファイルを 2 つの crate で共有し、二重管理を避ける。
- **Alternatives considered**: `serde_json`（開発用でも依存の監査・ビルド時間が増える）／既存の probe の `field` 方式（入れ子の配列を扱えない）。

## R-07 測定記録の追記（git）

- **Decision**: `crates/perf/src/record.rs` の `append(line, opts)` が IF-006 §3 の手順を `git` コマンド（`std::process::Command`）で行う。`--remote <name|path>`（既定 `origin`）と `--no-push`。一時的な worktree は `target/ulide-perf/records-<乱数>` に作り、終わったら `git worktree remove --force`。ブランチが無ければ `git worktree add --detach` の後に `git checkout --orphan perf-records` → `git rm -rf .` で空から作る。push は 60 秒で打ち切り（子プロセスを待ち、超えたら kill）、失敗時は最大 3 回やり直す。最終的に失敗したら `target/ulide-perf/perf-record.jsonl` に行を追記して終了コード 2。
- **Rationale**: IF-006 のとおり。追記のみの検査はバイト列の比較（`existing == new[..existing.len()]`）で行う。SHA-256 は検査には不要（バイト列で比べる）なので計算しない。
- **手元で送信しない既定**：`run` は CI（環境変数 `GITHUB_ACTIONS=true`）のときだけ送信し、手元では `--no-push` と同じ（A-004）。受入は `--remote <一時的な bare リポジトリのパス>` で行う。

## R-08 時刻と ID

- **Decision**: `SystemTime` の UNIX 時刻から暦日を計算して ISO 8601 UTC（ミリ秒）と `yyyyMMddTHHmmssZ` を作る（外部の crate なし）。乱数 8 桁の 16 進は `RandomState` のハッシュ ＋ 時刻 ＋ プロセス ID。
- **Rationale**: 依存を増やさない。

## R-09 測定環境の情報

- **Decision**: OS のビルド：`RtlGetVersion`（`Wdk_System_SystemServices`）とレジストリ `UBR`（`RegGetValueW` の読み取り。perf は配布物外）。CPU：`__cpuid` のブランド文字列。RAM：`GlobalMemoryStatusEx`。画面：`EnumDisplaySettingsW`（解像度・リフレッシュレート）と `GetDpiForSystem`（倍率）。描画方式：IDE を 1 回起動し、`GetPropW(hwnd, "ULIDE.RenderBackend")` が 1 なら `dwrite_gdi`。測定機の識別名・基準機か・ストレージは `--config perf-runner.toml`（リポジトリ外）から読み、無ければ `machine_id` ＝ コンピューター名、`is_reference=false`、`storage="unknown"`。コンパイラの版は `rustc -V`、コミットは `GITHUB_SHA` か `git rev-parse HEAD`、アプリの版は `crates/app/Cargo.toml`（ワークスペースの版）。
- **Rationale**: M-037 §4.4 のとおり。

## R-10 長時間試験（L1）

- **Decision**: `ulide-perf soak [--minutes 480] [--exe]` を新設。S2 で IDE を起動し、慣らしの 3 周（A-024）の後、10 秒待って 60 秒のアイドルの PWS の最大を「開始時」とし、指定時間が過ぎるまで次の 1 周を繰り返す：Ctrl+P → ファイル名 → Enter → 文字入力 → Ctrl+S → Ctrl+W、Ctrl+Shift+T（表示の切り替え）→ シェルが running になるのを待つ → `dir` → Enter → 2 秒待つ → ターミナルを閉じる（Alt+T, C）（A-020：ワークスペースを開くとプロンプトの文字列が変わるため、プロンプトの一致では待たない）。終わったら 10 秒待って 60 秒の最大を「終了時」とし、比を出す。途中で IDE が終了した・probe が応えないときは失敗（判定不能）。`run --kind soak` は `soak` を子として呼び、`soak_mem_ratio` だけを記録する。
- **Rationale**: M-037 §4.2 の L1。既存の E2E の操作部品（`input`・`probe`・`e2e_ctx`）を使う。
- **Alternatives considered**: 既存の E2E を繰り返す（操作が L1 と違い、測定区間を作れない）。

## R-11 xtask（品質ゲート・依存監査・パッケージ）

- **Decision**:
  - 置き場所：`xtask/`（ワークスペースの members に `"xtask"` を足す）。`.cargo/config.toml` に `[alias] xtask = "run --quiet --package xtask --"`。依存は `ulide-core`（TOML の読み取り：`settings::toml::parse`）だけ。外部の crate を足さない。`unsafe` は使わない（`#![forbid(unsafe_code)]`）。
  - `scan`：`.rs` を簡易の字句分割（行コメント・ブロックコメント（入れ子）・文字列・生文字列・文字リテラルを読み飛ばす）して識別子の列にし、規則（`xtask/scan-rules.toml`）の識別子の前方一致・完全一致・パス（`std::net`）で照合する。`Cargo.toml` の `windows` の features は文字列なので、規則 `net-features` は `Cargo.toml` の行の文字列を照合する。対象は `crates/**` の `.rs` と `Cargo.toml`（`prototype/`・`target/` は除く）。許可の例外はファイル単位（`pty.rs` の `CreateProcessW`、`theme.rs` の `RegGetValueW`（読み取りは規則の対象外：書き込み系だけを検出）、`term/tests/vt23_memory.rs` の `unsafe`（テスト専用の数える割り当て器）など）。
  - `deps-direction`：`cargo metadata --format-version 1 --no-deps` の `packages[].dependencies[].name` から workspace の辺を作り、00_Module_Common §3 の禁止辺と `ulide-core`／`ulide-term` → `windows` を検出する。
  - `decisions`：`git merge-base <base> HEAD` を基点に `git diff --name-status -M <base> HEAD -- docs/decisions/`（A-014）。
  - `audit`：`cargo deny --manifest-path crates/app/Cargo.toml check licenses bans sources` と `cargo deny --manifest-path crates/app/Cargo.toml --format json check advisories`。`--manifest-path crates/app/Cargo.toml` と `deny.toml` の `[graph] exclude-dev = true` で配布物の閉包に限る。CVSS は JSON の診断の `advisory.cvss`（ベクトル文字列 `CVSS:3.x/AV:…`）から CVSS v3.x の基本値の式で点数を計算する（xtask の小さな実装、FIRST の仕様の例でテスト）。ベクトルが無い・v3 以外（v4 等）・解析できないものは 7.0 以上とみなす（仮置き M-61）。`deny.toml` には `[licenses.private] ignore = true`（workspace の crate は `publish = false` でライセンスの欄が無い：DEP-005 の未決のため）と `unused-allowed-license = "allow"` を置く（開始時点の試行で、この 2 つが無いと workspace の crate が unlicensed で失敗した）。開始時点の試行（2026-12-04、cargo-deny 0.22.3）：advisories・bans・sources・licenses とも errors 0。
  - `licenses`：`cargo about generate --manifest-path crates/app/Cargo.toml about.hbs`。テンプレートで TBL-007 の一覧部・本文部を出し、xtask が BOM ＋ CRLF にして `target/package/THIRD_PARTY_LICENSES.txt` に書く。`Cargo.lock` の SHA-256（xtask 内の小さな実装、テストベクトルで確認）を見出しに入れる。
  - `package`：zip は Windows 標準の `tar.exe`（bsdtar）で `tar -a -c -f <zip> -C target/package <4 ファイル>` で作る（Deflate、階層なし）。`LICENSE` が無ければ zip を作らず失敗、`--check` は警告で続ける（A-005）。
- **Rationale**: M-039 のとおりで、依存を増やさない。zip は OS の標準の道具で足りる（Windows 10 1803 以降に `tar.exe` が標準で入っている）。
- **Alternatives considered**: `regex`・`serde_json`・`zip` の crate（依存が増える）／PowerShell の `Compress-Archive`（PowerShell の起動が遅く、引数の引用が壊れやすい）。

## R-12 CI の定義

- **Decision**: `.github/workflows/ci.yml`（`pull_request` と `push: main`、`windows-latest`、`Swatinem/rust-cache` は使わず `actions/cache` で `~/.cargo` と `target` を保存、`cargo install --locked cargo-deny cargo-about` は `~/.cargo/bin` のキャッシュがあれば省く、`cargo xtask ci`、`THIRD_PARTY_LICENSES.txt` を成果物に）。`.github/workflows/perf.yml`（`push: main` で `--kind auto`、`schedule`（週 1 回、月曜 03:00 JST ＝ 日曜 18:00 UTC）と `workflow_dispatch` で `--kind soak`、`runs-on: [self-hosted, windows, perf]`、`permissions: contents: write`、`concurrency` で同時に 1 つ、`perf-record.jsonl` を成果物に）。
- **Rationale**: M-039 §2・M-037 §2・ADR-016。actions は GitHub 公式（`actions/checkout`・`actions/cache`・`actions/upload-artifact`）だけを使い、第三者の action を入れない（依存の最小化）。
- **注記**: 実際の GitHub 上での実行は、利用者が push した後に確かめる（A-002）。ランナーの登録は TBD-007（A-003）。

## R-13 性能への影響

- **Decision**: IDE 本体（`ulide-app` とその依存）のコードは変えない。配布する `ulide.exe` はこの単位の前後でバイト数が同じことを確かめる（SC-009）。起動・アイドルは前のビルドと交互に測る。
- **Rationale**: 憲章 原則 I。この単位の成果物はすべて配布物外（ASM-066）。
