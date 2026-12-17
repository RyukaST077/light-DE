# Research: Git の差分ビューとコンフリクト補助（単位 #22）

**Feature**: `specs/022-git-diff-conflict` | **Date**: 2026-12-17

## R-01: インライン差分（Unified Diff）の取得方式と上限

- **Decision**: `GitOp::DiffUnifiedHead { repo_rel: String }` を `platform::git` に追加し、`Win32GitRunner` で既存安全プレフィックス（`--no-optional-locks -c core.fsmonitor=false -c core.pager=cat -c diff.external= -c core.quotePath=false`）に続けて `diff --no-ext-diff --no-color --unified=3 HEAD -- <repo_rel>` を実行する。出力上限は既存の `CAP_DIFF_HEAD`（4 MiB）を再利用する。
- **Rationale**:
  - 単位 #21 のガター差分（`DiffHead`：`--unified=0`）と同一の比較基準（`HEAD`）を使うことで、「ガターに目印が出ているのに差分ビューが空」といった不一致を完全に防げる。
  - `--unified=3` は標準的なユニファイド差分の文脈行数であり、削除行・追加行の前後関係を把握しやすい。
  - バイナリファイルは `git diff` が `Binary files ... differ`（または NUL バイトを含む出力）を返すため、コア側のパーサーで `UnifiedDiff::Binary` として安全に判定・除外できる。
  - 上限超過（`output.truncated == true`）時は UTF-8 安全境界（`from_utf8_lossy` の末尾不完全文字切り捨て）で文字列化し、末尾に `\n... (差分が大きいため 4 MiB で打ち切りました)` を 1 行追加する。
- **Alternatives considered**:
  - Rust で HEAD の内容を `git show HEAD:<path>` で取得し自前 Myers diff を計算する案：コード量・メモリ（元ファイル全文 2 重保持）・exe サイズが増えるうえ、`git diff` の方が高速かつ rename / バイナリ判定も正確。却下。
  - サイドバイサイド 2 ペイン差分：レイアウト・同期スクロール・描画コードが肥大化し、憲章 I（軽量性）および `01_Requirements.md` §7.3.2 の対象外規定に反する。却下。

## R-02: 仮想差分タブの表現とライフサイクル

- **Decision**: `ulide_core::tabs::Tab` にオプショナルなメタデータ `diff_view: Option<DiffTabData>`（`source_path: PathBuf`, `repo_rel: String`, `line_kinds: Vec<DiffLineKind>`, `hunk_lines: Vec<usize>`）を持たせ、`path: None`, `final_path: None`, `untitled_no: None`, `display_override: Some("{name}（差分）")`, `editor.read_only = true`, `saved_state = editor.undo.state_id()` として既存のタブ・エディタ基盤をそのまま再利用する。
- **Rationale**:
  - 専用の差分ビューウィジェットを新設しないため、選択・コピー（`Ctrl+C`）・検索（`Ctrl+F`）・スクロール・高 DPI・テーマ切替・DirectWrite 描画がすべて無料で動作し、exe サイズとメモリ増加を最小化できる。
  - `path: None` であるため `Tabs::find_by_path` が元ファイルタブと衝突しない。同一ファイルの重複差分タブは `Tabs::find_diff_by_source_path(&Path)` で検索して再利用・更新する。
  - `is_dirty() == false`, `conflict == false`, `missing == false` となるため、`recovery_flow`（自動退避）および `needs_close_confirm`（C-001 / C-004）の対象外になる。
  - `CommandContext.active_is_diff` を追加して `Save` / `SaveAs`（および `file_flow` の保存入口）を無効化し、仮想タブの誤保存を防ぐ。
  - ワークスペース切替時（`on_workspace_changed`）に `diff_view.is_some()` なタブを自動で閉じる。
- **Alternatives considered**:
  - 差分専用の別ウィンドウや下部パネルを作る案：ウィンドウ／パネル管理の複雑さとメモリが増える。既存タブの方がキーボード切替（`Ctrl+Tab` / `Ctrl+W`）と統一でき軽量。却下。

## R-03: コンフリクトマーカー検出と通常編集時のゼロオーバーヘッド戦略

