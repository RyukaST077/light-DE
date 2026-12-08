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
- 実装の注記（単位 #2）：IDE との測定用の窓口は次のとおり（`ULIDE_PERF_READY` があるときだけ有効）。
  - `ULIDE.EditorProbe`／`WM_APP + 0x50`：IDE はウィンドウのプロパティ `ULIDE.EditorProbe` を付ける。perf は `SendMessageTimeoutW(WM_APP + 0x50, wParam＝perf のメッセージ専用ウィンドウ、lParam＝行（1 始まり、0＝なし）)` で要求し、IDE は `WM_COPYDATA`（`dwData = 0x554C4944`）の JSON 1 行で返す。内容そのものは含めない。項目は `hash`・`len`・`lines`・`line`・`col`・`sel`・`top`・`dpi`・`line_len`・`line_hash` に、E2E のクリック位置・画素の判定用の `text_left`・`text_top`・`line_h`（DIP）を加える（A-017、A-021）。
  - `dpi --simulate <dpi>`：`WM_APP + 0x51`（測定時だけ IDE が受ける）で表示スケールの変更を模擬し、WM_DPICHANGED の処理全体（DPI の保持・行の高さ・行の間隔・状態の保持・復帰）を判定する。実際の表示スケールの切り替えは人が行う確認として残す（specs/002 A-018、A-032）。
  - `ULIDE_PERF_INPUT_LOG`：§4.1 のとおり（入力遅延は `latency` サブコマンドが使う）。
  - サブコマンドの追加：`e2e --only edit|shell`（編集の E20〜E34／単位 #1 の E01〜E13 だけ）、`latency`（§4.3 の入力遅延の手順）、`dpi [--attach]`（DPI・行の間隔・ぼやけの判定）。`idle` の出力に `exe_bytes`（NFR-003）を加える（A-029）。
- 実装の注記（単位 #3）：
  - サブコマンドの追加：`open`・`savekill`、`latency --during-open`、`e2e --only file`（ファイルの開閉・保存の E40〜E59）。
  - プローブ（`WM_APP + 0x50` の返答）に `doc`・`dialog`・`dialog_kind`・`notice`・`load_done_qpc` を加える（R-13）。
- 実装の注記（単位 #5：specs/005-clipboard-ime）：
  - サブコマンドの追加：`e2e --only clip`（クリップボードの E80〜E90）、`e2e --only ime`（日本語 IME の E91〜E99）、`ime [--cycles 30] [--shots]`（変換→確定の往復を繰り返し、確定の成否・二重挿入・候補ウィンドウの位置・IME の遅延・メモリを判定する）。
  - プローブに `ime` のオブジェクトを加える（変換中の文字列のハッシュと長さだけ。文字列そのものは含めない：EditorProbe.ime、M-020 §4.1）。
  - `WM_APP + 0x52`：IME のオン（wParam＝1。元の状態を保存）／元に戻す（wParam＝0）。測定時だけ IDE が受ける。`0x51` は DPI の模擬が使っているため（A-019）。
  - 入力ログ（`ULIDE_PERF_INPUT_LOG`）に `ime_samples`（`kind = 1`：`WM_IME_COMPOSITION` の受信 → 描画完了の組）を加える。
- 実装の注記（単位 #7：specs/007-find-replace）：
  - サブコマンドの追加：`e2e --only find`（検索・置換の E115〜E133）、`findperf`（検索・置換の測定）。
  - プローブに `find` を加える（件数・状態・矩形だけで、検索語・置換語・本文は含めない）。バーが閉じているときは JSON の末尾を `,"find":null` で終える（A-019）。
  - E131 の IME の切り替えは `WM_APP + 0x52`（単位 #5）を使う。`0x51` は DPI の模擬（A-027）。

- 単位 #8 の注記（specs/008-workspace-file-tree、R-14、A-019）：probe JSON に `tree`・`quick_open`・`marks`（`tree`・`index`・`cands` の時刻）を足した。サブコマンド `treeperf`（TP1〜TP5）と `idle --s2`・`latency --s2`、E2E の E134〜E158（`e2e --only tree`）を足した。
- 単位 #9 では `e2e --only ops`（E159〜E183）と `treeopperf`（TO1〜TO9）を追加する。probe は `tree.op`・`tree.editing`・`tabs[].missing`・`popup`・`marks.treeop` を返し、名前入力は文字数・選択範囲・行位置などの状態だけを記録する（specs/009-tree-file-ops、R-12）。

