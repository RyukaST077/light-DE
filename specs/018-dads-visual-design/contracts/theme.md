# Contract: 配色と状態の表示

> **§1・§2 の配色は不採用**（PO 判断 2026-12-07）。実装の色は 00_Screen_Common §3.10 の表のまま。

00_Screen_Common §3.10 の表を置き換える。実装・テスト・E2E はこの表に従う。

## 1. 配色の対応表

| トークン | 用途 | ライト | ダーク |
| -- | -- | -- | -- |
| bg ／ tab_active_bg | エディタ・ターミナル・入力欄、選択中のタブ | white `#FFFFFF` | gray-900 `#1A1A1A` |
| fg ／ chrome_fg | 文字 | gray-900 `#1A1A1A` | gray-100 `#E6E6E6` |
| chrome_bg | メニュー・タブバー・ツリー・ステータスバー・重ねる欄 | gray-50 `#F2F2F2` | black `#000000` |
| chrome_hover | ホバー、分割線の地 | gray-100 `#E6E6E6` | gray-800 `#333333` |
| selection | 選択範囲 | blue-200 `#C5D7FB` | light-blue-1000 `#00428C` |
| current_line | 現在行 | gray-50 `#F2F2F2` | gray-800 `#333333` |
| line_number | 行番号、補助・無効の文字、枠、つまみ | gray-600 `#666666` | gray-300 `#B3B3B3` |
| line_number_current | 現在行の番号 | gray-900 `#1A1A1A` | white `#FFFFFF` |
| caret | キャレット | black `#000000` | white `#FFFFFF` |
| focus_border | 強調、領域のフォーカス | blue-900 `#0017C1` | blue-300 `#9DB7F9` |
| tree_selected_bg | ツリー・ファイル名検索の選択行 | blue-100 `#D9E6FF` | light-blue-1000 `#00428C` |
| warning | 警告 | yellow-1000 `#806300` | yellow-300 `#FFD43D` |
| error | エラー | red-900 `#CE0000` | red-300 `#FF9696` |
| conflict_bar_bg | 競合バー | yellow-50 `#FBF5E0` | yellow-1200 `#604B00` |
| syntax_keyword | キーワード | blue-900 `#0017C1` | blue-300 `#9DB7F9` |
| syntax_string | 文字列 | red-1000 `#A90000` | orange-300 `#FFA66D` |
| syntax_char | 文字 | magenta-900 `#8B008B` | magenta-300 `#FF8EFF` |
| syntax_comment | コメント | green-900 `#115A36` | green-300 `#71C598` |
| syntax_number | 数値 | orange-1000 `#8B3200` | yellow-300 `#FFD43D` |
| term_ansi_0〜15 | ターミナルの 16 色 | 変更なし | 変更なし |

テーマによらない定数：`FOCUS_RING_OUTER` ＝ black `#000000`、`FOCUS_RING_INNER` ＝ yellow-300 `#FFD43D`。

検索の一致の背景は、今と同じく selection と行の背景の平均（ライト `#E2EBFD`・現在行 `#DCE5F7`、ダーク `#0D2E53`・現在行 `#1A3B60`）。

## 2. コントラストの検査

| 前景 | 背景 | 下限 | 最小の値（ライト／ダーク） |
| -- | -- | -- | -- |
| fg、syntax_* | bg、current_line、selection、一致の背景 2 種 | 4.5 | 5.39 ／ 4.70 |
| line_number、line_number_current | bg、current_line | 4.5 | 5.13 ／ 6.03 |
| chrome_fg、line_number | chrome_bg、chrome_hover、tab_active_bg、tree_selected_bg | 4.5 | 4.57 ／ 4.64 |
| chrome_fg | conflict_bar_bg | 4.5 | 15.94 ／ 6.72 |
| warning | chrome_bg、chrome_hover、tab_active_bg、conflict_bar_bg | 4.5 | 4.54 ／ 5.89 |
| error | chrome_bg、bg | 4.5 | 5.18 ／ 8.33 |
| focus_border（一致した文字） | chrome_bg、tree_selected_bg | 4.5 | 8.83 ／ 4.90 |
| focus_border（線） | 全背景 | 3.0 | 7.65 ／ 4.22 |
| line_number（枠・つまみ） | bg、chrome_bg、chrome_hover、current_line | 3.0 | 4.60 ／ 6.03 |
| caret | エディタの全背景 | 3.0 | 14.49 ／ 9.73 |

二重の枠は、ライトは黒、ダークは黄が周りとの差を受け持つ（黒と gray-50 は 18.76、黄と黒は 14.74）。

## 3. 状態の表示

| 対象 | 表示 |
| -- | -- |
| 領域のフォーカス | 内側に focus_border 1 DIP（今と同じ位置） |
| 入力欄・検索バーのボタンのフォーカス | 内側に、外から黒 2 DIP・黄 1 DIP |
| 入力欄（フォーカスなし） | line_number 1 DIP。検索の一致なしは error 1 DIP |
| 検索の一致なし（フォーカスあり） | 二重の枠と、error 色の文言 |
| `Aa` がオン | chrome_hover の地と focus_border 1 DIP。フォーカスがあれば二重の枠 |
| 選択中のタブ | tab_active_bg の地と、上辺に focus_border 3 DIP |
| ツリー・ファイル名検索の選択行 | tree_selected_bg の地と、左端に focus_border 3 DIP |
| メニューの選択項目 | chrome_hover の地と、左端に focus_border 3 DIP |
| 開いている・選択中のメニューの見出し | chrome_hover の地と、下辺に focus_border 2 DIP |
| ファイル名検索・行へ移動・検索バー・ツールチップ | 影なし、枠は line_number 1 DIP |
| 行へ移動の入力の誤り | error 色の文言 |
| 分割線 | chrome_hover の地 4 DIP と、中央に line_number 1 DIP |
| 縦のつまみ（エディタ） | 左 2 DIP を空けて描く。当たり判定は変えない |

寸法・文字の大きさ・キー操作・設定項目は変えない。