- **Decision**: `ulide_core::git` に純粋関数のコンフリクト解析器 `scan_conflicts(&Buffer) -> Vec<ConflictBlock>` を実装し、タブ側に `conflicts: Vec<ConflictBlock>` と `conflicts_rev: u64` をキャッシュする（あるいは `GitFlow` 側で `TabId -> ConflictCache` を保持）。通常編集時（`conflicts` が空のタブ）は、編集前後の影響行にマーカー文字（`<`, `|`, `=`, `>` の 7 連続）が含まれるか O(1) で事前チェックし、該当しない限り全行再走査を一切行わない。
- **Rationale**:
  - 99.9% の編集セッションではコンフリクトマーカーが存在しない。事前チェックにより通常文字入力（`NFR-005`、S2/H1/H2 入力遅延）への影響はほぼ 0 ns になる。
  - マーカー規則は Git 標準に準拠する：
    - 開始行：行頭が `<<<<<<<`（7 文字、直後は行末または空白）
    - 共通祖先（任意・`diff3`）：行頭が `|||||||`（7 文字、直後は行末または空白。1 ブロック内で 1 回のみ、`=======` より前）
    - 区切り行：行頭が `=======`（7 文字、行末まで空白以外なし）
    - 終了行：行頭が `>>>>>>>`（7 文字、直後は行末または空白）
  - ネストや閉じ忘れ（`>>>>>>>` 不在、別の `<<<<<<<` が先に出現した場合）は前の未完結開始を破棄して新しい開始から再解釈し、有効に閉じたブロックのみ採用する。
  - 10 MB 超のファイルでも初回走査は改行区切りで先頭バイトが `<`/`|`/`=`/`>` の行だけ 7 バイト比較するため高速（数 ms 未満）。さらにファイルサイズが 10 MB 超（`MAX_DIFF_FILE_BYTES` 超）の場合は自動スキャンをスキップして大容量ファイル打開性能（NFR-007）も守る。
- **Alternatives considered**:
  - 描画フレームごとに表示行周辺を遡って探索する案：ファイル先頭から続く長いコンフリクトを見落とす、またはスクロール毎に重複走査する。キャッシュ＋イベント駆動更新の方が正確かつ高速。

## R-04: コンフリクト簡易解決の適用・改行維持・単一 Undo 保証

- **Decision**: `ulide_core::git::resolve_conflict_edit(buffer: &Buffer, block: &ConflictBlock, choice: ConflictChoice) -> (usize, usize, String)` で、置換対象の文字オフセット範囲 `(start_char, end_char)` と置換後テキストを純粋計算し、`EditorState` に単一 Undo 可能な置換メソッド（例：`apply_replace_range(start_char, end_char, text)` → 内部で `EditCmd::ReplaceRanges` を 1 回実行し、カーソルを置換開始位置へ移動・選択解除）を呼ぶ。
- **Rationale**:
  - バッファ内の各行の末尾改行（LF / CRLF）をそのまま切り出して保持するため、元のファイルの改行コード（BRL-002）を 100% 維持できる。
  - `end_line` がファイル最終行で末尾改行を持たない場合と、後続行がある場合の両方を「ブロック先頭行の開始文字オフセット〜終了行の末尾（改行含む／ファイル末なら終端）」として統一計算し、採用側が空（0 行）のときも余分な空行を残さない（最終行かつ採用側が空の場合は直前改行との境界を丁寧に処理し、テスト CF01〜CF14 で全境界を検証する）。
  - `EditCmd::ReplaceRanges` は既存の Undo スタックに 1 エントリとして積まれるため、`Ctrl+Z` 1 回で解決前のマーカー付き状態へ完全に復元でき、`Ctrl+Y` で再適用もできる。
- **Alternatives considered**:
  - 行ごとに削除コマンドを連続発行する案：Undo 履歴が複数に分かれてしまい、1 回の `Ctrl+Z` で戻せなくなる。却下。

## R-05: 変更破棄の安全コマンド・引数防御・外部変更競合抑止

