# Data Model: タブ管理（単位 #4）

永続化するデータは無い（タブの並び・開いていたファイルは保存しない。退避は単位 #11）。以下はすべて UI スレッドのメモリ上の状態。
単位 #3 の data-model（`Tab`、`FileFlow`、ワーカー）に **追加・変更** する部分だけを書く。

## 1. TabId と Tab（ulide-core `tabs.rs`、M-010 §5）

| 型 | 内容 |
| -- | -- |
| `TabId(u32)` | `Copy, Eq, Ord, Hash, Debug`。1 から増やすだけで再利用しない。`LayoutKey.owner`（単位 #2）には `layout_owner::text_owner(TabId.0)`（下位 8 ビット＝種類 0x01、上位 24 ビット＝タブ番号）として使う（ASSUMPTION A-017） |
| `TabView` | `top_line: usize`、`scroll_x: f32`。初期値 0／0.0。単位 #2 の `EditorView` の作業コピーを切り替え時に書き戻す（R-06） |

`Tab` への追加（単位 #3 の data-model §4 のフィールドはそのまま）：

| フィールド | 型 | 新規 | 開いた後 | 規則 |
| -- | -- | -- | -- | -- |
| `id` | `TabId` | 採番 | 採番 | 一意・不変 |
| `view` | `TabView` | 0 | 0 | 切り替え時だけ更新 |
| `ever_edited` | bool | false | false | 最初の `on_edited` で true（S-04：一度でも編集した「無題-1」は置き換えない。Undo で戻しても true のまま） |

導出値の追加：

| 値 | 規則 |
| -- | -- |
| `needs_close_confirm()` | `is_dirty`（この単位）。単位 #10 で `Conflict`・`Missing` を足す（A-002、M-010 §4.7、M-22） |
| `is_replaceable_startup()` | `untitled_no == Some(1)` かつ `!ever_edited` かつ 内容が空（S-04） |
| `tooltip()` | `path` のフルパス（`to_string_lossy`）／`無題-{n}（未保存）` |

## 2. Tabs（ulide-core `tabs.rs`、M-010 §4・§5：R-01）

| フィールド | 型 | 初期値 | 規則 |
| -- | -- | -- | -- |
| `tabs` | `Vec<Tab>` | 起動時の「無題-1」1 つ | 並び順＝タブバーの左から |
| `active` | `Option<TabId>` | 「無題-1」 | `tabs` が空なら None、空でなければ必ず `tabs` のどれか |
| `next_id` | u32 | 2（無題-1 が 1） | 再利用しない |
| `untitled` | `UntitledCounter` | 2（無題-1 で 1 を使用） | 単位 #3 の型を移す |

| 操作 | 前提 | 結果 |
| -- | -- | -- |
| `new_untitled(eol) -> TabId` | 任意 | 「無題-n」を `insert_pos()` に挿入してアクティブ化 |
| `insert_pos()` | — | アクティブの添字 + 1、空なら 0（M-23） |
| `find_by_path(p, &dyn Paths) -> Option<TabId>` | — | `path` または `final_path` が `same_path`（大小文字を区別しない） |
| `open_loaded(path, Loaded) -> TabId` | 同じファイルのタブが無い | アクティブが `is_replaceable_startup` ならその位置で置き換え（旧タブは破棄）、そうでなければ `insert_pos()` に挿入。アクティブ化 |
| `activate(id) -> bool` | `id` が存在 | 前のアクティブの `editor.undo.seal()`、`active = id`。同じ id なら false（何もしない） |
| `next()` ／ `prev()` | `len >= 2` | 並び順で隣、端で折り返す（S-05） |
| `close(id) -> Option<Tab>` | `id` が存在 | 取り除いて返す。アクティブだったら右隣、無ければ左隣、無ければ None。アクティブでなければ `active` 不変（FR-016） |
| `get(id)`／`get_mut(id)`／`active()`／`active_mut()`／`len()`／`iter()` | — | 線形探索 |
| `display_names() -> Vec<String>` | — | §3 の規則で全タブの表示名（並び順） |
| `needs_close_confirm(id) -> bool` | — | §1 |
| `on_edited(id)` | — | `ever_edited = true`（未保存の判定は単位 #3 の `state_id` 比較のまま） |

存在しない `TabId` への操作は何もしない・None を返す（M-010 §6：ワーカーの結果が閉じた後に届く）。

## 3. 表示名の重複（S-16）

1. 各タブの基本名：`path` のファイル名、または「無題-n」。
2. ファイル名を大文字小文字を区別せずに（`to_lowercase` で）数え、2 つ以上あるファイル名のタブは「{ファイル名} — {親フォルダ名}」。親フォルダ名は `path.parent().file_name()`（ドライブ直下なら `C:` のようなドライブ名）。
3. 「無題-n」は重複判定の対象外。
4. 計算はタブの追加・閉じる・別名保存の後だけ行い、`Shell` は前回と変わったタブの幅だけ測り直す（R-08）。

## 4. TabCloseFlow（ulide-core `close_flow.rs`、M-016 §4.5・§5 の部分集合：R-03）

