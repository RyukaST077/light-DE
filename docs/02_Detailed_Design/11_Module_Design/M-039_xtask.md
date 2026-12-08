# M-039 xtask

← FNC-039、FNC-040、BAT-003、BAT-004、RPT-003、RPT-004、TBL-006、TBL-007、NFR-003、NFR-006、NFR-013、NFR-016、NFR-017、NFR-019、FR-068、CON-009、ADR-001、ADR-014、ADR-015、ADR-016 ／ データ → [TBL-006](../06_Data_Design/TBL-006_decision_record.md)、[TBL-007](../06_Data_Design/TBL-007_third_party_licenses.md) ／ → M-038、[00_Module_Common](00_Module_Common.md) §1.2、§3、仮置き M-13

## 1. 概要
開発用のタスクランナー（`cargo xtask <サブコマンド>`）。CI の品質ゲート（BAT-003、FNC-039）、依存監査とライセンス一覧の生成（BAT-004、RPT-004）、判定記録の保護（TBL-006、RPT-003）、ソース検査（仮置き M-13）、配布パッケージの作成とサイズ検査（FNC-040）を行う。CI とローカルで同じコマンドを使う。

## 2. パッケージ/配置
- **Package**: `xtask`（bin、配布物外）
- **File**: `xtask/src/main.rs`、`ci.rs`、`scan.rs`、`deps.rs`、`licenses.rs`、`package.rs`、`decisions.rs`
- **ワークフロー**：`.github/workflows/ci.yml`（ホスト型 `windows-latest`、Pull Request と main への取り込み）
- **設定**：`deny.toml`、`about.toml`／`about.hbs`（cargo-about のテンプレート）、`xtask/scan-rules.toml`

## 3. 依存関係
- 外部コマンド：`cargo`（fmt、clippy、test、build、metadata）、`cargo-deny`、`cargo-about`、`git`
- M-038：`xtask perf append <file>` は `ulide-perf append raw <file>` を呼ぶ

## 4. 公開メソッド/関数定義（サブコマンド）
### 4.1 `ci`（BAT-003 と BAT-004 の全体）
#### 処理フロー
1. `cargo fmt --all -- --check`
2. `cargo clippy --workspace --all-targets -- -D warnings`
3. `cargo test --workspace --no-fail-fast`（決定表のテスト：NFR-019。1 つの crate が失敗しても残りの crate も実行し、失敗をまとめて出す）
4. `scan`（§4.2）、`deps-direction`（§4.3）、`decisions`（§4.6）
5. `audit`（§4.4）
6. `cargo build --release -p ulide-app` → `package --check`（§4.5）
- いずれかが失敗したら終了コード 1（取り込まない：BAT-003）。各段の結果をジョブサマリーに 1 行ずつ出す。

### 4.2 `scan`（ソース検査、仮置き M-13）
| 規則 | 対象 | 検出したら |
| -- | -- | -- |
| `unsafe` の使用 | `crates/platform-win32`・`crates/perf`・`xtask` 以外の `.rs`。加えて該当 crate の `lib.rs`／`main.rs` に `#![forbid(unsafe_code)]` があること | 失敗 |
| レジストリ書き込み系 API | 識別子 `Reg(Set\|Create\|Delete\|Rename\|Copy\|Load\|Save\|Replace\|Restore\|Unload\|Flush)\w*`、`SHSetValue\w*`、`SHDeleteKey\w*`、`SHRegSet\w*` | 失敗（NFR-017、仮置き I-02）。読み取りは `RegGetValueW` だけを `crates/platform-win32/src/window.rs` で許可（M-021 の IF-008 の実装位置） |
| 実行系 API | `ShellExecute\w*`、`WinExec`、`CreateProcess\w*`（`crates/platform-win32/src/pty.rs` と、製品自身だけを起動する `launcher.rs`（単位 #20、BRL-017）以外） | 失敗（FR-068、08 共通 §2.1） |
| ネットワーク系 | `std::net`、`WSAStartup`、`WinHttp\w*`、`Internet(Open\|Connect)\w*`、`URLDownloadToFile\w*` | 失敗（NFR-013） |
| `windows` crate の feature | `Win32_Networking_*`、`Win32_System_Com_Urlmon` 等ネットワーク系の feature | 失敗 |

