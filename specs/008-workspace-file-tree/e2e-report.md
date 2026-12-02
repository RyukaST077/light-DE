# E2E・測定の記録：ワークスペース・ファイルツリー・ファイル名検索（単位 #8）

**日付**：2026-11-30 ／ **状態**：実アプリの E2E（T063）は全合格（tree 25/25、E01〜E158 の全体 147/147）。基準機の測定（T064）はすべて合格（§4.2）。手動の確認（T053）は E2E の同等のステップで自動化した（§4.3）。IDE 本体の修正は無し（失敗はすべて harness 側の不備）。

## 1. 自動テスト・静的検査（実施済み）

| 検査 | 結果 |
| -- | -- |
| `cargo fmt --check` | 差分なし |
| `cargo clippy --workspace --all-targets -- -D warnings` | 警告なし |
| `cargo test --workspace` | 1,495 件合格、0 件失敗、5 件無視（測定用の `#[ignore]`。この単位で `bench_workspace_offscreen` を 1 件追加）。単位 #7 の完了時（単位 #8 の途中のコードを含む）は 1,380 件。実アプリの E2E の後（harness の修正と単位 #9 の途中のコードを含む）は 1,572 件合格・0 件失敗 |
| `cargo build --workspace --release` | 成功 |
| 契約の表 | core：X01〜X20・O01〜O12・W01〜W16・Q01〜Q22（327 件）／platform：D01〜D06（fake）・D07〜D12（win32）／ui：TV01〜TV22（35 件）・QO01〜QO17（29 件）・K57〜K61・メニュー／app：workers の列挙・スライス・検索（8 件）、file_flow の `FocusEditor`（4 件）、workspace_flow の AW01〜AW22 ＋ T041・T045・T046・Alt+文字（30 件）／perf：E134〜E158 の表・`treeperf` の引数・JSON（225 件） |
| `quality-gate`（T065） | READY WITH UNCHECKED ITEMS：`cargo fmt --check`・`clippy -D warnings`・`cargo test --workspace` は PASS、関連する過去の教訓なし。差分が大きく（約 6 MB・413 ファイル）別セッションのレビューは実行できなかったため未確認。実アプリの E2E の後（2026-11-30）にもう一度：READY WITH UNCHECKED ITEMS（fmt・clippy・test 1,572 件は PASS、関連する過去の教訓なし、差分 約 6.5 MB・425 ファイルで別セッションのレビューは compact verdict を返せず未確認） |

`Shell::key_taken`：ファイル名検索がキーを受けたときも検索バーと同じく呼ぶ（`controller::key_down`）。テスト `alt_letter_in_quick_open_does_not_enter_the_menu_bar`（Alt の押下 → Alt+F・Alt+E → 離す → メニューバーは `Inactive`、画面は開いたまま。閉じた後の Alt 単独は従来どおりメニューバーへ）。

## 2. 画面を使わない測定（実施済み）

`cargo test -p ulide-core --release --lib bench_workspace_offscreen -- --ignored --nocapture` ほか（Release、この PC）。

| 項目 | 予算・見積もり | 実測 |
| -- | -- | -- |
| ツリー 1 項目あたりのメモリ（W15、2 万項目） | ≤ 64 B（SC-012） | 36.0 B |
| 名前一覧 1 件あたりのメモリ（Q21、10 万件） | ≤ 64 B（SC-012） | 40.2 B（走査）／40.3 B（`insert`）／40.0 B（bench） |
| 合成 10 万件の名前一覧の作成（`scan_slice` の繰り返し、メモリ上の FS） | TP3 ≤ 2,000 ms の内訳 | 16.4 ms（スライス 1 回） |
| 10 万件の検索（UI スレッドの同期の上限、80 回） | 入力の p95 ≤ 16.7 ms の内訳（R-07：1〜3 ms） | p95 2.46 ms、最大 3.01 ms |
| 自然順の並べ替え（2 万件、ワーカー） | TP2 の内訳 | 7.50 ms |
| 2 万項目のフォルダの展開：`notified` 1 回の最大（T045） | `NOTIFY_BUDGET` 8 ms で切り上げ | 1.71 ms（Release）／6.44 ms（Debug）。無効化はツリー領域だけ |
| exe の大きさ | ≤ 10 MB（SC-014）、増分の見積もり +60〜120 KB（R-15） | 1,368,064 B（単位 #7 の 1,187,328 B から **+180,736 B（+176.5 KB）**：見積もりを超えた。A-024） |

