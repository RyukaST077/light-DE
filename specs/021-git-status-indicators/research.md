# Research: Git の状態表示（単位 #21）

**Feature**: `specs/021-git-status-indicators` | **Date**: 2026-12-09

## R-01: Git 実行方式と安全なプロセス起動（ASM-031 / BRL-017 / NFR-013 / NFR-018）

- **Decision**:
  利用者が別途導入済みの `git.exe` を、新設する `platform::git::GitRunner` trait（Win32 実装 `crates/platform-win32/src/git.rs`）経由で `CreateProcessW`（`CREATE_NO_WINDOW | CREATE_SUSPENDED | CREATE_UNICODE_ENVIRONMENT`）＋匿名パイプ（stdout 読み取り、stdin/stderr は `NUL` または廃棄）＋専用 Job Object（`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`）で短命プロセスとして実行する。
- **安全な実行制約（FR-003、ASM-031 改訂）**:
  1. `git.exe` の探索はカレントディレクトリ（＝ワークスペース直下）を含まないよう、`PATH` 環境変数の各ディレクトリを順に走査して実在する `git.exe` の絶対パスを解決し、`CreateProcessW` の `lpApplicationName` に明示指定する（ワークスペース直下に置かれた悪意ある `git.exe` を絶対に起動しない）。
  2. 毎回必ず以下の読み取り専用・安全オーバーライド引数を先頭に付与する：
     - `--no-optional-locks`（`.git/index.lock` を作らず他ツール・ターミナルと競合しない）
     - `-c core.fsmonitor=false`（悪意ある `.git/config` の fsmonitor フック自動実行を遮断）
     - `-c core.pager=cat`
     - `-c diff.external=`（外部差分ツールの自動起動を遮断）
     - `-c core.quotePath=false`（非 ASCII パスを UTF-8 のまま出力）
  3. 子プロセス環境変数に `GIT_TERMINAL_PROMPT=0` と `GIT_OPTIONAL_LOCKS=0` を追加し、認証プロンプトによるハングとロック取得を防止する。
  4. 許可するサブコマンドを `GitOp` enum（`RevParse` / `Status` / `DiffHead` の 3 種のみ）に型レベルで固定し、任意のコマンド文字列を受け取る口を作らない（`launcher.rs` の設計パターンを踏襲）。
  5. タイムアウト（既定 5 秒）・取り消しフラグ（`Arc<AtomicBool>`）・出力上限（status: 8 MiB、diff: 4 MiB）を設け、超過時・キャンセル時・IDE 終了時に Job Object 経由で子孫ごと即終了する。
- **Rationale**:
  基本設計 §8.1（GT-01）の「利用者が導入した git コマンドを必要時に起動して結果を読む（ライブラリを同梱しない）」および憲章 II（依存最小）・V（安全・残存プロセス 0）をすべて満たせる。`no_exec.rs` と `xtask/scan-rules.toml` には `platform-win32/src/git.rs` を 3 つ目の例外として登録し、`CreateProcess` の使用回数を厳格検査する。
- **Alternatives considered**:
  - `git2`（libgit2）や `gix`（gitoxide）クレートの同梱：実行ファイルが数 MB 増加し、依存数・ライセンス・脆弱性管理（NFR-016）・ネットワーク系依存の禁止（`deny.toml`）と衝突するため不採用。
  - `std::process::Command`：`CREATE_SUSPENDED` での起動直後の Job Object 割り当てや `lpApplicationName` の厳格制御ができず、`no_exec.rs` の統制方針とも合わないため不採用。

## R-02: リポジトリ検出と状態取得（最小コマンド数・大規模フォルダ高速化）

