# Research: VS Code に揃えたショートカット

調査は既存のコードと VS Code（Windows）の既定の割り当てを対象にした。外部の調査は不要（依存の追加なし）。

## R-01 VS Code の既定の割り当て（Windows）

- Decision：次のとおり揃える。フォルダーを開く `Ctrl+K Ctrl+O`、行へ移動 `Ctrl+G`、行コメント `Ctrl+/`、行の移動 `Alt+↑/↓`、行の複製 `Shift+Alt+↑/↓`、
  行の削除 `Ctrl+Shift+K`、行の選択 `Ctrl+L`、行の挿入 `Ctrl+Enter`／`Ctrl+Shift+Enter`、字下げ `Ctrl+]`／`Ctrl+[`、1 行スクロール `Ctrl+↑/↓`、
  タブの切り替え `Ctrl+PageUp/PageDown`、設定 `Ctrl+,`、閉じたエディタを開き直す `Ctrl+Shift+T`、ターミナルの開閉 `` Ctrl+` ``。
- Rationale：PO 判断 2026-12-06。
- Alternatives：ターミナルの代わりのキーに `Ctrl+J`（パネルの開閉）→ PO が不採用（Ctrl+Shift+` のまま）。

## R-02 行の編集を Undo 1 回にする方法

- Decision：影響する行の範囲 `[行頭(first), 行頭(last+1))` を 1 回の `Buffer::replace` で新しい文字列に置き換え、`undo.record(e, EditKind::Other, now, before)` を 1 件だけ積む。前後で `undo.seal()`。
  Undo は `before` の選択を戻す（既存の `UndoHistory` の約束）。
- Rationale：既存の `replace_ranges` の密な場合と同じ方法。記録は置き換えた範囲の分だけで、10 万行のファイルでも範囲は数行。
- Alternatives：行ごとに挿入・削除を記録して `begin_group/end_group` でまとめる → 記録が増え、Redo の選択の扱いが複雑。

## R-03 2 段階のキー（Ctrl+K → Ctrl+O）

- Decision：`Shell` に `chord_pending: bool` を持つ。Ctrl+K（ターミナル以外、IME の変換中でない）で `true` にしてステータスバーに「(Ctrl+K) が押されました。2 つ目のキーを待っています…」を出す。
  次のキー押下（修飾キー単独は無視）で `false` に戻し、第 2 キーの表（`CHORD2: [(KeyChord, Command)]`、今は Ctrl+O → `FileOpenFolder` だけ）を引く。
  無ければ「(Ctrl+K, X) にコマンドは割り当てられていません」を 5 秒出し、キーを捨てる（handled）。Esc は取り消し（表示を消すだけ）。
  フォーカスの変更・マウスの押下・IME の変換開始・ウィンドウの非アクティブ化で取り消す。
- Rationale：タイマーを使わない（原則 III）。VS Code と同じく期限なし。状態は 1 ビット。
- Alternatives：汎用のキー列の木 → 1 組しか無いので過剰。

## R-04 行コメントの記号

- Decision：拡張子（大文字小文字を区別しない）で決める小さな静的な表。`//`：rs, c, h, cpp, hpp, cc, cs, java, js, mjs, ts, tsx, jsx, go, swift, kt, kts, scala, dart, zig, jsonc。
  `#`：toml, py, sh, bash, ps1, psm1, yaml, yml, rb, pl, r, cmake, gitignore, dockerfile（ファイル名 `Dockerfile` も）。`--`：sql, lua, hs。`;`：ini, asm。`REM`：bat, cmd。
  無題・ほかの拡張子は何もしない（FR-012）。
- Rationale：表は数百バイト。言語の判定の仕組み（構文ハイライト）は Rust だけなので、拡張子の表で十分。
- Alternatives：Rust だけ → 設定ファイル（.toml）が多いので `#` も必要。

## R-05 行へ移動の入力欄