- **Decision**:
  1. `GitOp::DiscardFile { repo_rel: String }` を追加し、`Win32GitRunner` で安全固定オプション（`--no-optional-locks -c core.fsmonitor=false -c core.pager=cat -c diff.external= -c core.quotePath=false -c core.hooksPath=NUL` 相当の安全フック無効化）付きで `checkout HEAD -- <repo_rel>` を実行する。
     - 注：Windows の Git で `core.hooksPath` に存在しない空ディレクトリや `NUL` を渡した場合の安全性を `Win32GitRunner` 単体テスト（実 `git.exe`）で必ず確認する（`git checkout HEAD -- <file>` はファイルチェックアウトでありブランチ切替の `post-checkout` フックを呼ばないが、念のため `-c core.hooksPath=` 等の挙動を検証し、問題があれば安全な無効パスまたは最小オプションとする）。
  2. パス検証：`repo_rel` が空、先頭 `/` や `\`、ドライブレター（`:`）、`NUL` 文字、または `..` パス要素を含む場合は `Win32GitRunner` 側で実行前拒否（`GitError::Failed(ERROR_INVALID_PARAMETER)`）。
  3. 対象制限：`RepoStatus` 上で `!branch.initial` かつ `FileStatus::Modified`（または `Renamed` 等 HEAD に存在する追跡済み変更）のみ許可し、`Untracked`・`Added`（HEAD 未存在）・`Conflict`・`Ignored`・クリーン（変更なし）は確認ダイアログを出さず情報通知で拒否する。
  4. 破棄フローと外部変更競合（SCR-010）の抑止：
     - 確認ダイアログ（`C-011`, tag `22`, `TaskIcon::Warning`, 既定ボタン＝キャンセル）で［変更を破棄(D)］が押されたら、`GitFlow` に破棄対象（`TabId`, `PathBuf`, `repo_rel`）を記録して `Job::GitDiscard` を `Lane::Git` へ投入する。
     - `Lane::Git` ワーカーで `git checkout HEAD -- <repo_rel>` を実行し、成功したら同一ジョブ内で対象ファイルを `ulide_core::fileio::load`（既存ローダー）で読み込んで `Loaded` を `Notify::GitDiscard` に乗せて返す。
     - UI スレッドは `Notify::GitDiscard` 受信時に、対象タブの `baseline` と本文を `Loaded` で一括更新（`is_dirty` 解除、`conflict = false`, `missing = false`, `ack = None`）し、該当ファイルの差分タブが開いていれば閉じ、Git 状態の再取得をトリガーする。
     - `discarding_tabs` に登録中のタブに対する `WatchFlow` 通知は破棄完了まで競合判定をスキップするため、破棄直後のファイル監視イベントで C-010 競合バーが誤表示されるレースコンディションを完全に防げる。
- **Rationale**:
  - `Lane::Git` は単一 FIFO スレッドなので、状態取得と変更破棄が同一リポジトリで並列衝突しない。
  - ワーカー内で復元直後に再読み込みまで完結させて返すことで、破棄→再読込のタイミングずれによる競合バー誤発火と二重 I/O を防げる。
- **Alternatives considered**:
  - `git restore --source=HEAD --staged --worktree -- <repo_rel>`：Git 2.23 未満で動作しないリスクがある。`git checkout HEAD -- <repo_rel>` は全バージョンの Git で同じ動作（index と worktree の両方を HEAD へ戻す）をし、互換性が最も高い。

## R-06: 配色トークンとエディタ行背景描画の統合

- **Decision**: `Theme` に 7 つの軽量トークンを追加する（各 `Color` 4 バイト × 7 = 28 バイト）：
  - `git_diff_add_bg`：差分タブ追加行背景（Light `#E6FFEC` / Dark `#1E3A2A`）
  - `git_diff_del_bg`：差分タブ削除行背景（Light `#FFEBE9` / Dark `#3F1F22`）
  - `git_diff_hunk_bg`：差分タブハンク見出し行背景（Light `#DDF4FF` / Dark `#1C3144`）
  - `git_conflict_current_bg`：コンフリクト現在側背景（Light `#DFF6DD` / Dark `#1F3B2D`）
  - `git_conflict_incoming_bg`：コンフリクト取り込み側背景（Light `#DEECF9` / Dark `#1D324A`）
  - `git_conflict_base_bg`：コンフリクト共通祖先側背景（Light `#F3F2F1` / Dark `#2D2D30`）
  - `git_conflict_marker_bg`：コンフリクトマーカー行背景（Light `#FFF4CE` / Dark `#433519`）
  描画は `EditorView::paint_with_git` の既存 1 行描画ループの `row_bg` 決定に組み込む（現在行は既存 `current_line` と競合しないよう、特殊行背景がある場合は特殊行背景を優先し、現在行の視認性はガターまたは微細区別で維持。あるいは特殊行背景があるときも `find_match_bg(row_bg)` と横スクロール時のガター塗り直しにそのまま渡す）。さらに差分タブでは `+` 行テキストに `git_added`、`-` 行テキストに `git_deleted`、`@@` 行に `git_gutter_modified`、メタヘッダ行に `git_ignored` を使って見やすさを高める。
