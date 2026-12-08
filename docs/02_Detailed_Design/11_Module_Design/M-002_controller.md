# M-002 controller

← FNC-002、FNC-007、FNC-009、FNC-012、FNC-013、FNC-014、FNC-021、FNC-022、FNC-026、FNC-028、FNC-029、FNC-032、FNC-033、FNC-034、FNC-035、SCR-001、SCR-002、SCR-003、SCR-004、SCR-005、SCR-006、SCR-007、SCR-008、SCR-009、SCR-010、SCR-011、SCR-012、SCR-013、SCR-014、SCR-015、SCR-016、SCR-017、SCR-018、SCR-019、IF-001、IF-007、07 共通 §5、ADR-005 ／ → [M-003 workers](M-003_workers.md)、[M-010 tabs](M-010_tabs.md)、[M-011 workspace](M-011_workspace.md)、[M-012 external_change](M-012_external_change.md)、[M-013 settings](M-013_settings.md)、[M-014 recovery](M-014_recovery.md)、[M-016 close_flow](M-016_close_flow.md)、[M-019 session](M-019_session.md)、[M-025 win32_dialogs](M-025_win32_dialogs.md)、[M-029 ui_shell](M-029_ui_shell.md)

## 1. 概要
画面から発行される内部コマンド（07 共通 §5）を受け取り、`core`・`term` の対応するモジュールを呼び、結果を画面へ反映する。UI スレッドだけが所有するアプリケーション状態（`AppState`）を持ち、ワーカー・監視・ターミナルのスレッドから届く通知（`Notify`：00_Module_Common §4）を振り分ける。モーダルダイアログ（SCR-004〜009、011〜018）の表示順序もここで制御する。

## 2. パッケージ/配置
- **Package**：`ulide-app`
- **File**：`crates/app/src/controller.rs`（コマンドごとの処理は `crates/app/src/cmd/{file,tab,edit,tree,terminal,settings,recovery}.rs` に分ける）

## 3. 依存関係 (Dependencies)
- `ulide_ui::keymap::Command`（M-034）：コマンドの型
- `ulide_ui::shell::Shell`（M-029）：画面の更新・無効化
- `ulide_ui::messages`（M-036）：`CoreError` → メッセージ ID
- `ulide_core::{tabs, workspace, external_change, settings, recovery, close_flow, search}`（M-010〜M-014、M-016、M-007）
- `ulide_term::session`（M-019）
- `ulide_platform::{Dialogs, FsOps, Clipboard}`（M-020）
- `workers::Workers`（M-003）

## 4. 公開メソッド/関数定義
### 4.1 Controller::new
#### 概要
`AppState` を初期化する（起動手順 7：M-001）。
#### 引数 (Arguments)
| 引数名 | 型 | 必須 | 説明 |
| -- | -- | -- | -- |
| platform | `Rc<dyn PlatformServices>` | 〇 | OS 実装一式（M-020） |
| settings | `Settings` | 〇 | 検証済みの設定（M-013） |
| instance | `Option<recovery::Instance>` | - | 退避が無効なら `None`（W-101） |
#### 返り値 (Return Values)
| 型 | 説明 |
| -- | -- |
| `Controller` | 「無題-1」タブを 1 つ持つ状態（仮置き S-04） |

