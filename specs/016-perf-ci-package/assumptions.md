# Assumptions (auto mode)

Decisions made without a human. Review in the PR and set Status to Approved or Rejected.

| ID | Date | Skill | Decision point | Chosen | Rationale | Alternatives | Status |
|----|------|-------|----------------|--------|-----------|--------------|--------|
| A-001 | 2026-12-04 | feature-specify | フォルダの番号 | 016-perf-ci-package | 015 まで使用済み | 015 を流用（不可） | Approved（2026-12-04 PO） |
| A-002 | 2026-12-04 | feature-specify | CI の実行の確認方法 | 定義ファイルを作り、受入は手元で同じコマンドを実行。GitHub への push・ランナー登録はしない | push は外部への送信で利用者の判断が要る | この単位で push して CI を動かす | Approved（2026-12-04 PO） |
| A-003 | 2026-12-04 | feature-specify | 自前ランナー（TBD-007 未決） | 設定の見本だけ置き、手元の開発機を is_reference=false で使う | TBD-007 は PO の決定事項 | 基準機を勝手に割り当てる | Approved（2026-12-04 PO） |
| A-004 | 2026-12-04 | feature-specify | 測定記録の追記の受入先 | 一時的なローカルのリポジトリ（bare）に送る。手元の既定は送信しない | 本物の origin への送信は外部への書き込み | origin の perf-records に push | Approved（2026-12-04 PO） |
| A-005 | 2026-12-04 | feature-specify | 製品のライセンス（DEP-005 未決）と zip | LICENSE が無ければ zip を作らない。--check は警告で続ける。受入は作業用のコピーに仮の LICENSE | ライセンスの選択は法務（高リスク）で自動で決めない | MIT 等を仮に置く（不可：高リスク）／CI を常に失敗させる | Superseded（2026-12-04 PO：MIT、著作権者 light-DE contributors に決定。ルートに LICENSE） |
| A-006 | 2026-12-04 | feature-specify | 外部ツールの導入 | cargo-deny・cargo-about を開発機に cargo install | M-039 で選定済み。開発用で配布物外 | 自前実装（重い・脆弱性 DB が無い） | Approved（2026-12-04 PO） |
| A-007 | 2026-12-04 | feature-specify | コールドスタートの権限 | 権限が無ければ失敗に数えて判定不能 | M-037 §4.3 のとおり。管理者で実行しない | 管理者権限で実行 | Approved（2026-12-04 PO） |
| A-008 | 2026-12-04 | feature-specify | 長時間試験の受入 | 数分の短縮実行で受入、8 時間は定期実行 | 8 時間はこの単位の作業時間に収まらない | 8 時間を実行 | Approved（2026-12-04 PO） |
| A-009 | 2026-12-04 | feature-specify | 既存のサブコマンド | 変えずに測定手順を組み合わせる | 既存の受入（単位 #1〜#14）を壊さない | 作り直す | Approved（2026-12-04 PO） |
| A-010 | 2026-12-04 | feature-specify | 判定記録の検査の受入 | 一時的なリポジトリで変更・削除・欠けを作る | DEC ファイルがまだ 0 件 | 本物の docs/decisions を変更 | Approved（2026-12-04 PO） |
| A-011 | 2026-12-04 | feature-specify | コード署名（TBD-006） | 扱わない。README は署名なし前提 | PO の未決事項 | 署名の仕組みを作る | Approved（2026-12-04 PO） |
| A-012 | 2026-12-04 | feature-clarify | 品質ゲートに E2E を含めるか | 含めない | ホスト型ランナーで実アプリを操作できない。M-039 §4.1 の段に E2E は無い | 自前ランナーで E2E も回す | Approved（2026-12-04 PO） |
| A-013 | 2026-12-04 | feature-clarify | 自動測定の試行数 | 既定は設計書どおり。手元用の短縮は基準値にできない | 統計の信頼性（RSK-008）と手元の確認の速さの両立 | 常に短縮／短縮なし | Approved（2026-12-04 PO） |
| A-014 | 2026-12-04 | feature-clarify | 判定記録の検査の基点 | 分岐点を基点。差分なしは合格、基点不明は実行不能 | main 上・ローカルでも動くように | 常に失敗／検査を省く | Approved（2026-12-04 PO） |
| A-015 | 2026-12-04 | feature-plan | zip の作成 | Windows 標準の tar.exe（bsdtar） | 依存なしで Deflate の zip を作れる | zip crate／PowerShell の Compress-Archive／自前の Deflate | Approved（2026-12-04 PO） |
| A-016 | 2026-12-04 | feature-plan | JSON・SHA-256・CVSS・TOML | 自前の小さな実装（JSON は perf と xtask で 1 ファイル共有）、TOML は ulide-core の既存の読み取り | 憲章 原則 II（依存なし） | serde_json・sha2・cvss・toml・regex の crate | Approved（2026-12-04 PO） |
| A-017 | 2026-12-04 | feature-plan | 判定記録のテンプレート | docs/decisions/_template_{feature_adoption,release,exception}.md を TBL-006 の項目で作る | TBL-006 §1 がテンプレートの存在を前提とする | 作らない | Approved（2026-12-04 PO） |
| A-018 | 2026-12-04 | feature-plan | 自動測定の組み立て | 既存サブコマンドを子プロセスで呼ぶ（R-01） | 既存の受入を変えず、失敗を隔離 | 同じプロセスで関数として呼ぶ | Approved（2026-12-04 PO） |
| A-019 | 2026-12-04 | feature-implement | 既存サブコマンドの出力の追加 | `latency --s2` に input_latency_ms・input_latency_e2e_ms・failures、`termperf` に `--exe`・TM2 の h2_input_p50_ms／h2_input_max_ms を足す（既存の項目は不変） | run が判定に要る値（時間系の中央値・失敗数）が出ていなかった | 子の出力を推定で補う | Approved（2026-12-04 PO） |
| A-020 | 2026-12-04 | feature-implement | soak のターミナルの開き方 | Ctrl+Shift+T（表示の切り替え）で開き、シェルが running になるのを待つ。閉じるのは Alt+T, C | ワークスペースを開くとプロンプトの文字列が変わり、プロンプトの一致で待てない | Ctrl+@ とプロンプトの一致 | Approved（2026-12-04 PO） |
| A-021 | 2026-12-04 | feature-implement | コールドスタートの API の呼び方 | `NtSetSystemInformation`・`RtlGetVersion` を ntdll から直接宣言（perf の中だけ） | windows crate の Wdk 機能の追加を避ける | windows の Wdk 機能 | Approved（2026-12-04 PO） |
| A-022 | 2026-12-04 | feature-implement | cargo-about の出力の整形 | about.hbs は生の行を出し、xtask が [Ln] の結合・並べ替え・1 始まりの番号付けをする。cargo-about の失敗は 1（ライセンスの問題と区別できないため）。windows-implement のビルド時の依存（proc-macro2・quote・syn・unicode-ident）も一覧に載せる | テンプレートだけでは 1 crate の複数の [Ln] を結合できない。ビルド時の依存も載せるのが安全側 | テンプレートだけで整形／ビルド時の依存を除く | Approved（2026-12-04 PO） |
| A-023 | 2026-12-04 | feature-implement | 記録のコミットのフック・署名 | リポジトリの設定に従う（`--no-verify`・`commit.gpgsign=false` を付けない）。user.name が空のときだけ ulide-perf の名前を渡す | 利用者の git の設定を黙って外さない | 付ける | Approved（2026-12-04 PO） |
| A-024 | 2026-12-04 | feature-implement | 長時間試験の「開始時」 | 慣らし 3 周の後に 10 秒待って 60 秒の PWS の最大を取る | 最初の数周は一度きりの確保（索引・ターミナル・フォント）で、含めると「増え続けない」の判定を誤る（慣らしなし 3 分で比 1.47、慣らしありで 1.10） | 起動直後を開始時にする | Approved（2026-12-04 PO） |
