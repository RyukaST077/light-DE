# モジュール設計共通

## 0. ドキュメント情報
| 項目 | 内容 |
| -- | -- |
| システム名 | 超軽量 Rust IDE（仮称：Ultra Lightweight IDE） |
| 対象範囲 | IDE 本体（app / ui / core / term / platform / platform-win32）と開発用ツール（perf / xtask）のモジュール設計 |
| バージョン | 1.2 |
| 作成日 | 2026-11-27 |
| 作成者 | Claude（ドラフト） |
| 承認者 | PO |
| 上位設計 | ← 03 §3.3（crate 構成）、§6.2（性能予算・入力経路）、§6.4（ログ）、§10（エラー）、ADR-001〜019 ／ ← [05](../../01_Project_Design/05_Feature_List.md) FNC-001〜040、BAT-001〜005 ／ ← [06](../06_Data_Design/00_Data_Common.md)、[07](../07_Screen_Design/00_Screen_Common.md)、[08](../08_Interface_Design/00_Interface_Common.md) |

### 0.1 Web 向けテンプレートからの読み替え
| テンプレートの項目 | 本書での扱い |
| -- | -- |
| サーバーサイド・パッケージ | Cargo ワークスペースの crate とモジュール（`crates/<crate>/src/<module>.rs`） |
| Repository | 永続化ファイル（TBL）を読み書きするモジュール（§6） |
| トランザクション管理 | 原子的置換と書き込み順序による整合性（§1.4） |
| Service | `core` の判定・操作モジュール（業務ルール BRL の決定表を実装） |
| API | 画面の内部コマンド（07 共通 §5）と、モジュール間の公開関数 |

## 1. 設計方針
### 1.1 言語・ビルド
- **言語**：Rust（edition 2024、安定版ツールチェーンを `rust-toolchain.toml` で固定）。ターゲット `x86_64-pc-windows-msvc`。
- **リリース設定**（ADR-015）：`opt-level=3`、`lto="fat"`、`codegen-units=1`、`strip=true`、`panic="unwind"`（ASM-106：ワーカー境界で捕捉）、CRT 静的リンク（`+crt-static`）、遅延読み込み DLL（`/DELAYLOAD:shell32.dll` 等：03 §6.2）、マニフェスト（`asInvoker`、PerMonitorV2、comctl32 v6、UTF-8 コードページ）。
- **crate 名**：Rust 標準の `core` と衝突させないため、パッケージ名に接頭辞 `ulide-` を付ける（仮置き M-01）。

| ディレクトリ | パッケージ名 | 種別 | 配布物 |
| -- | -- | -- | -- |
| `crates/app` | `ulide-app`（実行ファイル名 `ulide.exe`） | bin | ○ |
| `crates/ui` | `ulide-ui` | lib | ○ |
| `crates/core` | `ulide-core` | lib | ○ |
| `crates/term` | `ulide-term` | lib | ○ |
| `crates/platform` | `ulide-platform` | lib | ○ |
| `crates/platform-win32` | `ulide-platform-win32` | lib | ○ |
| `crates/perf` | `ulide-perf` | bin | × |
| `xtask` | `xtask` | bin | × |

- **外部依存（配布物に入るもの）**：`windows`（Win32 の必要な feature のみ）、`ropey`、`vte`、`toml`（`serde` を使わず `toml::Table` を手で検証：仮置き M-02）、`unicode-segmentation`。これ以外の追加は ADR（BP-102）を要する。開発用は `serde_json`（perf）等を許可。

### 1.2 アーキテクチャ（層と依存方向）
- 03 §3.3 の層分けに従う。`core`・`term` は OS に依存せず（`windows` crate を使わない）、OS の機能は `platform` のトレイト越しに使う（ADR-001）。
- `unsafe` は `platform-win32`（と開発用の `perf`）だけ。他の crate は `#![forbid(unsafe_code)]`。
- 状態は UI スレッドが所有する `AppState`（M-002）に集める。ワーカーには **所有権を移した値**（rope の複製は O(1)：ropey）だけを渡し、共有の可変状態（`Mutex` で守る大きな状態）を作らない（ADR-005）。

### 1.3 エラーハンドリング
- **エラー型**：`platform` の `PlatformError { kind: ErrorKind, code: u32, path: Option<PathBuf> }`（kind は TBL-004 §2.1、変換は 08 共通 §2.3）。`core` は `CoreError`（`Platform(PlatformError)`、`TooLarge`、`InvalidEncoding`、`InvalidName(NameReason)`、`Format`、`Conflict`、`Cancelled` 等）を返す。外部 crate（`thiserror` 等）は使わず手書きする（仮置き M-02）。
- **利用者への提示**：`ui::messages`（M-036）が `CoreError` → メッセージ ID（07 共通 §3.2）に変換する。
- **ログ基準**（03 §6.4、§10.1）：

| 区分 | レベル | 例 |
| -- | -- | -- |
| 書き込みの失敗、内部エラー、パニック | ERROR | 保存失敗、退避失敗、シェル起動失敗、E-901 |
| 継続できた想定外 | WARN | 設定の不正項目、監視のあふれ、強制終了、バックアップの削除失敗 |
| 利用者の入力不正、開けないファイル | 記録しない（EX-015 の読めないファイルは WARN） | E-101、E-102、E-202、E-401 |

- **パニック**（ASM-106）：ワーカー・読み取りスレッドの処理は `std::panic::catch_unwind` で囲み、パニックを `CoreError::Internal` として UI に返す（E-901）。UI スレッドでのパニックはパニックフックでエラーログ（バックトレース付き）を書いてから終了する（未保存の内容は直前の退避から次回起動時に復元：NFR-011）。

