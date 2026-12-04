# M-022 win32_render

← FNC-001、FNC-020、FNC-024、FNC-033、SCR-001、SCR-002、SCR-003、SCR-010、IF-008、FR-025、FR-027、FR-040、FR-041、FR-061、FR-062、NFR-001、NFR-002、NFR-005、NFR-013、ADR-019（ADR-003 を置き換え）、03 §6.2、仮置き M-04、M-11、M-40、M-42、M-43、TBL-005（`env.render_backend`） ／ → [M-020](M-020_platform.md)、[M-021](M-021_win32_window.md)、M-030、M-032、M-035、M-037

## 1. 概要
DirectWrite と GDI による描画を実装する（`Renderer`、フォント関係の `Display`）。
- 文字は DirectWrite で整形し、`IDWriteBitmapRenderTarget`（GDI のメモリ DC）に自前のテキストレンダラーで描く。
- 矩形・線は GDI でメモリ DC に描く。
- `WM_PAINT` では、無効領域を高さ 128 px の帯に分け、帯ごとにメモリ DC（クライアント幅 × 128 px）へ描いて `BitBlt` する（仮置き M-42）。
  - 画面 1 枚分のバッファは持たない。DWM がウィンドウの内容を保持するので、ほかのウィンドウが外れても描き直しは要らない。
  - 表示前の 1 枚目だけは画面 1 枚分のメモリ DC に描き、最初の転送の後に解放する（M-38）。

この方式（dwrite-gdi）は ADR-019 と仮置き M-04 による。Phase 0 の計測（`prototype/phase0/RESULTS.md` 第 2 回）で決めた。Direct2D・Direct3D・DXGI は使わない。
- 単位 #12 の注記（specs/013-integrated-terminal、A-023）：`shape_grid_line` を足す。各文字の送り幅をセル幅の倍数にそろえる（`IDWriteTextLayout1::SetCharacterSpacing`。全角・絵文字でも格子の誤差 0.0 DIP：PW14）。太字の範囲は書式に入れ、書式のハッシュをキーに含める。ただし `draw_shaped` の `keyed_layout` はハッシュを見ないので、ターミナルは整形の直後に描く（キャッシュに頼らない）。

## 2. パッケージ/配置
- **Package**：`ulide-platform-win32`
- **File**：`crates/platform-win32/src/render.rs`（メモリ DC・GDI の描画命令・表示）、`text.rs`（DirectWrite・テキストレンダラー・レイアウトキャッシュ）、`fonts.rs`（フォント列挙）

## 3. 依存関係 (Dependencies)
- `windows`（`Win32_Graphics_DirectWrite`、`Win32_Graphics_Gdi`、`Win32_Graphics_Dwm`）
- `windows-core`（`#[implement]` で `IDWriteTextRenderer` を実装するため）
- M-021（`HWND`、DPI）

## 4. 公開メソッド/関数定義
### 4.1 `GdiRenderer::new`
#### 概要
起動予算の「DWrite の初期化、フォント取得」区間（5 ms：03 §6.2）。
#### 引数
| 引数名 | 型 | 必須 | 説明 |
| -- | -- | -- | -- |
| hwnd | `HWND` | 〇 | 描画先（非表示のままでよい：M-38） |
| dpi | `u32` | 〇 | 初期 DPI |
| fonts | `&FontRequest` | 〇 | エディタ・ターミナルのフォント名と pt、UI フォント（Segoe UI 9 pt：S-01） |
#### 返り値
| 型 | 説明 |
| -- | -- |
| `Result<GdiRenderer, PlatformError>` | 描画器。`backend()` は `RenderBackend::DwriteGdi` を返す |
#### 処理フロー
1. `DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)` → `IDWriteFactory2`（カラー絵文字の `TranslateColorGlyphRun` に必要）。
2. `GetSystemFontCollection(includeDownloadableFonts=FALSE)`（NFR-013）。
   - 設定のフォントを `FindFamilyName` で確認し、無ければ既定値 → `Consolas`（D-06）に置き換える。
   - 使うフォントの `IDWriteTextFormat` だけを作る。フォールバック用のフォントは、必要になったときに DirectWrite が読む。
3. `GetGdiInterop()` → `CreateBitmapRenderTarget(NULL, クライアント幅, クライアント高さ)` で、1 枚目用のメモリ DC を作る（最初の転送の後に帯の大きさへ作り直す：§4.2）。
   - `SetPixelsPerDip(dpi / 96)`。
   - 描画パラメータは `CreateMonitorRenderingParams(MonitorFromWindow(hwnd))` で作る（ClearType の設定はモニターに合わせる）。
