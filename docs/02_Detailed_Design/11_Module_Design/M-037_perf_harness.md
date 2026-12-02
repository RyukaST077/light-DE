# M-037 perf_harness

← FNC-037、BAT-001、BAT-005、RPT-002、TBL-005、FR-070、NFR-001〜012（NFR-001、NFR-002、NFR-003、NFR-004、NFR-005、NFR-006、NFR-007、NFR-008、NFR-009、NFR-012）、01 §8.2、ADR-016、ASM-069、ASM-081、03 §12.5 の未決事項（入力遅延の測定方法） ／ データ → [TBL-005](../06_Data_Design/TBL-005_measurement_record.md) §2.6、§2.7 ／ → M-038、M-039、M-001（測定用の環境変数）、M-022（描画方式）

## 1. 概要
Release ビルドの IDE を別プロセスとして起動し、TBL-005 §2.6 の 16 指標を測定シナリオ（01 §8.2 の S1〜S4、TBL-005 §2.7 の S2D・H1・H2・L1）で測る開発専用のハーネス。測定値を M-038 に渡して判定・記録させる。配布物には含めない。

- 実行：`ulide-perf run --kind auto|formal|soak --exe <ulide.exe> --package <展開済みフォルダ> --config perf-runner.toml`
- BAT-001（main への取り込みごと）：`--kind auto`、L1 以外の全シナリオ
- BAT-005（週 1 回・リリース判定時）：`--kind soak`、L1 のみ
- 正式測定（BP-103）：`--kind formal`、基準機で L1 以外の全シナリオ

## 2. パッケージ/配置
- **Package**: `ulide-perf`（bin、`unsafe` 可）
- **File**: `crates/perf/src/harness.rs`、`scenario.rs`、`probe/latency.rs`（Desktop Duplication）、`probe/process.rs`（メモリ・CPU）、`fixtures.rs`
- **ワークフロー**：`.github/workflows/perf.yml`（自前ランナー、`runs-on: [self-hosted, windows, perf]`）

## 3. 依存関係

外部変更の受入では `e2e --only watch`（E184〜E208）と `watchperf`（WP1〜WP9）を使う（A-021）。測定用の `WM_APP + 0x53` と `ULIDE_PERF_WATCH_FAIL`・`ULIDE_PERF_WATCH_OFF` は `ULIDE_PERF_READY` が設定された場合に有効。
- `windows`（DXGI、Toolhelp、ProcessStatus、Pdh、Threading、Input）
- M-038 perf_verdict：判定・記録・RPT-001 の出力
- 測定対象の IDE（M-001）が読む環境変数（§4.1、仮置き M-06）

## 4. 公開メソッド/関数定義
### 4.1 `launch`（IDE の起動）
#### 引数
| 引数名 | 型 | 必須 | 説明 |
| -- | -- | -- | -- |
| exe | `&Path` | 〇 | 測定する `ulide.exe` |
| opts | `LaunchOpts` | 〇 | 下表の環境変数 |

| 環境変数（IDE が読む） | 内容 |
| -- | -- |
| `ULIDE_PERF_READY` | 名前付きイベント名。IDE は最初の `WM_PAINT`（メモリ DC の `BitBlt`）の直後、アクティブ化を終えた状態でこのイベントを立てる（仮置き M-06） |
| `ULIDE_PERF_WORKSPACE` ／ `ULIDE_PERF_OPEN` | 編集可能状態の後に開くフォルダ／ファイル。ファイルを開いて最初の描画（`WM_PAINT`）の後に `<READY>.opened` イベントを立てる（仮置き M-54: S2・S3 の準備と NFR-007 の終点を UI 操作なしで再現する。`ULIDE_PERF_READY` が無いときは読まない） |
| `ULIDE_PERF_INPUT_LOG` | ファイルパス。IDE はキー入力の最初のメッセージ（WM_KEYDOWN）の受信時刻と、その結果の転送完了時刻の QPC を組にして記録し、終了時にこのファイルへ JSON で書く（仮置き M-05、ASM-082。`ULIDE_PERF_READY` が無いときは読まない） |

#### 返り値
| 型 | 説明 |
| -- | -- |
| `Launched { pid, process: HANDLE, t0_qpc, ready_qpc }` | 起動直前と READY 受信の QPC 時刻 |