- **Decision**:
  1. ワークスペース検出・メタ情報取得：
     `git <safe-flags> rev-parse --show-toplevel --git-dir --show-prefix`
     - リポジトリでない（終了コード != 0）場合は即座に非 Git 扱いとし、以降の監視・差分取得を一切行わない。
     - 1 回の呼び出しで (a) リポジトリルート、(b) `.git` ディレクトリ位置（サブフォルダ・Worktree 対応）、(c) ワークスペースの相対プレフィックスを取得できる。
  2. 進行中操作状態（マージ中／リベース中／チェリーピック中／リバート中）：
     追加の `git` プロセスは起動せず、`git_dir` 内の標準状態ファイル／ディレクトリの存在を `FsOps::stat`（または `exists`）で直接確認する：
     - `rebase-merge` または `rebase-apply` → `Rebase`
     - `MERGE_HEAD` → `Merge`
     - `CHERRY_PICK_HEAD` → `CherryPick`
     - `REVERT_HEAD` → `Revert`
  3. 状態一覧の取得：
     `git <safe-flags> status --porcelain=v2 --branch --ignored=matching -unormal -z`
     - `--porcelain=v2 --branch` で `# branch.oid`, `# branch.head`, `# branch.ab +A -B` を安定フォーマットで取得。
     - `-z`（NUL 区切り）＋ `-c core.quotePath=false` で空白・日本語・記号を含むパスを完全無曖昧にパース。
     - `--ignored=matching` と `-unormal` により、大量ファイルを含む無視フォルダ（`target/` 等）や未追跡フォルダをディレクトリ単位の 1 レコード（末尾 `/`）に集約し、実行時間・メモリを劇的に削減する。ツリー描画時は親フォルダの `Untracked` / `Ignored` 状態を展開された子へ継承する。
- **Rationale**:
  1 回の更新で `status` 1 コマンド（初回のみ `rev-parse` を合わせて 2 コマンド）で完結し、大規模フォルダでも出力が小さく高速。
- **Alternatives considered**:
  - `-uall --ignored=traditional`：`target/` や `node_modules/` の数万ファイルすべてを列挙するため、CPU・メモリ・出力上限の面で軽量性に反するため不採用。

## R-03: エディタガター差分の取得とハンク分類

- **Decision**:
  - アクティブなタブのファイルがワークスペース内にあり、かつリポジトリが初期コミット後（`branch.oid != "(initial)"`）であり、さらにリポジトリ状態上で当該ファイルが「変更／追加／名前変更／競合」（`clean`・`untracked`・`ignored` 以外）のときだけ以下を実行する：
    `git <safe-flags> diff --no-color --no-ext-diff --no-textconv --unified=0 HEAD -- <repo_rel_path>`
  - 出力から `@@ -<old_start>[,<old_count>] +<new_start>[,<new_count>] @@` 行のみを抽出し、本文行は保存・解析しない。
  - ハンク分類（0 始まり行番号）：
    - `old_count == 0 && new_count > 0` → `HunkKind::Added`, 行範囲 `new_start - 1 .. new_start - 1 + new_count`
    - `old_count > 0 && new_count == 0` → `HunkKind::Deleted`, 境界位置 `new_start`（0＝先頭行の上端、`k > 0`＝0 始まり `k - 1` 行目の下端）
    - `old_count > 0 && new_count > 0` → `HunkKind::Modified`, 行範囲 `new_start - 1 .. new_start - 1 + new_count`
  - クリーン（未変更）ファイル・未追跡・無視・初期コミット前・無題・ワークスペース外・10 MB 超のファイルは `git diff` を起動せず即座に空（0 ハンク）とする。
- **Rationale**:
  ほとんどのファイル閲覧（未変更ファイル）では `git diff` が 0 回で済み、変更ファイルでも数バイト〜数 KB のヘッダー処理のみで完結する。
- **Alternatives considered**:
  - 常に `git show HEAD:<path>` で本文を取得して自前 Myers diff を計算：メモリ使用量（ファイルサイズ分）と実装サイズが増え、Clarify Q1 の決定（案 A：保存時更新・HEAD 本文非保持）にも反するため不採用。

## R-04: ワーカー設計・デバウンス・タイマー管理（原則 I・III）

