---
title: "入力遅延の測定（TM10）で打鍵がエディタの監視領域に届かず、測定が無効なまま数値が出る"
date: "2026-12-03"
incident_id: "INC-20261203-005"
cause_category: "Operation/Human"
tech: [rust, windows, sendinput, desktop-duplication]
error_type: [invalid-measurement, wrong-focus]
library: [ulide-perf]
keywords: [TM10, F6, Shift+F6, フォーカス, 監視領域, カーソルが隠れる, failures, 測定の無効化, 入力ログ]
status: "resolved"
distribution: "project"
lesson_key: "latency-measurement-must-verify-samples-reached-target"
lesson_status: "active"
severity: "medium"
recurrence_count: 1
prevention_level: 3
related_paths: "crates/perf/src/termperf.rs, crates/perf/src/latency.rs, crates/perf/src/input.rs, specs/013-integrated-terminal/contracts/perf-cli.md"
applies_when: "SendInput で打鍵して遅延を測る測定ツールを書く・条件を足すとき（パネルの表示・フォーカスの移動・レイアウトの変更を伴う準備があるとき）"
lesson: "遅延の測定は、打鍵が意図した場所に届き画面に出たこと（failures が 0）を毎回確かめ、1 件でも出なかった標本があれば測定を無効にする。準備でレイアウトやフォーカスが変わったら、監視領域を決める前に位置を取り直す。"
preflight_check: "測定の準備でフォーカス・レイアウトが変わる条件を足すとき、フォーカスの巡回順と、準備後のカーソルや監視領域の位置を確かめる"
gate_check: "全ての条件で failures が 0 で、termperf TM10 が pass:true になっている証拠"
detection: "termperf TM10 が、どの条件でも画面に出なかった標本（failures）があるとエラーにする。latency.rs の setup で監視領域を取り直す"
promotion_condition: "別の測定（findperf・paintprof など）で同じ無効な標本が出たとき、failures の確認を共通の処理にする"
promotion_candidate: "latency 系の測定に共通の「failures が 0」の判定を入れる"
---

# 開発ナレッジ報告書

## タイトル
入力遅延の測定（TM10）で打鍵がエディタの監視領域に届かず、測定が無効なまま数値が出る

## 概要
TM10（ターミナルを開いてプロンプトで待たせた状態のエディタの入力遅延）の準備で F6 を押してエディタへ戻していたが、F6 の巡回は「ツリー → エディタ → ターミナル」なので、ターミナルからの F6 はツリーへ移る。さらに、パネルが開くとエディタが縮み、500 行目のカーソルがパネルの下に隠れて、監視領域が古い位置のままだった。Shift+F6 に直し、カーソルを見える位置へ動かして監視領域を取り直し、画面に出なかった標本が 1 件でもあれば測定を無効にするようにした。

## 背景
- プロジェクト: light-DE（ulide。軽量 IDE）
- 機能 / 作業内容: 単位 #12 ターミナルの TM10（SC-014）の測定ツールの作成
- 技術スタック: Rust 2024、Win32、SendInput、Desktop Duplication（`ulide-perf`）
- 環境: Windows 11 26200、Release ビルド
- 発生タイミング: TM10 の測定中
- 関連ファイル: crates/perf/src/termperf.rs、crates/perf/src/latency.rs、crates/perf/src/input.rs、specs/013-integrated-terminal/contracts/perf-cli.md
- 関連コマンド: `ulide-perf termperf --only tm10`

## 問題
- 期待した挙動: ターミナル表示中の、エディタの文字入力の遅延が測れる
- 実際の挙動:
  - F6 の準備で、ターミナル表示中の入力 p95 が約 4.3〜5.1 ms と悪く、描画ログの末尾 100 件は 7 帯・92 行の整形（全画面の描き直しに見える）。無効化の記録の末尾には、全体の無効化と、エディタ全体の矩形の無効化が並んでいた
  - Shift+F6 に直し、画面に出なかった標本を数える確認を足した最初の実行で、ターミナル表示中の条件が「画面に出なかった標本 100」になった（カーソルがパネルの下に隠れて、監視領域が古い位置のままだったため）
- エラーメッセージ: `TM10 samples not shown: no terminal 0, terminal 100, baseline 0`
- 再現手順: `ulide-perf termperf --only tm10` で、準備が F6 のとき、または Shift+F6 でカーソルを動かさないとき

## 原因
- 推測した原因: ターミナルの描画が打鍵のたびに走っている（最初の仮説）。その後、描画ログの内容が測定の準備中のものではないかを疑った
- 確定した原因:
  - 準備で F6 を使っていたが、フォーカスの巡回は「ツリー → エディタ → ターミナル」（`cycle_focus` の順序）で、ターミナルからの F6 はツリーへ移る。エディタへ戻すには Shift+F6 が要る。なお F6 の押下後にフォーカスが実際にツリーにあったことを直接観測した記録は会話にはなく、巡回の順序からの判断
  - パネルが開くとエディタの高さが縮み、500 行目のカーソルがパネルの下に隠れる。監視領域はパネルを開く前の位置で決めていたため、打鍵が画面に出ても監視領域には映らなかった
