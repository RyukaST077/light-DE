# Contract: ツリー・ファイル名検索の画面と振り分け（ui・app）

表駆動テストの正。ui は `FakeWindow`・`RecordingRenderer`（既存）、app は `FakeFs`・`FakeWindow` と `wait`（既存の controller のテストの補助）で確かめる。

## 1. キー対応表の追加（`crates/ui/tests/keymap.rs`、表は変えない）

既存の K01〜K56 に続ける。ツリーのキーは `PassToView`（`TreeView` が処理）であることを固定する。

| ID | キー | 修飾 | 領域 | 期待 |
| -- | -- | -- | -- | -- |
| K57 | ↓ | — | Tree | PassToView |
| K58 | Enter | — | Tree | PassToView |
| K59 | R（0x52） | — | Tree | PassToView（頭文字ジャンプ） |
| K60 | P | C | Tree | Run(FileQuickOpen) |
| K61 | O | CS | Terminal | PassToShell（ターミナルでは IDE が処理しない） |

## 2. コマンドの有効化（`crates/ui/src/command.rs`）

- `FileOpenFolder`・`FileQuickOpen` を `is_available` に足す。`is_enabled` は常に true（ワークスペースが無いときの Ctrl+P は I-007 を出す：FR-022）。
- `TreeNewFile`・`TreeNewFolder`・`TreeRename`・`TreeDelete` は単位 #9 まで `is_available = false` のまま（A-003）。
- controller の `ctx()` は `workspace_open` と `tree_selection`（`TreeView::selection_kind`）を埋める（FR-020）。
- `enabled_set_for_this_unit` などの既存テストの期待に `FileOpenFolder`・`FileQuickOpen` を足す。

## 3. `TreeView`（`crates/ui/src/tree_view.rs`、M-031、R-08）

モデルは core の `Tree`（テストでは小さな `Tree` を直接作る）。行の高さ 22、字下げ 16、ツリー領域 `x=0, y=26, w=240, h=750`。

| ID | 準備 | 入力 | 期待 |
| -- | -- | -- | -- |
| TV01 | ワークスペースなし | `paint` | 案内文「フォルダが開かれていません（Ctrl+Shift+O）」を `chrome_fg` で描く。クリック → `OpenFolderDialog` |
| TV02 | ルート＋子 5（フォルダ 2・ファイル 3） | `rebuild_rows` | 行 6（ルート depth 0、子 depth 1）、フォルダ行に `▸` |
| TV03 | 1,000 行、`h=750` | `paint` | `draw_text` は表示行（⌈750/22⌉＋1 行）だけ |
| TV04 | 選択なし | ↓ | ルートを選択。続けて ↓ で次の行 |
| TV05 | 最後の行 | ↓ | 動かない。Home → ルート、End → 最後 |
| TV06 | 100 行 | PageDown | 表示行数 − 1 だけ進み、選択が見える位置へスクロール |
| TV07 | 折りたたみのフォルダを選択 | → | `Expand(id)`。展開済みなら → で最初の子を選択（`Expand` なし） |
| TV08 | 展開中のフォルダ | ← | `Collapse(id)`。折りたたみ済みなら ← で親を選択 |
| TV09 | 展開中のフォルダ | Enter | `Collapse(id)`（切り替え：A-008）。折りたたみなら `Expand` |
| TV10 | ファイルを選択 | Enter | `Open(id)` |
| TV11 | フォルダの行 | ダブルクリック | 切り替え（A-008） |
| TV12 | ファイルの行 | ダブルクリック | `Open(id)` |
| TV13 | フォルダの ▸ の上 | クリック（1 回） | `Expand(id)` と選択 |
| TV14 | `Unreadable` のフォルダ | → ／ Enter ／ ダブルクリック | `Expand` を返さない。行に「（読み取り不可）」、文字色 `line_number` |
| TV15 | `Loading` のフォルダ（展開） | `paint` | 子の位置に「読み込み中…」の行 |
| TV16 | 兄弟 `a, README.md, readme2, src` で `a` を選択 | 文字 `r` | `README.md`、もう一度 `r` → `readme2`、もう一度 → `README.md`（折り返し：M-51） |
| TV17 | 1,000 行 | ホイール −120 | `wheel_scroll_lines`（3）行スクロール、選択は動かない |
| TV18 | 1,000 行 | つまみのドラッグ・溝のクリック | スクロール位置が比例して動く／1 ページ |
| TV19 | 名前に U+202E | `paint` | 描く文字列に `\u{202E}` を含み、U+202E そのものを含まない（S-13） |
| TV20 | 選択の状態 | `selection_kind` | 無し→`None`、ルート→`Root`、他→`Item` |
| TV21 | ルート行 | マウスの `Hover` | ツールチップにフルパス。`Leave` で消える |
| TV22 | 子フォルダの読み込み結果が届いた | `rebuild_rows` | 選択中の項目は同じ項目のまま、選択行より上に行が増えても選択が画面内に残る |

## 4. `QuickOpen`（`crates/ui/src/overlays/quick_open.rs`、M-033 §4.1、SCR-002、R-10）

クライアント `1024×800`、エディタ領域の上端 `y=26+30`（タブバーの下）を基準に、幅 `min(600, 1024−32)`、x 中央。