```text
enum Step   { AskTabClose(TabId), SaveTab(TabId), CloseNow(TabId), Abort }
enum Answer { SaveAnd, DiscardAnd, Cancel, Saved { still_dirty: bool }, SaveFailed, SaveCancelled }
struct TabCloseFlow { tab: TabId, phase: Phase }      // Phase = Asking | Saving | Done
```

| 状態 | 入力 | 出力 Step | 次の状態 |
| -- | -- | -- | -- |
| （開始）`start(tab, needs_confirm=false)` | — | `CloseNow(tab)` | Done |
| （開始）`start(tab, needs_confirm=true)` | — | `AskTabClose(tab)` | Asking |
| Asking | `SaveAnd` | `SaveTab(tab)` | Saving |
| Asking | `DiscardAnd` | `CloseNow(tab)` | Done（単位 #11 で退避内容の削除を足す） |
| Asking | `Cancel` | `Abort` | Done |
| Saving | `Saved { still_dirty: false }` | `CloseNow(tab)` | Done |
| Saving | `Saved { still_dirty: true }` | `Abort` | Done（保存中の編集を守る） |
| Saving | `SaveFailed` ／ `SaveCancelled` | `Abort` | Done（S-21） |
| 任意 | 状態と合わない入力 | `Abort` | Done（防御。テストで固定） |

## 5. FileFlow の変更（ulide-app `file_flow.rs`：R-02、R-04、R-05）

| 項目 | 単位 #3 | この単位 |
| -- | -- | -- |
| `loading` | `Option<LoadReq>` | `Vec<LoadReq { req, path }>`。新しい開く操作で取り消さない。同じパスは追加しない |
| `saving` | `Option<SaveReq>` | `Vec<SaveReq { req, tab: TabId, job_state, target, then }>`（タブごとに最大 1） |
| `save_again` | bool | `Vec<TabId>` |
| `pending_replace` | `Option<Replace>` | **削除**（置き換えが無くなる） |
| `AfterSave` | `Nothing | Replace` | `Nothing | CloseFlow`（`then=CloseFlow` の保存の結果を controller が `TabCloseFlow` に `Answer` として渡す） |
| `DialogTag` | `PickOpen | PickSave{then} | ConfirmReplace | ConfirmOverwrite{path} | ConfirmExternal | Error` | `ConfirmReplace` を削除。`PickSave`・`ConfirmOverwrite`・`ConfirmExternal` に `tab: TabId` を追加。`ConfirmClose { tab }`（C-004）は controller が `TabCloseFlow` 用に出す |
| `FlowIn::CmdSave`／`CmdSaveAs` | 引数なし | `(TabId, AfterSave)` |
| `FlowIn::CmdNew` | 置き換え | `OpenNewTab` を返すだけ（確認なし：FR-004） |
| `Effect::ReplaceWithNew`／`ReplaceWithLoaded` | 置き換え | `OpenNewTab`／`OpenLoadedTab(Loaded, PathBuf)`（controller が `Tabs::new_untitled`／`open_loaded` を呼ぶ） |
| `Effect::ActivateTab(TabId)` | — | **追加**（`CmdOpenPath` で既存のタブがあったとき、読み込み完了時に同じファイルのタブがあったとき） |
| `Effect::ApplySaved` | `{path, baseline, state_id, save_as}` | `{tab, ..}` を追加 |
| `Effect::SaveFinished { tab, outcome }` | — | **追加**。`outcome = Saved | Failed | Cancelled`。`then=CloseFlow` のときだけ出す |

`FileFlow` は `&Tabs` を読むだけで変更しない（`Effect` を返し、controller が `Tabs` を変える）。

## 6. AppState の変更（ulide-app `controller.rs`、M-002 の部分集合）

| フィールド | 内容 |
| -- | -- |
| `tabs: Tabs` | 単位 #3 の `doc: Tab` と `untitled` を置き換え |
| `close_flow: Option<TabCloseFlow>` | 同時に 1 つ（M-32）。実行中の `TabClose*` は無視 |
| `flow: FileFlow` | §5 |

`tabs` が変わったとき（追加・閉じる・切り替え・別名保存・dirty の変化）は、`Shell` に「タブバーの表示値が変わった」ことを知らせ、`tabbar`・ステータスバー・タイトルの必要な矩形だけを無効化する。

## 7. タブバーの表示状態（ulide-ui `shell/tabbar.rs`、M-029：R-08〜R-10）

| フィールド | 型 | 規則 |
| -- | -- | -- |
| `items` | `Vec<TabItem { id: u32, name: String, name_w: f32, dirty: bool, ro: bool }>` | `AppState.tabs` から作る。`name` が変わったものだけ `name_w` を測り直す |
| `scroll` | f32 | `0 ..= max_scroll`。M-029 §5 `tab_scroll` |
| `hover` | `Option<(u32 /*id*/, bool /*on_close*/)>` | `Move` で更新、`Leave` で None |
| `pressed` | `Option<(TabHit, MouseButton)>` | `Down` で記録、`Up` で照合（同じ対象なら実行） |
| `tooltip` | `Option<(u32, RectDip)>` | `Hover` で表示、`Leave`・移動・クリック・キーで None |
| `popup_owner` | `PopupOwner { MenuBar, Tab(u32) }` | `menu_result` の振り分け（R-11） |

