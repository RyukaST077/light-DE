# Contract: 検索・置換バー（ui の `FindBar`・`TextInput`、app の `find_flow`、`EditorView` の強調）

型は data-model.md §2・§3。ui はフェイク（`FakeWindow`・`FakeClipboard`・`MonoShaper`・`RecordingRenderer`）で、app は controller のテスト（単位 #2〜#4 と同じ）で確かめる。
単位 #4（`Tabs`）・#5（`Clipboard`・`ImeEvent`）・#6（`paint` の `Highlighter` 引数）の契約の上に足す。

## 1. キーの振り分け（K01〜K24。controller の `key_down`：R-07）

「バー」＝バーにフォーカス、「エディタ」＝バーは開いているがエディタにフォーカス、「閉」＝バーなし。

| ID | 状態 | キー | 期待 |
| -- | -- | -- | -- |
| K01 | 閉 | Ctrl+F | バー（検索モード）を開く、検索語にフォーカス・全選択（FR-001、FR-002） |
| K02 | 閉 | Ctrl+H | 置換モードで開く |
| K03 | バー（置換モード） | Ctrl+F | 検索モードへ、検索語にフォーカス・全選択（A-004） |
| K04 | エディタ（検索モード） | Ctrl+H | 置換モードへ、検索語にフォーカス、`anchor` をカーソルに取り直す（A-006） |
| K05 | バー（検索語） | Enter／F3／`↓` のクリック | `SelectNext` |
| K06 | バー（検索語） | Shift+Enter／Shift+F3 | `SelectPrev` |
| K07 | エディタ | F3／Shift+F3 | `SelectNext`／`SelectPrev`（A-002） |
| K08 | 閉 | F3 | 何もしない（`handled = false`、A-002） |
| K09 | バー／エディタ | Esc | `Close`、エディタへフォーカス、選択はそのまま（FR-004、A-007） |
| K10 | 閉 | Esc | 従来どおり（エディタは何もしない） |
| K11 | バー | Alt+C | 区別を切り替えて `Search`（`move_selection`） |
| K12 | バー（置換語） | Enter | `ReplaceOne` |
| K13 | バー（置換語） | Ctrl+Alt+Enter | `ReplaceAll` |
| K14 | バー（置換語）・読み取り専用 | Enter／Ctrl+Alt+Enter | 何もしない（FR-016） |
| K15 | バー | Tab／Shift+Tab | 次／前の部品へ（無効な部品・検索モードの 2 段目を飛ばす。端で折り返す：FR-005） |
| K16 | バー（ボタン） | Space／Enter | そのボタンの動作 |
| K17 | バー（検索語、入力欄の取り消しの段あり） | Ctrl+Z | 入力欄を戻す（エディタは不変） |
| K18 | バー（入力欄の段なし） | Ctrl+Z | エディタの `EditUndo`（A-010） |
| K19 | バー（すべて置換の直後） | Ctrl+Z | エディタの Undo で置換前に戻る（A-010、AC-037） |
| K20 | バー | Ctrl+A／Ctrl+C／Ctrl+X／Ctrl+V | 入力欄の全選択／コピー／切り取り／貼り付け（エディタ・エディタの選択は不変） |
| K21 | バー | Ctrl+S／Ctrl+Tab／F6／Alt（メニュー） | 従来どおり（全体のキー）。F6 でほかの領域へ移ったらバーのフォーカスを外す |
| K22 | バー | ←→ Home End（＋Shift）、BackSpace、Delete | 入力欄の編集（エディタは不変） |
| K23 | バー（IME 変換中、`composing`） | 任意 | バーも Shell も処理しない（単位 #5 のとおり IME へ） |
| K24 | タブなし | Ctrl+F／Ctrl+H | 無効（何もしない：FR-020） |

## 2. 入力欄（T01〜T16：`TextInput`）