4. テキストレンダラー（§4.3.1）を作り、ファクトリ・メモリ DC・描画パラメータを持たせる。
5. ウィンドウにプロパティ `ULIDE.RenderBackend`（1＝`dwrite_gdi`）を `SetPropW` で付ける（仮置き M-40: 測定ハーネス M-037 が別プロセスから `GetPropW` で読み、TBL-005 の `env.render_backend` に記録する）。
6. 失敗したら `Internal` を返す（仮置き M-43）。

### 4.2 `prerender` ／ `paint_frame`
#### 概要
1 フレームの描画（仮置き M-42）。
- `prerender`：表示前に 1 枚目を、画面 1 枚分のメモリ DC に描く。
- `paint_frame`：無効領域を帯に分け、帯ごとにメモリ DC へ描いて画面へ転送する。
#### 引数
| 引数名 | 型 | 必須 | 説明 |
| -- | -- | -- | -- |
| hdc | `HDC` | 〇 | `BeginPaint` の DC（`paint_frame` のみ） |
| dirty | `RectPx` | 〇 | 今回の無効領域（`rcPaint`）。`prerender` はクライアント全体 |
| f | `&mut dyn FnMut(&mut dyn Renderer, RectDip)` | 〇 | 呼び出し側（M-029 等）の描画。渡された矩形に掛かる部分を、描画命令（§4.3）で描く |
#### 処理フロー
- `prerender(f)`（M-021 §4.2 の手順 1。ウィンドウは非表示）
  1. クライアント領域と同じ大きさのメモリ DC に、`f(self, クライアント全体)` で 1 枚目を描く。
  2. `full_frame = true` にする。
- `paint_frame(hdc, dirty, f)`（M-021 の `WM_PAINT` から呼ぶ）
  1. `full_frame` が true のとき（表示直後の最初の `WM_PAINT`）
     1. 画面 1 枚分のメモリ DC を `BitBlt` する。
     2. メモリ DC を解放して `full_frame = false` にする。
     3. 終わる。
  2. 帯のメモリ DC（クライアント幅 × 128 px）が無ければ作る。幅が変わっていれば `Resize` する。
  3. `dirty` の上端から 128 px ずつ帯に分け、帯ごとに次を行う。
     1. 帯の範囲を背景色で塗る。
     2. 描画の原点を帯の上端だけずらして、`f(self, 帯の矩形)` を呼ぶ。帯の外へはみ出した部分は、メモリ DC の外なので描かれない。
     3. 帯を `BitBlt(hdc, 帯の位置, memdc, 0, 0, SRCCOPY)` で転送する。
- 画面 1 枚分のバッファは持たない。ほかのウィンドウが外れたときの描き直しは要らない（DWM がウィンドウの内容を保持する）。最小化からの復元などで `WM_PAINT` が来たときは、その領域を描き直す。
- Phase 0 では、帯の境目に継ぎ目は出なかった。1 行の描き直しは p95 1.3 ms（受信から転送完了まで）だった。
- 単位 #16 の注記（specs/012-fast-full-repaint e2e-report §5 の E238）：帯の原点は無効領域の上端ではなく、クライアントの上端からの固定の格子（128 px の倍数）に揃える。原点が無効領域によって変わると、144 DPI などで `top_px / scale` の丸めの差から同じ行が 1 px ずれて描かれ、部分の描き直しと全体の描き直しの画素が一致しなかった（既存の不具合）。帯の最初の部分は無効領域の上端から（原点より下）描いて転送する。
- 単位 #12 の注記（specs/013-integrated-terminal の TM10）：無効領域が複数の矩形のとき（`GetUpdateRgn` が `COMPLEXREGION`）は、帯ごとに「帯 ∩ 無効領域」の外接矩形だけを塗り・描き（`f` に渡す矩形）・転送する。無効領域に掛からない帯は飛ばす。`rcPaint`（外接矩形）で切ると、離れた 2 か所（エディタの編集行とステータスバー）の間にあるターミナルの行まで毎回描き直し、ターミナルを表示したままのエディタの入力が p95 で約 1.9 ms 遅くなった。帯の原点（格子）は変えない。
- 単位 #16 の測定点（測定モードだけ。`perf::prof_time`／`prof_count`、無効なら 1 回の分岐）：`fill_px` の `FillRect`、帯・全体の `BitBlt`、`draw_layout` の `Draw`、`draw_shaped` の回数、`apply_runs`、ブラシ・ペンの作成の回数、帯の数。テキストレンダラーの `TranslateColorGlyphRun` と `DrawGlyphRun`、`CreateTextLayout`（M-030 の行のレイアウトを含む）。

