# E2E・性能の記録：003-file-open-save

## 遅延ロードの確認（T003、R-09）

- `crates/app/build.rs` に `/DELAYLOAD:ole32.dll`・`shell32.dll`・`comctl32.dll`・`bcrypt.dll` と `delayimp.lib` を追加。
- `dumpbin /dependents target/release/ulide.exe`（VS 2022 の MSVC 14.44.35207）：通常の依存は api-ms-win-core-synch・kernel32・advapi32・dwrite・oleaut32・user32・bcryptprimitives・api-ms-win-shcore-scaling・dwmapi・ntdll・gdi32 だけ。**ole32・comctl32・shell32・bcrypt は「delay load dependencies」の側だけ**。
- windows crate の raw-dylib でも `/DELAYLOAD` が効いたため、A-014（`LoadLibraryExW`＋`GetProcAddress`）は使わない（ASSUMPTION A-017）。単位 #2 まで通常インポートだった ole32（`CoCreateFreeThreadedMarshaler`）も遅延側へ移った。

## 条件

| 項目 | 内容 |
| -- | -- |
| 日時 | 2026-11-28 15:40〜18:30（JST） |
| 機器 | 単位 #1・#2 と同じ開発機（Intel Core i5-12400、12 論理 CPU、RAM 32 GB）、Windows 11 Home 10.0.26200.9974、144 Hz、96 DPI、ダーク。**基準機 DEP-001 ではない** |
| ビルド | `cargo build --release --workspace`（Rust 1.100.0、fat LTO、codegen-units 1、strip、CRT 静的リンク） |
| 道具 | `ulide-perf`（SendInput ＋ 画面取り込み ＋ EditorProbe ＋ ファイルのハッシュ。contracts/perf-cli.md） |
| 注意 | 利用者が同じ PC を使用中の可能性がある状態で測定した |

## 静的検査・単体テスト（T069）

| 項目 | 結果 |
| -- | -- |
| `cargo test --workspace` | **646 件合格・0 件失敗・1 件無視**（2026-11-29 の再実行。core 104：L01〜L20・N01〜N12・P01〜P05 ほか、platform 13、platform-win32 117：S01〜S17・実ファイルの統合テスト、app 108＋no_exec 3：F01〜F24 ほか、ui 133＋結合 70、perf 98）。無視の 1 件はシンボリックリンク経由の保存（作成に権限 1314 が要る） |
| `cargo clippy --workspace --all-targets -- -D warnings` | 警告 0 |
| `cargo fmt --all --check` | 差分なし |
| `cargo tree -p ulide-core -e normal` | ropey 1.6.1（smallvec・str_indices）、ulide-platform、unicode-segmentation 1.13.3。`windows` を含まない |
| exe サイズ | 946,176 バイト（単位 #2：666,624。**+279,552 バイト**。plan の見込み +60〜120 KB を超える。NFR-003 ≤ 10 MB は合格） |

## E2E（`ulide-perf e2e`、E01〜E59 全部、T071・T073〜T075・T077・T080）

結果：**48/48 合格、終了コード 0**（単位 #1 の E01〜E13、単位 #2 の E20〜E34 に後退なし）