- 走査はコメント・文字列リテラルを除いた識別子に対して行う（簡易の字句分割。ドキュメントコメントの記述で誤検出しない）。規則は `xtask/scan-rules.toml` に置き、許可の例外はファイル単位で明示する（仮置き M-60: 規則を文書とコードで二重管理しない）。

### 4.3 `deps-direction`（crate の依存方向）
- `cargo metadata --format-version 1` から workspace 内の依存辺を取り、00_Module_Common §3 の禁止辺（`ulide-core`／`ulide-term` → `ulide-ui`・`ulide-platform-win32`、`ulide-ui` → `ulide-platform-win32`、`ulide-platform` → 他の workspace crate）があれば失敗。`ulide-core`・`ulide-term` が `windows` crate に依存していたら失敗（ADR-001）。

### 4.4 `audit`（BAT-004）
1. `cargo deny check licenses bans sources`：
   - 許可ライセンス：MIT、Apache-2.0、BSD-2-Clause、BSD-3-Clause、Zlib、ISC、Unicode-3.0（ADR-014）。
   - 禁止 crate（`deny.toml` の `bans.deny`）：ネットワーク・非同期ランタイム・WebView 系（`reqwest`、`hyper`、`ureq`、`tokio`、`async-std`、`native-tls`、`openssl`、`rustls`、`webview2`、`wry` 等）（ADR-014）。
   - 取得元は crates.io のみ。
2. `cargo deny --format json check advisories` の結果から、各勧告の CVSS 基本値を読み、7.0 以上が 1 件でもあれば失敗、7.0 未満は件数をサマリーに出して成功（仮置き M-61: NFR-016 は「CVSS 7.0 以上 0 件」。7.0 未満はリリース判定の `deps_audit.cvss_lt_7` に記録して計画的に対応する。CVSS が無い勧告は 7.0 以上として扱う）。
3. 配布物に入る crate（`ulide-app` の通常依存の閉包。`perf`・`xtask`・dev-dependencies を除く）だけを対象にする（TBL-007 §1）。

### 4.5 `package`（FNC-040）と `licenses`（RPT-004）
#### 引数
| 引数名 | 型 | 必須 | 説明 |
| -- | -- | -- | -- |
| `--check` | フラグ | - | zip を作らずサイズ検査だけ行う（CI） |
| `--version` | 文字列 | - | 版（既定は `ulide-app` の `Cargo.toml`） |

#### 処理フロー
1. `licenses`：`cargo about generate about.hbs --manifest-path crates/app/Cargo.toml` で TBL-007 の形式（一覧部＋本文部、同一本文は 1 回）を出力し、UTF-8（BOM 付き）・CRLF に変換して `target/package/THIRD_PARTY_LICENSES.txt` に書く（TBL-007 §1）。毎回生成し直す（TBL-007 §4）。
2. `target/package/` に `ulide.exe`、`LICENSE`、`THIRD_PARTY_LICENSES.txt`、`README.txt`（04 §7：動作環境、データ領域の場所と削除方法、SmartScreen の警告）をそろえる。
3. サイズ検査：`ulide.exe` ≤ 10,000,000 バイト（NFR-003）、`target/package/` の合計 ≤ 20,000,000 バイト（NFR-006）。超えたら失敗。値は M-037 の `exe_size_bytes`／`install_size_bytes` と同じ定義（10 進）。
4. `--check` でなければ `ulide-<版>-x86_64-windows.zip` を作る（Deflate、フォルダ階層なし）。公開は PO が BP-103 の後に手動で行う（03 §9）。

### 4.6 `decisions`（TBL-006、RPT-003）
1. Pull Request の基点（`GITHUB_BASE_REF`、ローカルでは `origin/main`）との差分を `git diff --name-status <base>...HEAD -- docs/decisions/` で取る。
2. 既存の `DEC-*.md` の変更（M）・削除（D）・名前変更（R）があれば失敗（1 判定 = 1 ファイル、既存ファイルを変更しない：TBL-006 §1、SOD-003）。テンプレート `_template_*.md` の変更は許可。
3. 追加（A）されたファイルは、先頭のメタ情報を読み、共通の必須項目（TBL-006 §2.1）と種類ごとの必須項目（§2.2〜2.4。`exception` は全項目：BRL-019）、`id` とファイル名の一致、連番の重複が無いことを確認する。
- メタ情報の読み取りは `key: value` と `[a, b]` の最小限の形式だけを扱う（YAML ライブラリを使わない）（仮置き M-62: テンプレートの形式に限定して依存を増やさない）。

