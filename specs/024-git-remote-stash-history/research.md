# Research: Git のリモート同期・Stash・ファイル履歴（単位 #24）

## R-01: リモート同期（Fetch / Pull / Push）のコマンド・非対話認証・タイムアウト

- **Decision**:
  - `GitOp::Fetch` → `-c core.hooksPath=NUL -c credential.interactive=never fetch`
  - `GitOp::Pull` → `-c core.hooksPath=NUL -c credential.interactive=never pull --ff-only`
  - `GitOp::Push` → `-c core.hooksPath=NUL -c credential.interactive=never push`
  - 全 3 操作で `GIT_TERMINAL_PROMPT=0`（既存 `build_env_block`）、`merge_stderr = true`、タイムアウト `GIT_REMOTE_TIMEOUT = Duration::from_secs(30)`、専用 Job Object（`KILL_ON_JOB_CLOSE`）＋ `cancel` フラグ監視。
- **Rationale**:
  - `--ff-only` により `pull.rebase` 未設定環境でも確実に動作し、分岐時の意図しないマージコミットや不完全なマージ状態を防げる。
  - `-c credential.interactive=never` と `GIT_TERMINAL_PROMPT=0` により、未認証リモートへのアクセス時にコンソールやポップアップ待ちでハングせず即座にエラー終了する。既存の認証ヘルパーや SSH エージェントが構成済みならそのまま利用できる。
  - ユーザー入力引数を一切受け取らないため、リモート名や URL 経由の引数インジェクション余地が 0。
- **Alternatives considered**:
  - `git pull --no-edit`（自動マージ）：分岐時に意図せずマージコミットや競合が発生し得る。
  - 5 秒タイムアウト統一：低速回線での通常 push/fetch が頻繁に中断する。30 秒＋終了時即キャンセルが最良。

## R-02: リモート同期・Stash の stderr エラー分類

- **Decision**: 既存の `classify_git_error(output: &[u8])` を拡張し、生の stderr を UI へ直接晒さず以下の定型日本語原因文へ写像する（原則 V：機密・ファイル内容漏洩防止）：
  - `NoUpstream`：`no tracking information` / `has no upstream branch` / `no upstream configured` / `specify which branch you want to merge`
  - `NoRemote`：`no configured push destination` / `does not appear to be a git repository` / `no such remote`
  - `Diverged`：`not possible to fast-forward` / `diverging branches`
  - `NonFastForward`：`non-fast-forward` / `fetch first` / `rejected`（push）
  - `AuthFailed`：`authentication failed` / `could not read username` / `could not read password` / `permission denied (publickey)` / `terminal prompts disabled`
  - `NetworkError`：`could not resolve host` / `failed to connect` / `unable to access` / `connection timed out` / `network is unreachable`
  - `NothingToStash`：`no local changes to save`
  - `StashConflict`：`conflict` / `could not restore untracked` / `merge conflict`（既存 `CheckoutConflict` と連携）
- **Rationale**: ネットワークや資格情報 URL の一部が生の stderr に含まれることがあるため、分類済みの定型文だけを表示することで安全性と分かりやすさを両立する。

## R-03: Stash のコマンドと厳格検証

- **Decision**:
  - `GitOp::ListStashes` → `stash list --format=%gd%x09%ci%x09%gs`（出力上限 256 KiB、`merge_stderr = false`）
  - `GitOp::StashPush { message }` → `-c core.hooksPath=NUL stash push`（`message` が非空なら `-m <trimmed>` を付与、出力上限 64 KiB、`merge_stderr = true`）
  - `GitOp::StashApply { stash_ref }` → `-c core.hooksPath=NUL stash apply -- <stash_ref>`? 注意：`git stash apply` は `--` の後に stash 名を取れない（`git stash apply stash@{0}` が正しい構文！）。そのため `validate_stash_ref` で厳格に `stash@{<digits>}` 形式（先頭 `stash@{`、末尾 `}`、中身 1〜6 桁の ASCII 数字のみ）のみ許可し、`-` 始まりのオプション注入を完全に遮断したうえで `stash apply <stash_ref>` / `stash pop <stash_ref>` / `stash drop <stash_ref>` を組み立てる！
- **Rationale**: 実 `git` では `git stash apply -- stash@{0}` はエラーになる（`--` はパス区切りと解釈される）。`stash@{<digits>}` 固定形式の厳格検証により、構文の正しさとインジェクション耐性 100% を両立する。
- **Alternatives considered**:
  - `git stash list -z`：`stash list` は `--format=...` の改行区切りで 1 件 1 行（`%gs` は subject 1 行のみ）になるため `\t` 区切り 3 フィールドで安全・高速にパース可能。

## R-04: ファイル履歴とコミット差分のコマンド・形式