### 4.2 Controller::dispatch
#### 概要
1 つのコマンドを処理する。UI スレッドからのみ呼ぶ。
#### 引数 (Arguments)
| 引数名 | 型 | 必須 | 説明 |
| -- | -- | -- | -- |
| cmd | `Command` | 〇 | 07 共通 §5 のコマンド |
#### 返り値 (Return Values)
| 型 | 説明 |
| -- | -- |
| `()` | 結果は画面の更新・ダイアログ・ワーカー依頼として表れる |
#### 処理フロー/ロジック（主なコマンド）
1. `FileOpenPath { path, from }`：`tabs.find_by_path(path)` があればそのタブをアクティブにして終了（FR-030）。なければ `workers.submit(Job::Load)`（M-009 `load`）。完了通知 `FileLoaded` で `tabs.open_loaded`、起動時の「無題-1」が未編集なら置き換える（S-04）。失敗は E-101／E-102／E-103。
2. `FileOpen`／`FileOpenFolder`／`FileSaveAs`：`platform.dialogs().pick(...)`（IF-007、M-025）。キャンセルなら何もしない。
3. `FileSave { tab }`：`tabs.save_plan(tab)`（M-010）が返す手順に従う。`NeedPath` → SCR-017、`NeedOverwriteConfirm` → SCR-011（C-006）、`Ready(job)` → ワーカーへ保存依頼。`Saved` 通知で `tabs.on_saved`、`recovery.on_saved`（退避の削除）。
4. `FileSaveAs` の保存先が既存（自分のパス以外）→ SCR-009（C-005、仮置き S-44）。
5. `TabClose`・`AppExit`・`TerminalClose`：M-016 の `TabCloseFlow`／`ExitFlow`／`TerminalCloseFlow` を作り、返る `Step`（確認ダイアログ・保存・ターミナル終了）を順に実行して応答を `on_answer` に返す。`Step::Terminate` では M-016 §4.3 の手順（ウィンドウ非表示 → ターミナル終了 → `ErrLog::flush` → `Recovery::shutdown_clean` → `PostQuitMessage`）を実行する。
6. `TreeDelete`：SCR-012 → `platform.recycle().move_to_recycle()`（IF-004、STA ワーカー）→ `DeleteDone`：`Recycled` ならツリー更新、`CannotRecycle` なら SCR-013 → 承認でワーカーの完全削除（IF-009 §3.5）。
7. `TerminalNew`／`TerminalClose`／`TerminalCloseId`／`TerminalActivate`／`TerminalNext`／`TerminalPrev`：`terminal_flow` の `Terminals`（`TermList<TermTab>` と M-019 の `Session` を持つ）を呼ぶ。追加は常に 1 つ加えて前面にする。閉じるときは対象の ID を覚え、実行中なら SCR-014（C-009）を出して、答えが来たときにその ID がまだあれば閉じる。IDE の終了の確認（C-002）は全ターミナルを合わせて 1 回（単位 #19）。`TerminalNewWindow` は §4.6。
8. `AppSettings`：SCR-004 をモーダル表示（M-025）。ダイアログからの `SettingsApply`／`SettingsReset` を M-013 で処理し、反映は §4.4。
9. `ConflictKeep`／`ConflictReload`：M-012。
10. `RecoveryRestore`／`RecoveryDiscard`／`RecoveryLater`：M-014（`RecoveryLater` は残りのエントリのロックを手放す：仮置き S-43）。
11. `TreeCommitName`：M-011 の名前の検証（BRL-009）→ 作成・名前変更をワーカーへ。名前変更が成功したら M-010 `on_path_renamed`。`TreeCopyPath`：M-024 `set_text`（フルパス）。
12. `QuickOpenBuildIndex`・`QuickOpenQuery`：M-011 の名前一覧の作成（ワーカー）と絞り込み（仮置き S-32）。
13. `FileOpenPath { from: OpenFrom::Perf }`：測定用（M-001、仮置き M-54）。開いて最初に描画した後に M-021 経由で `<READY>.opened` イベントを立てる。

### 4.3 Controller::on_notify
#### 概要
`Notify` を受け取り該当モジュールへ渡す（`WM_APP_NOTIFY` の処理）。チャネルが空になるまで処理し、1 回の呼び出しで最大 8 ms 使ったら残りを次の `WM_APP_NOTIFY` に回す（仮置き M-16: 大量の通知（列挙・ターミナル）があってもキー入力の処理を 1 フレーム以上待たせない：NFR-009）。
#### 処理フロー/ロジック
1. `revision` 付きの結果（保存・検索・読み込み）は、対象のタブの現在の `revision` と照合し、古ければ捨てる（00_Module_Common §1.4）。ただし `Saved` は捨てず、基準値の更新だけ行い、未保存状態は「保存時の `revision` と現在が同じ」場合だけ解除する。
2. `RecoveryFound`：起動直後の場合は SCR-007 をエントリ数だけ順に表示（M-025 の `task_dialog`）。
3. `Error`：M-036 で文言を作り SCR-018 の待ち行列へ（仮置き S-49）。

### 4.4 Controller::apply_settings
#### 概要
設定の変更をメモリ上の状態と画面に反映する（SCR-004 §4 適用の (2)）。
#### 処理フロー/ロジック
1. テーマ・フォント：`shell.set_theme`、`shell.set_fonts`（全体を無効化して 1 回描画）。
2. 除外対象：`workspace.set_excludes` → 展開済みフォルダの再列挙、名前一覧の破棄。
3. シェル・改行：`AppState.settings` を置き換えるだけ（次回のターミナル起動・新規ファイルから有効）。
- 単位 #13 の注記（specs/014-settings-theme-font、R-08）：設定の反映の手順は `app::settings_flow`（`crates/app/src/settings_flow.rs`）に置き、コントローラーはそれを呼ぶだけにする。

### 4.5 単位 #14 の注記（specs/015-exit-multi-instance）
- `AppExit` と `close_requested`（×・Alt+F4・外からの `WM_CLOSE`）は `app::exit_flow::start` に入り、M-016 の `ExitFlow` の Step を実行する。C-001（tag 19）・C-002（tag 20）は TaskDialog、保存は「保存して閉じる」と同じ `FlowIn::CmdSave(id, AfterSave::CloseFlow)` を使い、`SaveFinished` は終了の流れが保存中のタブなら先にそちらへ渡す。`Terminate` は既存の `close(win, discard)`（`discard` は退避フォルダの削除だけを変える）。probe の `TabsProbe.exiting`（0〜3）。