### 4.3 描画命令（`Renderer` の実装）
| メソッド | 実装 |
| -- | -- |
| `fill_rect(rect, color)` | 色ごとの `HBRUSH` をキャッシュして `FillRect`（メモリ DC） |
| `draw_line(p1, p2, color, width)` | 色・太さごとの `HPEN` をキャッシュして `MoveToEx`／`LineTo`（下線・分割線・IME の文節線） |
| `text_format(family, pt, bold, italic)` | `IDWriteTextFormat` を作成・キャッシュ（pt → DIP は `pt × 96 / 72`） |
| `layout(key, text, format, max_width)` | `IDWriteTextLayout` をキャッシュから返す（無ければ作る）。キーは呼び出し側が決める（例：`(tab_id, line, line_revision)`）。色分けは `SetDrawingEffect` で範囲ごとに色（§4.3.1 の色オブジェクト）を設定する（構文ハイライト FR-027、検索の一致） |
| `draw_layout(layout, origin)` | `IDWriteTextLayout::Draw(テキストレンダラー, origin)`（絵文字：FR-040） |
| `hit_test_point`／`hit_test_position` | `IDWriteTextLayout::HitTestPoint`／`HitTestTextPosition`。書記素境界は `GetClusterMetrics`（ADR-019） |
| `draw_glyph_run_cells(row)` | ターミナルの 1 行：背景色の範囲を先に `FillRect`。同じ属性の連続範囲ごとにレイアウトを作り `Draw`（セル幅に揃えるため `DWRITE_TEXT_ALIGNMENT_LEADING`、固定ピッチ） |

- 色はすべて不透明（半透明は使えない：ADR-019）。選択範囲・検索の一致・現在行は、テーマの不透明な背景色を先に `FillRect` してから文字を描く。

#### 4.3.1 テキストレンダラー（`IDWriteTextRenderer` の実装）
`#[implement(IDWriteTextRenderer)]` の構造体で実装する。

| メソッド | 実装 |
| -- | -- |
| `DrawGlyphRun` | `IDWriteFactory2::TranslateColorGlyphRun` を呼ぶ。<br>・成功した場合（カラーフォント）：層ごとに `IDWriteBitmapRenderTarget::DrawGlyphRun` で描く。層の色は `runColor`、`paletteIndex = 0xFFFF` の層は文字色。<br>・`DWRITE_E_NOCOLOR` の場合：文字色（`clientDrawingEffect` の色オブジェクト、無ければ既定の文字色）で 1 回描く。 |
| `DrawUnderline`／`DrawStrikethrough` | 何もしない（下線は呼び出し側が `draw_line` で描く） |
| `DrawInlineObject` | 何もしない（インラインオブジェクトは使わない） |
| `GetPixelsPerDip`／`GetCurrentTransform` | メモリ DC（`IDWriteBitmapRenderTarget`）の値を返す |
| `IsPixelSnappingDisabled` | `FALSE` |

- カラー絵文字は COLR v0（単色の層の重ね合わせ）で描く。COLR v1 のグラデーションは付かない（ADR-019 のトレードオフ）。

### 4.4 キャッシュ
- テキストレイアウトの LRU キャッシュの上限は推定 4 MB（仮置き M-11）。
- 単位 #13 の注記（specs/014-settings-theme-font、R-08）：レイアウトのキャッシュは `FontRole` ごとに Ui 1 MB／Editor 384 KB／Terminal 128 KB に分ける（合計は従来の予算内）。`FontRole::Terminal` を足し、フォント変更時は `set_fonts` で該当の枠を作り直す。
  - 推定量は `256 + 64 × 文字数` バイト／レイアウト。上限を超えたら古いものから解放する。
  - 調査項目の修正の注記（2026-12-04、PWS の増加）：代替フォントを使う文字（U+2E80 以降：CJK・かな・ハングル・全角・絵文字）を含むレイアウトは、実測で 1 個あたり約 6 KB 多い（ASCII 8 文字 ≈ 1.2 KB、日本語 8 文字 ≈ 6.5 KB）。推定に `FALLBACK_COST`＝6 KB を足す（文字列キャッシュ・キーで引くキャッシュの両方）。足さないと日本語の多い画面でキャッシュが上限の数倍の実メモリを持つ。