### 1.4 整合性（トランザクションの代わり）
| 対象 | 方式 |
| -- | -- |
| 利用者のファイル・設定・退避 | 原子的置換（IF-009 §3.3）。保存前か保存後のどちらかの完全な内容 |
| 退避の目録と内容 | 書き込みは 内容 → 目録、削除は 目録 → 内容 の順（TBL-002 §4） |
| メモリ上の状態 | UI スレッドだけが変更する。ワーカーの結果は「依頼時の版（`revision`）」と照合し、古い結果は捨てる（例：保存中に編集された場合） |

### 1.5 ロギング
- 書式は TBL-004。出力は `core::errlog`（M-015）の専用ワーカー 1 本に送り、UI スレッドはチャネルに入れるだけ（I/O をしない）。
- 記録しないもの：ファイルの内容、編集内容、検索語、ターミナルの入出力、操作履歴（03 §6.4）。

### 1.6 スレッド構成

外部変更の監視スレッド（`ulide-fswatch`）はワークスペースまたはワークスペース外のタブを監視している間だけ 1 本存在し、最初の監視登録時に起動し、最後の対象の解除または IDE 終了で停止する。監視中に通知が無ければ完了ポートで無期限に待つ。
| スレッド | 数 | 役割 | スタック |
| -- | -- | -- | -- |
| UI スレッド | 1 | メッセージループ、`AppState` の所有、描画、IME、クリップボード、ダイアログ | 既定（1 MiB） |
| ワーカー | 2（固定） | ファイルの読み込み・保存・列挙、名前一覧、検索（1 MB 超）、退避、設定の保存 | 256 KiB |
| ログ | 1 | エラーログの追記（最初の記録時に起動） | 64 KiB |
| 監視 | 1 | IF-002（ワークスペースを開いたとき、またはワークスペース外のファイルを開いたときに起動） | 64 KiB |
| ターミナル | 2（読み取り・書き込み） | IF-001（ターミナルを開いたときだけ） | 128 KiB |
| STA ワーカー | 必要時 1 | IF-004（削除の間だけ） | 256 KiB |

- 起動直後に動くのは UI スレッドだけ。ワーカーは最初の依頼時に作る（起動予算：03 §6.2）（仮置き M-03）。
- UI スレッドへの通知は `PostMessageW(hwnd, WM_APP_NOTIFY, 0, 0)` と `mpsc` チャネル（`Notify`：§4）。

### 1.7 試験方針
- NFR-019：BRL の決定表（BRL-001、002、004〜006、009〜011、015、016、018）は、全条件列を 1 列 1 テストで `core`（BRL-018 は `perf`）の単体テストにする。テスト名に条件列 ID を入れる（例：`brl005_c2_unsaved_modified_becomes_conflict`）。
- OS の失敗は `platform` の偽実装（`FakeFs` 等）で再現する。`platform-win32` は Windows ランナーで一時フォルダを使う結合試験（08 共通 §2.5）。

