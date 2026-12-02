# Contract: ui（競合のバー・キー・表示）と app（再読み込みの流れ・監視の管理）

## 1. キー対応表（`crates/ui/tests/keymap.rs`）— K68〜K71

| ID | 状況 | キー | 期待 |
| -- | -- | -- | -- |
| K68 | エディタにフォーカス、アクティブなタブが競合 | Alt+K | `Command::ConflictKeep` |
| K69 | 同上 | Alt+R | `Command::ConflictReload` |
| K70 | エディタにフォーカス、競合でない | Alt+K／Alt+R | コマンドなし（既存の動きのまま） |
| K71 | ツリー・検索バーにフォーカス、競合 | Alt+K／Alt+R | コマンドなし。競合で再読み込み中（`conflict_busy`）の Alt+K／Alt+R もなし |

## 2. 競合のバー（`cargo test -p ulide-ui`）— CB01〜CB10

| ID | 条件 | 期待 |
| -- | -- | -- |
| CB01 | `Shell` の `conflict_bar=true`、幅 800 | タブバー 30 の直下に高さ 32 の `conflict`、エディタはその下から |
| CB02 | `conflict_bar=false` | `conflict=None`、エディタの位置は単位 #4 と同じ |
| CB03 | 描画（`RecordingRenderer`） | 背景 `conflict_bar_bg`、左端 3 DIP の `warning`、文言 C-010、ボタン 2 つが右寄せ |
| CB04 | 幅 400（足りない） | 文言が省略記号で切られ、ボタンは切られない |
| CB05 | ［保持］の矩形をクリック | `ConflictBtn::Keep` → `ConflictKeep` |
| CB06 | ［再読み込み］の矩形をクリック | `ConflictReload` |
| CB07 | `busy=true` でクリック | 何も返さない、ボタンは無効の色 |
| CB08 | ボタンのホバー | ホバーの背景（他のボタンと同じ規則） |
| CB09 | タブバー：`TabItem.conflict=true` | 表示名の後に `⚠`（warning 色）、`●` も表示 |
| CB10 | `messages`：C-010・ボタン・W-201・I-001・「（ディスク上に無し）」 | 00_Screen_Common の文言と一致 |

## 3. `ExternalFlow`（`cargo test -p ulide-app`、副作用なし）— XF01〜XF20

| ID | 入力 | 期待（`XEffect`） |
| -- | -- | -- |
| XF01 | `FsTabs([1,2])` | `SubmitStat { items=[(1,p1),(2,p2)] }` を 1 回 |
| XF02 | `TabsStat`：1 は保存済みで値が違う | `SubmitLoad(1)`（`req` を記録、`state_id` を記録） |
| XF03 | XF02 の `Loaded(Ok)`、`state_id` が同じ | `ApplyReload(1)`、`Notice(I-001, name1)` |
| XF04 | XF02 の `Loaded(Ok)`、その間に編集（`state_id` が違う） | `ApplyReload` を出さず `MarkConflict(1)`（A-006） |
| XF05 | 自動の再読み込みが `Err(InvalidEncoding)` | `ShowError(E-102 相当)`、`SetBaselineOnly(1, stat の値)` |
| XF06 | XF05 の後、同じ値の通知がもう一度 | `Nothing`（エラーを繰り返さない：M-27） |
| XF07 | `TabsStat`：2 は未保存で値が違う | `MarkConflict(2)`、`Invalidate` |
| XF08 | `TabsStat`：存在しない | `MarkMissing` |
| XF09 | 再読み込み中のタブに `FsTabs` | `SubmitStat` は出すが、結果は `Defer` → 完了後に `SubmitStat` を 1 回だけ（A-015） |
| XF10 | 同じ処理で 1・2・3 を再読み込み、アクティブは 2 | I-001 は 1 件、名前は 2（A-008） |
| XF11 | アクティブを含まない 1・3 | I-001 は 1 件、名前は最後（3） |
| XF12 | `ConflictKeep(2)` | `KeepMine(2, ack=最後の stat の値)`、`Invalidate` |
| XF13 | `ConflictReload(2)` | `SubmitLoad(2, from_bar)`、バーを `busy` に |
| XF14 | XF13 の `Loaded(Ok)` | `ApplyReload(2)`、`busy` 解除、退避の破棄の口（`DiscardRecovery(2)`：単位 #11 まで何もしない） |
| XF15 | XF13 の `Loaded(Err(TooLarge))` | `ShowError(E-101)`、競合のまま、`busy` 解除 |
| XF16 | 1 MB 超の再読み込みの `Progress` | `ShowProgress(I-002)`、完了で I-001 に置き換え（A-016） |
| XF17 | 再読み込み中にタブが閉じられた | `Loaded` を捨てる（何も出さない） |
| XF18 | `TabsStat` の `req` が古い（タブが閉じた） | 閉じたタブは捨てる |
| XF19 | 読み取り専用のタブの再読み込み | `ApplyReload`（M-012 §4.1 の 3） |
| XF20 | `Loaded` の `req` が `FileFlow` のもの | `ExternalFlow` は受け取らない（controller が先に振り分け） |