- 実装の注記（単位 #4：specs/004-tab-management A-019）：閉じたタブの本文の行のレイアウトは、`TextShaper::forget_owner(owner)` で閉じた直後に FIFO キャッシュから捨てる（10 MB のファイルを 10 回開閉したときの PWS の増加：捨てない場合 6.26 MB、捨てる場合 2.98 MB）。
- **PO 判断 2026-11-30**（M-11 の変更。specs/005-clipboard-ime A-023）：キーで引くレイアウトのキャッシュ（`shape_line`／`draw_shaped`）は `LayoutKey` の `(owner, line)` を 1 つの枠とし、1 枠に 1 個だけ持つ。同じ枠に新しいレイアウトを入れると古いものを置き換えてその場で解放する（以前は `(owner, line, revision)` がキーで、行を編集するたびに revision が変わるため、同じ行の古いレイアウトが上限の推定 2.5 MB まで溜まっていた：単位 #5 の `ime --cycles 30` で PWS +1.04〜1.07 MB）。
  - 当たりの判定は枠・役割・テキストが同じこと（revision は見ない。レイアウトはテキストと役割だけで決まる）。別の行の編集で revision だけ進んだ行は作り直さず、記録した `runs_hash` もそのまま使う。テキストが違えば作り直し、新しい項目は空の列のハッシュから始まる。`set_runs_hash` はテキストが一致する項目にだけ記録する。
  - FIFO の挿入順の列は `(枠, 通し番号)` を持ち、置き換えた古い印は消さずに追い出し時に読み飛ばす。古い印が `2 × 項目数 + 32` を超えたら列を詰める（挿入 1 回あたり償却 O(1)、ヒープの追加なし）。上限・推定コスト・`forget_owner`・DPI の変更での全消去は変えない。文字列がキーの `draw_text` 用のキャッシュ（Ui 1 MB・Editor 512 KB）は変えない。
- グリフの画像はキャッシュしない。字形は描くたびにメモリ DC へ描く。フォントのデータは DirectWrite の内部キャッシュ（フォントキャッシュサービス）に任せる。
- `HBRUSH`・`HPEN` はテーマの色の数だけ持つ。テーマ変更時にすべて作り直す。

### 4.5 `resize(size_px)`／`set_dpi(dpi)`
1. `resize`：帯のメモリ DC の幅を `IDWriteBitmapRenderTarget::Resize(w, 128)` で合わせる。
   - 失敗したら、前の幅のまま描き続け、エラーログに ERROR を記録して次のリサイズで再試行する（仮置き M-43）。
2. `set_dpi`：`SetPixelsPerDip(dpi / 96)` を行い、描画パラメータをモニターに合わせて作り直す（`CreateMonitorRenderingParams`）。
   - レイアウトキャッシュは空にする（ピクセル位置合わせのやり直し）。
   - テキスト形式（DIP 単位）は作り直さない。
3. 全体を無効化する。

- 帯のメモリ DC はクライアント幅 × 128 px（4K の最大化で約 2 MB。03 §6.2 の描画基盤 5 MB に含む）。
- 表示前の 1 枚目だけは画面 1 枚分（4K で一時的に約 33 MB）を使い、最初の転送の後に解放する。アイドル時（NFR-002 の判定区間）には残らない。

### 4.6 デバイス喪失
- GPU を使わないため、デバイス喪失は起きない。
- 画面の構成変更（モニターの抜き差し・DPI の変更）は、`WM_DPICHANGED`／`WM_DISPLAYCHANGE` で §4.5 を行う。

### 4.7 `font_families()`（`Display`）
- システムフォントコレクションのファミリーを列挙して返す。設定画面を開いたときだけ呼ぶ（SCR-004、S-38）。
  - 名前は `GetUserDefaultLocaleName` のもの。無ければ `en-us`、それも無ければ最初の名前。
  - 代表フォント（標準の太さ）が固定ピッチかどうか（`IDWriteFont1::IsMonospacedFont`）も返す。