## 2. モジュール一覧
| モジュールID | 名称 | 概要 | 責任 | crate | パス |
| -- | -- | -- | -- | -- | -- |
| [M-001](M-001_app_main.md) | app_main | 起動・終了の手順 | FNC-001、FNC-003〜005、起動予算 | app | `crates/app/src/main.rs` |
| [M-002](M-002_controller.md) | controller | 内部コマンドの配送と AppState | 07 共通 §5 の全コマンド、通知の反映 | app | `crates/app/src/controller.rs` |
| [M-003](M-003_workers.md) | workers | ワーカーと UI への通知 | スレッド、パニックの捕捉、古い結果の破棄 | app | `crates/app/src/workers.rs` |
| [M-004](M-004_buffer.md) | buffer | テキストバッファ | rope、改行・書記素・位置変換 | core | `crates/core/src/buffer.rs` |
| [M-005](M-005_undo.md) | undo | Undo 履歴 | 操作のまとめ方、10,000 操作の上限 | core | `crates/core/src/undo.rs` |
| [M-006](M-006_editor.md) | editor | 編集操作 | カーソル・選択・入力・自動インデント・読み取り専用 | core | `crates/core/src/editor.rs` |
| [M-007](M-007_search.md) | search | 検索・置換 | BRL-012 | core | `crates/core/src/search.rs` |
| [M-008](M-008_syntax.md) | syntax | Rust の構文ハイライト | 字句解析と行状態キャッシュ（ADR-007） | core | `crates/core/src/syntax.rs` |
| [M-009](M-009_fileio.md) | fileio | 開く・保存の規則 | BRL-001〜003、TBL への読み書きの共通部 | core | `crates/core/src/fileio.rs` |
| [M-010](M-010_tabs.md) | tabs | タブと状態遷移 | BRL-004、重複タブ、無題の採番 | core | `crates/core/src/tabs.rs` |
| [M-011](M-011_workspace.md) | workspace | ワークスペース・ツリー・名前一覧 | BRL-009〜011、除外規則 | core | `crates/core/src/workspace.rs` |
| [M-012](M-012_external_change.md) | external_change | 外部変更の判定 | BRL-005、ASM-109 | core | `crates/core/src/external_change.rs` |
| [M-013](M-013_settings.md) | settings | 設定 | BRL-016、TBL-001 | core | `crates/core/src/settings.rs` |
| [M-014](M-014_recovery.md) | recovery | 退避・復元 | BRL-007、TBL-002・003、BAT-002 | core | `crates/core/src/recovery.rs` |
| [M-015](M-015_errlog.md) | errlog | エラーログ | TBL-004、FR-009 | core | `crates/core/src/errlog.rs` |
| [M-016](M-016_close_flow.md) | close_flow | 閉じる・終了の手順 | BRL-006 | core | `crates/core/src/close_flow.rs` |
| [M-017](M-017_vt.md) | vt | 制御シーケンスの解釈 | BRL-014 | term | `crates/term/src/vt.rs` |
| [M-018](M-018_grid.md) | grid | 画面とスクロールバック | 10,000 行（BRL-008） | term | `crates/term/src/grid.rs` |
| [M-019](M-019_session.md) | session | ターミナルセッション | 状態遷移、BRL-013、BRL-015 | term | `crates/term/src/session.rs` |
| [M-020](M-020_platform.md) | platform | OS 抽象 | トレイト・エラー型・偽実装 | platform | `crates/platform/src/lib.rs` |
| [M-021](M-021_win32_window.md) | win32_window | ウィンドウとメッセージループ | ウィンドウ、DPI、タイマー、入力の受け取り | platform-win32 | `crates/platform-win32/src/window.rs` |
| [M-022](M-022_win32_render.md) | win32_render | 描画 | DirectWrite ＋ GDI のメモリ DC（ADR-019） | platform-win32 | `crates/platform-win32/src/render.rs` |
| [M-023](M-023_win32_ime.md) | win32_ime | IME | IF-005 | platform-win32 | `crates/platform-win32/src/ime.rs` |
| [M-024](M-024_win32_clipboard.md) | win32_clipboard | クリップボード | IF-003 | platform-win32 | `crates/platform-win32/src/clipboard.rs` |
| [M-025](M-025_win32_dialogs.md) | win32_dialogs | ダイアログ | TaskDialog、IF-007、設定ダイアログ | platform-win32 | `crates/platform-win32/src/dialogs.rs` |
| [M-026](M-026_win32_pty.md) | win32_pty | 疑似コンソール | IF-001 | platform-win32 | `crates/platform-win32/src/pty.rs` |
| [M-027](M-027_win32_fswatch.md) | win32_fswatch | ファイル変更通知 | IF-002 | platform-win32 | `crates/platform-win32/src/fswatch.rs` |
| [M-028](M-028_win32_fs.md) | win32_fs | ファイル入出力・ゴミ箱・パス | IF-004、IF-009 | platform-win32 | `crates/platform-win32/src/fs.rs`、`recycle.rs`、`paths.rs` |
| [M-029](M-029_ui_shell.md) | ui_shell | レイアウト・メニュー・ステータスバー | SCR-001 の枠、フォーカス | ui | `crates/ui/src/shell.rs` |
| [M-030](M-030_ui_editor_view.md) | ui_editor_view | エディタの表示と入力 | SCR-001 エディタ | ui | `crates/ui/src/editor_view.rs` |
| [M-031](M-031_ui_tree_view.md) | ui_tree_view | ファイルツリーの表示と入力 | SCR-001 ツリー | ui | `crates/ui/src/tree_view.rs` |
| [M-032](M-032_ui_terminal_view.md) | ui_terminal_view | ターミナルの表示と入力 | SCR-001 ターミナル | ui | `crates/ui/src/terminal_view.rs` |
| [M-033](M-033_ui_overlays.md) | ui_overlays | オーバーレイとバー | SCR-002、SCR-003、SCR-010 | ui | `crates/ui/src/overlays.rs` |
| [M-034](M-034_ui_keymap.md) | ui_keymap | キーマップとコマンド定義 | 07 共通 §3.6、§3.7、§5 | ui | `crates/ui/src/keymap.rs` |
| [M-035](M-035_ui_theme.md) | ui_theme | テーマとフォントの解決 | 07 共通 §3.10 | ui | `crates/ui/src/theme.rs` |
| [M-036](M-036_ui_messages.md) | ui_messages | メッセージ文言 | 07 共通 §3.2 | ui | `crates/ui/src/messages.rs` |
| [M-037](M-037_perf_harness.md) | perf_harness | 測定ハーネス | FNC-037、BAT-001、BAT-005、測定方法（03 §12.5） | perf | `crates/perf/src/harness.rs` |
| [M-038](M-038_perf_verdict.md) | perf_verdict | 判定と記録 | BRL-018、FNC-038、TBL-005、IF-006 | perf | `crates/perf/src/verdict.rs`、`record.rs` |
| [M-039](M-039_xtask.md) | xtask | CI 検査・配布パッケージ | FNC-039、FNC-040、BAT-003、BAT-004、TBL-007 | xtask | `xtask/src/main.rs` |