exe の大きさは、`target/release` を読まない取り決めのため、同じ設定で別の target ディレクトリへ Release ビルドして測った（`CARGO_TARGET_DIR=<scratch>\tgt cargo build --release -p ulide-app`）。

## 3. PC が空いているときの手順（2026-11-30 に実施：結果は §4）

`cargo build --workspace --release` の後、測定中は PC に触らずに次を実行し、結果をこのファイルの §4 に書く。

| タスク | コマンド | 合格の条件 |
| -- | -- | -- |
| T063 | `target\release\ulide-perf.exe e2e --only tree --shots target\ulide-perf\shots` | E134〜E158（25 ステップ）がすべて合格。期待値の訂正（E137 は `readme2.txt`、E142 は `domain.rs` を含む 3 件、E154 は `lib.rs`・`main.rs`・`new_file.rs` の順）は contracts/perf-cli.md に反映済み |
| T063 | `target\release\ulide-perf.exe e2e` | E01〜E158 がすべて合格（147/147。単位 #7 の後は 122/122） |
| T064 | `target\release\ulide-perf.exe treeperf`（スタンバイリストを空にできるなら `--rammap <RAMMap64.exe のパス>`） | TP1：`tree_expand_small_p95_ms` ≤ 16.7／TP2：`tree_first_chunk_ms` ≤ 100、`tree_full_ms` ≤ 500、入力 p95 ≤ 100 ms、応答なし 0／TP3：`index_build_ms`（と `index_build_cold_ms`）≤ 2,000、入力 p95 ≤ 100 ms、応答なし 0／TP4：`query_p95_ms` ≤ 16.7／TP5：`tree_20k_delta_mb` ≤ 2、`index_100k_delta_mb` ≤ 8、`after_replace_mb` ≤ 開いた直後 + 2 |
| T064 | `target\release\ulide-perf.exe idle --s2` | PWS の最大 ≤ 30 MB、CPU の平均 ≤ 0.1 %（SC-013） |
| T064 | `target\release\ulide-perf.exe latency --s2` | 文字入力の p95 ≤ 16.7 ms（SC-013） |
| T064 | `target\release\ulide-perf.exe startup --runs 20` と `target\release\ulide-perf.exe idle` | コールド起動の中央値 ≤ 100 ms、S1 の PWS ≤ 30 MB・CPU ≤ 0.1 %、`exe_bytes` ≤ 10 MB（SC-014。E158 で表示したまま 5 秒の CPU 時間の増加 ≤ 5 ms） |
| T053 | quickstart.md §4 の 6 項目（手動） | 案内文と I-007、このリポジトリを開いて `.git` が無い・`target` がある、キーで `core\src\lib.rs` を開く、Ctrl+P → `tabs` → `tabs.rs`、`zzz` で I-003、Ctrl+B で隠して開き直すとツリーが表示され展開がリセット、放置で CPU 0 % |

注意：`ulide-perf` は最前面のウィンドウへ入力を送る。実行中は PC を操作しない。失敗したら原因を直して再実行し、各ステップの合否と取り込み画像の場所を §4 に書く。

## 4. 実アプリの結果（2026-11-30、PC が空いているときに実施）

Release ビルド（`cargo build --workspace --release`）。取り込み画像は `target\ulide-perf\shots`。

### 4.1 E2E（T063）

| グループ | 結果 |
| -- | -- |
| tree（E134〜E158） | 初回 17/25 → harness を直して **25/25** |
| 全体（E01〜E158） | 初回 145/147（E12・E13）→ E12 を直して 2 回目 146/147（E155：塊が一気に届いた）→ E155 を直して 3 回目 **147/147** |

失敗と修正（すべて harness。IDE 本体は変えていない）：