| ID | 前提 | 操作 | 期待 |
| -- | -- | -- | -- |
| T01 | 空 | `abc` を入力 | `abc`、caret 3、`Changed` |
| T02 | `abc`、caret 3 | BackSpace／← ← Delete | `ab`／`ac` |
| T03 | `abc` | Home → Shift+End | 選択 0..3 |
| T04 | `日本語`、caret 9 | ← | caret 6（書記素単位） |
| T05 | `e\u{301}x` | →（caret 0） | caret 3（結合文字を 1 つとして） |
| T06 | 選択 0..3 | Ctrl+C | クリップボード `abc`、`Moved` |
| T07 | 選択 0..3 | Ctrl+X | クリップボード `abc`、欄は空、`Changed` |
| T08 | クリップボード `abc\r\ndef` | Ctrl+V | `abc`（最初の改行の前まで：S-35） |
| T09 | 999 文字 | `あい` を入力 | 1,000 文字（`あ` まで） |
| T10 | 1,000 文字 | Ctrl+V（`xyz`） | 不変 |
| T11 | `abc` を入力した直後 | Ctrl+Z → Ctrl+Y | 空 → `abc` |
| T12 | 段なし | Ctrl+Z | `Ignored`（エディタへ渡る） |
| T13 | 任意 | WM_CHAR `\r`・`\t`・`\u{1b}`・`\u{7f}` | 入らない |
| T14 | 任意 | `ImeEvent::Composition("にほん")` | 欄に下線付きで表示、`text` は不変、`Moved` |
| T15 | T14 の後 | `ImeEvent::Commit("日本")` | `日本` が caret に入る、`Changed` |
| T16 | 欄の幅より長い文字列 | End | キャレットが見えるように `scroll_x` が増える |

## 3. 検索の流れ（F01〜F22：app の `find_flow`）

| ID | 前提 | 操作 | 期待 |
| -- | -- | -- | -- |
| F01 | `Foo foo FOO`（≤ 1 MB） | Ctrl+F → `foo` | 1 文字ごとに同期で検索、最後に 3 件・`1/3`、選択 `0..3`、表示領域を無効化 |
| F02 | F01 | Alt+C | 1 件 `1/1`、選択 `4..7` |
| F03 | F01 | 検索語を `bar` | 0 件、`NoMatch`（I-004、検索語の枠は error）、選択は変えない |
| F04 | カーソル 5 で Ctrl+F → `f`→`fo`→`foo` | 入力 | 基準 5 のまま：`f` は `4..5`、`foo` は `4..7`（A-006） |
| F05 | エディタで 1 行の `foo` を選択 | Ctrl+F | 検索語 `foo`（全選択）、すぐに検索 |
| F06 | 2 行にまたがる選択 | Ctrl+F | 前回の検索語（`find_memory.query`） |
| F07 | 2 MB の内容 | `x` を入力 | 同期では探さない、`pending`（「検索中…」）、`FIND_TIMER` を 150 ms で張る |
| F08 | F07 | 100 ms 後に `y` | タイマーを張り直す（ワーカーへは出さない） |
| F09 | F08 | タイマー満了 | `kill_timer`、`Job::Find`（Scan、最新の `req`）、前の `req` を取り消す |
| F10 | F09 | `Notify::Found`（req・key 一致） | 反映、`pending = false`、現在の一致を選択（検索語の変更による検索なので） |
| F11 | F09 | 古い `req` の結果／`revision` が違う結果 | 捨てる（状態不変） |
| F12 | 3 件一致・エディタ | 一致の文字列をもう 1 つ入力 | 同期で再検索、4 件、選択・スクロールは動かさない（FR-010a） |
| F13 | F12 | Ctrl+Z | 3 件 |
| F14 | 2 つのタブ（3 件・5 件） | Ctrl+Tab | 新しいタブで再検索、5 件、置換の可否を新しいタブに合わせる（FR-019） |
| F15 | 最後のタブ | 閉じる | バーを閉じる（FR-020） |
| F16 | `foo foo foo`、選択＝現在の一致 `0..3` | ReplaceOne（`bar`） | `bar foo foo`、Undo 1 件、選択 `4..7`、`1/2` |
| F17 | 選択がカーソル 9 | ReplaceOne | 置換しない、選択 `8..11`（SCR-003 §3） |
| F18 | `foo`（1 件）、選択＝一致 | ReplaceOne | `bar`、カーソル 3、`NoMatch`（A-009） |
| F19 | `foo foo foo` | ReplaceAll（`bar`） | `bar bar bar`、Undo 1 件、通知 I-008「3 件を置換しました。」、0 件・`NoMatch` |
| F20 | 一致 0 件 | ReplaceAll | 内容・Undo 不変、I-008「0 件を置換しました。」（A-003） |
| F21 | 読み取り専用 | ReplaceOne／ReplaceAll | 何もしない（`ReadOnly` の通知 I-006 も出さない。部品は無効の表示） |
| F22 | バーを開いたまま | 何もしない | タイマー・ワーカーの依頼・無効化が発生しない（FR-025） |