#### 処理フロー
1. 測定前に `%LOCALAPPDATA%\UltraLightIDE` を退避用フォルダへ移し、空の状態（既定の設定：S1）で起動する。測定後に元へ戻す（仮置き M-56: 設定・退避の残りで測定条件が変わるのを防ぐ。自前ランナーは測定専用の OS ユーザー）。
2. `CreateEventW` → QPC `t0` → `CreateProcessW` → イベントを最大 10 秒待つ。超えたら失敗 1 回。

### 4.2 シナリオと測定手順
| シナリオ | 準備 | 測る指標（TBL-005 §2.6） |
| -- | -- | -- |
| S1 | 既定設定・ワークスペースなし | `startup_cold_ms`、`startup_warm_ms`（各 20 回）、`idle_private_ws_mb`、`idle_commit_mb`、`gpu_mem_mb`、`idle_cpu_pct`、`total_mem_mb` |
| S2 | 固定の合成プロジェクト（§4.5）を `ULIDE_PERF_WORKSPACE`、1,000 行のファイルを `ULIDE_PERF_OPEN` | `idle_*`、`gpu_mem_mb`、`idle_cpu_pct`、`input_latency_ms`（50 標本）、`total_mem_mb` |
| S2D | S2 の後、表示中のタブに 1 文字入力し 6 秒待つ（退避の完了） | `idle_cpu_pct` |
| S3 | 10,000,000 バイトのファイル（§4.5）を `ULIDE_PERF_OPEN` | `open_10mb_ms`（20 回、READY → `.opened`） |
| S4 | S1 で 10 秒待ってアイドル時の値を測り、Ctrl+@ を送ってプロンプトの表示を待つ（出力が 2 秒止まるまで） | `terminal_mem_delta_mb`、`shell_mem_mb`、`total_mem_mb` |
| H1 | 50,000,000 バイトのファイルの読み込み中に、別のタブ（無題-1）で文字入力 100 回 | `heavy_input_latency_ms`、`not_responding_count` |
| H2 | ターミナルで `for /L %i in (1,1,100000) do @echo %i` を実行中に、エディタで文字入力 100 回 | 同上 |
| L1 | S2 で「Ctrl+P → ファイル名 → Enter → 入力 → Ctrl+S → Ctrl+W」「Ctrl+@ → `dir` → Alt+T, C」を 8 時間繰り返す | `soak_mem_ratio`（開始時と 8 時間後のアイドル時メモリ） |
| （サイズ） | ビルド成果物と展開済みパッケージ | `exe_size_bytes`、`install_size_bytes` |

### 4.3 プローブ（測り方）
| 指標 | 方法 |
| -- | -- |
| 起動（コールド） | 測定前に `NtSetSystemInformation(SystemMemoryListInformation, MemoryPurgeStandbyList)` でスタンバイリストを破棄（`SeProfileSingleProcessPrivilege` を有効化）。値 ＝ `ready_qpc − t0_qpc`（仮置き M-06）。権限が無ければ失敗として数える |
| 起動（ウォーム） | 直前の起動・終了の直後にそのまま起動 |
| アイドル時メモリ | 編集可能状態の 10 秒後から 60 秒間、1 秒ごとに `GetProcessMemoryInfo(PROCESS_MEMORY_COUNTERS_EX2)` の `PrivateWorkingSetSize`（最大値、MB＝10^6 バイト）、`PrivateUsage`（コミット）（01 §8.2、ASM-081） |
| GPU メモリ | PDH の `\GPU Process Memory(pid_<pid>*)\Dedicated Usage` と `Shared Usage` の合計。内訳として記録するだけで、NFR-002 の判定には使わない（判定は `PrivateWorkingSetSize` のみ。内蔵 GPU では GPU 共有メモリがその中に含まれる：ASM-069） |
| アイドル CPU | 同じ 60 秒の `GetProcessTimes`（カーネル＋ユーザー）の差 ÷（60 秒 × 論理 CPU 数）× 100 |
| 子プロセスを含む合計 | Toolhelp のスナップショットで IDE の子孫プロセスを求め、各プライベートワーキングセットを合計 |
| 入力遅延 | 下記（仮置き M-05） |
| 応答なし | H1・H2 の間、100 ms ごとに `IsHungAppWindow(hwnd)` を確認し、偽 → 真の変化を数える |