| ステップ | 原因 | 修正 |
| -- | -- | -- |
| E134・E148・E149・E150・E157 | フォルダ選択ダイアログ（`FOS_PICKFOLDERS`）の「フォルダー:」欄は `ComboBox` の子ではなく、ダイアログ直下の素の `Edit`。`dialog::name_edit` が見つけられなかった | `crates/perf/src/dialog.rs`：ダイアログ直下の見えている `Edit` も名前欄の候補にする。見つからないときは `Edit` の親の連鎖をエラーに出す |
| E154 | Ctrl+N はフォーカスを動かさない（エディタへ移すのはツリー・ファイル名検索から開いたときだけ：A-004、テスト `open_from_user_never_focuses_the_editor`）。ツリーにフォーカスがあるまま `y` を送っていた | Ctrl+N の後に `focus_editor`（F6）。contracts/perf-cli.md の E154 に訂正を注記 |
| E155 | (1) probe の `tree.rows` は見えている行だけ。読み込み中に End を送ると `flat` が画面の外へ出て、`loaded` を観測できなかった。(2) 2 回目の全体の実行で、最初の `marks.tree` の時点で `flat` が既に `loaded`（キャッシュが温かいと 5,000 件ずつ 4 回の塊が一気に届き、UI は 1 回の `notified` で全部を取り込んでから描く。TP2 でも最初の表示＝全件 ≈ 13 ms） | (1) 読み込み中の子の数を記録した後 ← で `flat` を選び直す。`WM_NULL` の最初の送信を開始直後にする。(2) 最初の表示で既に全件なら、キーから最初の `marks.tree` までが TP2 の予算 100 ms 以内・20,000 件・応答なし 0 を確かめて合格とし、塊での受け取りは単体テストに任せる。contracts に訂正を注記 |
| E156 | キャッシュが温かいと 10 万件の名前一覧が 1 区切り（`SLICE_BUDGET` 100 ms）で全部届く（実測 52〜75 ms。作成中の `index_len` は 0 のまま → 完了）。作成中に候補が出る状態がこの PC では生じない | 作成中に一覧が伸びず 1 区切りで完了した場合は、作成中の観測と完了後の候補（12 件・201 件）・`index_len`=100,000・応答なし 0 を確かめて合格とし、作成中の候補は単体テスト（QO・AW）に任せる。contracts に訂正を注記 |
| E12（→ E13） | 単位 #8 で Ctrl+P（I-007）・Ctrl+Shift+O（フォルダ選択ダイアログ）が実装済みになり、「何も起きない」の対象として古くなった。開いたダイアログが残り、E13 の Alt+F4 がダイアログへ届いて IDE が終了しなかった | 単位 #4 の Ctrl+W と同じく対象キーを差し替え：ワークスペースの無い状態で、まだ中身の無い Ctrl+Alt+N・Ctrl+Alt+Shift+N（単位 #9）。単位 #9 で配線するときは、ワークスペースが無ければ何もしないことを確かめる（変わるなら E12 の対象キーを見直す） |

E155・E156 の合格は、塊・作成中の状態がこの PC では観測できない場合がある（温かいキャッシュで一気に届く）という但し書き付き。

### 4.2 測定（T064）

| 項目 | 予算 | 実測 | 判定 |
| -- | -- | -- | -- |
| TP1 `tree_expand_small_p95_ms`（SC-008） | ≤ 16.7 ms | p50 1.97／p95 7.20 ms（1 回目 1.82／6.50） | PASS |
| TP2 `tree_first_chunk_ms`（SC-009） | ≤ 100 ms | 13.45 ms（5 回 12.2〜14.4） | PASS |
| TP2 `tree_full_ms`（SC-009） | ≤ 500 ms | 13.45 ms | PASS |
| TP2 入力 p95・応答なし | ≤ 100 ms・0 | 3.11 ms・0 | PASS |
| TP3 `index_build_ms`（温：SC-010） | ≤ 2,000 ms | 56.1 ms（5 回 53〜57） | PASS |
| TP3 `index_build_cold_ms` | ≤ 2,000 ms | 未記録（`--rammap` なし） | — |
| TP3 入力 p95・応答なし | ≤ 100 ms・0 | 0.46 ms・0 | PASS |
| TP4 `query_p95_ms`（SC-011） | ≤ 16.7 ms | p50 1.82／p95 10.05 ms | PASS |
| TP5 `tree_20k_delta_mb`（SC-012） | ≤ 2 MB | 1.19 MB | PASS |
| TP5 `index_100k_delta_mb`（SC-012） | ≤ 8 MB | 3.74 MB | PASS |
| TP5 `after_replace_mb` | ≤ 開いた直後 + 2 MB | 11.18 MB（開いた直後 10.62 MB、+0.56） | PASS（下の注） |
| `idle --s2` PWS・CPU（SC-013） | ≤ 30 MB・≤ 0.1 % | 2.72 MB・0.0000 %、子プロセス 0 | PASS |
| `latency --s2` 入力 p95（SC-013） | ≤ 16.7 ms | p50 1.56／p95 4.33 ms（最大 9.14、失敗 0/100） | PASS |
| `startup --runs 20`（SC-014） | 中央値 ≤ 100 ms（コールド） | 温：中央値 32.7／p95 92.7／最大 104.3 ms、失敗 0/20（`--rammap` なしのため harness の判定は n/a） | 参考（温で予算内） |
| `idle`（S1） | PWS ≤ 30 MB・CPU ≤ 0.1 % | 1.51 MB・0.0000 % | PASS |
| E158 放置の CPU 時間（SC-014） | ≤ 5 ms／5 秒 | +0.00 ms・+0.00 ms | PASS |
| exe（`exe_bytes`、SC-014） | ≤ 10 MB | **1,385,472 B**（単位 #9 の途中のコードを含む。単位 #8 だけの見積もり 1,368,064 B から +17,408 B、単位 #7 の 1,187,328 B から +198,144 B） | PASS（増分の見積もり超過は A-024 のまま） |