## 5. 内部構造 (Struct/Member)
```rust
pub enum RenderBackend { DwriteGdi }   // TBL-005 env.render_backend: "dwrite_gdi"

pub struct GdiRenderer {
    hwnd: HWND,
    dwrite: IDWriteFactory2,
    fonts: IDWriteFontCollection,
    target: Option<IDWriteBitmapRenderTarget>, // メモリ DC（GetMemoryDC）。1 枚目は画面 1 枚分、以降は帯
    params: IDWriteRenderingParams,      // モニターごとの ClearType 設定
    text_renderer: Option<IDWriteTextRenderer>, // §4.3.1（メモリ DC を作り直すたびに作り直す）
    size_px: (u32, u32),
    full_frame: bool,                    // メモリ DC が表示前の 1 枚目（画面 1 枚分）を持っているか
    band_px: u32,                        // 帯の高さ 128（M-42）
    formats: HashMap<FormatKey, IDWriteTextFormat>,
    layouts: LruCache<LayoutKey, (IDWriteTextLayout, usize /* 推定バイト */)>,
    layout_bytes: usize,                 // 上限 4 MB（M-11）
    brushes: HashMap<u32, HBRUSH>,
    pens: HashMap<(u32, u32), HPEN>,
    dpi: u32,
}

#[implement(IDWriteTextRenderer)]
struct TextRenderer {
    dwrite: IDWriteFactory2,
    target: IDWriteBitmapRenderTarget,
    params: IDWriteRenderingParams,
    default_color: COLORREF,
}
```

## 6. エラーハンドリング
- 初期化の失敗（DirectWrite のファクトリ・メモリ DC）：`Internal` を返す → M-001 が `MessageBoxW` で示して終了（仮置き M-43、I-23）。
- 描画中の DirectWrite の失敗（レイアウトの作成等）：その行を描かずに続け、エラーログに WARN を記録する（1 フレームにつき 1 件まで）。
- リサイズの失敗：§4.5。
- フォントが見つからない：既定値へ置き換えて続ける（W-002 の対象は設定の読み込み時：M-013）。

## 改訂履歴
| バージョン | 日付 | 変更内容 | 承認者 |
| -- | -- | -- | -- |
| 1.0 | 2026-11-27 | ゲート4合意（Direct2D ＋ D3D11 ＋ フリップモデル、WARP への切り替え） | PO |
| 1.1 | 2026-11-27 | Phase 0 の結果で dwrite-gdi に変更（ADR-019、仮置き M-04・M-11・M-40・M-42・M-43 の改訂、M-41 の廃止） | PO（Phase 0 第 2 回の判断） |
| 1.2 | 2026-11-27 | 帯状の描画に変更（§4.2、M-42 の改訂）。4K で最大化したときのメモリを 34.7 MB から 1.5〜3.5 MB に | PO（Phase 0 第 3 回の判断） |
| 1.3 | 2026-11-30 | 単位 #6（specs/006-syntax-highlight）の実装に合わせて注記：§4.3.1 の色オブジェクトは `windows-core` の `#[interface]` の 1 メソッドのインターフェース `IColorEffect { color() -> COLORREF }`（`#[implement]` の `ColorEffect`、`GdiRenderer.effects` に色ごとに 1 つ、線形探索、破棄しない）。`DrawGlyphRun` は効果が `IColorEffect` ならその色（COLR の `paletteIndex == 0xFFFF` の層も）。§4.4 のキーで引くレイアウトのキャッシュ項目に `runs_hash: u64`（最後に設定した色の範囲の FNV-1a）を持ち、違うときだけ `SetDrawingEffect` をやり直す（レイアウトは作り直さない。作り直したレイアウトは空の列のハッシュから始まる。キャッシュの容量・追い出し・キーは変えない）。適用の途中の失敗は無視して既定の色（R-08、A-009） | — |
| 1.4 | 2026-11-30 | §4.4：キーで引くレイアウトのキャッシュを `(owner, line)` の枠ごとに 1 個にし、同じ行の新しいレイアウトが古いものを置き換える（M-11 の変更。specs/005-clipboard-ime A-023） | PO（PO 判断 2026-11-30） |
| 1.5 | 2026-11-30 | 単位 #16（specs/012-fast-full-repaint）の実装に合わせて注記（§4.2）：帯の原点をクライアントの上端からの 128 px の格子に揃える（E238 の 1 px のずれの修正）、測定モードだけの段階別の計測点。F2（帯の境目を行に合わせる）・F3 は効果・条件が無く入れていない（research.md R-21） | — |
| 1.6 | 2026-12-03 | 単位 #12：`shape_grid_line`（`SetCharacterSpacing` で格子にそろえる。A-023） | — |
| 1.7 | 2026-12-03 | 単位 #13（specs/014-settings-theme-font）の実装に合わせて注記（§4.4 `FontRole::Terminal` とキャッシュの分割） | — |
