# Contract: `ulide-perf` プローブ・E2E・性能検証（単位 #24）

## 1. `GitProbe` / `GitInfo` 拡張（パス・内容・メッセージ本文・認証情報は一切含めない：原則 V）

`crates/platform/src/ui.rs`、`crates/platform-win32/src/perf.rs`、`crates/perf/src/probe.rs` に末尾追加：

| フィールド | 型 | 意味 |
| -- | -- | -- |
| `remote_ops_completed` | `u64` | Fetch / Pull / Push 完了累計回数 |
| `remote_busy` | `bool` | リモート同期実行中か |
| `stash_ops_completed` | `u64` | Stash Push / Apply / Pop / Drop 完了累計回数 |
| `stash_picker_open` | `bool` | Stash オーバーレイが開いているか |
| `stash_picker_count` | `usize` | Stash オーバーレイの絞り込み後 Stash 件数 |
| `stash_picker_can_save` | `bool` | Stash オーバーレイで保存可能か |
| `history_opens_completed` | `u64` | 履歴／Blame／コミット差分表示の完了累計回数 |
| `active_git_view` | `&'static str` / `String` | アクティブタブの仮想ビュー種別（`"none" \| "diff" \| "history" \| "blame" \| "commit_diff"`） |

## 2. E2E シナリオ追加（`crates/perf/src/e2e_git.rs`：E399〜E410、計 12 件、全 52 件）

| ID | 対象 US | 検証内容 |
| -- | -- | -- |
| E399 | US1 | ローカル bare リモート接続のクローンで起動・アイドル中の `remote_ops_completed == 0` を確認後、`Alt+G F`（Fetch）で `I-424`・`behind` 更新・`remote_ops_completed == 1` |
| E400 | US1 | リモート先行状態で `Alt+G I`（Pull `--ff-only`）→ `I-425`・`behind == 0`・保存済みタブ自動再読込・仮想差分タブ自動クローズ |
| E401 | US1 | ローカルコミット後に `Alt+G O`（Push）→ `I-426`・`ahead == 0`・実 bare リモートの HEAD が一致 |
| E402 | US1 | Detached HEAD で Pull/Push → `I-427`、初期コミット前 Push → `I-428`、分岐リポジトリで Pull → `E-407`（非破壊維持）、上流未設定 Push → `E-407` |
| E403 | US2 | 変更ありワークスペースで `Alt+G T`（Stash オーバーレイ）→ メッセージ入力＋`Enter` で Stash 保存（`I-429`, `dirty == 0`, `stash_ops == 1`） |
| E404 | US2 | Stash オーバーレイで既存 Stash を絞り込み → `Enter` で Apply（`I-430`, 作業ツリー復元・Stash 保持）→ 変更破棄後 `Shift+Enter` で Pop（`I-431`, 作業ツリー復元・Stash 0 件） |
| E405 | US2 | Stash オーバーレイで `Delete` → `C-012`（警告・既定キャンセル）→ `Esc` キャンセルで Stash 残存 → 再実行 `Alt+D` 承認で Drop 完了（`I-432`, Stash 0 件） |
| E406 | US2 | 変更なし時の Stash 保存拒否（`I-422`）および作業ツリー競合時の Stash Apply 失敗（`E-408`、Stash 保持・データ非破壊） |
| E407 | US3 | 複数コミット履歴ファイルで `Ctrl+Alt+H` → 仮想履歴タブ（`active_git_view == "history"`）、再実行で重複せず更新、コミット行で `Enter` → コミット差分タブ（`active_git_view == "commit_diff"`・ハンク移動可） |
| E408 | US3 | 未追跡ファイル・無題タブ・非 Git で `Ctrl+Alt+H` → タブを開かず通知（`I-433` / `I-404`） |
| E409 | US4 | コミット済み＋未コミット編集行混在ファイルの任意行で `Ctrl+Alt+B` → 仮想 Blame タブ（`active_git_view == "blame"`）が開き元カーソル行へ移動、コミット済み行で `Enter` → コミット差分タブ、未コミット行で `Enter` → `I-435`、対象外で `I-434` |
| E410 | 横断 | ダークテーマでの `StashPicker`・ソース管理同期ボタン描画、ワークスペース切替時のオーバーレイ・履歴／Blame タブ自動閉鎖、SCR-019 非波及（`Ctrl+Alt+H`/`B` がシェルへ渡り Git メニュー・オーバーレイなし）、IDE 終了 4 秒後の残存プロセス 0 |

## 3. 性能検証（`gitperf`・`quick`・`soak`・`termperf`）

- `gitperf --baseline target\ulide-perf\baseline-unit24-ulide.exe`：GP1〜GP6 全 PASS（exe 増分 ≤ 120 KiB、全体 ≤ 10 MB）。
- `run --kind auto --quick --no-push`：予算超過 0 件。
- `soak --minutes 3`：比 ≤ 1.10、`termperf --only tm6,tm7`：PASS。