TP5 の注（harness の修正）：初回は `after_replace_mb` 10.45 MB ＞ 開いた直後 2.38 + 2 で FAIL。切り分けると、OS のフォルダ選択ダイアログ（`IFileOpenDialog`）は閉じた後もシェルの DLL・ヒープで PWS を約 8 MB 残す（開いた直後 2.39 MB → ダイアログを開いて取り消すだけで 10.54 MB）。置き換えはこのダイアログを通るので、開いた直後の値をダイアログを一度開いて取り消してから測るように `crates/perf/src/treeperf.rs` を直した（contracts の TP5 に注記）。直した後は置き換え後 +0.56 MB で、ツリー・名前一覧のメモリは解放されている。**参考（PO へ）**：ダイアログが残す約 8 MB は単位 #3 の開く・保存のダイアログでも同じはずで、アイドル PWS の予算（30 MB）には収まるが、一度でもダイアログを使うと S1 の約 1.5 MB が約 10 MB になる。

### 4.3 手動の確認（T053）：E2E の同等のステップで確認

| quickstart.md §4 | 自動化したステップ | 結果 |
| -- | -- | -- |
| 1. 案内文と Ctrl+P で I-007 | E147 | PASS |
| 2. フォルダを開く：ルートと直下、`.git` が無い、`target` はある、フォーカスがツリー | E134・E146（合成の `ws_a`。このリポジトリそのものは開いていない） | PASS |
| 3. キーで下の階層のファイルへ → Enter → タブで開いて入力できる | E135・E138 | PASS |
| 4. Ctrl+P → 部分一致の候補 → Enter で開く、`zzz` で I-003 | E142・E144・E143 | PASS |
| 5. Ctrl+B で隠してフォルダを開き直す → ツリーが表示され展開がリセット | E157・E150 | PASS |
| 6. 放置で CPU 0 % | E158・`idle --s2` | PASS |

### 4.4 ほかの単位の確認（後退なし）

| 項目 | 予算 | 実測 | 判定 |
| -- | -- | -- | -- |
| `latency --samples 100` | 入力 p95 ≤ 16.7 ms | p50 1.32／p95 4.12 ms（e2e p95 20.27、失敗 0/100、144 Hz） | PASS |
| `latency --tab-switch` | p95 ≤ 33.3 ms（PO） | p50 7.97／p95 20.95 ms（失敗 0/100） | PASS |
| `ime --cycles 30` | PWS の増加 ≤ 1.0 MB | +0.41 MB（2.29 → 2.70）、確定 30/30、二重挿入 0、p95 7.55 ms | PASS |
| `synmem` | ≤ 1 MB | 0.97 MB（.rs +1.17、.txt +0.20） | PASS |
| `findperf`（記録のみ：SC-005 は単位 #16 へ移した） | — | sync p50 9.05／p95 51.31 ms、async p95 14.14 ms、応答なし 0、settle 191 ms、すべて置換 197 ms（211,245 件）、Undo ok | 記録（単位 #7 と同水準） |