| ID | 結果 | 判定の内容（抜粋） |
| -- | -- | -- |
| E40 | PASS | Ctrl+N → 「無題-2」、dirty false、len 0（AC-021） |
| E41 | PASS | 「a」Enter「b」→ Ctrl+S → 保存先 → `new1.txt` ＝ `a\nb`、タイトルに ● なし（AC-040、AC-047） |
| E42 | PASS | `utf8_ja.txt` を開く → probe のハッシュ一致、1 行目に fg の画素（AC-022） |
| E43 | PASS | 編集でタイトル「utf8_ja.txt● — …」→ Ctrl+S で期待のバイト列（AC-040、FR-027〜029） |
| E44 | PASS | 別名保存で `copy.txt`、元のファイルは不変（AC-041） |
| E45 | PASS | 同名への別名保存 → C-005 → Esc で不変、Alt+O で上書き（AC-042） |
| E46 | PASS | Shift_JIS・.exe → E-101（InvalidEncoding）、ハッシュ不変、子プロセス 0（AC-023、AC-081） |
| E47 | PASS | 0 バイト → len 0、UTF-8（AC-024） |
| E48 | PASS | 50,000,000 バイトは開く、50,000,001 バイトは E-102（AC-025） |
| E49 | PASS | 読み取り拒否 → E-103/PermissionDenied、共有 0 のロック → E-103/Locked（AC-026） |
| E50 | PASS | 読み取り専用：編集を拒否して I-006、Ctrl+S で保存ダイアログ、別名保存で ro 解除・元は不変（AC-027） |
| E51〜E54 | PASS | BOM・BOM なし・CRLF・混在：BOM と既存の改行を維持、追加の改行は LF、`混在 (LF)`、編集なしの保存でバイト列が完全一致（AC-045、AC-046、AC-048、SC-006） |
| E55 | PASS | 作成権限の無いフォルダ → E-104/PermissionDenied、dirty のまま、ハッシュ不変（AC-043） |
| E56 | PASS | 外部変更 → C-006 → Esc で外部の内容のまま、Alt+O で IDE の内容（A-004） |
| E57 | PASS | 未保存で開く → C-004 → Esc で不変、Alt+N で置き換え（A-001、A-008） |
| E58 | PASS | `build.rs` を表示、IDE の子プロセス 0、新しい cmd.exe なし（AC-081、SC-008） |
| E59 | PASS | Ctrl+O → Esc で何も変わらない（FR-003） |

途中の経過：最初の実行では perf 側のファイル選択ダイアログの操作（キー入力のパスがオートコンプリートで崩れる）、読み取り拒否のファイルを OS のダイアログが自分の警告で止める、全体実行で最初の probe が遅れる、の 3 点で失敗した。前 2 点は A-025（`WM_SETTEXT`＋IDOK）・A-023（`FOS_NOVALIDATE`）・A-024（`(RD)`）で、最後は最初の probe を最大 5 秒待つようにして解消。

## 10 MB を開く（NFR-007、AC-092、SC-001、T072）

```json
{"kind":"open","file_bytes":10000000,"runs":20,"open_ms":{"p50":17.16,"p95":19.72,"max":21.33},"failures":0,"budget_ms":500,"pass":true}
```

中央値 **17.2 ms ≤ 500 ms：合格**（ウォーム。Phase 0 の 22.2 ms と同程度）。

## 50 MB の読み込み中の入力遅延（NFR-009、AC-094 のファイル部分、SC-002、T078）

```json
{"kind":"latency_during_open","file_bytes":50000000,"samples":100,"input_latency_ms":{"p50":0.89,"p95":2.74,"max":29.04},"hung":false,"launches":14,"budget_ms":100,"pass":true}
```

p95 **2.74 ms ≤ 100 ms、「応答なし」0：合格**。

## 保存中の強制終了（AC-044、SC-004、T076）：合格（PO 判断 2026-11-29 の後）

### 経緯（2026-11-28、設計どおりの `ReplaceFileW`）

```json
{"kind":"savekill","runs":20,"before":7,"after":12,"corrupt":1,"errors":0,"leftover_tmp":8,"pass":false}
```

- 追加の 120 回：corrupt 5。5 回とも「保存先の名前が無く、`.bak-*`＝保存前、`.tmp-*`＝保存後」。`ReplaceFileW` が内部で「元→バックアップ名」「一時→元の名前」の 2 回の名前変更を行い、その間に強制終了すると名前が無くなる。
- 試験：バックアップ名なしの `ReplaceFileW` は 120 回中 2 回で保存先が無くなり保存前の内容も残らない。`MoveFileExW(MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH)` は 120 回中 0 回。
- 設計書の手順を変える判断として PO に上げた（BLOCKED）。

### PO 判断 2026-11-29 の後（`MoveFileExW` の単一の名前変更 ＋ 作成日時・属性・DACL を置換の前に写す：A-026、A-027）

```json
{"kind":"savekill","runs":120,"before":33,"after":87,"corrupt":0,"errors":0,"leftover_tmp":19,"pass":true}
{"kind":"savekill","runs":20,"before":3,"after":17,"corrupt":0,"errors":0,"leftover_tmp":2,"pass":true}
```

