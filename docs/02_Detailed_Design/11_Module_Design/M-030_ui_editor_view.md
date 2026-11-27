# M-030 ui_editor_view

← SCR-001（エディタ）、FNC-016、FNC-017、FNC-018、FNC-019、FNC-020、FNC-023、FNC-024、IF-003、IF-005、FR-021〜027、FR-039〜041、NFR-005、NFR-009、ASM-101、ASM-063 ／ 画面 → [00_Screen_Common](../07_Screen_Design/00_Screen_Common.md) §3.6、§3.8、[SCR-001](../07_Screen_Design/SCR-001_メインウィンドウ.md) §2.3、§4.4 ／ → M-004、M-006、M-008、M-029、M-034、M-035、M-020（`Renderer`、`Ime`、`Clipboard`）

## 1. 概要
アクティブなタブの内容を表示し、キー・文字・マウス・IME の入力を編集コマンド（M-006 への `editor.input`／`editor.mouse` 等）に変換する。表示は見えている行だけをレイアウト・描画し、入力経路では I/O と全体の再レイアウトをしない（03 §6.2 入力経路）。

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

### 4.2 `LineCache`（行レイアウト）
| 項目 | 規則 |
| -- | -- |
| 作成 | 行のテキストを表示用に変換：タブ文字は表示幅 4 桁の位置へ（仮置き S-06）、タブ以外の C0 制御文字・0x7F・単独の CR は U+2400 台の記号（仮置き S-09）。変換前後の位置対応表を持つ |
| 長い行 | 1 行が 4,096 バイトを超える場合は、表示範囲の横位置の前後 1,024 バイト（書記素境界に合わせる）だけをレイアウトする（仮置き M-49: 03 §6.2「長い行は表示範囲だけレイアウト」の具体化） |
| 無効化 | 編集で変わった行（M-004 の変更範囲）、構文の状態が変わった後続行（M-008）、フォント・DPI・テーマの変更で全体 |
| 上限 | 表示行 ± 64 行。それ以外は捨てる（メモリ：03 §6.2 UI 状態 2 MB） |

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