| ID | 準備 | 入力 | 期待 |
| -- | -- | -- | -- |
| QO01 | — | `open` | 矩形 `x=212, y=上端+8, w=600`、検索語は空、候補・件数なし（Empty） |
| QO02 | 一覧 Complete（Q01 の ws） | 「main」 | 候補 2（`main.rs`、`MAIN_notes.txt`）、件数欄「2 件」、選択 0 |
| QO03 | QO02 | 「zzz」 | 候補の位置に I-003、件数欄なし |
| QO04 | 300 件一致 | — | 表示 12 行、件数欄「200 件以上（上位 200 件を表示）」 |
| QO05 | QO02 | ↓ ／ ↓ ／ ↑ | 選択 1 → 1（端で止まる） → 0 |
| QO06 | 200 件 | PageDown ／ End なし | 選択 11（表示行 − 1）、スクロールが追従 |
| QO07 | QO02 | Enter | `Open(候補 0)` を返して閉じる |
| QO08 | 表示中 | Esc ／ Ctrl+P | 何も返さず閉じる、`prev_area` を返す |
| QO09 | 表示中 | 画面外の `Down` | 閉じて `PassThrough`（同じイベントを従来の経路へ：A-010） |
| QO10 | 候補の行 | クリック | `Open(その候補)` |
| QO11 | 一覧 Building（n=1,234） | — | 件数欄「ファイル一覧を作成しています…（1,234 件）」、候補は作成済みの範囲 |
| QO12 | QO11 で 1 件目を選択中、一覧が進んだ | `refresh(grew)` | 同じファイルを選択したまま（A-012） |
| QO13 | 検索語の変更 | — | 選択 0 に戻る（A-012） |
| QO14 | 一致位置 `hit=(0,4)` | `paint` | 名前の先頭 4 文字を `focus_border`、残りを `chrome_fg`、相対フォルダを `line_number` で描く（A-007） |
| QO15 | 261 文字を貼り付け | — | 260 文字（FR-029） |
| QO16 | 件数 > 100,000 | 検索語の変更 | `QueryAsync(req)` を返し、前の候補を表示したまま（FR-029a）。古い `req` の結果は捨てる |
| QO17 | IME の変換中 | Enter | 入力欄が処理（候補を開かない） |

## 5. app の流れ（`crates/app/src/workspace_flow.rs`、controller）

`FakeFs` にワークスペースを置き、`FakeWindow` のダイアログの要求・結果を差し込む。

| ID | 手順 | 期待 |
| -- | -- | -- |
| AW01 | Ctrl+Shift+O | `request_dialog(Pick { kind: OpenFolder, title: "フォルダを開く", initial_folder: None })`、tag 9 |
| AW02 | AW01 → `Picked(ws)` | Scan レーンに `ListDir`、まだ `workspace` は `None` → 結果の後 `Some`、ツリーにルート＋子、フォーカス `Tree`、ルート選択（A-011） |
| AW03 | ツリー非表示（Ctrl+B）で AW02 | ツリーが表示される |
| AW04 | `Picked(deny)` | E-201（tag 10、原因はアクセス拒否）、`workspace` は前のまま（FR-003） |
| AW05 | A を開いてタブを編集 → B を開く | ツリーが B、タブの数・内容・未保存は同じ（FR-002、AC-016） |
| AW06 | A の列挙中に B を開く | A の `DirListed` は捨てられる（FR-005） |
| AW07 | 同じフォルダを開き直す | ツリーが作り直され、ルート直下だけ展開、名前一覧が `None`（FR-004） |
| AW08 | キャンセル | 何も変わらない |
| AW09 | ワークスペースなしで Ctrl+P | `quick_open` は `None`、ステータスバーに I-007（FR-022） |
| AW10 | Ctrl+P（初回） | `IndexSlice` が出る。スライスの結果ごとに次のスライス、`Complete` で止まる |
| AW11 | AW10 の作成中に Esc | 作成は最後まで続く（A-009） |
| AW12 | AW10 の作成中にツリーで展開 | `ListDir` が次のスライスより先に処理される（FR-032） |
| AW13 | 候補で Enter | `CmdOpenPath(path, QuickOpen)` → 読み込み → タブ、フォーカス `Editor`（A-004） |
| AW14 | ツリーでファイルを Enter（既にタブあり） | 新しいタブを作らず既存のタブをアクティブ、フォーカス `Editor` |
| AW15 | ツリーで開けないファイル（`TooLarge`） | E-102、タブは増えない、フォーカスは `Tree` のまま |
| AW16 | 展開済みの `src` へ名前を付けて保存 | `src` を読み込み直し、新しいファイルが行に出る。一覧があれば `insert`（FR-031） |
| AW17 | ワークスペースの外へ保存 | 列挙・一覧の変化なし |
| AW18 | 起動直後 | `workspace = None`、Scan レーンのスレッドなし、`quick_open = None`（FR-033） |
| AW19 | Ctrl+P の表示中のキー | ↑↓・Enter・Esc・文字は QuickOpen、Ctrl+S は捨てる、Alt+F4・F6 は従来どおり |
| AW20 | 一覧が 100,001 件で検索語を入力 | `QueryIndex` が出る。古い `req` の `QueryDone` は捨てる |
| AW21 | ツリーの選択がファイル | `ctx().tree_selection == Item`、`workspace_open == true` |
| AW22 | `ULIDE_PERF_WORKSPACE` 相当（`with_perf_workspace`） | 最初の描画の後にルートを開き、`ULIDE_PERF_OPEN` はその後に開く |
