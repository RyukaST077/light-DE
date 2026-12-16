# Contract: 測定・E2E 検証（`ulide-perf` & Probe）

**Feature**: `specs/021-git-status-indicators`

## 1. テスト用プローブ拡張（`ulide-platform::ui::GitProbe` / `platform-win32::perf.rs`）

既存の `ULIDE_PERF_PROBE` 応答 JSON に `git` オブジェクトを追加する（通常起動時は一切生成しない）：

```json
"git": {
  "enabled": true,
  "active": true,
  "branch": "main",
  "detached": false,
  "initial": false,
  "operation": "none",
  "dirty_count": 3,
  "ahead": 1,
  "behind": 0,
  "status_text": "main *3 ↑1",
  "tree_marked": 3,
  "hunks": 2,
  "hunk_added": 1,
  "hunk_modified": 1,
  "hunk_deleted": 0,
  "refreshes": 1,
  "diff_runs": 1,
  "runner_calls": 2
}
```

## 2. E2E シナリオ（`ulide-perf e2e --only git`：E359〜E374）

| ID | 検証内容 | 合格基準 |
|---|---|---|
| E359 | 起動時（ワークスペースなし） | `git.runner_calls == 0`, `git.active == false`, `status_text == ""` |
| E360 | 非 Git フォルダを開く | エラーダイアログなし、`git.active == false`, `status_text == ""`。手動更新（Alt+G→R）で通知 `I-404` |
| E361 | 通常 Git リポジトリを開く | 2 秒以内に `git.active == true`, `branch == "main"`, `dirty_count == 0`, `status_text == "main"` |
| E362 | 変更・追加・未追跡・無視のツリー装飾と件数 | `M`/`A`/`U`・親フォルダ伝播・`.gitignore` 対象が状態に反映され、`dirty_count` に無視ファイルを含めない |
| E363 | エディタガター差分（追加・変更・削除） | 追跡済み変更ファイルを開くと `hunk_added / hunk_modified / hunk_deleted` が期待どおりで、クリーン／未追跡ファイルでは `hunks == 0` |
| E364 | 変更箇所ジャンプ（`Alt+F5` / `Shift+Alt+F5`） | 複数ハンク間を前後・循環移動でき、カーソル行が各ハンク先頭へ移る |
| E365 | 変更なしファイルでの変更箇所ジャンプ | カーソル不動、ステータスバーに `I-402` |
| E366 | IDE 上での編集・保存による自動更新 | 未保存編集中は `runner_calls` が増えず、行挿入で既存ハンク位置が追従し、`Ctrl+S` 保存後 2 秒以内にステータス・ツリー・ガターが最新化 |
| E367 | 外部（`git` CLI）でのブランチ切替・コミット自動追従 | 外部で `git checkout -b feat`・`git commit` 実行から 2 秒以内に `branch == "feat"` へ自動更新 |
| E368 | Detached HEAD と Ahead/Behind 表示 | ローカル bare リモート比較で `↑n ↓m` が表示され、コミット直チェックアウトで `detached == true`・短縮 OID 表示 |
| E369 | マージ中状態と競合（`C`）表示 | コンフリクト状態のリポジトリで `operation == "merge"`, 競合ファイルと親フォルダが `Conflict` 表示 |
| E370 | サブフォルダをワークスペースとして開く | 上位リポジトリを認識し、サブフォルダ内のファイルにツリー装飾とガター差分が表示され、外部操作にも追従 |
| E371 | 初期コミット前の新規リポジトリ | エラーなくブランチ名と未追跡／追加ファイルが表示され、`initial == true`, `hunks == 0` |
| E372 | 設定 `git.status = false` で無効化 | リポジトリを開いても `runner_calls == 0`, `active == false`。手動更新で `I-403` |
| E373 | ワークスペース切替・テーマ切替・専用ウィンドウ非波及 | 別フォルダ（非 Git）へ切替で状態消去、ダーク／ライト切替で描画正常、専用ウィンドウでは `runner_calls == 0` |
| E374 | IDE 終了後の残存プロセス 0 | リポジトリを開いて更新した直後に IDE 終了し、4 秒後に `ulide` / `git` 子プロセス残存 0 |

## 3. 性能測定（`ulide-perf gitperf` および `run --kind auto --quick`）

| 項目 | 目標（spec SC-002〜SC-006） |
|---|---|
| GP1: S1/非 Git 起動・アイドル・入力の回帰 | 基準値から +10% 以内、起動時 `runner_calls == 0` |
| GP2: S2 相当 Git リポジトリ（100 ファイル・10,000 行）のアイドル PWS 増加 | 非 Git S2 比 ≤ +1.0 MB |
| GP3: Git リポジトリ表示中のアイドル CPU（60 秒、短縮測定あり） | ≤ 0.1%、アイドル中の描画回数 0 |
| GP4: Git リポジトリの変更ファイル編集時の入力遅延 p95 | ≤ 16.7 ms（変更前から +10% 以内） |
| GP5: 保存・外部 `git checkout` 後の自動更新遅延 | ≤ 2,000 ms |
| GP6: 実行ファイルサイズ増加 | 変更前比 ≤ +100 KiB（全体 ≤ 10 MB。PO 判断 2026-12-09 で 80 → 100 KiB に改訂） |
