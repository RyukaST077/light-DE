# Phase 0 計測用プロトタイプ（phase0-probe）

製品コードではない。ADR-002/003 の技術選定（Win32 直接 ＋ Direct2D/DirectWrite）で、
性能予算 NFR-001〜004 に収まる見込みがあるかを **最初に** 確かめるための使い捨てプログラム。
特に TBD-001（GPU 描画か CPU 描画か）と RSK-102（GPU ドライバー DLL のメモリ消費）を判断する材料を取る。

## 何をするプログラムか

Win32 のウィンドウを 1 枚作り、エディタ 1 画面分のテキスト（行番号付きの Rust コード）を描画するだけ。
入力・ファイル操作・ツリー等はない。製品の「空の起動状態（S1）」の下限に相当する。

| 引数 | 値 | 意味 |
| -- | -- | -- |
| `--render` | `d2d-hw`（既定） | Direct2D の HWND レンダーターゲット、GPU（ハードウェア）描画 |
| | `d2d-sw` | 同、CPU（ソフトウェア）描画 |
| | `gdi` | 比較用の基準線。GDI の TextOutW（ADR-003 案B 相当） |
| | `dwrite-gdi` | DirectWrite で整形し、`IDWriteBitmapRenderTarget`（GDI のメモリ DC）に描いて BitBlt。D2D/D3D を使わない。カラー絵文字は `TranslateColorGlyphRun`（COLR の層）で描く（第 2 回で追加） |
| `--content` | `empty` | 行番号 1 つだけ |
| | `code` | ASCII の Rust コード 80 行（表示範囲だけ描画） |
| | `mixed`（既定） | `code` ＋ 日本語・カラー絵文字・結合文字（フォントフォールバックが起きる） |
| | `jp` | `code` ＋ 日本語・半角カナ・結合文字のみ（カラーフォントを使わない） |
| | `emoji` | `code` ＋ カラー絵文字のみ（日本語フォントを使わない） |
| `--show` | `normal`（既定） | 作成 → ShowWindow（SW_SHOW）→ UpdateWindow で最初の描画（第 1 回と同じ） |
| | `prerender` | ShowWindow の前にレンダーターゲットを作る。dwrite-gdi は 1 枚目をメモリ DC に描き終えてから表示する（M-38） |
| | `notransition` | `DWMWA_TRANSITIONS_FORCEDISABLED` を設定してから表示する |
| | `lateactivate` | SW_SHOWNA で表示し、最初の 1 枚の後に SetForegroundWindow でアクティブにする |
| | `noactivate` | SW_SHOWNA で表示し、アクティブにしない（診断用。製品では使えない） |
| | （組み合わせ） | `prerender+lateactivate` のように `+` でつなぐ |
| `--trace` | | ShowWindow 中に処理したメッセージ（番号・入れ子の深さ・開始・所要時間）を JSON に含める |
| `--scale` | `150` など | 表示スケール（%）を擬似的に指定する（dwrite-gdi のみ。高 DPI の見え方の確認用） |
| `--surface` | `3840x2160` など | dwrite-gdi のメモリ DC の大きさ（4K で最大化したときのメモリの再現） |
| `--band` | `128` など | dwrite-gdi を帯状に描く（帯の高さ px）。表示前の 1 枚目を転送した後、画面 1 枚分のメモリ DC を解放する |
| `--decor` | | 現在行・選択範囲・検索の一致・キャレット・変換中の下線を、不透明色で描く |
| `--input-log <path>` | | キー入力を受け付け（dwrite-gdi のみ）、WM_CHAR の受信と転送完了の QPC 時刻を終了時に書く |
| `--ime` | | IMM32 で日本語 IME の入力を受け付ける（dwrite-gdi のみ。M-023 の試作）。`--input-log` があれば IME のイベントと時刻も書く |
| `--report <path>` | | 最初の表示が終わった時点の区間時刻を JSON で書き出す |
| `--exit-after-paint` | | 最初の表示が終わったら終了する（起動時間の測定用） |
| `--open <path>` | | 最初の表示の後にファイルを開く（dwrite-gdi のみ。第 5 回、NFR-007）。ワーカーで「1 MiB ずつ読み込み → UTF-8 検証・NUL 検査 → 改行の集計 → rope 構築」をして、先頭の 1 画面を描く |
| `--open-report <path>` | | 開く操作の各段階の終了時刻（開始からの ms）を JSON で書き出す |
| `--exit-after-open` | | 開いたファイルを描き終えたら終了する |
| `--term <shell>` | `cmd.exe` など | ConPTY でシェルを起動し、Job Object に入れて、出力を vte で解釈して画面に出す（dwrite-gdi のみ。第 5 回、NFR-008） |
| `--term-on-message` | | ターミナルを最初の表示の直後ではなく、`WM_APP+4` を受けてから起動する（測定スクリプトが起動前後のメモリを測るため） |
| `--term-report <path>` | | ターミナルの起動の時刻と画面の内容を JSON で書き出す（出力を描くたびに更新） |

