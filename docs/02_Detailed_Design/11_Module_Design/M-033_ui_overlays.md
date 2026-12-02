# M-033 ui_overlays

← SCR-002、SCR-003、SCR-010、FNC-011、FNC-013、FNC-021、FNC-028、IF-003、IF-005、FR-013、FR-028、FR-029、FR-050、BRL-011、BRL-012、NFR-005、NFR-009 ／ 画面 → [SCR-002](../07_Screen_Design/SCR-002_ファイル名検索.md)、[SCR-003](../07_Screen_Design/SCR-003_検索・置換バー.md)、[SCR-010](../07_Screen_Design/SCR-010_外部変更の競合通知.md)、[00_Screen_Common](../07_Screen_Design/00_Screen_Common.md) §4 ／ → M-007、M-011、M-012、M-029、M-030、M-034、M-035、M-036

## 1. 概要
メインウィンドウに重ねる自前描画の部品を受け持つ。
- `QuickOpen`：ファイル名検索（SCR-002）
- `FindBar`：検索・置換バー（SCR-003）
- `ConflictBar`：外部変更の競合通知（SCR-010）
- `TextInput`：1 行入力（IME・選択・コピー・貼り付け・Undo 1 段）。QuickOpen・FindBar・ツリーの名前入力（M-031）で共用

## 2. パッケージ/配置
- **Package**: `ulide-ui`
- **File**: `crates/ui/src/overlays.rs`、`overlays/quick_open.rs`、`overlays/find_bar.rs`、`overlays/conflict_bar.rs`、`overlays/text_input.rs`

## 3. 依存関係
- M-011 workspace：名前一覧への問い合わせ（`NameIndex::query`）、作成状況
- M-007 search：検索・置換（1 MB 以下は同期、超える場合はワーカー）
- M-036 messages：I-003、I-004、I-005、I-007、I-008、C-010
- `Clipboard`、`ImeControl`（M-020）：TextInput の貼り付け・変換

## 4. 公開メソッド/関数定義
### 4.1 `QuickOpen`
| 関数 | 概要 |
| -- | -- |
| `open(&AppState) -> Vec<Command>` | ワークスペース未選択なら開かず `notify(I-007)`。開いたら検索語を空にしてフォーカス。名前一覧が未作成なら `quick_open.build_index` を返す（ASM-104） |
| `on_input(InputEvent) -> Vec<Command>` | 下表 |
| `on_index_progress(n)` ／ `on_index_ready()` | I-005（件数は 100 ms ごとに更新）。表示中なら候補を再計算 |
| `paint(&mut dyn Renderer, client: RectDip)` | 幅 600（クライアント幅 − 32 が上限）、エディタ上端 + 8、中央。検索語 30、候補 1 行 26・最大 12 行、件数欄 22。一致部分は太字 |

**処理フロー（入力）**
1. 検索語の変更 → `NameIndex::query(text, limit=200)`。名前一覧が 100,000 件以下なら UI スレッドで同期に、超える場合は `quick_open.query` をワーカーへ出し、最新の検索語の結果だけを反映（仮置き S-32）。並び順と上限は M-011（仮置き S-17）。
2. ↑↓・PageUp・PageDown・ホイールで選択行を移動（端で止まる）。
3. Enter・クリック → `file.open_path { path, from: QuickOpen }` を返して閉じる。
4. Esc・外側のクリック・Ctrl+P → 閉じて直前の領域へフォーカスを戻す。
5. 件数欄：0 件は I-003、200 件超は「200 件以上（上位 200 件を表示）」。

- 単位 #8 の注記（specs/008-workspace-file-tree、R-09、R-10、A-007、A-010、A-012）：フォーカスは `Area` を増やさず副フォーカス。入力欄は `TextInput`（`layout_owner::QUICK_OPEN_INPUT = 0xFFFF_FF03`。`0xFFFF_FF04` は単位 #9 の名前入力に予約）。一致部分は太字ではなく `focus_border` の色。画面の外の押下は閉じてから同じ押下を従来の経路へ渡す。表示中のキーは Alt+F4・F6 以外をこの画面が受け、受けたら `Shell::key_taken` を呼ぶ（Alt+文字でメニューバーへ入らない）。

### 4.2 `FindBar`
| 関数 | 概要 |
| -- | -- |
| `open(mode: Find \| Replace, selection: Option<String>)` | 初期値：選択範囲が 1 行以内ならその文字列、それ以外は前回の検索語。検索語を全選択してフォーカス |
| `on_input(InputEvent) -> Vec<Command>` | 下表 |
| `on_tab_changed(&Tab)` ／ `on_buffer_changed(&Tab)` | 同じ検索語で再検索（仮置き S-33） |
| `highlights() -> Option<&FindHighlights>` | M-030 が描く一致範囲と現在の一致 |
| `paint(...)` | 幅 420（エディタ幅 440 未満なら幅 − 20）、エディタの右上 + 4、1 段 30。置換モードは 2 段。スクロールバー横の目印（2 DIP の横線）（仮置き S-34） |