- Decision：`overlays/goto_line.rs` に新しい部品。位置・幅・配色は `QuickOpen` の入力の段と同じ（SCR-002 の見た目に合わせる）。中身は既存の `TextInput` 1 つと案内の文字列だけ。
  案内：「行番号を入力（現在 12 行目、全 340 行）。行:列 も可」。入力が正しくない状態で Enter → 欄の下に「1〜340 の行番号を入力してください」（欄は閉じない）。
- Rationale：`TextInput` は IME・クリップボード対応済み。候補の一覧が無いので数百行で済む。
- Alternatives：Win32 の入力ダイアログ → モーダルになり VS Code の動きと違う。`QuickOpen` に「:」モードを足す → VS Code は Ctrl+P で「:」も使えるが、ファイル名検索の索引に依存して複雑。

## R-06 閉じたタブの履歴

- Decision：`AppState.closed_tabs: Vec<ClosedTab>`（新しい順に末尾へ積み、20 件を超えたら先頭を捨てる）。`ClosedTab { path, sel_head, top_line, scroll_x }`。
  積む場所は `close_tab`（全経路の合流点。終了時の一括の閉じ方は積まなくてよいが、積んでも害はない）。パスの無いタブは積まない。
  開き直し：末尾から取り出し、今開いている（`find_by_path`）・ディスクに無い（`Path::exists` が false）ものは捨てて次へ。見つかったら `FlowIn::CmdOpenPath(path, OpenFrom::Reopen)` を出し、
  `pending_restore = Some((path, sel_head, top_line, scroll_x))` を持つ。読み込みが終わってタブが表示されたら位置を戻す（範囲外は丸める）。読み込みが失敗したら捨てる。
- Rationale：最大 20 件 × 数十バイト。起動時は確保なし。
- Alternatives：Undo の履歴まで持つ → メモリを使う。VS Code も既定では内容を持たない。

## R-07 Ctrl+↑/↓ のスクロール

- Decision：`EditorView` のホイールと同じスクロールの関数で 1 行ぶん動かす。カーソルは動かさない（画面の外に出てもよい）。
- Rationale：既存の経路を使えば描画の無効化・スクロールバーの更新も同じ。

## R-08 字下げの単位（Ctrl+] / Ctrl+[）

- Decision：文書の最初の 1,000 行で、最初に見つかった字下げのある行が空白で始まっていれば「4 個の空白」（設定に `tab_size` は無いため固定値 `INDENT_WIDTH = 4`：実装時の変更 2026-12-06）、タブ文字か見つからなければ `\t`。
  Ctrl+[ は行頭のタブ 1 つ、または最大 4 個の空白を消す。空の行は増やさない（VS Code と同じ）。
- Rationale：今の Tab キーは `\t` を入れるだけ（S-06）だが、rustfmt のファイル（空白 4 つ）に `\t` を混ぜるのは困る。走査は最大 1,000 行で O(1) に近い。
- Alternatives：常に `\t` → Rust のファイルを壊す。設定を新しく足す → 設定画面の変更が要る。

## R-09 行の選択の範囲の決め方

- Decision：選択の行の範囲は `first = line_of(min)`、`last = line_of(max)`。ただし選択が空でなく、`max` が行頭（列 0）で `last > first` なら `last -= 1`（VS Code と同じ）。

## R-10 テスト

- Decision：core の単体テスト（各操作 × LF/CRLF × 先頭・末尾・選択・読み取り専用・Undo/Redo）、ui の表駆動テスト（全キー → コマンド、ターミナルでの扱い、2 段階）、
  app のテスト（履歴の積み方・飛ばし方・20 件の上限）、E2E E307〜E316（実アプリへのキー送信で probe の本文のハッシュ・カーソル・タブ・ダイアログを確かめる）。
  性能：`ulide-perf latency`（既存）と 10 万行で Alt+↑・Ctrl+Shift+K の p95（E2E の中で probe の時刻を使う）。