製品と同じ条件にしている点：Release 設定（`lto = "fat"`、`codegen-units = 1`、`strip`、CRT 静的リンク：ADR-015）、
Per-Monitor DPI v2、キャレット点滅・タイマーなし（ASM-101）、WM_PAINT でのみ描画（CON-004）、
システムフォントコレクションを明示指定（ADR-003）。

## 前提

- Windows 11 x64
- Rust（stable、`x86_64-pc-windows-msvc`）と Visual Studio 2022 Build Tools（C++ ワークロード）

## 実行

```powershell
cd prototype\phase0
# ビルド ＋ ウォーム起動 20 回 ＋ アイドル 60 秒（描画方式 3 × 内容 2 = 6 通り。約 8 分）
powershell -ExecutionPolicy Bypass -File .\measure.ps1

# 早く傾向だけ見る
powershell -ExecutionPolicy Bypass -File .\measure.ps1 -Runs 5 -IdleSeconds 15 -Contents mixed

# 表示方法の比較（起動のみ）
powershell -ExecutionPolicy Bypass -File .\measure.ps1 -SkipIdle -Shows normal,prerender,prerender+lateactivate

# 追加の引数を付けたメモリ計測（例：4K 相当・帯状）
powershell -ExecutionPolicy Bypass -File .\measure.ps1 -SkipStartup -Renders dwrite-gdi -Contents mixed -ExtraArgs '--surface 3840x2160 --band 128'

# 入力遅延（NFR-005）。プローブを起動して SendInput で 'a' と Backspace を交互に送り、
# Desktop Duplication で画面に出た時刻（LastPresentTime）を取る。測定中はマウス・キーボードに触らない
.\target\release\latency.exe --samples 100 --out results\latency.json [--probe-args "--band 128"]

# 日本語 IME（FR-039、AC-050）。プローブを --ime で起動し、IME をオンにして「nihongo」→ 変換 → 候補一覧 → 確定 を繰り返す。
# 確定した文字列・二重入力・候補一覧の位置（画素で判定）・遅延・メモリを出す。Windows 標準の日本語 IME が既定であること。
# 測定中はマウス・キーボードに触らない。--shots を付けると 1 回目の各段階の画面を BMP で保存する
.\target\release\ime.exe --cycles 30 --out results\ime.json [--shots <フォルダ>]

# コールドスタート（NFR-001 の合否条件）。管理者の PowerShell で、Sysinternals RAMMap を使い
# 毎回スタンバイリスト（ファイルキャッシュ）を空にしてから起動する。RAMMap は一度手動で起動して EULA に同意しておく
powershell -ExecutionPolicy Bypass -File .\measure.ps1 -SkipIdle -RamMap C:\tools\RAMMap64.exe

# 第 5 回：10 MB ファイルを開く（S3、NFR-007）とターミナル（S4、NFR-008）。約 10 分
# S3 のファイル（10,000,000 バイト、LF、1 行約 50 バイト、日本語を含む）と 50,000,000 バイトのファイルは
# target\data\ に生成する（コミットしない）。-RamMap を付けると毎回ファイルキャッシュを空にする
powershell -ExecutionPolicy Bypass -File .\measure5.ps1
powershell -ExecutionPolicy Bypass -File .\measure5.ps1 -Scenario open -Runs 5 -IdleSeconds 15   # 早く傾向だけ見る
powershell -ExecutionPolicy Bypass -File .\measure5.ps1 -Scenario term -TermRuns 1
```