- **Decision**:
  - `GitOp::FileLog { repo_rel }` → `log --follow --max-count=100 --date=short --format=%H%x09%h%x09%ad%x09%an%x09%s -- <repo_rel>`（出力上限 256 KiB、`merge_stderr = false`）
  - `GitOp::ShowCommitDiff { oid, repo_rel }` → `show --no-ext-diff --no-color --unified=3 --format=medium <oid> -- <repo_rel>`（出力上限 4 MiB、`merge_stderr = false`）
  - `CommitOid`：`7..=40` 桁の ASCII 16 進文字列（`0-9a-fA-F`）のみ許可する固定長 41 バイトの `Copy` 型。
- **Rationale**:
  - `--follow` によりファイル名変更を跨いだ履歴も追える。`--max-count=100` と 256 KiB 上限により巨大リポジトリでも 5 秒以内・低メモリで完結する。
  - `%H`（フル 40 桁）と `%h`（短縮）を両方受け取ることで、`git show` には曖昧性のない `%H` を渡し、表示には見やすい `%h` を使える。
  - 出力を既存の `Tab::from_diff`（`DiffScope::History`）へ入れ、`DiffTabData.line_oids` に行ごとの `CommitOid` を持たせることで、テキスト再パースなしに `Enter`／ダブルクリックから該当コミットの差分へ遷移できる。

## R-05: Blame（`--porcelain`）の解析と純 Rust 日付変換

- **Decision**:
  - `GitOp::Blame { repo_rel }` → `blame --porcelain -- <repo_rel>`（出力上限 4 MiB、`merge_stderr = false`）
  - `parse_blame_porcelain(bytes: &[u8], truncated: bool)`：
    - ヘッダ行 `<40-hex-oid> <orig-line> <final-line> [<num-lines>]` でコミット開始を検知し、コミットメタ（`author`, `author-time`, `author-tz`）を OID ごとのキャッシュ `HashMap<CommitOid, BlameMeta>` に保存（`git blame --porcelain` は同一コミットの 2 回目以降の行ではメタ行を省略するため必須！）。
    - `\t` で始まる行が本文 1 行。本文行が現れたら 1 件の `BlameLine` を確定する。
    - 全桁 `'0'`（`00000000...`）は未コミット行（`uncommitted = true`、`oid = CommitOid::EMPTY`）として扱い、`00000000 (未コミット)         | <line>` と整形する。
    - Unix 秒（`author-time` + `author-tz` オフセット）から `YYYY-MM-DD` への変換は Howard Hinnant のアルゴリズム（純 Rust 15 行、外部 crate 0）で計算する。
- **Rationale**: `--porcelain` は作成者名に空白・括弧・日本語が含まれても曖昧さがゼロであり、未コミット行も確実に識別できる。`author-tz`（`+0900` 等）を加算してから日付へ変換するため、ローカルコミット日と一致する。
- **Alternatives considered**:
  - `git blame --date=short` の通常出力をパース：作成者名に `(` や `)` があると壊れやすい。`--porcelain` の方が確実で堅牢。

## R-06: 仮想タブの `Enter` / ダブルクリック連携（履歴・Blame → コミット差分）

- **Decision**:
  - `EditorView` への大きな変更を避け、`controller.rs` 側でアクティブタブが `DiffScope::History | DiffScope::Blame` のとき：
    - エディタにフォーカスがある状態で修飾なし `Enter`（`vk::RETURN`, `!ctrl && !shift && !alt && !composing`）を押下したとき、現在カーソル行の `diff_view.line_oids.get(line)` を確認し、有効な `CommitOid` なら `open_commit_diff(source_path, repo_rel, oid)` を実行、空なら `I-435` 通知を出す。
    - エディタ本文領域への左ダブルクリック（`MouseKind::DoubleClick`、`MouseButton::Left`）でも同様に該当行のコミット差分を開く（通常の単語選択の直後にコミット差分へ遷移）。
- **Rationale**: 読み取り専用の履歴／Blame タブでは `Enter` は編集に使われないため、自然なドリルダウン操作として機能し、`EditorView` の通常編集ホットパス（NFR-005）への影響が完全に 0。

## R-07: ソース管理パネル上部の同期ボタン配置と実行ファイルサイズ

- **Decision**:
  - `SourceControlView` のヘッダー右端ボタン列を `[↓ Pull] [↑ Push] [↻ Refresh] [📁 Explorer]` の 4 ボタン（各 `20×20 DIP`、間隔 `2 DIP`）にする。非 `Active` 時は Pull/Push ボタンを描画・応答しない。
  - `crates/ui/src/overlays/stash_picker.rs` は `branch_picker.rs` の設計を踏襲し、描画・イベント処理の共通ヘルパーを `#[inline(never)]` でコンパクトにまとめて Release exe 増分を +60 KiB 以内（予算 120 KiB の半分以下）に収める。
- **Rationale**: 単位 #23 で `ulide-app` に `opt-level = "s"` を適用した実績から、コードサイズを抑えつつホットパス性能を完全に維持できる。