- **Decision**:
  - 既存の `Workers`（`crates/app/src/workers.rs`）に `Lane::Git`（スレッド名 `ulide-worker-git`、スタック 256 KiB）を追加する。`Workers` の既存設計により最初の `Lane::Git` ジョブ送信までスレッドは生成されない（起動時・非 Git フォルダ・`git.status = false` 時はスレッド 0）。
  - デバウンス用ワンショットタイマー `TIMER_GIT_REFRESH: TimerId = 6`（既存タイマー：1＝オートスクロール、2＝通知、3＝構文解析、4＝検索、5＝退避スナップショット。番号の衝突を実装時に確認して一意の ID を割り当てる）、遅延 200 ms。アイドル中は一切動作しない。
  - 実行中フラグ（`in_flight`）＋再実行予約フラグ（`pending_status` / `pending_diff`）＋世代番号（`repo_gen: u64`）＋キャンセルフラグ（`Arc<AtomicBool>`）により、多重起動を 0 に抑え、ワークスペース切替・終了時に即座にキャンセル・破棄する。
- **Rationale**:
  既存のワーカー基盤（`catch_unwind`・`UiWaker`・`shutdown`）を再利用することで exe 増とバグ面を最小化できる。

## R-05: `.git` 監視の最小化（A-006）

- **Decision**:
  - `WatchFlow`（`crates/app/src/watch_flow.rs`）の監視フィルタを拡張し、`git_status` 有効時のみ、以下の `.git` 主要状態パスを通過させる：
    - `HEAD`, `index`, `MERGE_HEAD`, `REBASE_HEAD`, `CHERRY_PICK_HEAD`, `REVERT_HEAD`, `packed-refs`
    - `refs/...`, `rebase-merge/...`, `rebase-apply/...`
  - ワークスペースがサブフォルダで `git_dir` がワークスペース外にある場合は、`WatchFlow` に任意の補助監視先（`git_dir_watch: Option<(WatchId, PathBuf)>`）を 1 つ追加登録し、ワークスペース切替時に解除する。
  - `external_flow`（ファイルツリー・タブの外部変更反映）は従来どおり `excluded(rel, &rules)` で `.git` 配下を無視するため、ツリーや名前索引に `.git` 項目は一切混入しない。`git_flow` だけが監視イベントを受け取り 200 ms デバウンス後に再取得する。
- **Rationale**:
  `.git/objects/` や `.git/logs/` の大量書き込みを監視スレッド側でフィルタ破棄できるため、アイドル CPU 0.00% と低負荷を保ちながら外部の `git checkout` / `git commit` / `git add` に 2 秒以内で自動追従できる。

## R-06: 未保存編集時のガター行番号追従（Clarify Q1 / A-004）

- **Decision**:
  - `EditorView`（または `AppState` のタブ別キャッシュ）が保持する `Vec<LineDiffHunk>` に対し、編集操作の前後の行数差 `delta = after_lines as isize - before_lines as isize` と編集開始行 `edit_line` を使って `shift_hunks(hunks, edit_line, delta)` を呼ぶ。
  - `delta == 0` の単一行編集では何もしない（コスト 0）。`delta != 0` のときだけ `edit_line` より後のハンクの行範囲を `delta` だけ移動し、削除で空になったハンクを畳む（O(ハンク数)、アロケーション 0）。
  - 保存完了時に `git diff HEAD` で正確なハンクへ置き換える。
- **Rationale**:
  打鍵ホットパスに 0.01 ms 未満のコストしか追加せず、未保存のまま改行・行削除しても既存目印が大きくずれない。

## R-07: 設定項目 `git.status` と TOML 読み書き（Clarify Q2 / FR-005a）

- **Decision**:
  - `crates/core/src/settings/toml.rs` の `Value` に `Bool(bool)` バリアントを追加（従来の `Value::Other("boolean")` を置換）。
  - `Settings` に `pub git_status: bool`（既定 `true`）を追加し、TOML キー `git.status`（`[git]\nstatus = false`）として読み込む。bool 以外の値は `W002`（不正項目通知＋既定値 `true`）。
  - 設定ダイアログ（SCR-004）の `Form` / UI には変更を加えず、設定ダイアログからの保存（`settings_flow`）時は既存の `self.settings.git_status` を保持して書き出す（設定ダイアログでテーマ等を変えて保存しても `git.status = false` が消えないようにする）。
  - `Settings::write_toml` では `git_status == false` のとき（または既定含め `[git]` セクションとして）出力する。既存テストとの互換性を保つため、`git_status == false` のときだけ `[git]\nstatus = false\n` を追記する形にすると、既定設定の TOML 出力テストを 1 件も壊さず後方互換も完璧！