## 3. 依存関係図
```mermaid
graph TB
    subgraph app
        M001[M-001 app_main] --> M002[M-002 controller]
        M002 --> M003[M-003 workers]
    end
    subgraph ui
        M029[M-029 shell] --> M030[M-030 editor_view]
        M029 --> M031[M-031 tree_view]
        M029 --> M032[M-032 terminal_view]
        M029 --> M033[M-033 overlays]
        M029 --> M034[M-034 keymap]
        M030 & M031 & M032 & M033 --> M035[M-035 theme]
        M029 --> M036[M-036 messages]
    end
    subgraph core
        M006[M-006 editor] --> M004[M-004 buffer]
        M006 --> M005[M-005 undo]
        M007[M-007 search] --> M004
        M008[M-008 syntax] --> M004
        M010[M-010 tabs] --> M006
        M010 --> M009[M-009 fileio]
        M011[M-011 workspace]
        M012[M-012 external_change] --> M010
        M013[M-013 settings] --> M009
        M014[M-014 recovery] --> M009
        M016[M-016 close_flow] --> M010
        M015[M-015 errlog]
    end
    subgraph term
        M019[M-019 session] --> M017[M-017 vt] --> M018[M-018 grid]
    end
    M020[M-020 platform（トレイト）]
    subgraph platform-win32
        M021[M-021 window] --> M022[M-022 render]
        M021 --> M023[M-023 ime]
        M024[M-024 clipboard]
        M025[M-025 dialogs]
        M026[M-026 pty]
        M027[M-027 fswatch]
        M028[M-028 fs]
    end
    M001 --> M021
    M002 --> M029
    M002 --> M010 & M011 & M012 & M013 & M014 & M015 & M016 & M019
    M029 --> M006 & M007 & M008 & M018
    M009 & M011 & M014 & M015 & M019 -.->|トレイト| M020
    M029 -.->|トレイト| M020
    M021 & M022 & M023 & M024 & M025 & M026 & M027 & M028 -.->|実装| M020
    subgraph 開発用
        M037[M-037 perf_harness] --> M038[M-038 perf_verdict]
        M039[M-039 xtask]
    end
    M037 -.->|プロセスとして起動| M001
```
- 依存の禁止：`core`・`term` → `ui`／`platform-win32`、`ui` → `platform-win32`、`platform` → 他のすべて。CI（M-039）で `cargo tree` を検査する。

## 4. UI スレッドへの通知（`Notify`）
ワーカー・監視・ターミナルのスレッドから UI スレッドへ送る値。07 の SCR-001 §3 の通知に対応する。

| Notify | 送り手 | 内容 | 受け手（M-002 で振り分け） |
| -- | -- | -- | -- |
| `FileLoaded` / `LoadProgress` | M-009（ワーカー） | 読み込み結果・進捗 | M-010、M-029（I-002） |
| `Saved` | M-009 | 保存結果（新しい基準値）または `CoreError` | M-010、M-016、M-014 |
| `DirListed` | M-011 | 列挙結果（5,000 項目ごと） | M-011、M-031 |
| `IndexProgress` / `IndexReady` | M-011 | 名前一覧の作成状況 | M-033（I-005） |
| `FsChanged` | M-027（監視） | まとめた変更通知 | M-012、M-011 |
| `SearchResult` | M-007（ワーカー） | 一致範囲（1 MB 超） | M-033 |
| `SnapshotDone` / `SnapshotFailed` | M-014 | 退避結果 | M-014、M-029（W-104） |
| `RecoveryFound` | M-014 | 復元対象 | M-002 → SCR-007 |
| `SettingsSaved` | M-013 | 保存結果 | M-029（E-402） |
| `TerminalDirty` / `TerminalExited` | M-019（読み取りスレッド） | 画面の変更・終了コード | M-032 |
| `DeleteDone` | M-028（STA ワーカー） | ごみ箱の結果（移動した／移動できない／エラー） | M-011（SCR-013、E-203） |
| `Error` | 各ワーカー | `CoreError` | M-036 → SCR-018 |

## 5. 画面・IF との対応
### 5.1 内部コマンド（07 共通 §5）とモジュール
| コマンド | 受け付け（ui） | 処理（core／term） | OS（platform-win32） |
| -- | -- | -- | -- |
| `file.new`・`tab.*` | M-034 | M-010 | — |
| `file.open`・`file.open_path` | M-034、M-031、M-033 | M-009、M-010 | M-025（IF-007）、M-028（IF-009） |
| `file.open_folder` | M-034 | M-011 | M-025、M-028、M-027 |
| `file.quick_open`・`quick_open.query` | M-033 | M-011 | M-028 |
| `file.save`・`file.save_as` | M-034 | M-009、M-010、M-012、M-016 | M-025、M-028 |
| `app.exit` | M-034、M-029 | M-016 | M-025（TaskDialog）、M-026 |
| `app.settings`・`settings.*` | M-034 | M-013 | M-025、M-028、M-022（フォント列挙） |
| `edit.*`・`editor.*` | M-030 | M-006、M-005、M-004 | M-024（IF-003）、M-023（IF-005） |
| `edit.find`・`edit.replace`・`find.*` | M-033 | M-007 | — |
| `view.*` | M-029 | — | — |
| `tree.*` | M-031 | M-011 | M-028、M-025 |
| `terminal.*` | M-032 | M-019、M-017、M-018 | M-026（IF-001）、M-024 |
| `conflict.*` | M-033 | M-012、M-010 | M-028 |
| `recovery.*` | M-025（SCR-007） | M-014 | M-028 |

### 5.2 外部 IF とモジュール
| IF | 実装 | 使う側 |
| -- | -- | -- |
| IF-001 | M-026 | M-019、M-002（新しいターミナルウィンドウの起動：`Win32Launcher`） |
| IF-002 | M-027 | M-012、M-011 |
| IF-003 | M-024 | M-030、M-032、M-033 |
| IF-004 | M-028 | M-011 |
| IF-005 | M-023 | M-030、M-032、M-033 |
| IF-006 | M-038 | M-037 |
| IF-007 | M-025 | M-002 |
| IF-008 | M-021、M-022 | M-035、M-001 |
| IF-009 | M-028 | M-009、M-011、M-013、M-014、M-015 |