F09 の補足：検索の依頼番号は `FIND_REQ_BASE`（`1 << 62`）からの別の域で振る。実行中の依頼は、新しい検索を予約した時点（検索語の入力・内容の変化）で取り消す（満了を待たない）。同じ `(TabId, revision)` の検索を予約・実行中なら `sync` は予約し直さない（ASSUMPTION A-031）。

## 4. 表示（V01〜V12：`EditorView::paint`・`FindBar::paint`、`RecordingRenderer`）

| ID | 前提 | 期待 |
| -- | -- | -- |
| V01 | 一致 3 件（1 行に 2 件） | 一致の矩形が `mix(selection, bg, 0.5)` で塗られ、本文より前に描かれる |
| V02 | 現在行に一致 | `mix(selection, current_line, 0.5)` |
| V03 | 現在の一致 | `stroke_rect` 1 DIP `focus_border` |
| V04 | 表示範囲外の一致 | 塗りの命令が出ない（表示範囲の行だけ） |
| V05 | 検索語が空／バーなし | 強調・目印なし（単位 #2 の描画と同じ命令列：既存のテストが変わらない） |
| V06 | 1,000 行のうち 10・500・990 行目に一致 | 溝の左に目印 3 つ（行の位置に比例する y） |
| V07 | 一致 100,000 件 | 目印の描画が溝の高さ ÷ 2 DIP 回以下 |
| V08 | エディタ幅 1,000 | バー幅 420、右端＝縦スクロールバーの左、上端＝エディタ上端 + 4 |
| V09 | エディタ幅 400 | バー幅 380 |
| V10 | 置換モード・読み取り専用 | 置換語の欄・［置換］［すべて置換］の文字が `line_number`（無効） |
| V11 | 0 件 | 件数欄に I-004（`error`）、検索語の枠 `error` |
| V12 | `Aa` オン | `Aa` の背景 `chrome_hover`・枠 `focus_border` |

## 5. マウス（M01〜M06）

| ID | 操作 | 期待 |
| -- | -- | -- |
| M01 | 検索語の欄をクリック | バーにフォーカス、クリック位置にキャレット |
| M02 | バーにフォーカス中にエディタの本文をクリック | バーのフォーカスを外し、エディタのクリックとして処理（バーは開いたまま：FR-003） |
| M03 | `↑`／`↓`／`×`／`Aa` | `SelectPrev`／`SelectNext`／`Close`／区別の切り替え |
| M04 | ［置換］／［すべて置換］（読み取り専用でない） | `ReplaceOne`／`ReplaceAll` |
| M05 | 無効のボタン | 何もしない |
| M06 | バーの上 | カーソルは入力欄で I ビーム、それ以外は矢印 |

## 6. IME・クリップボードの接続（app）

- `ime(ev)`：バーにフォーカスがあれば入力欄へ（`Commit` は欄に挿入して `Search`）、無ければ単位 #5 のとおりエディタへ。
- `ime_char_rect(byte)`：バーにフォーカスがあれば入力欄の `char_rect`。
- `ImeControl::set_caret`：バーにフォーカスがある間は入力欄のキャレットと欄の矩形。`enable(true)` のまま。
- クリップボードは `win.clipboard()`（単位 #5）。開けない（`Locked`）ときは何もしない（入力欄は不変。エラー表示は単位 #5 の規則どおり出さない）。

### 実装の注記（feature-implement）

`FindBar::open(mode, prefill: Option<&str>, FindInit { query, replace, case_sensitive }, anchor)`、`paint(&mut self, …)`。バーは `FindAction::FocusEditor` を出さない（Esc は `Close`、エディタのクリックは controller が `blur()`）。`consumed = false` のキーは従来の経路へ（ASSUMPTION A-028）。
