# knowledge/ — トラブル知見の蓄積と再利用

開発中に起きたトラブル（エラー / ビルド失敗 / 起動しない / 設定ミス / 依存衝突 …）と
その解決策を、**1トラブル = 1ファイル**で構造化して貯めるフォルダです。
「前に見たことある、けど直し方を忘れた」を**grep一発で再利用できる状態**にするのが目的。

## 中身

```
knowledge/
├── README.md                  ← このファイル
├── ACTIVE_LESSONS.md          ← Node routerが検索する現在有効な学びの短い索引
├── INDEX.md                   ← 全エントリの索引（新しい順・save時に自動追記）
└── YYYY-MM-DD-<slug>.md       ← トラブル1件ごとの報告書
```

各報告書は YAML frontmatter（検索タグ + lesson metadata）と、背景 / 問題 / 原因 / 学習 /
解決策 / 検証 / 再発防止 / 再発・昇格などの固定フォーマット。テンプレートは
`.claude/skills/save-knowledge/templates/knowledge-report.md`。

> `2026-06-22-spring-boot-port-8080-in-use.md` は**フォーマット例の初期サンプル**です。
> 実エントリが溜まったら削除して構いません。

このリポジトリ自身の改善で得たincidentには `distribution: "source-only"` を付けています。
インストーラはそれらを配布先へコピーせず、`INDEX.md` と `ACTIVE_LESSONS.md` も新規プロジェクト用の
空の状態から生成します。既存プロジェクトの両ファイルは `--force` 時も上書きしません。

## 4つの入口で回す

| スキル | 役割 | いつ |
|--------|------|------|
| **quality-preflight** | 過去の失敗を今回の事前チェックへ変換 | コード・テスト・設定を変更する前 |
| **consult-knowledge** | `knowledge/` を検索して過去の修正を再利用 | トラブルに当たった瞬間（自動 / 「過去に無い?」） |
| **record-trouble** | 別セッションで incident と Active Lesson を記録 | ユーザが記録を依頼したとき |
| **quality-gate** | 最終差分を過去の失敗と照合し、検証を判定 | 完了を宣言する前 |

`save-knowledge` は `record-trouble` が起動した記録専用セッションで動く内部フローです。

```
quality-preflight ─▶ cache ─▶ 実装 ─┬─▶ quality-gate ─▶ 完了
                           └─▶ トラブル ─▶ consult-knowledge ─▶ 解決
                                                       └─▶ record-trouble ─▶ 次回のpreflight/gateへ
```

## 自動で回す仕組み（hooks）

スキルは本来「エージェントが自発的に気づいたら発火」ですが、それを取りこぼさないよう
Claude Code の `.claude/hooks/` にあるフックが発火を後押しします。

| hook | イベント | 動き |
|------|----------|------|
| `consult-on-prompt.cjs` | UserPromptSubmit | セッションIDを記録し、トラブルなら **consult-knowledge** を促す |
| `quality-gate-state.cjs baseline` | UserPromptSubmit | 作業前のGit指紋を記録し、短い`QG_TOKEN`だけを注入 |
| `consult-on-failure.cjs` | PostToolUseFailure / PostToolUse互換 (Bash) | 実際の失敗だけを検出し、**consult-knowledge** をセッション内の失敗パターンごとに1回促す |
| `knowledge-fork-launch.cjs` | `record-trouble` から実行 | 現在の会話を継承した記録専用セッションを起動 |
| `quality-gate-state.cjs hook` | Stop | 差分に対応するREADY指紋がなければ終了を一度block |

- consult系hookは**ヒントを出すだけ**です。Stopのquality-gate hookだけは、未検証差分を検知すると
  終了を一度blockします。記録専用セッションはユーザが `record-trouble` を依頼したときだけ起動します。
- うるさい / 不要なら `.claude/settings.json` の該当エントリを外せば無効化できます。
- マーカーは `.claude/.cache/knowledge/` と `.claude/.cache/quality-gate/`（git管理外）に置かれます。
- 通知済みの「session + 失敗パターン」マーカーは30日または256件を上限に自動清掃されます。