## 6. 永続化ファイル（TBL）へのアクセス（Repository に相当）
| TBL | 読み書きするモジュール | 書き込み方式 |
| -- | -- | -- |
| TBL-001 settings | M-013（解釈・検証・直列化）→ M-009 の原子的書き込み → M-028 | 原子的置換 |
| TBL-002 recovery_manifest | M-014 | 原子的置換、ロックは M-028 |
| TBL-003 recovery_snapshot | M-014 | 原子的置換 |
| TBL-004 error_log | M-015 | 追記（ミューテックスは M-028） |
| TBL-005 measurement_record | M-038 | Git 追記（IF-006） |
| TBL-006 decision_record | （PO が手で作成）。既存ファイルの変更検出は M-039 | 新規ファイル |
| TBL-007 third_party_licenses | M-039 | 生成物 |

## 7. 上流の未決事項の扱い
| 03 §12.5 の未決事項 | 扱い |
| -- | -- |
| 描画バックエンドと表示方式 | 解決済み：Phase 0 の結果で dwrite-gdi に決定（ADR-019）。M-022 の M-04 で具体化 |
| 入力遅延の測定方法 | 解決済み：判定する区間は入力メッセージの受信から画面への転送完了まで（ASM-082、PO 判断）。M-037 の M-05 で具体化 |
| 基準機・コード署名・GitHub リポジトリ | 設計の対象外（DEP-001、DEP-006、IF-006 §5 の代替手順） |
| ゴミ箱・保存時の扱い | 08 で解消済み（仮置き I-12、I-13、I-17、I-18） |