- 単位 #15 の注記（specs/016-perf-ci-package）：`run`（§4.6）は既存のサブコマンドを子プロセスで順に呼び、標準出力の最後の 1 行の JSON から `RawMetric` を作る（`harness.rs`、R-01・R-02）。子の終了コード 2・JSON の欠けは、その子が受け持つ指標の失敗。データ領域は退避せず、子ごとに使い捨ての `LOCALAPPDATA`（§4.1 手順 1 の読み替え：R-04）。追加：`startup --cold`（`NtSetSystemInformation` を `ntdll` から直接呼ぶ。`SeProfileSingleProcessPrivilege` が無ければ 2：`coldstart.rs`）、`idle --s2d`（S2D）、`idle` の全モードで `gpu_*`・`total_ws_mb`、`latency --s2` に `input_latency_ms`・`input_latency_e2e_ms`・`failures`、`termperf --exe` と TM2 の `h2_input_p50_ms`・`h2_input_max_ms`、TM4 の `s4_total_mb`、`fixtures::ensure_h1`（50,000,000 バイト）。`soak`（L1：`soak.rs`）はターミナルを Ctrl+Shift+@（表示の切り替え。0.2.0 で Ctrl+Shift+T から変更）で開き、シェルが `running` になるのを待つ（ワークスペースを開いているとプロンプトの文字列が変わるため）。H1・H2 の入力遅延は入力ログの区間（受信 → 転送完了）の値（§4.3 との差分：R-02）。測定機の設定が無いときは `machine_id` ＝ コンピューター名・`is_reference=false`・`storage="unknown"`（§4.4）。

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

- 実装の注記（単位 #4：specs/004-tab-management contracts/perf-cli.md）：`e2e --only tab`（E60〜E79）、`latency --tab-switch`、`tabmem`、`idle --tabs N --dirty K` を追加。プローブに `tabs`／`active`／`tabbar`／`hover`／`tooltip`／`dialog_target` を加える（表示名だけで、パスは含めない）。E57 の期待値は「新しいタブが開く（C-004 なし）」に変更（A-016）。E12 は Ctrl+W を何もしないキーから外す（タブを閉じるため）。

- 単位 #16 の注記（PO 判断 2026-12-01）：**描画の速さの予算は、CPU を温めた条件で判定する**。
  - SC：`findperf` の sync、`latency --page`、`latency --tab-switch`。
  - 条件：測定ツールが別の物理コアの CPU を回し続ける。`--warm other` で、空回しは測定ツールの中だけ、IDE は回さない。
  - 通常（`--warm none`、CPU が冷えた）の値も参考として記録する。開発機では CPU のアイドル復帰で p95 が 2〜4 倍になる（specs/012-fast-full-repaint research.md R-20）。
  - 文字入力の後退の確認は、同じ時間帯に変更前の IDE（`--exe`）と交互に測って比べる。
  - アイドル復帰の影響は、基準機 DEP-001 で確かめ直す。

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
- 単位 #13 の注記（specs/014-settings-theme-font、A-016）：probe の JSON に `"settings"` オブジェクトを足す（フォント名・シェルは FNV-1a 64 のハッシュだけで文字列は出さない。カウンターは applies／saves／save_failures／font_sets／full_invalidations、ほかに寸法）。E2E の番号は E265〜E284（`ulide-perf e2e --only settings`）、`settingsperf` は SP1〜SP6。`ulide-perf` は IDE を起動するたびに、開発者の `settings.toml` を退避し、終了後に戻す。
- 単位 #14 の注記（specs/015-exit-multi-instance）：probe の `tabs` に `exiting`（0＝なし、1＝C-001、2＝保存中、3＝C-002）。E2E の番号は E285〜E299（`ulide-perf e2e --only exit`）、`exitperf` は EX1〜EX2（終了の指示からウィンドウが消えるまで・プロセスの終了まで、前のビルドと交互）。`paintprof` に `--scenario type`（`latency` の文字入力と同じ準備・標本。画面の取り込みが使えない時の入力遅延の代わりの測り方）。`proc::Ide::close()` と `dialog::close_ide` は終了の確認（C-001・C-002）に「保存せずに終了」「終了する」で答える。
- AC-076・AC-105 の補い（2026-12-04）：`ulide-perf e2e --only keys` は E300〜E306（ほかの群が押していなかった Ctrl+Shift+Z・Ctrl+H・Ctrl+Shift+S・Shift+F6・Ctrl+Shift+←・Ctrl+@ と、Alt＋アクセスキーの 5 つのメニュー・Shift+F10 の文脈メニュー）。E303・E304 はツリーが要るので一時フォルダを `ULIDE_PERF_WORKSPACE` で開いた 2 つ目の IDE で行う。キーと E2E の対応は `docs/test-records/AC-076_AC-105.md`。`termperf` の TM8（b）は終了の確認に C-001＝Alt+N、C-002＝Alt+E で答える。

