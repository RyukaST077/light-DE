# Contract: ulide-perf（この単位の最小版）のコマンドライン

配布物に含めない開発用ツール（M-037 の部分集合。完全版は単位 #15）。`crates/perf`、bin 名 `ulide-perf`。
対象は Release ビルドの `target\release\ulide.exe`（`--exe` で変更可）。出力は標準出力への 1 行 JSON（手書き。依存なし）と、人が読む要約を標準エラーへ。
測定中はマウス・キーボードに触らない。終了コード：0＝全項目合格、1＝不合格あり、2＝測定できなかった（起動しない・イベントが来ない等）。

## `ulide-perf startup [--runs 20] [--rammap <path>] [--exe <path>]`

1. 名前付きイベント `ulide-perf-<pid>-<n>` を作り、環境変数 `ULIDE_PERF_READY` に入れて IDE を `CreateProcessW`。直前の QPC を t0。
2. イベントを最大 10 秒待ち、受けた QPC を t1。値＝t1 − t0（ms）。
3. `WM_CLOSE` を送って終了を待つ（最大 5 秒、超えたら `TerminateProcess` して失敗に数える）。
4. `--rammap` があれば、各回の前に `<path> -Et` を実行してスタンバイリストを空にする（コールド。管理者権限が必要。Phase 0 の measure.ps1 と同じ）。無ければウォーム。

出力：`{"kind":"startup","mode":"cold|warm","runs":N,"median_ms":..,"p95_ms":..,"max_ms":..,"failures":k,"budget_ms":100,"pass":true|false}`
（p95 は最近傍順位法：順位＝ceil(0.95n)、M-58。合否は mode=cold のときだけ NFR-001 で判定し、warm は `"pass":null`）

## `ulide-perf idle [--exe <path>]`

1. startup と同じ方法で起動し、READY を待つ。
2. 10 秒待ってから 60 秒間、1 秒ごとに `GetProcessMemoryInfo`（`PROCESS_MEMORY_COUNTERS_EX2`）の `PrivateWorkingSetSize` と `PrivateUsage`、`GetProcessTimes` を取る（ASM-081）。
3. 子プロセス（Toolhelp スナップショットで親 PID が IDE）の数を数える。
4. 終了させる。

出力：`{"kind":"idle","pws_max_mb":..,"commit_max_mb":..,"cpu_avg_pct":..,"cpu_core_pct":..,"logical_cpus":N,"children":0,"pass":{"pws":..,"cpu":..,"children":..}}`
（`cpu_avg_pct` は NFR-004 どおり全論理 CPU 容量に対する平均。`cpu_core_pct` は 1 コア基準の参考値）
（基準：PWS ≤ 30 MB、CPU ≤ 0.1%、children = 0）

## `ulide-perf e2e [--exe <path>] [--shots <dir>]`

IDE を起動し、ウィンドウを探して前面に置き、クライアント領域の画面座標と DPI を求める。各ステップで `SendInput` → 300 ms 待つ → 画面を取り込み（`GetDC(NULL)`＋`BitBlt`＋`GetDIBits`）→ 画素で判定。座標はレイアウト（data-model §2）と DPI から求める。テーマの色（ライト／ダーク）は IDE と同じ方法（AppsUseLightTheme）で決める。

| ステップ | 操作 | 判定（画素） | 対応 |
| -- | -- | -- | -- |
| E01 | 起動直後 | メニューバー（y=13）・ツリー（x=120, 本体中央）・ステータスバー（y=下端−12）が `chrome_bg`、エディタ中央が `bg`、ターミナル領域（本体下部 15% の位置）が `bg`（ターミナル無し）。子プロセス 0 | AC-001、SC-005 |
| E02 | Ctrl+B | x=120 が `bg`（ツリーが消えエディタが広がる） | AC-002 |
| E03 | Ctrl+B | x=120 が `chrome_bg`（ツリーが戻る）、ツリーの右端（x=240+2 付近の分割線）が元の位置 | AC-002 |
| E04 | Ctrl+@（VK_OEM_3 が JIS の '@' キーでない 101 配列では、IME が半角/全角に変換して届かないため［表示］→［ターミナル(M)］で代替：ASSUMPTION A-028） | 本体の下から 30% 付近にターミナル見出し（`chrome_bg`）が現れる。フォーカス枠（`focus_border`）がターミナル領域にある | FR-015、A-011 |
| E05 | Ctrl+@（E04 と同じ代替） | ターミナル見出しの位置が `bg` に戻る | FR-015 |
| E06 | F6（ツリーへ）→ Ctrl+Shift+→ ×2 | 分割線の x が +32 DIP 移動 | FR-017、SC-006 |
| E07 | 分割線をマウスでドラッグ（+80 DIP） | 分割線の x が +80 DIP 移動、エディタの左端も同じだけ移動 | FR-016、AC-002 |
| E08 | F6 を 2 回 | フォーカス枠がツリー → エディタ → ツリー（ターミナル非表示時）と巡回 | FR-026 |
| E09 | Alt（押下→離し） | メニューバーの見出しに下線（`chrome_fg` の 1 px 線）が出る | FR-024 |
| E10 | Esc → Alt+V → ↓（Enter で「ファイルツリー」を選ぶ） | ポップアップが表示される（見出しの下の矩形が `chrome_bg` 系）→ 選択後にツリーが消える | FR-023〜025 |
| E11 | Alt+F → 「保存」行の文字色 | 無効項目の文字色（`line_number`）の画素がある | FR-025 |
| E12 | Ctrl+N、Ctrl+S、Ctrl+P（後続単位のコマンド） | 画面が変化しない（取り込み前後で同一）、ダイアログが出ない（IDE のプロセスにトップレベルウィンドウが 1 つ） | FR-027 |
| E13 | Alt+F4 | 5 秒以内にプロセスが終了、子プロセス無し | FR-011 |

出力：`{"kind":"e2e","steps":[{"id":"E01","pass":true,"detail":"..."},...],"pass":true|false}`

- 画素の判定は ±8（各色成分）の許容で比較する（ClearType のにじみを避け、文字の無い位置を選ぶ）。
- `--shots` があれば各ステップの取り込み画像を BMP で保存する（コミットしない）。