## 4. 監視の管理と controller（`cargo test -p ulide-app`、`FakeWatch`・`FakeFs`）— AX01〜AX24

| ID | 操作 | 期待 |
| -- | -- | -- |
| AX01 | 起動直後 | `watch=None`（`FakeWatch` を作っていない） |
| AX02 | ワークスペースを開いた | `watch(root, true)` が 1 回、フィルターが設定される |
| AX03 | 外のファイル `C:\a\x.txt` を開いた | `watch(C:\a, false)` |
| AX04 | `C:\a\y.txt` も開く → `x` を閉じる → `y` を閉じる | `watch` は 1 回、最後に `unwatch` 1 回 |
| AX05 | ワークスペースを置き換えた | 古いルートの `unwatch`、新しいルートの `watch`、古いルートの中のタブは外のフォルダとして `watch` |
| AX06 | `Changed{Added src\b.rs}`、`src` が Loaded | `Job::ListDir(src)` が 1 回、`watch.batches += 1` |
| AX07 | AX06 の `ListDir` 実行中にもう一度 `Changed{Added src\c.rs}` | 追加の `ListDir` は完了後に 1 回だけ |
| AX08 | 単位 #9 の作成の完了（`SelfChanges` に記録）→ その echo の `Changed{Added src\n.rs}` | `ListDir` を出さない、一覧に重複なし |
| AX09 | 保存（`Saved` の反映）→ その echo の `Changed{RenamedTo a.rs}` | `StatTabs` → `Nothing`（再読み込み・競合・I-001 なし） |
| AX10 | `Changed{Removed src}`、`src\a.rs`・`src\b.rs` のタブ | 2 つのタブを `StatTabs`（前方一致） |
| AX11 | `Changed{overflow}` | Loaded のフォルダすべての `ListDir`、範囲内の全タブの `StatTabs`、一覧が Complete なら `index=None` |
| AX12 | AX11 で Ctrl+P の一覧が開いている | `IndexSlice` をすぐ始める |
| AX13 | `Gone(root)` | ルートの表示が「（ディスク上に無し）」、W-201、範囲内のタブの `StatTabs`、`unwatch` |
| AX14 | `Gone(外のフォルダ)` | そのフォルダのタブの `StatTabs`、W-201 は出さない |
| AX15 | `watch(root)` が失敗 | W-201 を 1 回、ワークスペースは開いたまま |
| AX16 | AX15 の後、別のフォルダを開いてまた失敗 | W-201 をもう 1 回（A-012） |
| AX17 | 外のフォルダの `watch` が 2 回失敗 | W-201 は 1 回だけ |
| AX18 | 競合のタブで Ctrl+S | C-006（tag 6）→［キャンセル］で保存しない |
| AX19 | 保持の後に Ctrl+S | 書き込む前に C-006（`NeedConfirmExternal`）→［上書きする］で保存、印が消える |
| AX20 | 保持の後に保存して閉じる（Ctrl+W → 保存）→ C-006 で［キャンセル］ | 閉じる流れが中止され、タブは残る（BRL-006） |
| AX21 | 終了（`close_requested` の最後） | `watch.shutdown()` が呼ばれる |
| AX22 | `Changed` の処理（タブ 50、変更 2,000 件） | UI スレッドでの処理 ≤ 8 ms（M-16 の予算）、`stat` を UI スレッドで呼ばない（`FakeFs` の呼び出しスレッドを記録して確かめる） |
| AX23 | 監視中に 5 秒何も起きない（`FakeWindow`） | `set_timer` の呼び出し 0、無効化 0 |
| AX24 | 競合のタブをアクティブにする／しない | `Shell` の `conflict_bar` が true／false、`CommandContext.active_conflict` が一致 |