- 単位 #19 の注記（specs/019-terminal-tabs contracts/perf-cli.md、R-09）：`e2e --only termtabs`（E323〜E340：複数ターミナルの追加・切り替え・閉じる・終了・キー・起動失敗・あふれ・大きさの変更）を足す。`termperf` に TM11〜TM15（1 つ追加ごとのメモリ、切り替えの遅延、後ろが大量出力中の入力遅延、10 個での待機の CPU、色付き 1 万行の増加と閉じた後の残り）を足し、TM8 を 3 つのターミナルでの個別に閉じる・終了・強制終了の残留確認に広げる。目標は 1 つ追加ごとに ≤ 1 MB（10 個で ≤ 10 MB）、切り替えの p95 ≤ 16.7 ms、後ろが 10 万行中の入力の p95 ≤ 100 ms、10 個で待機中の CPU ≤ 0.1%、終了から 4 秒で残るべきでないプロセス 0（2026-12-08 の測定ですべて目標内：specs/019-terminal-tabs/e2e-report.md §3）。probe（`TerminalProbe`）の末尾に、`tabs`（番号・状態・シェルの PID・矩形）・`active_number`・`closing`・`add_rect` を足す（文字の内容は出さない）。既存の項目は前面のターミナルの値で、並びが空なら `state` は `none`。メニューの［ターミナルを開く(O)］を押す手順（Alt+T → O）は、［新しいターミナル(N)］（Alt+T → N）に直す。`toggle_terminal` は、S4 の基準値と比べられるように、これまでどおりメニュー経由のままにする。基準機（101 配列＋日本語 IME）は `VK_OEM_3` を送れないので、Ctrl+Shift+@ は表駆動の単体テストとメニューの経路で、Ctrl+J は実際のキーで確かめる。

- 単位 #20 の注記（specs/020-terminal-window contracts/perf-cli.md、R-10）：`e2e --only termwin`（E341〜E358：開く・作業フォルダ・複数の窓・画面・タブ・閉じる・大きさ・IDE との独立・退避に触れない・キー・起動の失敗）と、`termperf` の TM16〜TM19 を足す。専用ウィンドウは「IDE の子で、`ULIDE.Main` を持つ新しい PID」として見つけて記録し、終了させるのは記録した PID だけ。TM16 はメニューの項目を実行してから専用ウィンドウが READY を立てるまで（測定ツールが READY のイベントをリセットしてから測る。製品に測定用の入口を足さない）、TM17 は専用ウィンドウ 1 つの待機 60 秒のメモリ・CPU・描画・タイマー、TM18 は専用ウィンドウでの入力の遅延（標本が目的のウィンドウに届いたことを確かめる）、TM19 は IDE で開いて閉じる 10 回の後の IDE のメモリ・ハンドル・スレッドの増加。専用ウィンドウは `ULIDE_PERF_OPEN`・`ULIDE_PERF_WORKSPACE` を読まないので、入力ログ・描画ログを使う測定（IDE と専用ウィンドウが同じファイルに書いて壊し合う）では、専用ウィンドウを引数つきで直接起動する。目標は 01 §7.3.1（開くまでの中央値 ≤ 100 ms、メモリ ≤ 5 MB、待機中の CPU ≤ 0.1%、入力の p95 ≤ 16.7 ms、閉じて 4 秒後のプロセス 0、開閉後の IDE の増加 ≤ 0.5 MB）。TM16〜TM19 は目標をすべて満たした（2026-12-08、specs/020-terminal-window/e2e-report.md）。

### 4.5 `fixtures`（測定用ファイルの生成）
| 名前 | 内容 |
| -- | -- |
| S2 プロジェクト | 固定の乱数シード（`0x5EED_0001`）で生成：`.rs` ファイル 100 個、合計約 10,000 行、フォルダ 3 階層、1,000 行のファイル 1 つ（ASM-071）。生成物のハッシュを記録し、変われば失敗 |
| S3 ファイル | 10,000,000 バイト、LF、1 行約 50 バイト、日本語を含む（01 §8.2） |
| H1 ファイル | 50,000,000 バイト（上限ちょうど。BRL-008） |
- 生成先は一時フォルダ。毎回同じ内容を作り直す（仮置き M-57: リポジトリに大きなファイルを置かない。シード固定で再現性を保つ）。

- 単位 #8 の注記（specs/008-workspace-file-tree、R-14）：S2（ASM-071 の合成プロジェクト）と E2E 用の `ws_a`・`ws_b`・大きなフォルダを固定シードで生成し、ハッシュを確かめる（S2 の生成物のハッシュ `0x35f876a75780166d`）。

