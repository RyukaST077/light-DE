# M-030 ui_editor_view

← SCR-001（エディタ）、FNC-016、FNC-017、FNC-018、FNC-019、FNC-020、FNC-023、FNC-024、IF-003、IF-005、FR-021〜027、FR-039〜041、NFR-005、NFR-009、ASM-101、ASM-063 ／ 画面 → [00_Screen_Common](../07_Screen_Design/00_Screen_Common.md) §3.6、§3.8、[SCR-001](../07_Screen_Design/SCR-001_メインウィンドウ.md) §2.3、§4.4 ／ → M-004、M-006、M-008、M-029、M-034、M-035、M-020（`Renderer`、`Ime`、`Clipboard`）

## 1. 概要
アクティブなタブの内容を表示し、キー・文字・マウス・IME の入力を編集コマンド（M-006 への `editor.input`／`editor.mouse` 等）に変換する。表示は見えている行だけをレイアウト・描画し、入力経路では I/O と全体の再レイアウトをしない（03 §6.2 入力経路）。
- 単位 #12 の注記（specs/013-integrated-terminal、A-023）：レイアウトのキャッシュの owner に `layout_owner::TERMINAL = 0x04`（ターミナルの行。`line` は行の通し番号）を足す。シェルを閉じたら `forget_owner(terminal_owner(0))` で捨てる。

## 2. パッケージ/配置
- **Package**: `ulide-ui`
- **File**: `crates/ui/src/editor_view.rs`（行レイアウトのキャッシュは `editor_view/line_cache.rs`）

## 3. 依存関係
- M-004 buffer：行の取得、位置の変換（バイト ↔ 行・列、書記素境界）
- M-006 editor：カーソル・選択の読み取り（変更は `Command` で M-002 経由）
- M-008 syntax：行ごとのトークン（色分け）
- M-035 theme：配色・エディタのフォント
- `Renderer`（M-020）：テキストレイアウトの作成・ヒットテスト・描画
- `ImeControl`（M-020）：変換位置・候補位置の通知

## 4. 公開メソッド/関数定義
### 4.1 `EditorView::paint`
#### 引数
| 引数名 | 型 | 必須 | 説明 |
| -- | -- | -- | -- |
| r | `&mut dyn Renderer` | 〇 | 描画先 |
| tab | `&Tab`（M-010） | 〇 | 表示するタブ（バッファ・カーソル・選択・IME 変換中文字列） |
| rect | `RectDip` | 〇 | エディタ領域 |
| find | `Option<&FindHighlights>` | - | 検索の一致範囲（M-033） |

#### 処理フロー
1. 表示行の範囲 = `top_line .. top_line + ceil(rect.h / line_h)`。
2. ガター幅 = `max(3, 総行数の桁数) × 数字幅 + 16`（07 共通 §3.8）。行番号は `line_number`、現在行は `line_number_current`。
3. 現在行の背景 `current_line`、選択 `selection`、検索一致（M-033 から受け取った範囲を表示範囲で切り取る）。
4. 各行のレイアウトを `LineCache` から取得（無ければ作成）。.rs のタブは M-008 のトークンで色を付ける（`syntax_*`）。
5. キャレット（幅 2 DIP、点滅しない：ASM-101）。IME 変換中は変換中文字列をキャレット位置に挿入して描き、下線（細線、変換対象の文節は太線）を引く（07 共通 §3.8）。
6. 縦・横スクロールバー。

- 単位 #7 の注記（specs/007-find-replace、R-09、R-10、A-014、A-015、A-020）：検索の一致の強調は背景の塗りだけで、構文の色の区間（`color_runs`）は変えない。一致の背景は selection 色と行の背景の 1:1 の混色、現在の一致の枠は `focus_border` の 1 DIP、スクロールバーの目印は溝の 2 DIP の帯ごとに一致の開始を二分探索で調べて描く。デバウンスのタイマーは `FIND_TIMER = 5`（用途に「1 MB 超の検索語の入力待ち」を足す）。
- 実装の注記（単位 #5：specs/005-clipboard-ime）：変換中の文字列は `EditorView.ime: Option<ImeView { owner, comp, anchor, serial, shaped }>` が持つ（持ち主のタブ付き。core の `EditorState.composition` は置かない：M-006 §4.5、A-014）。
  - 変換中の行の `LayoutKey.owner` は `layout_owner::IME`（0x03。割り当ては `ulide_platform::ui::layout_owner` の表 1 か所だけ：M-020 §4.1）。
  - 下線は 1 DIP（変換対象の文節は 2 DIP。物理ピクセルでは最小 1）で、文字色（`fg`）で引く（A-010）。
  - 変換中の行（行＋変換中の文字列）の整形は `on_ime` の中で `Composition` ごとに 1 回だけ行い（A-021）、描画と `ime_char_rect` はその結果（`shaped` の `stops`）を読むだけで再整形しない（FR-027）。`Commit` の後に `Composition` が続いたときは `anchor` を取り直す（A-020）。