## メインコンテキストを守る仕組み

`quality-preflight`は`quality-context.cjs`へ予定pathとtask語を渡します。scriptが
`ACTIVE_LESSONS.md`を読み、最大3件のPreflight/Gate/Detectionだけを返すため、Claudeは索引全体を
読みません。incident本文は`DETAIL_REQUIRED yes`（criticalまたは再発）か、compact fieldだけでは
判断できない場合に限定します。

選択結果は`.claude/.cache/quality-gate/<token>.preflight.json`へ保存します。完了時にActive Lessonの
hashが同じで、実変更pathが予定範囲内ならgateはその結果を再利用します。追加pathだけ再routingし、
差分全文ではなく関連hunkだけを確認します。検証commandは`compact-check.cjs`が成功時1行、失敗時も
末尾40行・8KiBまでに要約します。

差分が推定50KiB以上、20 file超、またはcritical/recurrent lessonを含む場合は`quality-gate-fork.cjs`が
別Claude sessionで高コストな確認を行えます。mainへ返すのは1,200文字以内の判定だけで、READYは
現在のworktree指紋が実際にmarkされた場合しか受理されません。

## 手で使うとき

```bash
# 検索（consult-knowledge が内部で使うスクリプト。直接叩いてもよい）
# Linux / macOS / Windows 共通
node .claude/skills/consult-knowledge/scripts/search-knowledge.cjs "EADDRINUSE" "port" "ポート競合"

# ざっくりgrep
grep -ri "8080" knowledge/
```

新規記録は `record-trouble` スキル（「このトラブルを記録して」等）から。ユーザの誤り指摘、
誤前提によるやり直し、回帰、実装ミスを示すテスト失敗、同一問題の再発では、解決後に記録を提案します。
詳細レポートと `ACTIVE_LESSONS.md` が一緒に更新されます。

## 再発時の昇格

注意力への依存を段階的に減らします。

1. Incident — 失敗と根本原因を記録
2. Active Lesson — 作業前・完了前のチェックリスト
3. Rule / Test / Linter — 機械的に検出
4. Hook / Permission — 許可できない操作をブロック

同じ `lesson_key` が再発したら `recurrence_count` を増やします。2回目または重大事故では
Level 3 を具体的に提案し、絶対防止が必要で機械判定できる場合だけ Level 4 を検討します。
昇格条件と候補はincidentだけでなく `ACTIVE_LESSONS.md` にも残り、次回のpreflightで判断対象、
quality-gateで未対応状況の報告対象になります。
archiveは、元incidentの回帰ケースを覆うLevel 3/4統制が標準のtest/lint/build経路またはblocking
hookで実行され、成功証拠をincidentに記録できた場合だけ行います。level番号や経過時間だけでは
archiveしません。Active Lessonを単に消さずtombstoneへ置き換えるため、遅れて到着した古い記録で
同じlessonが復活することはありません。より大きい `recurrence_count` の新しい再発だけ、以前より
低い実際のprevention levelでも再有効化できます（旧統制を突破した事実を隠さないため）。

## 完了ゲートの強制力

`quality-preflight` はSkillのdescriptionと生成される `CLAUDE.md` によって自律起動します。
完了側はStop hookも使い、プロンプト開始後にGit worktreeが変わったのに、同一指紋へ
`quality-gate` のREADY証跡が無ければ終了を一度blockします。ゲート後の追加編集で証跡は失効します。
状態キャッシュ `.claude/.cache/**` と、別記録セッションが生成する `knowledge/**` は指紋から除外し、
同一worktreeの複数Claudeセッションはgate ownerを直列化して相互承認を防ぎます。
承認はプロンプトごとに短く注入される`QG_TOKEN`へ結び付けるため、別sessionの `mark` は流用されません。
Git未初期化またはGit未導入のdirectoryでは適用外として通過します。Git worktree内の指紋計算異常は
一度blockして可視化します。Claude Codeの再帰防止用 `stop_hook_active` では再blockしないため、
CIやproject固有のtest/lint/buildを置き換えるものではありません。