### 4.6 `run`
1. ビルド成果物のサイズを測る。
2. シナリオごとに §4.2 を実行。各試行の後に IDE を `WM_CLOSE` で終了させ、5 秒で終わらなければ強制終了して失敗 1 回。
3. 指標ごとの標本と失敗回数を `RawMetric` にまとめ、M-038 の `judge_and_record` に渡す。
4. 回帰の再測定（ASM-051 の補足、2026-12-04 PO 判断）：判定で `regression` になった指標を含むシナリオだけを 1 回測り直して判定し直す。1 回目も 2 回目も回帰なら `regression`、2 回目が合格・超過・判定不能ならその結果、1 回目は回帰でなく 2 回目だけ回帰の指標は 1 回目のまま（M-038 `confirm_regression`）。記録する値は採った方の回。`soak` とサイズの指標は測り直さない。RPT-001 の最後の行に測り直したシナリオを書く。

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

## 改訂履歴
| バージョン | 日付 | 変更内容 | 承認者 |
| -- | -- | -- | -- |
| 1.1 | 2026-11-28 | 単位 #2 の実装に合わせた注記（EditorProbe の項目、入力ログ、e2e --only・latency・dpi、idle の exe_bytes） | — |
| 1.2 | 2026-11-28 | 単位 #3（003-file-open-save）の実装に合わせて注記（open・savekill・latency --during-open・e2e --only file、probe の doc／dialog／dialog_kind／notice／load_done_qpc R-13） | — |
| 1.3 | 2026-11-29 | 単位 #5（specs/005-clipboard-ime）の実装に合わせて注記（e2e --only clip／ime、ime サブコマンド、probe の ime、`WM_APP + 0x52`、入力ログの ime_samples） | — |
| 1.4 | 2026-11-30 | 単位 #7（specs/007-find-replace）の実装に合わせて注記（e2e --only find の E115〜E133、`findperf`、probe の `find`、E131 は `WM_APP + 0x52` A-019・A-027） | — |
| 1.5 | 2026-11-30 | 単位 #16（specs/012-fast-full-repaint）の実装に合わせて注記：`paintprof --scenario find\|page\|tab [--samples] [--gap] [--warm none\|pin\|sibling\|other] [--no-dup]`（`ULIDE_PERF_PAINT_LOG` の段階別の記録と入力ログを突き合わせ、速い・遅い標本の集計・待ち行列・較正との相関を出す。`--warm` は測定ツールの中だけで CPU を固定・空回しする）、`e2e --only repaint`（E233〜E242：操作の直後とウィンドウ全体の描き直しの後の画面が画素単位で一致）、`latency`・`findperf` のシナリオの準備を関数に分けて共有（受入のコマンドの引数・既定値・判定は不変） | — |
| 1.6 | 2026-12-01 | 単位 #16 の PO 判断 2026-12-01 を注記（§4.2：描画の速さの予算は `--warm other` で判定し、冷えた CPU の値は参考。`findperf`・`latency --page`／`--tab-switch` に `--warm`） | PO |
| 1.7 | 2026-12-03 | 単位 #13（specs/014-settings-theme-font）の実装に合わせて注記（§4.3 probe の `settings`・E265〜E284・`settingsperf`・設定ファイルの退避） | — |
| 1.8 | 2026-12-04 | 単位 #14（specs/015-exit-multi-instance）の実装に合わせて注記（§4.3 probe の `exiting`・E285〜E299・`exitperf`・`paintprof --scenario type`・閉じるときの確認への応答） | — |
| 1.9 | 2026-12-04 | 単位 #15（specs/016-perf-ci-package）の実装に合わせて注記（run・append・soak、startup --cold、idle --s2d、出力の追加、データ領域の扱い） | — |
| 1.10 | 2026-12-04 | `e2e --only keys`（E300〜E306：AC-076・AC-105 の補い）と TM8（b）の終了の確認への応答を注記 | — |
| 1.11 | 2026-12-04 | §4.6 に回帰の再測定（回帰になったシナリオを 1 回測り直し、2 回続けて超えたときだけ回帰）を追記 | PO |
| 1.12 | 2026-12-07 | 単位 #19（specs/019-terminal-tabs）の測定を注記（`e2e --only termtabs` の E323〜E340、`termperf` の TM11〜TM15・TM8 の拡張、probe の `tabs`・`active_number`・`closing`・`add_rect`、メニューのキー O → N） | — |
| 1.13 | 2026-12-08 | 単位 #20（specs/020-terminal-window）の測定を注記（`e2e --only termwin` の E341〜E358、`termperf` の TM16〜TM19） | PO（2026-12-08、specs/020 の承認） |