`TabBarLayout`（純関数 `layout` の結果）：

| 値 | 規則 |
| -- | -- |
| タブ幅 `w_i` | `clamp(name_w_i + 40, 80, 240)`。表示名が 240 − 40 を超えたら末尾を「…」で切る |
| 内容の幅 `total` | `Σ w_i` |
| 矢印 | `total > bar.w` のときだけ、左右 20 DIP ずつ。タブの表示域＝`bar.w − 40` |
| `max_scroll` | `max(0, total − 表示域)` |
| タブ i の矩形 | `x = 表示域の左 + Σ_{j<i} w_j − scroll`、高さ 30 |
| 閉じるボタン | タブの右端から 24 DIP の正方形（16 DIP、上下中央）。表示条件：アクティブ、ホバー中、または dirty（dirty は `●`、ホバー中は `×`） |
| `ensure_visible(i)` | タブ i が表示域からはみ出していれば、はみ出した側の端に合わせて `scroll` を変える |
| `step(Left/Right)` | その方向に一部でも隠れている最初のタブが全部見える `scroll`（A-011） |

色（00_Screen_Common §3.10 の既存のトークン）：タブの背景 `chrome_bg`、アクティブ `tab_active_bg`、ホバー `chrome_hover`、文字 `chrome_fg`、`●` は `chrome_fg`、`[読み取り専用]` は `line_number`（淡色）。

## 8. 空状態（00_Screen_Common §3.5 Empty：A-006）

| 項目 | タブ 0 個のとき |
| -- | -- |
| エディタ領域 | 背景 `bg`、中央に「Ctrl+N で新規作成、Ctrl+O でファイルを開く、Ctrl+Shift+O でフォルダを開く」（`FontRole::Ui`、`line_number` 色） |
| タイトル | 「Ultra Lightweight IDE」 |
| ステータスバー右側 | 行・列、文字コード、改行コード、未保存、読み取り専用をすべて表示しない |
| `CommandContext.has_tabs` | false（保存・別名保存・閉じる・切り替え・編集系はグレー、キーは何もしない） |

## 9. 測定用（`ULIDE_PERF_READY` があるときだけ：contracts/perf-cli.md §4）

probe の JSON に `tabs`（各タブの `id`・`name`・`dirty`・`ro`・`rect`）、`active`、`tabbar`（`scroll`・`max_scroll`・`arrows`）、`hover`、`tooltip`、`dialog_target`（表示中の C-004 の対象の `TabId`）を足す。内容・パスは返さない（`name` は表示名のみ：原則 V）。

## 10. 実装時の差分（feature-implement、2026-11-29）

- `LayoutKey.owner` の割り当ては `ulide_platform::ui::layout_owner` の 1 か所（A-017）。本文 `(n << 8) | 0x01`、行番号 0x02、IME 0x03（単位 #5）、`0xFFFF_FF00..` は UI の入力欄（検索 0xFFFF_FF01・置換 0xFFFF_FF02：単位 #7）。
- タブを閉じたら `TextShaper::forget_owner(text_owner(id))` でそのタブの本文の整形結果を捨てる（A-019。R-13 の代替案を測定に基づき採用）。空の行は整形せず `ShapedLine::empty` を使う（空のタブごとにレイアウトを積まない）。
- §5 FileFlow：C-004（閉じる確認）のタグは `DialogTag` の列挙子ではなく `CLOSE_CONFIRM_TAG = 8`（controller が出す。FileFlow は無視）。`SaveReq` は `{req, tab, target, path, then}`（`job_state` は持たない：`plan_save` は controller）。`then=CloseFlow` の保存が始められない（別のダイアログ・保存中）ときは直ちに `SaveFinished{Cancelled}`。`is_saving_tab(id)` は保存先の選択・存在確認・C-005／C-006 の表示中も含む（その間の閉じる指示は無視）。`CmdNew` はファイル選択の表示中でも新しいタブを足す。I-009 は最後の保存が終わったときに消す。
- §7 タブバー：`pressed` はタブの添字でなく id で持つ。閉じるボタンの当たり判定は 16 DIP の四角（右端からタブの内側 8 DIP）で、印を描いていないタブでも `Close(i)`。閉じるボタンのダブルクリックは無視（1 回目で閉じた後に隣のタブを閉じないため）。保存済みのアクティブなタブにも `×` を描く（FR-008。単位 #1 の起動画面のテスト `startup_draws_active_tab_with_clamped_width` の期待値を変更）。
- §9 probe：`tabbar` に `arrow_left`／`arrow_right`（矢印の矩形、物理ピクセル。無ければ null）を足した（E75 で › をクリックするため）。タブ 0 個でも probe に応答する（`doc` は null）。