## 8. 仮置き一覧（ゲート4で一括承認）
| No | 箇所 | 仮置き内容 | 根拠 |
| -- | -- | -- | -- |
| M-01 | §1.1 | パッケージ名に接頭辞 `ulide-`、実行ファイル名 `ulide.exe` | `core` という crate 名は Rust 標準と衝突する。正式名称（DEP-005）決定後に定数で変える |
| M-02 | §1.1、§1.3 | `toml` は `serde` なしで使い、エラー型は手書き | 依存と実行ファイルサイズを減らす（NFR-003） |
| M-03 | §1.6 | ワーカー 2 本固定、最初の依頼時に起動 | 起動予算を使わない。2 本で読み込みと保存・退避が互いを待たない |
| M-04 | M-022 | 描画方式（ADR-019。03 §12.5 の未決事項 1 は解決済み）：DirectWrite で整形し、`IDWriteBitmapRenderTarget`（GDI のメモリ DC。クライアント領域と同じ大きさ）に自前のテキストレンダラーで描く。カラー絵文字は `IDWriteFactory2::TranslateColorGlyphRun` の層ごとに描く。矩形・線は GDI。`WM_PAINT` で無効領域を帯状に描いて `BitBlt` する（M-42）。Direct2D・Direct3D・DXGI は使わない（v1.1 で改訂。旧：Direct2D 1.1 ＋ D3D11 ＋ フリップモデル） | Phase 0 第 2 回：メモリ約 5 MB で絵文字を描いても増えない（Direct2D の CPU 描画は 11〜19 MB、GPU 描画は内蔵 GPU で 27〜131 MB）。起動も最速。PO 判断（2026-11-27） |
| M-05 | M-037 | 入力遅延の測定方法：環境変数 `ULIDE_PERF_INPUT_LOG` があると、IDE はキー入力の最初のメッセージ（WM_KEYDOWN）の受信時刻と、その結果の転送完了時刻（`EndPaint` の後に `GdiFlush` してから）の QPC を組にして記録する。ハーネスは `SendInput` 直前の QPC 時刻 t0 と、Desktop Duplication で監視領域の変化を検出したフレームの `LastPresentTime` t1 も取る。判定値は IDE の記録の「受信 → 転送完了」の p95（ASM-082）、記録値は t1 − t0 の p95 と内訳。S2 は 100 標本（AC-090）、間隔は 200 ms に 0〜16 ms のばらつきを加える（v1.2 で改訂。旧：t1 − t0 で判定、50 標本） | Phase 0 第 3 回：60 Hz では DWM の合成と表示が 1〜2 フレーム（p95 約 28 ms）で、アプリによらない。アプリ内の処理だけを判定すると、OS 側の揺れに左右されず性能の後退も検出しやすい。PO 判断（2026-11-27） |
| M-06 | M-037 | 起動時間の終点は、最初の `WM_PAINT` で `BitBlt` を終えた直後に、環境変数 `ULIDE_PERF_READY` で指定された名前付きイベントを立てた時刻。このときウィンドウは `ShowWindow` の中でアクティブ化済み（M-38）で、キー入力を受け付ける（＝編集可能状態：01 の用語定義）。コールドは測定前にスタンバイリストを破棄（自前ランナーは管理者権限）、ウォームは直前の起動の直後（v1.1 で終点の表現を描画方式に合わせて改訂） | 本番ビルドのまま測れる（変数が無ければ何もしない）。コールドの条件を毎回そろえる。表示だけ先に行う方式では終点（キー入力の受け付け）より前にイベントが立ってしまうため、アクティブ化の後に立てる |
| M-07 | M-005 | Undo の「1 操作」：連続した位置への文字入力（改行を除く、前回から 1 秒以内）、同じ方向の連続した削除をまとめる。改行・貼り付け・切り取り・IME の確定・置換・すべて置換・カーソル移動の後は新しい操作 | BRL-008 の「まとめ方は設計で定義」。一般的なエディタの挙動 |
| M-08 | M-018 | ターミナルの幅を変えたとき、行の折り返し直し（リフロー）はしない（画面内は切り詰め・空白埋め、スクロールバックはそのまま） | BRL-014 の範囲外。実装とメモリを小さくする |
| M-09 | M-008 | 構文ハイライトのキーワードは Rust 2024 の厳格・予約キーワードと `true`／`false`／`Self`。生文字列・ネストしたブロックコメント・ライフタイムと文字リテラルの区別に対応 | FR-027 の 5 種類を誤りなく色分けする最小限 |
| M-10 | M-011 | 名前一覧の上限 1,000,000 件（超えたら作成を止め、作成済みの範囲で検索） | 異常に大きなフォルダでメモリ予算を超えないようにする |
| M-11 | M-022 | テキストレイアウトのキャッシュ上限 4 MB（LRU）。グリフの画像はキャッシュしない（v1.1 で改訂。旧：グリフ・テキストレイアウト） | 03 §6.2 のメモリ予算。dwrite-gdi は毎回メモリ DC に字形を描くため、グリフの画像を持たない |
| M-12 | M-014 | 退避の失敗後の再試行は 5 秒後に 1 回ずつ。成功するまで W-104 を表示し続ける | TBL-003 §4 |
| M-13 | M-039 | CI のソース検査：`platform-win32` 以外の `unsafe`、レジストリ書き込み系 API、`ShellExecute*`、ネットワーク系 API の使用を検出したら失敗 | NFR-013、NFR-017、FR-068、ADR-001 を機械的に守る |
| M-14 | M-001 | コマンドライン引数は MVP では解釈しない（あっても無視）。例外：先頭が `--terminal-window` のときだけ、ターミナル専用のウィンドウとして起動する（単位 #20。製品が自分に渡す内部の引数で、ファイルを開く手段ではない） | 01 に起動引数でファイルを開く要件が無い |
| M-15 | M-001、M-003 | 終了時、ワーカーと監視スレッドの終了待ちは最大 1 秒 | 保存は完了済みで、残るのは捨ててよい処理だけ。終了を遅らせない |
| M-16 | M-002 | 通知の処理は 1 回 8 ms まで。残りは次の `WM_APP_NOTIFY` に回す | 大量の通知があってもキー入力を 1 フレーム以上待たせない（NFR-009） |
| M-17 | M-003 | ワーカー 2 本を用途で固定（Io＝読み込み・保存・設定・退避、Scan＝列挙・名前一覧・検索） | 列挙や検索が保存・退避を遅らせない |
| M-18 | M-007 | 一致が書記素の途中で区切れる場合も一致とする | 結合文字の一部だけを検索しても見つかる方が分かりやすい |
| M-19 | M-007 | すべて置換は、件数表示の上限（100,000 件）で打ち切らず全件を UI スレッドで置換する | 利用者が明示した一括操作で、件数表示の打ち切り（S-37）とは目的が違う |
| M-20 | M-008 | 構文解析は 1 回 4 ms まで。続きは `PostMessageW` で予約し、表示範囲より後ろは解析しない | 10 MB のファイルの末尾へ飛んだ直後でも入力をふさがない（NFR-009） |
| M-21 | M-009 | 読み取り専用のタブで上書き保存を指示されたら、名前を付けて保存へ回す | FR-020 は読み取り専用タブの別名保存を認めている。何も起きないより分かりやすい |
| M-22 | M-010、SCR-005、SCR-008 | 「ディスク上に無し」のタブは、保存済みの内容でも閉じる・終了の確認の対象にする | 閉じるとその内容の唯一の写しが失われる |
| M-23 | M-010 | 新しく開いたタブは、アクティブなタブの右隣に挿入する | 一般的なエディタの挙動 |
| M-24 | M-011 | 名前の長さ（1〜255、フルパス 32,767 以下）を事前に判定し、超過は E-202（理由「名前が長すぎます。」） | OS の上限を OS に渡す前に判定し、E-203 ではなく理由付きで示す |
| M-25 | M-011 | 名前一覧は小文字化した名前と相対パスを 1 本の文字列領域にまとめ、オフセットで参照する | 10 万件で数 MB に収め、03 §6.2 のメモリ予算を守る |
| M-26 | M-012 | 「ディスク上に無し」のタブのパスに外部で再作成されたら、保存済みは再読み込み、未保存は競合にする | 内容の食い違いを利用者に選ばせる |
| M-27 | M-012 | 自動再読み込みで BRL-001 により開けなくなった場合は、内容を変えずに E-101〜103 を出し、基準値だけ更新する | 開けない内容でタブを置き換えず、同じエラーを繰り返さない |
| M-28 | M-013 | `workspace.exclude` の不正な要素はその要素だけ無視し、W-002 でキー名を通知する | 要素単位で無視しつつ、利用者に気付かせる |
| M-29 | M-014 | 退避内容と目録の書き込みは常に Io ワーカーに順に流す | 2 本のワーカーが並行して目録を古い内容で上書きするのを防ぐ |
| M-30 | M-015 | ログの `detail` は型で固定文言と数値だけに限る（`&'static str`＋数値） | FR-009 の禁止事項をコンパイル時に守る |
| M-31 | M-015 | 設定の不正キー名は TBL-001 の定義済みキーだけを記録し、未知のキーは `unknown` として件数だけ記録する | 利用者が書いた任意の文字列をログに入れない |
| M-32 | M-016 | 閉じる・終了のフローは同時に 1 つだけとし、進行中の別の指示は無視する | 確認ダイアログの多重表示と保存の二重実行を防ぐ |
| M-33 | M-017 | CSI `@ P X L M`（文字の挿入・削除・消去、行の挿入・削除）に対応する | ConPTY が行の再描画に出力するため、BRL-014 の「崩れずに表示」に必要 |
| M-34 | M-017 | CSI の引数は 32 個まで、各値は 0〜65,535 に丸める | 異常なシーケンスによる過大な計算を防ぐ |
| M-35 | M-018 | ターミナルの単語選択は空白と `()[]{}<>"'`・制御文字で区切り、`\ / . : - _` は単語に含める | パスや URL をひとまとまりで選べる |
| M-36 | M-018 | 属性表は画面ごとに最大 4,096 種とし、超えたら使用の少ないものを既定色に戻す | 24 ビット色を多用する出力でもメモリを一定に保つ |
| M-37 | M-019 | グリッドと VT を `Arc<Mutex<TermModel>>` で UI と共有し、ロックは `feed` 1 回の間だけ取る | 描画と解釈の衝突を単純に防ぐ。ロックは短い |
| M-38 | M-021 | メインウィンドウは非表示で作り、1 枚目をメモリ DC に描き終えてから、`DWMWA_TRANSITIONS_FORCEDISABLED` を設定して `ShowWindow(SW_SHOWNORMAL)` → `UpdateWindow`（`WM_PAINT` は `BitBlt` だけ）。表示をアクティブ化より先に行う方式（`SW_SHOWNA` → 後から `SetForegroundWindow`）は使わない（v1.1 で改訂） | 白い画面が一瞬出るのを防ぎ、表示直後の描画待ちをなくす。表示アニメーションを止めると Phase 0 で 4〜11 ms 縮んだ。アクティブ化を後回しにしても、編集可能状態（NFR-001 の終点）までの時間は縮まなかった（Phase 0 第 2 回、PO 判断 2026-11-27） |
| M-39 | M-021 | 3 回クリックを自前で数える（ダブルクリックの後、`GetDoubleClickTime` 以内・`SM_CXDOUBLECLK` 内の 3 回目） | Win32 は 3 回目を通知しない（S-25 のトリプルクリックのため） |
| M-40 | M-022 | 描画方式をウィンドウのプロパティ `ULIDE.RenderBackend`（1=`dwrite_gdi`）で公開し、測定ハーネスが `GetPropW` で読む（v1.1 で値を改訂） | ファイルを書かずに TBL-005 の `env.render_backend` を記録できる。将来、描画方式を加えたときも記録を区別できる |
| M-41 | M-022 | **廃止（v1.1）**。旧：描画前に待機可能オブジェクトを最大 20 ms 待つ | スワップチェーンを使わなくなったため（M-04） |
| M-42 | M-022 | 描く領域＝今回の無効領域。高さ 128 px の帯に分け、帯ごとにメモリ DC（クライアント幅 × 128 px）へ描いて、その帯だけを `BitBlt` する。画面 1 枚分のバッファは持たない。表示前の 1 枚目だけは画面 1 枚分のメモリ DC に描き、最初の転送の後に解放する（M-38）（v1.2 で改訂） | 4K で最大化すると画面 1 枚分のメモリ DC は 34.7 MB で 30 MB を超える。帯状なら 1.5〜3.5 MB で、起動時間・入力遅延は変わらなかった（Phase 0 第 3 回、PO 判断 2026-11-27）。DWM がウィンドウの内容を保持するので、ほかのウィンドウが外れても描き直しは要らない |
| M-43 | M-022 | 起動時に DirectWrite のファクトリ・メモリ DC を作れなければ `MessageBoxW` で E-901 を示して終了する。リサイズ時にメモリ DC を作り直せなければ、前の大きさのまま描き、エラーログに ERROR を記録して次のリサイズで再試行する（v1.1 で改訂。旧：WARP への切り替え） | I-23 と同じ。描画できない状態では他の表示手段が無い。リサイズの失敗（メモリ不足）では作業中の内容を失わないよう終了しない |
| M-44 | M-024 | コピー時の LF/CRLF → CRLF 変換（I-11）は `set_text` の中で行い、`get_text` は改行を変換せずに返す | 変換を 1 か所に集める。貼り付け先ごとの変換は呼び出し側 |
| M-45 | M-025 | `TaskSpec.on_cancel` で Esc・× の意味を決める（SCR-007＝後で確認する、SCR-018＝OK） | キャンセルボタンの無いダイアログでも動作を決めておく |
| M-46 | M-025 | 設定ダイアログのコントロール ID と DLU 配置を 1 案に固定し、表示確認で調整する | SCR-004 §1 の配置を実装可能な形にする |
| M-47 | M-025 | `TaskDialogIndirect` が失敗したら `MessageBoxW` に縮退（3 択は YESNOCANCEL、2 択は OKCANCEL で既定はキャンセル、SCR-007 は YESNO、エラーは OK） | 確認を出せないまま操作が進むのを防ぐ |
| M-48 | M-027 | 監視スレッドは最初の `watch` で起動し、監視対象が 0 になったら終了する | 監視対象が無い間スレッドを持たない（NFR-004、M-03 と同じ方針） |
| M-49 | M-030 | 4,096 バイトを超える行は、表示位置の前後 1,024 バイト（書記素境界に合わせる）だけをレイアウトする | 03 §6.2「長い行は表示範囲だけレイアウト」の具体化 |
| M-50 | M-031 | ツリーの行の高さは 22 DIP | Segoe UI 9 pt に上下の余白を足した値で、エクスプローラーの既定に近い |
| M-51 | M-031 | ツリーで文字キーを押すと、その文字で始まる次の項目へ選択を移す（頭文字ジャンプ） | エクスプローラーと同じ。キーボード操作（NFR-020）の補助 |
| M-52 | M-032 | ターミナルの Shift／Ctrl＋矢印は xterm 形式（`ESC[1;2A` 等）で送る | PowerShell などの単語移動で使われるため |
| M-53 | M-035 | ターミナルの 16 色の具体値は Windows Terminal の One Half Light（ライト）と Campbell（ダーク）の公開値。既定の前景・背景はエディタの fg／bg | 07 共通 §3.10 の「相当」を具体化 |
| M-54 | M-001、M-037 | 環境変数 `ULIDE_PERF_WORKSPACE`／`ULIDE_PERF_OPEN` で起動後にフォルダ・ファイルを開き、開いて最初に描画した後に `<READY>.opened` イベントを立てる。`ULIDE_PERF_READY` が無いときは読まない | S2・S3 の準備と NFR-007 の終点を、UI 操作なしで再現するため |
| M-55 | M-001、M-037 | **廃止（v1.1）**。旧：環境変数 `ULIDE_PERF_RENDER=hw\|sw` で描画方式を固定する | 描画方式が 1 つになったため（M-04） |
| M-56 | M-037 | 測定の前後でデータ領域（`%LOCALAPPDATA%\UltraLightIDE`）を退避・復元する。自前ランナーは測定専用の OS ユーザーで動かす | 残った設定・退避内容で測定条件が変わるのを防ぐ |
| M-57 | M-037 | 測定用ファイルは固定シードで毎回生成し、生成物のハッシュを確認する | リポジトリに大きなファイルを置かずに再現性を保つ |
| M-58 | M-038 | p95 は最近傍順位法（順位＝ceil(0.95n)） | 標本数 20〜100 で補間方式による差が出ないようにする |
| M-59 | M-038 | 基準値が 0 の指標は回帰の判定をしない | 0 での割り算を避ける。応答なし回数は基準目標の判定で済んでいる |
| M-60 | M-039 | ソース検査の規則は `xtask/scan-rules.toml` に置き、コメント・文字列を除いた識別子を検査する | 規則を一元管理し、コメント中の記述で誤検出しないようにする |
| M-61 | M-039 | CVSS 7.0 以上の脆弱性は失敗、7.0 未満は件数を記録して成功。CVSS が無い勧告は 7.0 以上として扱う | NFR-016 とリリース判定に合わせる |
| M-62 | M-039 | 判定記録（DEC）のメタ情報は最小限の `key: value`／`[a, b]` だけを解釈する（YAML ライブラリを使わない） | テンプレートの形式に限定し、依存を増やさない |