結果は `results/phase0-<日時>.jsonl`（全測定値）と `results/phase0-<日時>.txt`（要約）に出る（第 5 回は `phase0-r5-<日時>.*`）。
**測定値は計測条件と合わせて記録として残す**（BRL-019 の判定記録の根拠にする）。

## 測る項目と判定

| 項目 | 測り方 | 基準（01_Requirements） |
| -- | -- | -- |
| 起動時間 | プロセス生成時刻（GetProcessTimes）から最初のフレームの表示（EndDraw / EndPaint）までを、プロセス内の高精度時計で測る。区間（main 到達・ウィンドウ生成・描画基盤の初期化・レンダーターゲット作成）も出す | NFR-001：コールドスタートの中央値 ≤ 100 ms。ウォームは記録のみ |
| メモリ | 最初の表示から 10 秒後を起点に 60 秒間、1 秒ごとにプライベートワーキングセット（WMI `Win32_PerfFormattedData_PerfProc_Process.WorkingSetPrivate` ＝タスクマネージャーの「メモリ」）を取り、最大値 | NFR-002：≤ 30 MB（ASM-070、ASM-081） |
| アイドル CPU | 同じ 60 秒間のプロセス CPU 時間の増分 ÷（経過時間 × 論理 CPU 数） | NFR-004：≤ 0.1% |
| exe サイズ | `target\release\phase0-probe.exe` | NFR-003：≤ 10,000,000 バイト |
| GPU メモリ | WMI `GPUProcessMemory` の Dedicated / Shared | ASM-069：内訳として記録。内蔵 GPU では PWS に含まれるため、含めたまま 30 MB で判定する（PO 判断 2026-11-27） |
| コミットサイズ・スレッド数 | `Process.PrivateMemorySize64`、`Threads.Count` | 記録のみ |

## 結果の読み方

- **`gdi` との差** が「D2D/DWrite を選んだことによる上乗せ」。`d2d-hw` と `d2d-sw` の差が TBD-001 の判断材料。
- 製品は、このプロトタイプの値に「エディタ・ツリー・タブの UI 状態、rope、設定、ワーカースレッド」が加わる。
  03_Architecture §6.2 の配分では描画基盤 10 MB ＋ フォント 4 MB。プロトタイプの PWS がおおむね **15 MB を超えたら赤信号**
  （残りの機能の予算がなくなる）。
- 起動の `gfx` 列（ウィンドウ生成 → D2D/DWrite 初期化の終わり）と `target` 列の差が §6.2 の「D2D / DWrite の初期化 35 ms」に相当する。
- `rendr` 列は dwrite-gdi で 1 枚目をメモリ DC に描き終えた時刻。`shown` は ShowWindow から戻った時刻。表示方法によって順序が入れ替わる（`prerender` では target → rendr → shown）。

## このプロトタイプで分からないこと（次の試作の候補）

- ~~入力遅延（NFR-005）~~：第 3 回で測定方法を決めた（`latency.exe`、ASM-082）。
- ~~フリップモデルのスワップチェーン~~：不要になった（Phase 0 第 2 回で描画方式を dwrite-gdi に決定し、GPU を使わないため：ADR-019）。
- ~~IME（IMM32）~~：第 4 回で確認した（`ime.exe`）。
- ~~10 MB ファイル（NFR-007）、ターミナル（NFR-008）~~：第 5 回で試作した（`--open`、`--term`、`measure5.ps1`）。
  ただし基準機ではない PC で測ったため、基準機での再測定が残る（RESULTS.md 第 5 回）。
- 重い処理の最中の応答性（NFR-009：50 MB の読み込み中、ターミナルの 10 万行の出力中のキー入力遅延）。
- この PC を基準機に決めた（01 DEP-001、2026-11-27 PO）。ただしプロトタイプの値は製品の値ではないため、製品を実装した後に再計測する。
