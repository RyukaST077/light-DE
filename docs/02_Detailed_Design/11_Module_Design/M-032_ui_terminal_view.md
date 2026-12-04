# M-032 ui_terminal_view

← SCR-001（ターミナル）、SCR-014、FNC-029、FNC-030、FNC-031、FNC-032、IF-001、IF-003、IF-005、FR-052〜060、BRL-014、NFR-008、NFR-009、ASM-110 ／ 画面 → [SCR-001](../07_Screen_Design/SCR-001_メインウィンドウ.md) §2.4、§4.5、[00_Screen_Common](../07_Screen_Design/00_Screen_Common.md) §3.6 ／ → M-018、M-019、M-029、M-034、M-035

## 1. 概要
ターミナルの画面（M-018 のグリッドとスクロールバック）を描き、キー・貼り付け・選択・スクロールを `terminal.*` コマンドに変換する。キーは VT のバイト列に変換してシェルへ送る（送信は M-019）。
- 単位 #12 の注記（specs/013-integrated-terminal、A-004、A-023）：`TerminalView`（`crates/ui/src/terminal_view.rs`）。描く前にモデルの `Mutex` の中で写し（`TermSnapshot`）を作り、描画はロックの外で行う。空の行は整形しない。下線は `fill_rect`（1 物理ピクセル）。カーソルの点滅のタイマーは張らない。IME の変換中の文字はカーソルのセルの位置に `layout_owner::IME` で描き、文節に下線を引く。スクロールバー・選択の塗り・右クリックのメニュー（コピー・貼り付け）を持つ。controller 側の流れは `crates/app/src/terminal_flow.rs`。行のレイアウトのキーは `(terminal_owner(0), 表示の行の位置)`（行の通し番号ではない：大量の出力で流れ去った行のレイアウトをキャッシュに残さない。テキスト・書式が違えば同じ位置で作り直す：TM6）。色の範囲（1 範囲 ≈ 128 バイト）もキャッシュのコストに数え、色オブジェクトの控えは 256 個まで。
- 単位 #13 の注記（specs/014-settings-theme-font、A-012）：`TerminalView` は描画・測定に `FontRole::Terminal` を使う。フォント変更後のターミナルの大きさの更新は、パネルが非表示の間は後回しにし、表示したときに行う。

## 2. パッケージ/配置
- **Package**: `ulide-ui`
- **File**: `crates/ui/src/terminal_view.rs`

## 3. 依存関係
- M-018 grid：表示行のセル（文字・属性）、カーソル、モード（カーソルキーのアプリケーションモード、ブラケットペースト）
- M-019 session：状態（未起動／実行中／終了済み）、シェル名
- M-035 theme：`bg`、`fg`、`selection`、`term_ansi_0〜15`
- `Renderer`（M-020）：セル単位のテキスト描画

## 4. 公開メソッド/関数定義
### 4.1 `TerminalView::paint`
#### 引数
| 引数名 | 型 | 必須 | 説明 |
| -- | -- | -- | -- |
| r | `&mut dyn Renderer` | 〇 | 描画先 |
| session | `&Session`（M-019） | 〇 | 状態とグリッド |
| header / body | `RectDip` | 〇 | 見出し（22）と本体 |
| dirty_rows | `RowRange` | 〇 | `TerminalDirty` で通知された行（無効化はこの範囲のみ） |

#### 処理フロー
1. 見出し：「ターミナル — {シェルのファイル名}」、終了済みなら右端に「[終了済み]」（FR-060）。
2. 本体：表示位置がスクロールバック内なら、その行から描く。セルの色は 16 色＝テーマのパレット、256 色・RGB＝指定どおり（07 共通 §3.10）。太字・下線・反転を反映。
3. 同じ属性の連続セルは 1 回のテキスト描画にまとめる（描画呼び出しを減らす）。
4. カーソル（ブロック、点滅しない）。最下部表示中だけ描く。IME 変換中はカーソル位置に変換中文字列と下線。
5. 選択範囲（行単位の連続選択）を `selection` で描く。