- **corrupt 0（120 回＋20 回）：合格**。もう 1 回の 120 回（同じビルド）も corrupt 0（ただし 1 回目の起動で perf の「k」の入力が二重に届き、保存の前に測定エラー 1 件。保存の結果ではない）。
- 残ったのは書き込み途中で止めた `*.tmp-*` だけ（IF-009 §5 で利用者のファイルとして扱う）。`*.bak-*` は作られない。

## 後退の確認（NFR-001〜005、SC-007、T079）

```json
{"kind":"startup","mode":"warm","runs":20,"median_ms":29.99,"p95_ms":79.99,"max_ms":90.02,"failures":0,"budget_ms":100,"pass":null}
{"kind":"idle","pws_max_mb":1.50,"commit_max_mb":2.13,"cpu_avg_pct":0.00,"cpu_core_pct":0.00,"logical_cpus":12,"children":0,"exe_bytes":946176,"pass":{"pws":true,"cpu":true,"children":true}}
{"kind":"latency","samples":100,"lines":1000,"input_latency_ms":{"p50":1.66,"p95":4.13,"max":5.54},"input_latency_e2e_ms":{"p50":11.93,"p95":19.70},"breakdown_ms":{"send_to_recv_p95":8.39,"done_to_present_p95":12.30},"failures":0,"refresh_hz":144,"dpi":96,"budget_ms":16.7,"pass":true}
```

| 項目 | 結果 | 基準 | 判定 |
| -- | -- | -- | -- |
| 起動（ウォーム中央値） | 30.0 ms | — | 参考（単位 #2 と同程度） |
| 起動（コールド、NFR-001） | **未測定** | ≤ 100 ms | 単位 #1・#2 と同じく管理者権限・RAMMap なし |
| アイドル PWS（NFR-002） | 1.5 MB | ≤ 30 MB | 合格 |
| アイドル CPU（NFR-004） | 0.00% | ≤ 0.1% | 合格。起動直後のワーカーは作られない（`Workers` は最初の依頼で作る。controller のテストで確認） |
| exe（NFR-003） | 946,176 バイト | ≤ 10 MB | 合格 |
| 入力遅延 p95（NFR-005） | 4.13 ms | ≤ 16.7 ms | 合格 |

## 手動確認（T033・T045・T070）

- quickstart §1（ビルド・静的検査）・§2（遅延ロード）を実行。§8 の目視の内容（UTF-8／LF の表示、● 未保存、I-006）は E42・E43・E50 で自動確認した。
- 長いパス（260 文字以上）は platform-win32 の統合テスト（260 文字を超えるパスの往復）で確認。**実アプリでの長いパス・ネットワーク上のフォルダ・ライトテーマのステータスバーは未確認**。

## quality-gate

（下の「再判定（2026-11-29）」を参照）

### 1 回目（2026-11-28）

判定 **NOT READY**：AC-044 の savekill が不合格（PO 判断待ち）。fmt・clippy・test・release は PASS。

### 再判定（2026-11-29、PO 判断 2026-11-29 の反映後）

判定：**READY WITH UNCHECKED ITEMS**

- 関係する教訓：0 件（NO_RELEVANT_LESSONS）。
- fork レビュー：差分が約 3.3 MB（単位 #1〜#3 と他単位の文書がどれも未コミット）で有効な判定を返さず（`QUALITY_GATE_FORK_ERROR`）。**差分全体のコードレビューは未実施**。置換の変更（`fs/atomic.rs`・`fs/win32_steps.rs`）だけはその場で読んで確認した。
- compact-check：`cargo fmt --all --check` PASS、`cargo clippy --workspace --all-targets -- -D warnings` PASS、`cargo test --workspace` PASS（646 件）、`cargo build --release --workspace` PASS。
- 実アプリ：`ulide-perf e2e`（E01〜E59）48/48 PASS、`savekill --runs 120` corrupt 0・`--runs 20` corrupt 0。
- `idle`（2026-11-29）：PWS 2.42〜2.48 MB、CPU 0.00〜0.01%、exe 944,128 バイト（いずれも合格。前日の 1.50 MB より約 0.9 MB 多いが、置換の変更はアイドル時に動かないため環境の差と見ている。未切り分け）。