### 4.2 `LineCache`（行レイアウト）
| 項目 | 規則 |
| -- | -- |
| 作成 | 行のテキストを表示用に変換：タブ文字は表示幅 4 桁の位置へ（仮置き S-06）、タブ以外の C0 制御文字・0x7F・単独の CR は U+2400 台の記号（仮置き S-09）。変換前後の位置対応表を持つ |
| 長い行 | 1 行が 4,096 バイトを超える場合は、表示範囲の横位置の前後 1,024 バイト（書記素境界に合わせる）だけをレイアウトする（仮置き M-49: 03 §6.2「長い行は表示範囲だけレイアウト」の具体化） |
| 無効化 | 編集で変わった行（M-004 の変更範囲）、構文の状態が変わった後続行（M-008）、フォント・DPI・テーマの変更で全体 |
| 上限 | 表示行 ± 64 行。それ以外は捨てる（メモリ：03 §6.2 UI 状態 2 MB） |

- 実装の注記（単位 #2）：
  - 長い行の窓の左端の x は、窓より前の文字数（`byte_to_char` の差）× 半角の幅で近似する（窓より前を整形すると長い行で入力ごとに数十 ms かかる：A-014）。
  - 横スクロールの範囲は、見えている行（縦スクロールで変われば更新）の最長の幅 ＋ 4 桁分。内容全体の最長行は求めない（A-012）。
  - スクロールバーはテーマ配色の自前描画（矢印なし、ホバー効果・アニメーションなし）。つまみのドラッグと溝のクリック（1 画面）（A-013）。縦のつまみは、検索の目印が隠れないよう左 2 DIP を空けて描く（当たり判定は全幅）。
  - ガター（行番号の欄）のクリックは行頭へカーソル移動、ドラッグは選択の拡張（行選択はトリプルクリックのみ：A-011）。
  - PageUp／PageDown は表示も「表示行数 − 1」行スクロールし、カーソルの画面上の位置を保つ。端ではカーソルだけ 1 行目／最終行へ（A-009）。
  - 表示矩形はエディタ領域を四辺 1 DIP 内側へ縮めたもの（フォーカス枠を残す）。描画順は Shell の背景（`paint_editor_base`）→ エディタ → 他の領域・枠（`paint_chrome`）。下端で一部だけ見える行は描かず、横スクロール中はガターを本文の後に描き直す（Renderer にクリップが無いため：A-026）。
  - マウスによる選択はカーソルを見える位置へスクロールしない（A-031）。

### 4.3 `EditorView::on_input`
#### 引数
| 引数名 | 型 | 必須 | 説明 |
| -- | -- | -- | -- |
| ev | `InputEvent` | 〇 | M-029 から渡された入力（ショートカット判定後） |

#### 返り値
| 型 | 説明 |
| -- | -- |
| `Vec<Command>` | `editor.input(EditInput)`、`editor.mouse(MouseInput)`、スクロールのみの場合は空（自身の表示位置だけ変える） |