### 4.2 `TerminalView::grid_size`
#### 返り値
| 型 | 説明 |
| -- | -- |
| `(u16, u16)` | 桁数 = `floor(body.w / cell_w)`、行数 = `floor(body.h / cell_h)`。最小 20 × 2（仮置き S-28） |
- 値が変わったら `terminal.resize(cols, rows)` を返す。連続するリサイズの間引き（50 ms）は M-019（IF-001 §3.3）。

### 4.3 `TerminalView::on_input`
#### 処理フロー（キー → バイト列：`terminal.input(bytes)`）
| キー | 送るバイト列 |
| -- | -- |
| 文字（IME の確定文字列を含む） | UTF-8 |
| Enter／BackSpace／Tab／Esc | `\r`／`0x7F`／`\t`／`0x1B` |
| Ctrl＋英字（A〜Z）、Ctrl+@（シェルへ渡す場合なし：IDE が使う）、Ctrl+[ ／ Ctrl+\ ／ Ctrl+] | `0x01〜0x1A`、`0x1B`、`0x1C`、`0x1D` |
| ↑↓→←（通常／アプリケーションモード） | `ESC[A` 〜 `ESC[D` ／ `ESC O A` 〜 `ESC O D` |
| Home／End | `ESC[H`／`ESC[F` |
| Insert／Delete／PageUp／PageDown | `ESC[2~`／`ESC[3~`／`ESC[5~`／`ESC[6~` |
| F1〜F4 | `ESC O P`〜`ESC O S` |
| F5、F7〜F9、F11、F12 | `ESC[15~`、`ESC[18~`〜`ESC[20~`、`ESC[23~`、`ESC[24~`（F6・F10 は IDE の操作：07 共通 §3.6） |
| Shift／Ctrl＋矢印 | `ESC[1;2A` 等（修飾コード 2＝Shift、5＝Ctrl）（仮置き M-52: xterm 互換の修飾表記。PowerShell の単語移動で使われる） |

- どのキーをシェルへ渡し、どれを IDE が処理するかは M-034 の判定（仮置き S-07）。終了済み・未起動のときはキー入力を捨てる。
- 入力を送るときは表示を最下部へ戻す。

#### 処理フロー（その他）
| 入力 | コマンド |
| -- | -- |
| Ctrl+Shift+C、右クリックメニュー［コピー］ | `terminal.copy`：選択範囲の文字列（行末の空白を除き、行は CRLF で区切る：IF-003 §3）。選択が無ければ何もしない |
| Ctrl+Shift+V、右クリックメニュー［貼り付け］ | `terminal.paste`（改行の変換・ブラケットペースト・1 MiB の上限は M-019：仮置き I-21） |
| ドラッグ／ダブルクリック | 選択範囲の更新（ダブルクリックは空白以外の連続を単語とする） |
| ホイール／Shift+PageUp・PageDown | `terminal.scroll`（1 ノッチ 3 行、ページは表示行数 − 1） |

## 5. 内部構造
```rust
pub struct TerminalView {
    cell_w: f32, cell_h: f32,     // フォントのメトリクスから（M-035）
    cols: u16, rows: u16,
    view_offset: usize,           // 0＝最下部、n＝スクロールバックを n 行さかのぼる
    selection: Option<(GridPos, GridPos)>,
}
```

## 6. エラーハンドリング
- 起動失敗（E-301）、閉じる確認（SCR-014）は M-019／M-002 が扱う。本モジュールは状態の表示だけを行う。
- グリッドの読み取りは UI スレッドで行い、読み取りスレッドとの共有は M-019 が定める方式（変更行の差分の受け渡し）に従う。

## 改訂履歴
| バージョン | 日付 | 変更内容 | 承認者 |
| -- | -- | -- | -- |
| 1.1 | 2026-12-03 | 単位 #12：`TerminalView` の写しと描画、IME・スクロールバー・選択（A-004・A-023） | — |
| 1.2 | 2026-12-03 | 単位 #13（specs/014-settings-theme-font）の実装に合わせて注記（`FontRole::Terminal`・非表示中のリサイズ後回し） | — |
