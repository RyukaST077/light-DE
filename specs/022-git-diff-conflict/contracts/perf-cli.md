# Contract: `ulide-perf` プローブ・E2E・性能測定（単位 #22）

**Modules**: `crates/platform/src/ui.rs`, `crates/platform-win32/src/perf.rs`, `crates/perf/src/e2e_git.rs`, `crates/perf/src/gitperf.rs`

## 1. `GitProbe` 拡張フィールド

既存 18 フィールドに加えて以下 5 フィールドを JSON 出力する（パス・ファイル内容は出力しない）：
- `active_is_diff: bool`
- `diff_hunk_count: usize`
- `diff_truncated: bool`
- `active_conflict_count: usize`
- `discard_completed_count: u64`

## 2. E2E シナリオ追加（`crates/perf/src/e2e_git.rs`：E375〜E386、計 12 件）

既存の `E359`〜`E374`（16 件）に続けて連番で追加し、`ulide-perf e2e --only git`（計 28 件）および全 E2E で実行する。

| ID | Story | 検証内容 |
|---|---|---|
| E375 | US1 | 追跡済み変更ファイルで `Ctrl+Shift+D` を押し、仮想差分タブ（`active_is_diff == true`、表示名に`（差分）`、`read_only == true`、`diff_hunk_count >= 1`）が開き、追加/削除行の背景色が実際に描画されていること |
| E376 | US1 | 同一ファイルで再度 `Ctrl+Shift+D` を押したとき重複タブが作られず既存差分タブが再利用・最新化されること、および `Alt+F5` / `Shift+Alt+F5` で差分タブ内のハンク間を循環移動し `Ctrl+W` で確認なしに閉じられること |
| E377 | US1 | 未保存編集ありでの差分表示時に `I-406` が通知されること、および変更なし・未追跡・非 Git・`git.status = false` でタブが開かず期待通知（`I-405` / `I-413` / `I-404` / `I-403`）が出ること |
| E378 | US1 | バイナリ変更ファイルで差分表示を実行するとタブが開かず `I-407` が通知されること、およびワークスペース切替で開いていた差分タブが自動で閉じること |
| E379 | US2 | 標準 2-way および `diff3` 形式のマージコンフリクトを含むファイルを開いたとき、`active_conflict_count == 2` となり、現在側・取り込み側・マーカー行にテーマの強調色が描画されること |
| E380 | US2 | 複数コンフリクトがあるファイルで `Alt+F7` / `Shift+Alt+F7` が各コンフリクト先頭行へ循環移動すること、およびコンフリクト 0 件ファイルで `I-408` が出ること |
| E381 | US3 | コンフリクト内でメニュー［Git(G)］→［現在の変更を採用(1)］を実行すると現在側のみ残り `active_conflict_count` が減少し、`Ctrl+Z` 1 回で完全に元に戻ること |
| E382 | US3 | コンフリクト内で［取り込む変更を採用(2)］および［両方の変更を採用(3)］（`diff3` 含む）が正しく適用され、改行コード（CRLF）を維持し、それぞれ `Ctrl+Z` 1 回で復元できること |
| E383 | US3 | コンフリクト外での解決実行は `I-409`、読み取り専用タブ（差分タブ含む）での解決実行は `I-006` となり本文が変わらないこと |
| E384 | US4 | 追跡済み変更ファイルで［Git(G)］→［このファイルの変更を破棄(X)...］を実行すると確認ダイアログ（`C-011`）が出て、`Esc`（キャンセル）でファイル・タブともに無変更のままであること |
| E385 | US4 | 確認ダイアログで［変更を破棄(D)］（`Alt+D`）を選ぶとディスクとタブ（未保存編集あり含む）が HEAD に戻り、競合バー（C-010）が出ず、開いていた差分タブが閉じ、`I-411` とステータスバー／ガター差分クリアが確認でき、終了後残存プロセス 0 であること |
| E386 | US4 | 未追跡・変更なし・競合中ファイルでの変更破棄はダイアログを出さず `I-410` を通知すること、およびテーマ切替・ターミナル専用ウィンドウ非波及を確認すること |

## 3. 性能検証契約（`gitperf` / `run --kind auto --quick`）

- 単位 #22 変更前の Release ビルドを `target/ulide-perf/baseline-unit22-ulide.exe` へ退避し、実装後に以下を確認する：
  - `ulide-perf gitperf --baseline target/ulide-perf/baseline-unit22-ulide.exe`：GP1〜GP5 全 PASS、exe 増加 ≤ 80 KiB（全体 ≤ 10 MB）
  - `ulide-perf run --kind auto --quick`：コールド起動（管理者権限なし時は除外）以外の全指標 PASS
  - `cargo xtask ci`：全 9 段 PASS
