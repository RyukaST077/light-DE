# Data Model: デジタル庁デザインシステムに沿った見た目

保存するデータ・設定・画面の状態は増えない。変わるのは静的な定数だけ。

| 型 | 変更 |
| -- | -- |
| `ui::theme::Theme`（`LIGHT`・`DARK`） | 項目は同じ。値を [contracts/theme.md](contracts/theme.md) §1 に替える |
| `ui::theme` の定数 | `FOCUS_RING_OUTER`・`FOCUS_RING_INNER` を足す |
| `platform` の `MenuStyle` | `accent: Color` を足す（メニューの選択項目の線） |
| `perf::capture::Theme` と `e2e_syntax` の色の写し | 同じ値に更新する |

検証の規則：ターミナルの 16 色を除く全トークンが DADS のパレットにあること、§2 の全組み合わせが下限以上であること。どちらも `cargo test` で検査する（パレットの一覧はテストだけに置き、製品に入れない）。