- 単位 #8 の注記（specs/008-workspace-file-tree、AW22）：M-54 の `ULIDE_PERF_WORKSPACE` を実装した（`AppHandler::with_perf_workspace`）。最初の描画の後にルートを開き、`ULIDE_PERF_OPEN` はルートの列挙の後に開く。ファイルが無ければルートを描いた後に `<READY>.opened`。
- 単位 #11 の注記（specs/011-recovery-errlog、R-05、R-16、A-011、A-018）：M-56 の「データ領域の退避・復元」の代わりに、**測定の道具が IDE を起動するたびに、その子プロセスにだけ別の `LOCALAPPDATA` を渡す**。専用の環境変数（`ULIDE_PERF_DATA_DIR`）は作らない（IDE に試験専用の分岐が要らない）。データ領域は `LOCALAPPDATA` から求める（00_Data_Common §2.1 の注記）ので、利用者の本物のデータ領域を読まない・消さない（途中で止まっても利用者のデータが退避先に残らない）。
  - 起動の入口（`crates/perf/src/proc.rs`）で、呼び出し側が指定しなければ `target\ulide-perf\data\appdata-<乱数 8 桁>\` を作って `LOCALAPPDATA` として渡す。これで単位 #1〜#10 の E2E も自動で分かれ、IDE を強制終了して残った退避内容が次の起動の復元確認になって他の試験を壊すことがない。
  - 復元の試験など、再起動をまたいで同じデータ領域を使う場合は `DataArea` 1 つを共有して渡す。
  - 前回の実行の残り（`appdata-*`）は、次の実行の最初に消す。削除は `Drop` の中で最大 5 回まで再試行する（強制終了した IDE がファイルを離すまでの猶予。「道具の終わりにもう一度消す」は採らない）。

## 改訂履歴
| バージョン | 日付 | 変更内容 | 承認者 |
| -- | -- | -- | -- |
| 0.1 | 2026-11-27 | 初版ドラフト（フェーズ4） | — |
| 1.0 | 2026-11-27 | ゲート4合意（仮置き M-01〜62 を承認） | PO |
| 1.1 | 2026-11-27 | Phase 0 の結果を反映（ADR-019）。M-04、M-06、M-11、M-38、M-40、M-42、M-43 を改訂、M-41、M-55 を廃止 | PO（Phase 0 第 2 回の判断） |
| 1.2 | 2026-11-27 | Phase 0 第 3 回の結果を反映。M-04、M-05、M-42 を改訂（帯状の描画、入力遅延の判定区間 ASM-082） | PO（Phase 0 第 3 回の判断） |
| 1.3 | 2026-12-03 | 単位 #11（specs/011-recovery-errlog）の実装に合わせて注記（M-56 の代わりに、測定の道具が IDE を起動するたびに別の `LOCALAPPDATA` を渡す A-018） | — |
| 1.4 | 2026-12-08 | 単位 #20（specs/020-terminal-window）：M-14 に、先頭が `--terminal-window` のときだけの例外を足す。§5.2 の IF-001 の使う側に M-002 を足す | PO（2026-12-08、specs/020 の承認） |
