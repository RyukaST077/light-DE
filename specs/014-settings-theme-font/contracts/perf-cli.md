# Contract: 測定ツール（E2E・settingsperf）

対象：`crates/perf`。Release の `target\release\ulide.exe` を起動して測る（憲章：SendInput・画面の取り込み・プロセスの計測・probe）。

## 0. 設定ファイルの扱い（A-007・A-016）

- `settings_guard`：`%LOCALAPPDATA%\UltraLightIDE\settings.toml` があれば `settings.toml.ulide-perf-backup` へ名前を変えて退避し、`Drop`（パニック・失敗を含む）で元へ戻す。退避先が既にあれば（前回の中断）先に元へ戻してから始める。
- `ulide-perf e2e`（全群）・`latency`・`startup`・`idle` など、IDE を起動するすべての測定は開始時にこの退避を行い、既定の設定で走らせる（既存の結果の前提を守る）。
- 書き込み不可の試験は、ファイルに読み取り専用の属性を付ける（`SetFileAttributesW`）。終わったら外す。

## 1. 設定画面の操作（`dialog.rs` に追加）

- `settings_dialog(ide) -> Option<HWND>`：IDE が所有するクラス `#32770` で、子に ID 1001 があるもの。
- `set_combo(dlg, id, text)`：`CB_SELECTSTRING` ＋ 親へ `WM_COMMAND(CBN_SELCHANGE)`。`set_edit(dlg, id, text)`：`WM_SETTEXT`（`EN_CHANGE` が出る）。`click(dlg, id)`：`BM_CLICK`。
- `task_dialog_text(owner)`：E-401／E-402 の TaskDialog の主文・補足（既存の `task_dialog` を設定画面の所有にも使う）。
- メニューからの開き方：Alt → F → T（SendInput）。

## 2. E2E：`ulide-perf e2e --only settings`（E265〜E284）

判定は probe の `settings`（data-model・platform-settings §5）、画素（エディタ・ツリー・ステータスバー・メニューバーの背景色）、設定ファイルの内容とハッシュ、プロセスの一覧。

| ID | 手順 | 合格の条件 | spec |
| -- | -- | -- | -- |
| E265 | 設定ファイル無しで起動 | probe：既定値（theme 0、size 11/11、eol 0）、notice ""、2 秒後も `settings.toml` が無い | US3-1、AC-078 (1) |
| E266 | 壊れた TOML（`[editor` ）で起動 | notice `W-001`、ステータスバーの左端に警告の画素、起動前後のハッシュ一致、エラーログに `settings_invalid` | US3-2、AC-078 (2) |
| E267 | `editor.font_size = 999`、`appearance.theme = "dark"` で起動 | dark、editor_size 11、notice `W-002`、ハッシュ一致 | US3-3、AC-078 (3) |
| E268 | 不正 7 つ（未知のキー 2・型違い 2・存在しないフォント・不正な除外・範囲外） | notice `W-002`、他の項目はファイルの値、ハッシュ一致 | US3-4 |
| E269 | BOM 付きの TBL-001 §2.1 の例（シェルは cmd.exe に替える）で起動 | 値がファイルどおり、notice "" | US3-5 |
| E270 | ライトで起動 → Alt, F, T | 設定画面が 300 ms 以内に表示、テーマの欄が「Windows の設定に従う」、［適用］が無効、probe `dialog_open` | US1-6、SC-007 |
| E271 | テーマ「ダーク」→［OK］ | 設定画面が閉じる、各領域の画素がダークの配色（bg・chrome_bg）、タイトルバーのダーク（`DwmGetWindowAttribute`）、ファイルに `theme = "dark"`、`full_invalidations` +1 | US1-1、AC-074 前半 |
| E272 | IDE を閉じて起動し直す | ダークで起動（画素・probe） | US1-2、AC-074 後半 |
| E273 | テーマ「Windows の設定に従う」→［OK］ | OS のモードの配色、ファイルに `[appearance]` が無い | US1-3 |
| E274 | テーマを変えて［適用］→［キャンセル］。別の値に変えて［キャンセル］ | 前者は配色が変わったまま、後者は変わらずファイルも同じ | US1-4・5 |
| E275 | エディタの文字サイズ 6 →［適用］→ 72 →［適用］→ 11 →［OK］ | `editor_line_h` が 6・72・11 の pt に比例（±1 px）、行番号の欄の幅が変わる、キャレットの位置が行の中 | US2-2、AC-075 |
| E276 | エディタの文字サイズ 5 →［適用］、73 →［OK］、シェルを空 →［適用］、除外に `../x` →［適用］ | 毎回 E-401（主文・補足の文言が SCR-004 §4.1）、OK の後フォーカスがその欄、設定画面は開いたまま、probe の値が変わらない | US2-4、US4-6、AC-075 |
| E277 | エディタのフォント「Consolas」→［OK］ | `editor_font_hash` が Consolas、`editor_digit_w` が Consolas の値、`terminal_font_hash` は変わらない | US2-1・6 |
| E278 | ターミナルを開いて `seq 50` → ターミナルの文字サイズ 16 →［OK］→ `mode con` | `terminal_cell_w` が大きくなる、`mode con` の桁数 ＝ floor(本体の幅 ÷ 新しいセル幅)、前の出力の行のハッシュが残る | US2-3 |
| E279 | 改行 CRLF →［OK］→ Ctrl+N → `a` Enter `b` → 名前を付けて保存 | ファイルのバイトが `a\r\nb`、BOM なし | US4-1、AC-047 後半 |
| E280 | シェル `powershell.exe` →［OK］→ ターミナルを開く（閉じた状態から） | IDE の子孫に `powershell.exe`、見出し「ターミナル — powershell.exe」 | US4-2、AC-064 |
| E281 | `target` と `.git` のあるワークスペースを開き、除外に `target` →［OK］→ 除外を空 →［OK］ | ツリーの probe で `target` が消え、戻すと現れる、`.git` は常に無い、ファイル名検索の一覧に `target` の下のファイルが無い／ある | US4-4、AC-018 後半 |
| E282 | E271〜E281 の後の状態（ダーク・Consolas・CRLF・powershell・除外 `target`、ターミナル 16）で起動し直す | すべて維持、設定ファイルが UTF-8 の文字として各値を含む | US4-5、AC-077 |
| E283 | ［既定に戻す］→［キャンセル］→ 起動し直す | 確認なし、既定値の表示（probe・画素）、ファイルに `[appearance]` が無い、起動し直しても既定値 | US5、AC-079 |
| E284 | 設定ファイルを読み取り専用にしてテーマ「ダーク」→［OK］→ 読み取り専用を外し、文字サイズ 12 →［OK］ | 1 回目：E-402（設定画面が親）→ OK → 設定画面が閉じる、配色はダーク、`unsaved`、エラーログに ERROR。2 回目：ファイルに dark と 12、`unsaved == false` | US6、AC-080 |