**処理フロー（入力）**
| 入力 | 処理 |
| -- | -- |
| 検索語の変更、`Aa`・Alt+C | タブの内容が 1,000,000 バイト以下なら `search::find_all` を同期で実行、超える場合は 150 ms 入力が止まってから `find.update` をワーカーへ（`revision` 付き。古い結果は捨てる）（仮置き S-18、S-19） |
| Enter・F3・`↓` ／ Shift+Enter・Shift+F3・`↑` | `find.next` ／ `find.prev`（端で折り返す） |
| 置換語で Enter・［置換］ | `find.replace_one` |
| Ctrl+Alt+Enter・［すべて置換］ | `find.replace_all`。完了後 I-008 |
| Esc・`×` | 閉じてエディタへフォーカス（現在の一致は選択のまま） |
| Tab ／ Shift+Tab | バー内の項目を移動 |

- 件数欄：`{i}/{n}`、0 件は I-004 と検索語の枠を `error` 色、100,000 件以上は「100,000+」（仮置き S-37）、ワーカー検索中は「検索中…」。
- 単位 #7 の注記（specs/007-find-replace、R-07、A-002、A-007、A-016）：バーのフォーカスは `Area` を増やさず `Area::Editor` の中の副フォーカスとして持つ（M-029 にも注記）。バーが閉じているときの F3 は何もしない。エディタにフォーカスがあるときの Esc はバーを閉じる（現在の一致は選択のまま）。
- 読み取り専用のタブでは置換語・［置換］・［すべて置換］を無効にする（BRL-012 5）。
- 検索語・置換語は 1,000 文字まで、改行を含めない（貼り付けは最初の改行の前まで）（仮置き S-35）。

### 4.3 `ConflictBar`

競合バーは `Renderer::draw_text` で描画し、狭い場合は文言を省略する。再読み込み中は両ボタンを無効にする。
- アクティブなタブが競合状態のときだけ、高さ 32 で描く（背景 `conflict_bar_bg`、左端 3 DIP の `warning` 色の線、文言 C-010、右寄せのボタン 2 つ）。
- ［IDE の内容を保持］・Alt+K → `conflict.keep(tab_id)`、［ディスクから再読み込み］・Alt+R → `conflict.reload(tab_id)`。Alt+K／Alt+R はエディタにフォーカスがあり、競合タブがアクティブなときだけ有効（M-034 のエディタ領域のキーマップ）。再読み込み中はボタンを無効にする。

### 4.4 `TextInput`
| 関数 | 概要 |
| -- | -- |
| `new(initial: &str, max_chars: usize)` | 1 行の入力欄 |
| `on_input(InputEvent) -> TextInputResult` | 文字入力・BackSpace・Delete・←→・Home・End・Shift 選択・Ctrl+A・Ctrl+C／X／V・Ctrl+Z（直前の 1 段のみ）・IME（M-023 経由の変換中文字列と確定）。Enter／Esc は `Commit`／`Cancel` を返す |
| `text() -> &str` ／ `select_range(a, b)` | |

- 単位 #7 の注記（R-08、A-021）：`TextInput` は単位 #8（ファイル名検索）・#9（ツリーの名前入力）が使える汎用の部品として `overlays/text_input.rs` に置く。整形の `LayoutKey.owner` は入力欄ごとの固定値で、`layout_owner::FIND_INPUT = 0xFFFF_FF01`・`layout_owner::REPLACE_INPUT = 0xFFFF_FF02`（`0xFFFF_FF03`・`0xFFFF_FF04` は単位 #8・#9 用に予約）。

## 5. 内部構造
```rust
pub struct Overlays { pub quick_open: Option<QuickOpen>, pub find: Option<FindBar> }
pub struct QuickOpen { input: TextInput, results: Vec<Candidate>, selected: usize,
                       scroll: usize, pending: Option<u64> /* ワーカー問い合わせの revision */ }
pub struct FindBar { mode: FindMode, query: TextInput, replace: TextInput, case_sensitive: bool,
                     result: Option<FindHighlights>, current: Option<usize>,
                     debounce: Option<TimerId>, revision: u64 }
pub struct FindHighlights { pub ranges: Vec<Range<usize>>, pub truncated: bool } // バイト範囲、100,000 件で打ち切り
pub struct TextInput { text: String, caret: usize, anchor: usize, max_chars: usize,
                       undo: Option<(String, usize)>, composition: Option<String> }
pub enum TextInputResult { Changed, Commit, Cancel, None }
```
- 単位 #7 の注記（R-07、R-08、A-016、A-021）：フォーカスは `Area` を増やさず `Area::Editor` の副フォーカス、`TextInput` の `owner` は §4.4 の注記の固定値。`FindHighlights` の範囲は `MatchRange`（M-007 §5）。

## 6. エラーハンドリング
- 候補を開けない場合（E-101〜E-103）は M-002 が SCR-018 を表示する。オーバーレイは閉じたまま。
- 再読み込みの失敗（E-101〜E-103）では ConflictBar を表示したまま、ボタンを再び有効にする（SCR-010 §4）。
- ワーカーの検索結果が古い（`revision` 不一致）場合は捨てる。