### 4.7 `perf`
- `xtask perf run …` ／ `xtask perf append <file>`：`ulide-perf` をビルドして同じ引数で呼ぶ（M-037、M-038）。

## 5. 内部構造
```rust
enum Cmd { Ci, Scan, DepsDirection, Audit, Licenses, Package { check: bool, version: Option<String> },
           Decisions { base: Option<String> }, Perf(Vec<String>) }
struct ScanRule { id: &'static str, pattern: Regex, applies_to: Glob, allow_files: Vec<Glob>, reason: &'static str }
struct StepResult { name: &'static str, ok: bool, summary: String }
```

## 6. エラーハンドリング
- 外部コマンドが見つからない（`cargo-deny`、`cargo-about` 未導入）→ 導入方法を表示して終了コード 2（ワークフローではキャッシュ付きで事前に導入する）。
- 検査の失敗は終了コード 1。どの規則・ファイル・行で失敗したかを `file:line: rule-id` の形で出す。

## 7. 実装の注記（単位 #15：specs/016-perf-ci-package）
- §2・§5：外部の crate を使わない（`regex`・`serde_json`・`zip` なし。A-016）。依存は `ulide-core`（`settings::toml::parse` で `scan-rules.toml` を読む）だけ。ファイルは `main.rs`・`ci.rs`・`scan.rs`・`deps.rs`・`decisions.rs`・`audit.rs`・`cvss.rs`・`licenses.rs`・`sha256.rs`・`package.rs`・`util.rs`。JSON の読み取りは `crates/perf/src/json.rs` を `#[path]` で共有。`cargo xtask` は `.cargo/config.toml` の別名。
- §4.1：段は失敗しても全部実行して結果を出す。全体は fail ＞ error ＞ ok。
- §4.2：`RegGetValueW` の実装の位置は `crates/platform-win32/src/theme.rs`（読み取りは規則の対象外：書き込み系だけを検出する）。テスト専用の `crates/term/tests/vt23_memory.rs`（割り当て器）の `unsafe` を例外にする。`perf` は配布物外のため registry-write・process-exec・network の対象外。
- §4.4：CVSS は cargo-deny の JSON の `advisory.cvss`（ベクトル）から v3.x の式で計算（`cvss.rs`）。v3 以外・無しは 7.0 以上として扱う。`deny.toml` に `[licenses.private] ignore = true`（workspace の crate は `publish = false` でライセンスの欄が無い：DEP-005 が未決のため）と `unused-allowed-license = "allow"`。（2026-12-04 追記：製品のライセンスが MIT に決まり、各 crate に `license = "MIT"`（ワークスペースの `license`）を付けたので `[licenses.private] ignore` は外した。自前の crate も検査の対象）
- §4.5：zip は Windows 標準の `tar.exe`（`%SystemRoot%\System32\tar.exe -a -c -f`、A-015）。zip は `target/ulide-<版>-x86_64-windows.zip`。`LICENSE`（MIT：DEP-005、2026-12-04 決定）が無ければ zip を作らず 1、`--check` は警告で続ける（A-005）。README の原本は `xtask/package/README.txt`。
- §4.6：基点は `git merge-base`（分岐点）。差分なしは合格（A-014）。手元では作業中の変更・未追跡のファイルも対象。判定記録のテンプレート 3 つ（`docs/decisions/_template_*.md`）を置いた（A-017）。
- §2 ワークフロー：`.github/workflows/ci.yml`（windows-latest、`actions/checkout`・`actions/cache`・`actions/upload-artifact` だけ）、`.github/workflows/perf.yml`（自前ランナー、push で auto・週 1 回で soak）。GitHub 上での実行の確認は push の後（A-002）。