- **Rationale**:
  - `EditorView` の既存描画パスに最小限の分岐を足すだけで済み、表示範囲外の行は一切描かないため CON-004・NFR-005 を完全に守れる。
  - ライト・ダーク両テーマとも本文文字色（Light `#1F1F1F` / Dark `#D4D4D4`）に対して高いコントラスト比（≥ 7:1 相当）を確保できる。

## R-07: コマンド・ショートカット・メニュー・メッセージ ID・ダイアログ Tag の割り当て

- **Decision**:
  - **新規 `Command`（7 件、合計 53 → 60 件）**：
    - `GitShowDiff` (`"git.show_diff"`) — `Ctrl+Shift+D`（`Scope::EditorOrTree`）
    - `GitNextConflict` (`"git.next_conflict"`) — `Alt+F7`（`Scope::EditorOrTree`）
    - `GitPrevConflict` (`"git.prev_conflict"`) — `Shift+Alt+F7`（`Scope::EditorOrTree`）
    - `GitAcceptCurrent` (`"git.accept_current"`) — ショートカットなし
    - `GitAcceptIncoming` (`"git.accept_incoming"`) — ショートカットなし
    - `GitAcceptBoth` (`"git.accept_both"`) — ショートカットなし
    - `GitDiscardFile` (`"git.discard_file"`) — ショートカットなし
  - **［Git(G)］メニュー（13 項目、うちセパレータ 3）**：
    `状態の更新(R)` / `──` / `差分を表示(D) Ctrl+Shift+D` / `次の変更箇所へ移動(N) Alt+F5` / `前の変更箇所へ移動(P) Shift+Alt+F5` / `──` / `次のコンフリクトへ移動(C) Alt+F7` / `前のコンフリクトへ移動(V) Shift+Alt+F7` / `現在の変更を採用(1)` / `取り込む変更を採用(2)` / `両方の変更を採用(3)` / `──` / `このファイルの変更を破棄(X)...`
  - **新規メッセージ ID**（既存体系と衝突ゼロ）：
    - `C-011`（確認ダイアログ、`tag = 22`、`BTN_GIT_DISCARD = 151`）：変更破棄確認（警告アイコン、既定＝`BTN_CANCEL`）
    - `E-403`（エラーダイアログ、`tag = 23`）：変更破棄失敗
    - `I-405`：このファイルに HEAD との差分はありません。
    - `I-406`：保存済みの内容と HEAD の差分を表示しています（未保存の変更は含まれません）。
    - `I-407`：バイナリファイルまたは大容量ファイルのため差分を表示できません。
    - `I-408`：このファイルにコンフリクトはありません。
    - `I-409`：コンフリクト箇所の中にカーソルを置いてから実行してください。
    - `I-410`：このファイルは変更破棄の対象外です（HEAD に存在する追跡済み変更ファイルのみ破棄できます）。
    - `I-411`：「{name}」の変更を破棄しました。
    - `I-412`：差分を取得できませんでした（タイムアウトまたはエラー）。
    - `I-413`：このファイルは差分表示の対象外です（Git 管理下の追跡済みファイルを開いてください）。
  - 既存の `I-006`（読み取り専用）、`I-401`（Git 未導入）、`I-403`（`git.status` 無効）、`I-404`（非 Git）はそのまま再利用する。
- **Rationale**:
  - 既存の全 ID・tag・ボタン ID・ショートカット・アクセスキーと一切衝突しない。

## R-08: 性能・実行ファイルサイズ予算の見積もり

- **Decision**:
  - **起動時間（NFR-001）**：増分 0 ms（起動時コード変更なし）。
  - **アイドルメモリ（NFR-002）**：差分タブ未開・コンフリクト無しの通常時は 0 KB 増。コンフリクトキャッシュは空 `Vec`（0 バイト確保）。差分タブ 1 枚（通常数 KB〜数十 KB）は閉じた時点で即座に解放。
  - **アイドル CPU（NFR-004）**：0%（タイマー追加なし、イベント駆動のみ）。
  - **入力遅延（NFR-005）**：コンフリクト無しの通常編集は O(1) 早期スキップで増分 ~0 ms。
  - **exe サイズ（SC-005）**：既存モジュールへの追加が中心で見込み +25〜55 KiB（上限 ≤ 80 KiB、全体 ~2.7 MB ≪ 10 MB）。ソートや過度なジェネリクス展開を避け、コード肥大を防ぐ。
- **Alternatives considered**: なし（すべての指標が既存予算内に余裕をもって収まる見込み）。