#### 処理フロー（キー → `EditInput`）
| 入力 | 変換 |
| -- | -- |
| `WM_CHAR`（サロゲートペアは 2 つを結合、0x20 未満は Tab・Enter 以外を捨てる） | `Insert(String)` |
| Enter | `Newline`（改行コード・自動インデントは M-006） |
| Tab | `Insert("\t")`（仮置き S-06）。Shift+Tab は何もしない |
| BackSpace／Delete、Ctrl＋同 | `DeleteBackward(Unit)`／`DeleteForward(Unit)`（Unit＝書記素／単語） |
| 矢印・Home・End・PageUp・PageDown・Ctrl+Home・Ctrl+End・Ctrl+←→、各＋Shift | `Move { to, extend }`。PageUp／Down の量は表示行数 − 1 |
| Alt+↑／Alt+↓ | `EditCmd::MoveLines { down }` |
| Shift+Alt+↑／↓ | `EditCmd::CopyLines { down }` |
| Ctrl+Shift+K | `EditCmd::DeleteLines` |
| Ctrl+L | `EditCmd::SelectLine` |
| Ctrl+Enter／Ctrl+Shift+Enter | `EditCmd::InsertLine { above: false／true }` |
| Ctrl+]／Ctrl+[（`VK_OEM_6`／`VK_OEM_4`） | `EditCmd::Indent { outdent, unit }`（unit は文書の字下げから決める：M-006） |
| Ctrl+/（`VK_OEM_2`） | `EditCmd::ToggleComment { token }`（token は app が拡張子から決めて渡す。キーは `edit.toggle_comment` として app へ） |
| Ctrl+↑／Ctrl+↓ | 表示位置だけ 1 行動かす（`view.scroll_line`）。カーソルは動かさない。範囲は先頭行〜末尾行 |
| IME の確定文字列（M-023） | `Insert(String)`（`DefWindowProcW` に渡さないのは M-023） |

#### 処理フロー（マウス）
1. クリック回数はダブルクリック時間（`GetDoubleClickTime` 相当を `Window` から取得）内の連続クリックで数える：1＝位置、2＝単語選択、3＝行選択、Shift＋クリック＝選択の拡張（仮置き S-25）。
2. 位置は `Renderer::hit_test_point`（書記素境界に丸める）で求め、`editor.mouse(MouseInput)` を返す。
3. ドラッグがエディタ外に出たら、外に出ている間だけ 50 ms のタイマーで自動スクロールする。
4. ホイール：1 ノッチ＝`SPI_GETWHEELSCROLLLINES` 行（IF-008、既定 3）、Shift＋ホイールは横。

### 4.4 `EditorView::ensure_visible`
- カーソルが表示範囲外になったら、見える最小量だけスクロールする（07 共通 §3.8）。横は左右 4 桁分の余白を残す。

### 4.5 `EditorView::ime_position`
- キャレットの矩形（クライアント座標の物理ピクセル）と現在行の矩形を返す。M-023 が `ImmSetCompositionWindow`／`ImmSetCandidateWindow` に使う（IF-005 §3）。

### 4.6 `EditorView::invalidate_lines`
- M-002 から編集結果（変更された行範囲）を受け取り、その行と、ガター幅が変わった場合は全体を無効化する。

## 5. 内部構造
```rust
pub struct EditorView {
    top_line: usize,          // 先頭に表示する行
    x_offset: f32,            // 横スクロール（DIP）
    line_h: f32, digit_w: f32,
    cache: LineCache,
    click: ClickTracker,      // 直前のクリック時刻・位置・回数
    autoscroll: Option<TimerId>,
}
pub enum EditInput {
    Insert(String), Newline, DeleteBackward(Unit), DeleteForward(Unit),
    Move { to: Motion, extend: bool },
}
pub enum MouseInput { Press { pos: TextPos, clicks: u8, shift: bool }, Drag(TextPos), Release }
```

## 6. エラーハンドリング
- テキストレイアウトの作成失敗（メモリ不足等）は、その行を空として描き、TBL-004 に WARN を 1 回記録する（表示の欠けで済ませ、編集は続ける）。
- 読み取り専用のタブでも `EditInput` は返す。拒否と I-006 の表示は M-006／M-002 が行う（仮置き S-27）。

## 改訂履歴
| バージョン | 日付 | 変更内容 | 承認者 |
| -- | -- | -- | -- |
| 1.1 | 2026-11-28 | 単位 #2 の実装に合わせた注記（窓の左端 A-014、横スクロールの範囲 A-012、スクロールバー A-013、ガターのクリック A-011、PageUp／Down A-009、表示矩形・描画順 A-026、A-031） | — |
| 1.2 | 2026-11-29 | 単位 #5（specs/005-clipboard-ime）の実装に合わせて注記（`ImeView`、`layout_owner::IME`、変換中の下線 A-010、整形は `Composition` ごとに 1 回 A-021、`Commit`→`Composition` の再アンカー A-020） | — |
| 1.3 | 2026-11-30 | 単位 #6（specs/006-syntax-highlight）の実装に合わせて注記：§4.1 手順 4 は `paint(.., hl: &mut Highlighter, ..)` で 1 回の描画に予算 4 ms を 1 つ使い、行ごとに `spans` → `color_runs`（制御文字の記号・長い行の窓で表示用テキストの位置へ変換、Plain を出さず同じ色をまとめる：R-09）→ `draw_shaped(.., fg, runs)`。予算切れの行はプレーンで描いて `syntax_pending` に足し、描画の直後に `schedule_syntax(win)` で続きを予約（`paint` は `Window` を受け取らないため別の呼び出し）。続きは `continue_syntax`（`notified` から）・`on_syntax_timer`（`TIMER_SYNTAX = 3`、入力待ちの間だけの一度だけのタイマー）。編集の後は `after_edit_syntax`（`invalidate` → `settle` 1 ms → 色が変わった行から表示の下端まで無効化）。タイマーの用途に「続きの構文解析の入力待ちの間だけ」を足す（R-10、R-11、A-010、A-011） | — |
| 1.4 | 2026-11-30 | 単位 #7（specs/007-find-replace）の実装に合わせて注記（§4.1：一致の背景の混色・現在の一致の枠 `focus_border`・スクロールバーの目印・`FIND_TIMER = 5`、構文の色の区間は変えない：R-09、R-10、A-014、A-015、A-020） | — |
| 1.5 | 2026-12-03 | 単位 #12：owner の表に `TERMINAL = 0x04`（A-023） | — |