### 4.6 単位 #20 の注記（specs/020-terminal-window）
- `TerminalNewWindow`：`terminal_flow::new_window` が、`launcher`（`WindowLauncher`：M-020）の `open_terminal_window(作業フォルダ, done)` を 1 回呼ぶだけで、待たない。パネル・フォーカス・タブは変えない。作業フォルダは、IDE ならワークスペースのルート（無ければホーム）、専用ウィンドウなら自分の `term_cwd`。`launcher` が無い（試験）ときは何もしない。
- 起動の失敗は、別のスレッドが `launch_errors` に積んで UI スレッドを起こし、`notified` が `on_launch_errors` で取り出して E-302（tag 21、OK だけ。M-036）にする。ログは ERROR で種類とコードだけを残し、作業フォルダは書かない。
- 専用ウィンドウ（`AppHandler::with_terminal_window(cwd)` で作る。`term_cwd` が `Some`）：
  - エディタのタブは空（`Tabs::empty()`：M-010）。「無題-1」は作らず、設定の改行コードを適用する処理も飛ばす。`Shell` は `Shell::new_terminal_only`（M-029）。
  - 最初の `resized`（描画の前）で、レイアウトを合わせたあとに `terminal_flow::start_window` が `add_terminal` を 1 回呼ぶ（2 回目以降は何もしない。`WindowLife`：`NotStarted` → `Open` → `Closing`）。作業フォルダは `term_cwd`（空ならホーム）。以降の `TerminalNew` も同じ作業フォルダ。
  - 本文（エディタの案内文を含む）は描かない。DPI の変更ではエディタの再計測をせず、全体を無効化するだけ。
  - タイトルは前面のターミナルから決める（`terminal_flow::sync_title`：「{番号}: {シェル} — {フォルダ名} — ターミナル — 製品名」）。ステータスバーの更新（`sync_doc`）は行わない。
  - 退避に触れない：`RecoveryFlow::after_first_paint` と退避の確認を呼ばず、`Workers` も作らない（`before_close`・`session_ending` は何もしない）。
  - 閉じる判定は 1 か所：コマンドとダイアログの処理の後に、`window_should_close`（`term_cwd` があり、`WindowLife::Open`、ダイアログと終了の流れが無く、ターミナルの並びが空）を見て `close()` を呼ぶ。閉じる確認（C-009）に答え済みなので、終了の確認（C-002）は重ねない。最初の起動の失敗（E-301）も OK の後に同じ所で閉じる。`exit` で終わったターミナルは「終了済み」で残るので閉じない。
  - 並びが空になっても、専用ウィンドウはパネルを隠さない（IDE は隠してエディタへフォーカスを移す）。
  - キー：表に無いキーはすべてシェルへ渡す（`keymap::term_window_lookup`：M-034）。

## 5. 内部構造 (Struct/Member)
```rust
pub struct Controller {
    state: AppState,
    shell: ulide_ui::shell::Shell,
    workers: Workers,
    platform: Rc<dyn PlatformServices>,
    error_queue: VecDeque<UserMessage>,   // SCR-018 の待ち行列（S-49）
    close_flow: Option<CloseFlow>,        // 実行中の閉じる・終了の手順
}

pub struct AppState {
    pub settings: Settings,
    pub tabs: Tabs,                        // M-010
    pub workspace: Option<Workspace>,      // M-011
    pub terminal: Option<Terminals>,       // M-019 の Session の並び（1 ウィンドウに複数：ASM-110。最初に開くまで None）
    pub recovery: Option<RecoveryState>,   // M-014（無効なら None）
    pub find: Option<FindState>,           // M-007
    pub term_cwd: Option<PathBuf>,         // 専用ウィンドウの作業フォルダ（単位 #20。Some なら専用。空はホーム）
    pub term_life: WindowLife,             // 専用ウィンドウの状態（NotStarted／Open／Closing）
    pub launcher: Option<Arc<dyn WindowLauncher>>, // 新しいターミナルウィンドウの起動口（無ければ何もしない）
    pub launch_errors: Arc<Mutex<Vec<PlatformError>>>, // 起動の失敗（別スレッドから積み、E-302 にする）
}
```

## 6. エラーハンドリング
- 各コマンドの失敗は `CoreError` で受け取り、M-036 でメッセージ ID に変換して SCR-018 またはステータスバーへ出す。コマンドの処理中に状態を半端に変えない（失敗したら変更前のまま）。
- ダイアログの表示自体の失敗（COM の失敗）：E-901（仮置き S-47）。
- 閉じる・終了の手順の途中でのキャンセル・失敗：`close_flow` を破棄して手順全体を中止（BRL-006）。
