# Quickstart: 起動・画面構成・キー操作の骨格の確認手順

## 前提

- Windows 11 x64（基準機 DEP-001 で正式な性能値を取る）
- Rust 1.100.0（`rust-toolchain.toml` で固定）と Visual Studio 2022 Build Tools（C++ ワークロード）
- Git Bash では `export PATH="$HOME/.cargo/bin:$PATH"`
- 測定中はマウス・キーボードに触らない。OS の表示スケールは何 % でもよい（perf が DPI から座標を求める）
- コールド起動の測定だけ：管理者の PowerShell と Sysinternals RAMMap（Phase 0 と同じ。一度手動で起動して EULA に同意しておく）

## 1. ビルドと単体テスト

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --release -p ulide-app -p ulide-perf
```

期待：
- テストがすべて合格する。特に `ulide-ui` の表駆動テストが [contracts/keymap.md](contracts/keymap.md) の K01〜K47、M01〜M07、メニュー定義の全行を通る（SC-007）。
- レイアウト（[data-model.md](data-model.md) §2）・パネルの範囲・フォーカスの巡回・メニューバーの状態遷移の単体テストが通る。
- `target\release\ulide.exe` が 10,000,000 バイト以下（SC-003。目安は 1 MB 未満）。

依存方向の確認（原則 IV）：

```powershell
cargo tree -p ulide-ui -e normal     # ulide-platform 以外の ulide-* が出ないこと、windows が出ないこと
cargo tree -p ulide-platform -e normal   # 依存なし
```

## 2. 手で見る確認（任意）

```powershell
.\target\release\ulide.exe
```

- メニューバー・ファイルツリー（「フォルダが開かれていません（Ctrl+Shift+O）」）・「無題-1」のタブ・空のエディタ・ステータスバーが出て、白い画面が一瞬も見えない。
- Ctrl+B／Ctrl+@／F6／Alt／Alt+V／分割線のドラッグ／Alt+F4 が [spec.md](spec.md) の User Story 1〜3 のとおり動く。
- OS の「アプリ モード」をダークにして起動するとダーク配色になる。

## 3. E2E（SendInput ＋ 画面取り込み）

```powershell
.\target\release\ulide-perf.exe e2e --shots target\e2e-shots
```

期待：[contracts/perf-cli.md](contracts/perf-cli.md) の E01〜E13 がすべて `"pass":true`、終了コード 0。

## 4. 性能（NFR-001〜004）

```powershell
# ウォーム起動 20 回（記録のみ）
.\target\release\ulide-perf.exe startup --runs 20
# コールド起動 20 回（管理者の PowerShell。NFR-001 の合否）
.\target\release\ulide-perf.exe startup --runs 20 --rammap C:\tools\RAMMap64.exe
# アイドル 60 秒（NFR-002、NFR-004、AC-001 の子プロセス 0）
.\target\release\ulide-perf.exe idle
```

期待（基準目標）：コールド中央値 ≤ 100 ms（Phase 0 の同条件は 50.9 ms）、PWS 最大 ≤ 30 MB（目安 10 MB 以下）、CPU 平均 ≤ 0.1%、子プロセス 0。
結果の JSON は `specs/001-app-shell-skeleton/e2e-report.md` に日時・機器・条件と一緒に貼る（TBL-005 の正式な記録は単位 #15 で始める）。管理者権限が無くコールドを測れなかった場合は、その旨とウォームの値を記録する。
