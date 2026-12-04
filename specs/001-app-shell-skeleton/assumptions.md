# Assumptions (auto mode)

Decisions made without a human. Review in the PR and set Status to Approved or Rejected.

| ID | Date | Skill | Decision point | Chosen | Rationale | Alternatives | Status |
|----|------|-------|----------------|--------|-----------|--------------|--------|
| A-001 | 2026-11-28 | feature-specify | FNC-001 の「設定を読み込み、不正なら既定値」をこの単位に含めるか | 含めない。既定値で起動し設定ファイルを読まない（単位 #13 で追加） | backlog で設定は単位 #13（FNC-033、035、M-013）。骨格を軽く保ち、単位ごとの範囲を守る | この単位で TBL-001 の読み込みと W-001/W-002 まで実装 | Approved（2026-12-04 PO） |
| A-002 | 2026-11-28 | feature-specify | FNC-001 の事後条件「退避フォルダとロックを作成済み」をこの単位に含めるか | 含めない（単位 #11 で追加） | backlog で退避は単位 #11（FNC-006〜008、M-014） | この単位で退避フォルダとロックを作成 | Approved（2026-12-04 PO） |
| A-003 | 2026-11-28 | feature-specify | 後続単位の機能に当たるショートカット・メニュー項目の扱い | キー対応表とメニュー定義は全部揃え、中身の無いコマンドは何もしない（メニューはグレー表示）。AC-076/AC-105 の最終確認は全単位完了時 | FNC-034 の骨格を一度で決めて後続単位が差し込めるようにしつつ、他単位の機能を先取りしない | 未実装キーを対応表に入れない／未実装でもメニューを有効表示 | Approved（2026-12-04 PO。AC-076・AC-105 の最終確認は MVP の受入試験で行う） |
| A-004 | 2026-11-28 | feature-specify | Ctrl+@ でターミナルパネルを開いたときの中身 | パネルの表示切り替えだけ行い、見出しと「ターミナルを開く」の案内を表示。シェルは起動しない | シェル起動は単位 #12（FNC-029〜032）。SCR-001 §5 の「未起動」表示と一致 | この単位では Ctrl+@ を無効にする | Approved（2026-12-04 PO） |
| A-005 | 2026-11-28 | feature-specify | 「無題-1」タブとエディタの範囲、および NFR-001 の終点 | タブ名とエディタ領域の描画のみ（入力は単位 #2）。終点は最初の転送完了＋アクティブ化（M-06） | 編集機能は単位 #2・#4。測定の終点は設計書 M-06 に定義済み | この単位で最小の文字入力まで実装 | Approved（2026-12-04 PO） |
| A-006 | 2026-11-28 | feature-specify | 終了（Alt+F4 等）の手順 | 確認なしで即時終了（確認フローは単位 #14） | この単位では未保存内容もターミナルも存在しない | 終了フローの枠（M-016）まで先に作る | Approved（2026-12-04 PO） |
| A-007 | 2026-11-28 | feature-specify | ステータスバーの表示項目 | 領域の描画だけ。項目は各後続単位が加える | 表示する情報（カーソル・文字コード等）を持つモジュールが未実装 | 固定文字列（UTF-8、LF 等）を仮表示 | Approved（2026-12-04 PO） |
| A-008 | 2026-11-28 | feature-specify | 表示スケール（DPI）対応の範囲 | 起動時のモニターの DPI に合わせる。WM_DPICHANGED への追従は単位 #2（FR-041） | backlog で高 DPI は単位 #2（FNC-024）。起動時の DPI はレイアウトに必須 | WM_DPICHANGED までこの単位で対応 | Approved（2026-12-04 PO） |
| A-009 | 2026-11-28 | feature-clarify | クリックによるフォーカス移動をこの単位に含めるか | 含める（ツリー・エディタ・ターミナル領域のクリックでフォーカス移動） | SCR-001 §4.1 の「フォーカスの移動」はクリックを含む。ヒットテストはレイアウトがあれば安価 | キーボード（F6）のみ | Approved（2026-12-04 PO） |
| A-010 | 2026-11-28 | feature-clarify | Ctrl+Shift+←／→ の向き | → で +16 DIP、← で −16 DIP（ツリー・ターミナル共通） | M-034 §4.2 の表（← が -16、→ が +16）に一致 | ターミナルは ←/→ を上下に読み替える | Approved（2026-12-04 PO） |
| A-011 | 2026-11-28 | feature-clarify | パネル表示時のフォーカス | Ctrl+@ でターミナル表示時はターミナルへ移す、Ctrl+B でツリー表示時は動かさない | SCR-001 §4.5 の表示切り替えの記述と一致。ツリーは設計に記述なし | どちらも動かさない／どちらも移す | Approved（2026-12-04 PO） |
| A-012 | 2026-11-28 | feature-clarify | この単位でのエラー記録先 | ファイルへは記録せず開発用デバッグ出力のみ（エラーログは単位 #11） | M-015 は単位 #11。書き込み先を増やさない（原則 V） | この単位で最小のログ書き込みを実装 | Approved（2026-12-04 PO） |
| A-013 | 2026-11-28 | feature-clarify | 「無題-1」タブの閉じるボタン | 描かない（表示名のみ。× と状態表示は単位 #4） | タブ操作は単位 #4。押しても何も起きないボタンを出さない | × を描いて押しても何もしない | Approved（2026-12-04 PO） |
| A-014 | 2026-11-28 | feature-plan | この単位で作る crate | app・ui・platform・platform-win32・perf（開発用）。core・term・xtask は作らない | 使う crate だけ作る（軽量化）。E2E 用の道具の置き場は設計上 perf（M-037） | 8 crate を全部作る／E2E を PowerShell で書く | Approved（2026-12-04 PO） |
| A-015 | 2026-11-28 | feature-plan | 依存 crate（新規依存の扱い） | windows 0.61・windows-core 0.61 のみ。設計書（00_Module_Common §1.1、M-022 §3）で採用済みのため判定記録は作らない | Phase 0 で同じ版を計測済み。MIT OR Apache-2.0 | 依存なし（COM の手書き）／windows-sys（#[implement] が無い）／新しい版 | Approved（2026-12-04 PO） |
| A-016 | 2026-11-28 | feature-plan | マニフェストの埋め込み方法 | build.rs からリンカー引数 /MANIFEST:EMBED /MANIFESTINPUT。バージョン情報リソースは単位 #15 | 依存も rc.exe も不要 | embed-resource crate／API で DPI 設定 | Approved（2026-12-04 PO） |
| A-017 | 2026-11-28 | feature-plan | WindowHandler・Window・Renderer の置き場所と受け渡し | ulide-platform の ui.rs に置き、ハンドラーの各メソッドに &dyn Window を渡す | ui は platform-win32 に依存できない（ADR-001）。ハンドラーはウィンドウより先に作られる | Rc<dyn Window> を後から注入 | Approved（2026-12-04 PO） |
| A-018 | 2026-11-28 | feature-plan | Command::is_enabled の入力 | ui の CommandContext ＋ is_available()（この単位で中身のあるコマンドだけ true） | AppState は app にあり ui から参照すると循環する | AppState を ui へ移す | Approved（2026-12-04 PO） |
| A-019 | 2026-11-28 | feature-plan | ウィンドウプロシージャの再入対策 | TrackPopupMenuEx・DestroyWindow を後回し処理にし、ハンドラーの借用外で実行 | メニューのモーダルループ中の WM_DRAWITEM/WM_PAINT で二重借用しない。Phase 0 の try_borrow は処理を捨てていた | try_borrow で捨てる／生ポインタ | Approved（2026-12-04 PO） |
| A-020 | 2026-11-28 | feature-plan | メニューの無効項目の文字色 | テーマの line_number 色 | 00_Screen_Common §3.10 に無効色のトークンが無い。不透明・既存トークンで十分なコントラスト | 新トークンを追加（設計書の変更が要る） | Approved（2026-12-04 PO） |
| A-021 | 2026-11-28 | feature-plan | E2E・測定の方式 | ulide-perf の最小版（startup／idle／e2e）。画面取り込みは GDI、PWS は GetProcessMemoryInfo、コールドは RAMMap -Et | 機能判定に Desktop Duplication は過剰。Phase 0 で実績のある方法 | Desktop Duplication／WMI／NtSetSystemInformation（単位 #15） | Approved（2026-12-04 PO） |
| A-022 | 2026-11-28 | feature-plan | 画面の文言の置き場所 | ui/messages.rs に最小限（この単位で使う文言だけ）を集約 | 00_Screen_Common §3.11 の「文言はメッセージ表に集約」。M-036 の残りは後続単位 | 文言をコードに直書き | Approved（2026-12-04 PO） |
| A-023 | 2026-11-28 | feature-plan | ツールチェーンの固定 | rust-toolchain.toml の channel = "1.100.0"（現環境の stable） | CON-001。現環境で動作確認済みの版 | channel = "stable" | Approved（2026-12-04 PO） |
| A-024 | 2026-11-28 | feature-plan | UI スレッドのパニック時の処理 | catch_unwind で捕まえて abort（ログ記録は単位 #11） | extern "system" 境界を越えて巻き戻さない。エラーログ（M-015）は未実装 | パニックフックで stderr に出す | Approved（2026-12-04 PO） |
| A-025 | 2026-11-28 | feature-implement | WM_DPICHANGED をこの単位で扱うか（A-008 では単位 #2） | 提示された矩形の適用（SetWindowPos）と全体の無効化だけ行う。フォント・レイアウトの追従は単位 #2 のまま | 何もしないとモニター間の移動でウィンドウの大きさが崩れる。数行で済み、常駐物・タイマーは増えない | 何もしない／完全な追従まで実装 | Approved（2026-12-04 PO） |
| A-026 | 2026-11-28 | feature-implement | Renderer::stroke_rect の線の位置 | 矩形の内側に引く（Win32 は 4 辺を FillRect で塗る） | 幾何ペンの Rectangle は右端・下端を 1 px 外に引き、エディタの右枠が画面外・下枠がステータスバーに重なった（E2E で発見） | Shell 側で 0.5 DIP 内側に寄せる（丸めで 1 px ずれた） | Approved（2026-12-04 PO） |
| A-027 | 2026-11-28 | feature-implement | オーナードローのポップアップの寸法とアクセスキー | 項目 24 DIP、区切り線 9 DIP、左右の余白 16 DIP、ラベルとショートカットの間 32 DIP。WM_MENUCHAR でアクセスキーを処理。TrackPopupMenuEx の ID は項目位置＋1 に振り直して呼び出し側の id へ戻す | 00_Screen_Common §3.7 に寸法の記述が無い。オーナードロー項目では OS のアクセスキー処理が働かない | OS 既定の寸法を使う（ダーク配色にできない） | Approved（2026-12-04 PO） |
| A-028 | 2026-11-28 | feature-implement | 101 配列＋日本語 IME の環境での E2E の E04／E05 | VK_OEM_3 が JIS の '@'（走査コード 0x1A）でなければ、Ctrl+@ を送らず［表示］→［ターミナル(M)］で同じコマンドを実行して判定する。Ctrl+@ の経路は表駆動テスト K19 とコントローラーの単体テストで確認 | この環境では IME が VK_OEM_3 を半角/全角（0xF3/0xF4）に変換して IDE に届かず、送ると利用者の IME 状態も切り替わる。代替キーの要否は設計判断（M-034 §4.2 に未決として注記） | Ctrl+@ を送り続けて不合格にする／キー割り当てを変える（設計変更：PO 判断） | Approved（2026-12-04 PO） |
| A-029 | 2026-11-28 | feature-implement | 開発用 crate・platform-win32 の windows features の追加 | platform-win32：Win32_System_Diagnostics_Debug（OutputDebugStringW）・Win32_UI_Controls（オーナードローの定数）。perf：Win32_Security（CreateProcessW 等の引数型） | tasks.md の列挙に無かったが同じ windows crate の feature で、新しい依存ではない | features を足さず自前で宣言する | Approved（2026-12-04 PO） |
