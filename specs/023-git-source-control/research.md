# Research: Git のソース管理パネルと基本操作（単位 #23、GT-02 基礎）

**Date**: 2026-12-17 | **Spec**: [spec.md](spec.md)

## R-01: サイドバー切替方式（常設アクティビティバー vs 単一左サイドバー切替）

- **Decision**: 既存の左サイドバー領域（`Shell::layout.tree`、既定幅 240 DIP）を `SidebarMode::Explorer`（ファイルツリー）と `SidebarMode::SourceControl`（ソース管理パネル）で切り替える方式を採用する。起動時は常に `Explorer` とし、`SourceControlView` は初回表示時まで `Option<SourceControlView> = None` で遅延生成する。
- **Rationale**:
  - 48 DIP の常設アクティビティバーを新設すると、起動時描画・非 Git ユーザー画面幅・既存 E2E の座標計算（ツリー左端 x=0 前提）に影響が出る。
  - 単一サイドバー切替＋遅延生成なら、起動時間 +0 ms・起動時確保 0 B・既存 Explorer のレイアウト不変（既存 E2E 無改修）を同時に満たせる。
  - `Ctrl+Shift+G`（ソース管理）、`Ctrl+Shift+E`（ファイルツリー）、`Ctrl+B`（サイドバー表示切替）、`F6`／`Shift+F6`（領域フォーカス巡回）、`Ctrl+Shift+←/→`（幅調整）でキーボード完結する。
- **Alternatives considered**:
  - 左端に常設アクティビティバー追加 → 横幅圧迫・非 Git 時も常時描画・既存 E2E 座標影響のため不採用。
  - 下部パネル（ターミナル枠）へ相乗り → 変更一覧の縦一覧性が低く、ターミナルと同時参照できないため不採用。

## R-02: 変更一覧のデータ取得（追加 `git.exe` 起動ゼロ）

- **Decision**: 単位 #21 で実行済みの `git status --porcelain=v2 --branch --ignored=matching -unormal -z` の出力から、`RepoStatus::changes: Vec<ChangeEntry>`（`Conflict` / `Staged` / `Unstaged`）を同時に抽出する。新たな `git.exe` 起動は増やさない。
- **Rationale**:
  - porcelain v2 の type `1`/`2` は `XY` 2 文字でインデックス（`X`）と作業ツリー（`Y`）の変更を独立して報告する。1 ファイルが `MM` や `AM` であれば `Staged` と `Unstaged` の両方にエントリを生成でき、VS Code と同等の 2 セクション表示を追加コスト 0 で実現できる。
  - type `u` は `Conflict` セクション、`?` は `Unstaged`（`ChangeKind::Untracked`、末尾 `/` なら `is_dir = true`）へ分類する。
  - `-unormal` を維持するため、巨大未追跡フォルダ（`target/` 等）で `git status` が肥大化しない（A-003）。
  - クリーンなリポジトリでは `changes` が空 `Vec`（ヒープ確保 0 B）となり S2 アイドルメモリ予算に一切影響しない。
- **Alternatives considered**:
  - `git diff --name-status` 等を追加実行する → プロセス起動回数が増えて更新遅延と CPU が悪化するため不採用。
  - `-uall` へ変更 → 大量未追跡ファイルで遅延・メモリ激増するため不採用。

## R-03: ステージ／アンステージ・初期コミット前・サブフォルダ対応の安全コマンド設計

- **Decision**: `GitOp`（閉じた enum）へ以下を追加し、全書き込み系に `-c core.hooksPath=NUL` とパス検証 `validate_repo_rel` を強制する：
  - `StageFile { repo_rel }` → `git ... -c core.hooksPath=NUL add -- <repo_rel>`
  - `StageAll { scope_rel }` → `git ... -c core.hooksPath=NUL add -A`（サブフォルダ時は `add -A -- <scope_rel>`）
  - `UnstageFile { repo_rel, initial }` → 通常は `reset HEAD -- <repo_rel>`、初期コミット前（`initial == true`）は `rm --cached -- <repo_rel>`
  - `UnstageAll { scope_rel, initial }` → 通常は `reset HEAD`（または `reset HEAD -- <scope_rel>`）、初期コミット前は `rm --cached -r -- <scope_rel or ".">`