## R-08: 描画レイアウト・配色・メニュー拡張

- **Decision**:
  1. **ガター差分描画（`editor_view.rs`）**：既存のガター幅（`gutter_w = max(3, digits) * digit_w + 16.0`、番号右余白 `8.0`）を一切変えず、右端 4 DIP の余白内に幅 `3.0` DIP の縦帯（追加／変更）および幅 `5.0 × 3.0` DIP の境界バー（削除）を描く。既存テストの幾何座標を破壊しない。
  2. **ツリー装飾（`tree_view.rs`）**：行右端（スクロールバーの左、`16.0` DIP 幅）に 1 文字バッジ（`C`/`M`/`A`/`R`/`U`、親フォルダ伝播は `●` または `C`）を右寄せ描画し、項目名テキストにも状態色を適用。無視項目は `git_ignored` 色（バッジなし）。ファイル名が長いときはバッジ領域の手前で省略（`…`）する。
  3. **ステータスバー（`shell.rs`）**：左端に `StatusGit` を描画（例：`main *3 ↑2 ↓1`）。通知があるときは空き幅を確認し、通知を優先して必要なら Git 表示を短縮または省略する。
  4. **メニュー（`keymap.rs`, `shell.rs`）**：`MENUS` を 5 → 6 項目にし、［ターミナル(T)］の右（または［表示(V)］と［ターミナル(T)］の間／末尾。既存メニューの順序を変えないため末尾 6 番目が最も自然で既存テストのインデックス 0..4 への影響もゼロ！）に［Git(G)］を追加する。`menu_ranges` を `[_; 6]` に拡張。`TERM_WINDOW_MENUS` は変更しない。
  5. **配色トークン（`theme.rs`）**：5 トークン追加（`git_added`, `git_modified`, `git_gutter_modified`, `git_deleted`, `git_ignored`）。ライト・ダーク両方とも背景に対して十分なコントラストを確保。
- **Rationale**:
  既存レイアウト・既存メニュー番号・既定設定 TOML を極力不変に保つことで、341 件の既存 E2E と 2,600+ 件の既存単体テストとの高い互換性を維持できる。

## R-09: 性能予算と実行ファイルサイズ見積もり

- **起動時間（NFR-001）**：起動時に Git 初期化・スレッド作成・プロセス起動を一切行わないため +0 ms。
- **アイドルメモリ（NFR-002）**：
  - S1（空起動）・非 Git ワークスペース：+0 MB（スレッド未作成、`Option<GitState>` は `None`）。
  - S2 相当の Git リポジトリ（100 ファイル）：`GitState`（`HashMap` 最大 100 件 ≈ 数 KB）＋ワーカー 1 スレッド（スタックコミット数十 KB）＝実測 +0.1〜0.3 MB 見込み（目標 ≤ 1 MB）。
- **アイドル CPU（NFR-004）**：イベント駆動＋ワンショットタイマーのみ。待機中 CPU 0.000%、再描画 0 回。
- **入力遅延（NFR-005）**：打鍵経路では `delta != 0` のときだけ O(ハンク数) の整数加算を行うのみ（< 0.01 ms）。
- **実行ファイルサイズ（SC-005）**：外部 crate 追加 0。新規コードは `core/src/git.rs`、`platform/src/git.rs`、`platform-win32/src/git.rs`、`app/src/git_flow.rs` と UI 追記のみで +35〜65 KiB 見込み（上限 ≤ 80 KiB）。実装後の実測は +124.5 KiB。コード削減（BTreeMap・安定ソートの単相化の除去、parse_status の分岐統合、tab_hunks の Vec 化など）で +98.5 KiB まで減らし、残りはパース・git.exe 起動・描画の本体のため、PO 判断（2026-12-09）で上限を ≤ 100 KiB に改訂した。