- 原因カテゴリ: Operation/Human
- 根拠: Shift+F6 と、`←` `End` でカーソルを見える位置へ動かす準備、準備の後に位置を取り直す処理を足すと、画面に出なかった標本が 0 になり、TM10 が合格した

## 学習
- 間違った前提 (Wrong assumption): 準備のキー操作を送れば、フォーカスもカーソルの位置も狙った状態になっている。測定が数値を返せば有効である
- 正しい判断 (Correct approach): 遅延の測定は、打鍵が意図した場所に届いて画面に出たこと（`failures` 0）を毎回確かめ、1 件でも出なかった標本があれば測定を無効（エラー）にする。入力ログの「末尾 N 件」を使う集計は、届かなかった標本を準備中の記録で置き換えてしまうので、`failures` の確認がないと無効な測定が合格や不合格として扱われる

## 解決策
- 試したこと:
  - 無効化の記録（`Window::invalidate` の矩形と時刻）と描画ログで、打鍵ごとに何が描かれているかを比べた。呼び出しの backtrace を取る形は IDE を遅くして準備が失敗したので、矩形だけの記録にした
  - ターミナルのパネルを隠す（Ctrl+Shift+T）形でも測った（3.00 ms で基準内）。表示したままの条件の測定には使えない
- 最終的な修正:
  - ターミナルからエディタへ戻すキーを Shift+F6 にした（`input.rs` に `Mods::SHIFT` を追加）
  - 準備に `←` と `End` を足して、パネルの下に隠れたカーソルを見える位置へ動かす
  - `latency.rs` の `SampleOpts` に `setup`（内容とカーソルの準備の後、監視領域を決める前に呼び、呼んだ後にカーソルの位置を取り直す）を足し、`run_before` が使う
  - どの条件でも `failures`（画面に出なかった標本）が 1 件でもあれば、TM10 をエラーにする
  - contracts/perf-cli.md の TM10 の行と §5 の注記を更新した
- 変更ファイル: crates/perf/src/termperf.rs、crates/perf/src/latency.rs、crates/perf/src/input.rs、crates/perf/src/paintprof.rs（`setup: None` の追加）、specs/013-integrated-terminal/contracts/perf-cli.md
- Before / After: Before＝F6 で戻し、監視領域は準備前の位置、failures は見ない。After＝Shift+F6、`←` `End`、`setup` の後に位置を取り直し、failures が 1 件でもあればエラー

## 検証
- 検証方法: `ulide-perf termperf --only tm10`、描画ログ、無効化の記録
- テスト結果: 修正の途中で failures 100 を検出し、修正後は 0。最終の termperf は pass:true（TM10：未起動 2.68 ms、表示中 3.70 ms、前のビルド 3.60 ms）。cargo test は 2,410 件合格（`--only terminal` の引数の解析のテスト 4 件も合わせて直した）
- ビルド結果: success
- 残課題: なし

## 再発防止
- 防止策: 遅延の測定の準備でフォーカスやレイアウトが変わる条件は、キーの巡回順とカーソルの位置を確かめ、準備の後に監視領域を取り直す。failures が 0 でない測定は無効にする
- 次回チェック手順: 測定値が想定と大きく違うときは、打鍵が狙った場所に届いたか（failures、フォーカス、監視領域とカーソルの位置）を最初に確認する。その後に描画ログを比べる
- チェックリスト項目: [ ] 打鍵が狙った場所に届く [ ] failures が 0 [ ] 準備の後に監視領域を取り直している
- 機械的な検出 (Detection): TM10 の failures の確認（エラー）
- 完了前の確認 (Quality gate): すべての条件で failures が 0 の termperf が pass:true

## 再発・昇格
- Incident ID: INC-20261203-005
- Lesson key: latency-measurement-must-verify-samples-reached-target
- 関連incident: INC-20261203-004（同じ測定で見つけた本物の遅れ）
- 再発回数: 1
- 現在の防止レベル: 3（TM10 が failures を見る）
- 次の昇格条件: 別の測定で同じ無効な標本が出たとき
- 昇格候補: latency 系の測定に共通の failures の判定を入れる

## 検索タグ
- Tech: rust, windows, sendinput, desktop-duplication
- Error Type: invalid-measurement, wrong-focus
- Library: ulide-perf
- Keywords: TM10, F6, Shift+F6, フォーカス, 監視領域, カーソルが隠れる, failures, 測定の無効化, 入力ログ