- **Rationale**:
  - 初期コミット前（unborn HEAD）では `git reset HEAD` が `ambiguous argument 'HEAD'` で失敗するため、`branch.initial` を見て `git rm --cached` へ切り替えることで確実にアンステージできる。
  - `ws_prefix` がある（サブフォルダをワークスペースに開いた）場合、`scope_rel` でワークスペース範囲に限定することで、画面に見えていない上位フォルダの変更を意図せずステージ／アンステージする事故を防ぐ。
  - すべてのパス引数に `--` と `validate_repo_rel`（空・NUL・先頭 `/` or `\`・`:`・`..` 拒否）および `push_quoted_wide` を適用し引数インジェクションを根絶する。
- **Alternatives considered**:
  - `git restore --staged` を使う → 古い Git（< 2.23）や unborn HEAD での挙動差（`--source` 必須）があるため、`reset HEAD`＋初期コミット時 `rm --cached` の方が堅牢で互換性が高い。

## R-04: コミット実行・安全性・失敗時エラー診断

- **Decision**:
  - `GitOp::Commit { message }` は `-c core.hooksPath=NUL -c core.editor=true -c commit.gpgsign=false commit --no-edit -m <message>` を実行する。
  - コミット入力は既存の `TextInput`（1 行、最大 500 文字、IME・クリップボード・選択・高 DPI 対応済み）を再利用し、送信前に前後空白除去・空拒否・`\0`/`\r`/`\n` 拒否を行う。
  - 書き込み系（`Stage*` / `Unstage*` / `Commit` / `SwitchBranch` / `CreateBranch`）は `Win32GitRunner` で `hStdError` を `pipe_write` に合流（追加ハンドル 0・追加スレッド 0）し、`exit_code != 0` のときだけ出力先頭から既知の原因カテゴリ（`Author identity` / `would be overwritten` / `already exists` / `index.lock` 等）を判定して安全な日本語エラー文を返す（ファイル内容や生パスをエラーログ・ダイアログに露出しない）。
- **Rationale**:
  - `-c core.hooksPath=NUL -c core.editor=true -c commit.gpgsign=false`＋`GIT_TERMINAL_PROMPT=0` により、悪意あるリポジトリの `.git/config` が設定したフック・エディタ・GPG プログラムが実行されたり対話待ちでハングしたりすることを完全に防げる（FR-068、BRL-017、ASM-031）。
  - `hStdError` を既存 `pipe_write` に合流させる設計なら、追加パイプ・追加リーダースレッドを作らず exe サイズ・メモリ・ハンドル数増加ゼロで分かりやすいエラー分類ができる。
- **Alternatives considered**:
  - stdin パイプを追加して `git commit -F -` で渡す → 書き込みスレッドまたは非同期書き込みが必要になり `platform-win32` のコード量と複雑度が増える。1 行入力（改行なし・≤ 500 文字）であれば既存のテスト済み `push_quoted_wide`＋`-m` が最も軽量かつ安全。

## R-05: ローカルブランチ一覧・切替・作成と命名検証

- **Decision**:
  - 一覧取得：`GitOp::ListBranches` → `git ... for-each-ref --format=%(HEAD)%09%(refname:short) refs/heads`（ローカルブランチのみ、ネットワーク通信 0）。
  - 切替：`GitOp::SwitchBranch { name }` → `git ... -c core.hooksPath=NUL checkout <name>`（強制オプション `-f` 不使用）。
  - 新規作成＋切替：`GitOp::CreateBranch { name }` → `git ... -c core.hooksPath=NUL checkout -b <name>`。
  - `core::git::validate_branch_name(name)` で `git check-ref-format --branch` 準拠の厳格検証（空・255 B 超・先頭 `-`・単独 `@`・`@{`・`..`・`//`・先頭/末尾 `/`・先頭/末尾 `.`・要素先頭 `.`・要素末尾 `.lock`・制御文字・空白・`~ ^ : ? * [ \` を拒否）を UI 入力時と `Win32GitRunner::validate_op` の二重で実施する。
- **Rationale**:
  - `validate_branch_name` が先頭 `-` を拒否するため、`git checkout <name>`／`git checkout -b <name>` でオプションインジェクションは原理的に不可能。
  - `-f` を付けないことで、未コミット変更と衝突する場合は Git が非破壊に拒否し、利用者のファイルを一切壊さない。
  - オーバーレイ `BranchPicker` は `QuickOpen` と同じ軽量構造（開いたとき生成、閉じたら即解放）なのでアイドル時 0 B。
- **Alternatives considered**:
  - `git branch --list` の出力パース → 出力書式がロケールや detached HEAD 行（`* (HEAD detached at ...)`）に揺れるため、機械可読な `for-each-ref --format=... refs/heads` が圧倒的に堅牢。

## R-06: 差分タブの比較種別（HEAD / Staged / Unstaged）

- **Decision**: `DiffScope`（`Head` / `Staged` / `Unstaged`）を導入し、`DiffTabData` に `scope: DiffScope` を追加する。
  - `Head`: `git diff --no-ext-diff --no-color --unified=3 HEAD -- <repo_rel>`（表示名 `{name}（差分）`、単位 #22 と完全互換）
  - `Staged`: `git diff --no-ext-diff --no-color --unified=3 --cached -- <repo_rel>`（表示名 `{name}（ステージ差分）`）
  - `Unstaged`: `git diff --no-ext-diff --no-color --unified=3 -- <repo_rel>`（表示名 `{name}（作業差分）`）
  - 重複再利用キーは `(source_path, scope)`。ワークスペース切替・ブランチ切替時は全差分タブを自動クローズ、ファイル変更破棄時は当該 `source_path` の全スコープ差分タブを自動クローズする。
- **Rationale**: ステージ済み変更と未ステージ変更を同じファイルで比較できる実用性を確保しつつ、既存 `EditorView` の差分描画・`Alt+F5` ハンク移動・`Tab::diff_view` ガードを 100% 再利用できる。

## R-07: ステータスバーのブランチ表示クリックと `SourceControlView` のキーボード制御

- **Decision**:
  - `Shell` はステータスバー描画時に Git 状態テキストの描画矩形 `status_git_rect: Option<RectDip>` を記録し、左クリック時に `Command::GitSwitchBranch` を返す（通知で省略中は `None` なので誤爆しない）。
  - `SourceControlView` が表示かつ `Area::Tree` にフォーカスがあるとき、`Controller::key_down` で `SourceControlView` へ優先ルーティングする（ただし `F6`/`Shift+F6`/`Alt`/`F10`/`Alt+F4`/`Ctrl+B`/`Ctrl+Shift+E`/`Ctrl+Shift+G`/`Ctrl+Shift+B`/`Ctrl+P`/`Ctrl+F`/`Ctrl+S`/`Ctrl+W`/`Ctrl+@`/`Ctrl+J`/`Ctrl+Tab` 等のグローバル・ウィンドウ操作は通す）。コミット入力欄フォーカス時は通常文字・編集キー（`Ctrl+A`/`C`/`V`/`X`/`BackSpace`/`Delete`/矢印）と IME を `TextInput` へ渡し、`Ctrl+Enter` でコミット、`Tab` で変更一覧へ移動する。
- **Rationale**: 既存の `TreeView::is_editing()` や `QuickOpen` / `FindBar` と同じ実績あるルーティング方式であり、隠れている `TreeView` の `F2`/`Delete`/`Ctrl+Alt+N` が誤発火するバグを構造的に防げる。

## R-08: 書き込み系 Git 操作の排他制御とテスト戦略

- **Decision**:
  - `GitFlow` に `in_flight_write: Option<InFlightWrite>` を設け、変更破棄・ステージ・アンステージ・コミット・ブランチ切替／作成の同時実行を 1 件に制限する（実行中の追加要求は `I-421` を通知）。
  - すべての書き込み操作完了後（成功時）、即座に `request_refresh` でステータス・変更一覧・ツリー・ガター差分を最新化する。
  - E2E は `crates/perf/src/e2e_git.rs` に E387〜E398（12 件）を追加して全 40 件とし、`gitperf`（`baseline-unit23-ulide.exe` 比較）で性能・exe 増加（≤ 120 KiB）を実測検証する。