**入力遅延の測定手順（仮置き M-05 の具体化）**：
1. `ULIDE_PERF_INPUT_LOG` を付けて IDE を起動する。IDE のウィンドウを前面・既定の位置に置き、エディタにフォーカスを移す。キャレットのある行の矩形（ガターの右から行末まで）を監視領域とする（ウィンドウの座標と行の高さから求める）。
2. ウィンドウを含む出力の `IDXGIOutputDuplication` を作る。
3. 1 標本：QPC `t0` → `SendInput`（`a` のキーダウン・アップ）→ `AcquireNextFrame` を繰り返し、`LastPresentTime ≠ 0` かつ監視領域が前のフレームと異なる最初のフレームの `LastPresentTime` を `t1` とする。1,000 ms 以内に変化が無ければ失敗 1 回。
4. 次の標本は BackSpace で同様に測る（交互に入力・削除し、内容を元に戻す）。標本の間隔は 200 ms に 0〜16 ms のばらつきを加える（フレームの位相と揃わないように）。S2 は 100 標本（AC-090）。H1・H2 は 100 標本、間隔 100 ms（TBL-005 §2.7）。
5. IDE を終了させ、`ULIDE_PERF_INPUT_LOG` の記録を標本と順番で対応付ける。記録の数と標本の数が合わなければ測定失敗とする。
   - 判定値 `input_latency_ms`：IDE の記録の「受信 → 転送完了」の p95（ASM-082）
   - 記録値 `input_latency_e2e_ms`：`t1 − t0` の p95。内訳（`t0` → 受信、転送完了 → `t1`）も記録する
   - H1・H2（`heavy_input_latency_ms`、NFR-009）は従来どおり `t1 − t0` で判定する
6. 画面のリフレッシュレート・表示スケールを `env.display` に記録する。

### 4.4 `collect_env`
- `env`：`machine_id`・`is_reference`・`storage` は `perf-runner.toml`（ランナーごとの設定ファイル、リポジトリ外）から。OS のビルド（`RtlGetVersion`）、CPU 名（`cpuid` のブランド文字列）、RAM（`GlobalMemoryStatusEx`）、画面（`EnumDisplaySettingsW`、`GetDpiForMonitor`）、`render_backend`（IDE のウィンドウのプロパティ `ULIDE.RenderBackend` を `GetPropW` で読む：仮置き M-40。1＝`dwrite_gdi`）。
- `build`：`rustc -V`、プロファイル、ターゲット。`commit`・`app_version` はワークフローの環境変数（`GITHUB_SHA`）と `Cargo.toml`。

### 4.5 `fixtures`（測定用ファイルの生成）
| 名前 | 内容 |
| -- | -- |
| S2 プロジェクト | 固定の乱数シード（`0x5EED_0001`）で生成：`.rs` ファイル 100 個、合計約 10,000 行、フォルダ 3 階層、1,000 行のファイル 1 つ（ASM-071）。生成物のハッシュを記録し、変われば失敗 |
| S3 ファイル | 10,000,000 バイト、LF、1 行約 50 バイト、日本語を含む（01 §8.2） |
| H1 ファイル | 50,000,000 バイト（上限ちょうど。BRL-008） |
- 生成先は一時フォルダ。毎回同じ内容を作り直す（仮置き M-57: リポジトリに大きなファイルを置かない。シード固定で再現性を保つ）。

### 4.6 `run`
1. ビルド成果物のサイズを測る。
2. シナリオごとに §4.2 を実行。各試行の後に IDE を `WM_CLOSE` で終了させ、5 秒で終わらなければ強制終了して失敗 1 回。
3. 指標ごとの標本と失敗回数を `RawMetric` にまとめ、M-038 の `judge_and_record` に渡す。

## 5. 内部構造
```rust
pub struct RunConfig { pub kind: Kind, pub exe: PathBuf, pub package_dir: PathBuf, pub runner: RunnerConfig }
pub struct RunnerConfig { pub machine_id: String, pub is_reference: bool, pub storage: String }
pub enum Kind { Auto, Formal, Soak }
pub struct RawMetric { pub metric: &'static str, pub scenario: &'static str, pub unit: Unit,
                       pub samples: Vec<f64>, pub failures: u32 }
```

## 6. エラーハンドリング
- 試行の失敗（起動しない、イベントが来ない、遅延の変化が検出できない、強制終了）は `failures` に数え、判定は M-038 が BRL-018 で `indeterminate` にする（EX-031）。測定は中断しない。
- ハーネス自体の失敗（権限・Desktop Duplication を作れない等）は終了コード 2 でジョブを失敗にする。データ領域の退避フォルダは必ず元に戻す（`Drop` で戻す）。
