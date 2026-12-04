# Knowledge Index

Index of development troubles and resolutions (newest first).
Search: `grep -ri "<keyword>" knowledge/`

このフォルダの仕組みと使い方は [README.md](./README.md) を参照。

## Entries

- [2026-12-04] [操作を繰り返すと IDE の PWS が増え続ける（変わり続ける文字列のレイアウトキャッシュと、従来ヒープの確保済みの増加）](./2026-12-04-pws-growth-status-cursor-layout-cache-and-legacy-heap.md) — `Resource` / tags: rust, windows, directwrite, win32-heap, segment-heap, memory-growth, PWS-growth, soak-failure
- [2026-12-03] [入力遅延の測定（TM10）で打鍵がエディタの監視領域に届かず、測定が無効なまま数値が出る](./2026-12-03-latency-probe-keystrokes-not-reaching-editor.md) — `Operation/Human` / tags: rust, windows, sendinput, invalid-measurement, wrong-focus
- [2026-12-03] [離れた 2 か所の無効化で間にあるターミナルの行まで描き直され、エディタの入力が遅くなる](./2026-12-03-partial-repaint-bounding-rect-redraws-terminal-rows.md) — `Code/Logic` / tags: rust, windows, gdi, latency-regression, over-repaint
- [2026-12-03] [スクロールバックを閉じても IDE のメモリが戻らない（小さな確保の残留とレイアウトキャッシュの費用漏れ）](./2026-12-03-scrollback-small-allocations-not-returned-to-os.md) — `Resource` / tags: rust, windows, directwrite, memory-retention, PWS-growth
- [2026-12-03] [ConPTY の代替画面（?1049）の中で出した出力が画面に残らない](./2026-12-03-conpty-alt-screen-output-not-preserved.md) — `Environment` / tags: rust, windows, conpty, vt, alt-screen, output-missing
- [2026-12-03] [統合ターミナルで Ctrl+C が効かない（Ctrl+C 無視の印がシェルへ引き継がれる）](./2026-12-03-inherited-ctrl-c-ignore-flag-blocks-shell-interrupt.md) — `Environment` / tags: rust, windows, conpty, ctrl-c-ignored, SetConsoleCtrlHandler
- [2026-06-22] [Spring Bootアプリがポート8080競合で起動しない](./2026-06-22-spring-boot-port-8080-in-use.md) — `Resource` / tags: java, spring-boot, PortInUse, ポート競合 _(初期サンプル)_