## 3. 測定：`ulide-perf settingsperf`（SP1〜SP6）

| ID | 内容 | 基準 | SC |
| -- | -- | -- | -- |
| SP1 | `settings::load` の時間（`ULIDE_PERF_READY` で起動時に QPC で測り probe に出す `settings_load_us`。全項目のファイル）× 20 起動 | 中央値 ≤ 3 ms | SC-003 |
| SP2 | `startup --runs 20`（設定ファイルなし・全項目あり、前のビルドと交互） | 中央値の差 ≤ +3 ms、≤ 100 ms | SC-003 |
| SP3 | `idle`（60 秒、前のビルドと交互） | PWS +0.2 MB 以内、CPU ≤ 0.1%、タイマーの発火 0 | SC-004 |
| SP4 | 設定画面を 1 回開閉（OS のコントロールの初期化。3 秒後の PWS を記録）→ さらに開閉 × 20（キャンセル）→ 10 秒待つ | 1 回目の後からの PWS の差 ≤ 0.5 MB、スレッド数が開く前と同じ（`first_open_mb` は記録だけ） | SC-005 |
| SP5 | テーマのライト ⇄ ダーク、エディタの文字サイズ 11 ⇄ 14 を各 10 回（［OK］の `BM_CLICK` を送った時刻 → 次の描き終わり（paint の終わりの QPC）） | p95 ≤ 100 ms、`full_invalidations` が 1 回ごとに +1 | SC-006 |
| SP6 | メニューの T を送った時刻 → 設定画面のウィンドウが見える × 10 | 中央値 ≤ 300 ms | SC-007 |

`latency --samples 100 --warm none`（前のビルドと交互、2 回の平均）で SC-008、`idle` の `exe_bytes` で SC-009。SC-010 は E2E の後に `%LOCALAPPDATA%\UltraLightIDE\` 以外の変更が無いこと（作業フォルダ・一時フォルダを除く）と、エラーログに値の文字列が無いことを確かめる。

## 4. 実装の注記（2026-12-03）

- **データ領域**：`e2e --only settings`・`settingsperf` は本物の `%LOCALAPPDATA%` を使わず、使い捨てのデータ領域を `LOCALAPPDATA` として渡す（他の群と同じ。IDE に新しい入口は作らない：A-007 のまま）。
  起動のたびにその中の `recovery\` を消す（前の起動の退避が残ると C-003 がフォーカスを取るため）。`settings_guard` は全コマンドの開始時に本物の設定を退避するが、
  **自分で退避したときだけ** `Drop` で戻し、退避の無い設定ファイルは消さない（入れ子・並行の実行で本物を消さないため）。
- **判定の制約**：E-401・E-402 の TaskDialog の文言は外から読めないので所有者と表示で判定する（文言は UI02・UI03）。E280 の見出しは子孫のプロセスで判定する。
  OS のテーマがダークの機械では、ライト・「OS に従う」の期待値を OS のモードから決める（`ULIDE_PERF_THEME` は使わない）。E275 の行の高さは 6 pt と 72 pt を通る直線から ±1.5 DIP。
- **SP2・SP3**：`startup`・`idle` を子プロセスとして呼ばず（入れ子の退避を避ける）、同じ数え方（`proc::launch` の READY までの時間、60 秒の PWS・CPU の標本）を settingsperf の中で行い、前のビルドと交互に測る。`idle` はタイマーの発火を出さないので SP3 の `timer_fires` は `null`。
- **SP5**：probe にエディタの描き終わりの QPC が無いので、［OK］の `BM_CLICK` から、エディタの左上の領域（260 × 160 DIP）の画素が 300 以上変わった最初の画面の取り込みまで（取り込み 1 回分を含む上限の値）。設定画面は IDE の右下へ動かして領域を隠さない。
- **SP4**：1 回目の開閉の後を起点にする（§3 の表。SC-005 の改定：利用者の判断 2026-12-03）。
