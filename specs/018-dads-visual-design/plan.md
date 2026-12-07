# Implementation Plan: デジタル庁デザインシステムに沿った見た目

**Branch**: `main`（ブランチは作らない） | **Date**: 2026-12-07 | **Spec**: [spec.md](spec.md)
**Input**: Feature specification from `specs/018-dads-visual-design/spec.md`

## Summary

既存の静的な配色表の値を DADS のパレットに替え、選択とフォーカスを示す線を足す。描画は今ある「四角を塗る」「枠を引く」だけで行い、描画の仕組み・文字・寸法は変えない。0.2.0 と交互に測り、ばらつきを超えて遅くなる変更は外す。

## Technical Context

**Language/Version**: Rust 1.100（edition 2024）
**Primary Dependencies**: 追加なし
**Storage**: なし
**Testing**: `cargo test`（パレット・コントラスト・描画の内容）、`ulide-perf e2e`（E317〜E322 を追加）、`cargo xtask ci`
**Target Platform**: Windows 11 x64
**Project Type**: デスクトップアプリ（既存のクレート構成）
**Performance Goals**: 0.2.0 同士のばらつきの範囲（SC-001）、NFR-001〜008
**Constraints**: exe の増加 ≤ 16 KiB、アイドル時の描き直し 0 回、GPU・影・アニメーション・同梱フォントなし
**Scale/Scope**: 配色 2 テーマ、状態の表示 13 種、色の値を参照するテスト（`crates/` の約 20 ファイル）

## Constitution Check

| 原則 | 判定 | 根拠 |
|---|---|---|
| I 軽量性 | PASS（実測で確定） | 起動予算：最初の描画に塗り 2 回。メモリ予算：描画基盤の枠の中で、ブラシが数色増えるだけ（上限 48 は同じ）。exe ≤ +16 KiB。合否は quickstart §2 の測定で決める |
| II 依存は最小 | PASS | 追加なし。色の値だけを定数で写し、MIT の表示を載せる |
| III 必要になるまで何もしない | PASS | 起動時・アイドル時の処理、タイマー、描き直しの契機を足さない（E322） |
| IV 層を分ける | PASS | 配色と描画は ui、メニューの線は platform-win32。依存の向きは同じ。`unsafe` は platform-win32 の既存の場所だけ |
| V 利用者の環境を汚さない | PASS | 通信・書き込みなし |
| VI 設計書が正 | PASS（条件あり） | 改訂の内容は下の一覧。PO がこの計画を承認してから、実装と同じ変更で更新する |

設計後の再確認：同じ結果。違反なし。

### 設計書の改訂（PO の承認が要る）

- 00_Screen_Common：§3.9（フォーカスの 2 種類の表示、コントラストを「目安」から必須へ）、§3.10（配色表）、S-11
- SCR-001・002・003（選択・フォーカス・枠、SCR-002 の影の削除）
- M-022・M-029〜M-035（該当する描画）、M-034・M-020（`MenuStyle`）、M-037（E317〜E322）
- TBL-007（crate 以外のライセンスの追加）

## Project Structure

### Documentation (this feature)

```text
specs/018-dads-visual-design/
├── spec.md
├── plan.md              # このファイル
├── research.md          # 判断の記録（R-01〜R-10）
├── data-model.md        # 変わる定数と型
├── contracts/theme.md   # 配色の対応表・コントラスト・状態の表示
├── quickstart.md        # 確かめ方
└── checklists/requirements.md
```

### Source Code (repository root)

```text
crates/ui/src/theme.rs                  # 配色の値、二重の枠の色、パレットとコントラストのテスト
crates/ui/src/overlays/text_input.rs    # 二重の枠（共通の関数）
crates/ui/src/overlays/find_bar.rs      # ボタンのフォーカス、一致なし
crates/ui/src/overlays/quick_open.rs    # 影の削除、枠、選択行の線
crates/ui/src/overlays/goto_line.rs     # 影の削除、枠、誤りの色
crates/ui/src/shell.rs                  # 分割線
crates/ui/src/shell/tabbar.rs           # 選択中のタブの線、ツールチップの枠
crates/ui/src/shell/menu.rs             # 見出しの線、MenuStyle の accent
crates/ui/src/tree_view.rs              # 選択行の線、名前の入力、ツールチップの枠
crates/ui/src/editor_view.rs            # 縦のつまみの描く幅
crates/platform/src/ui.rs               # MenuStyle の accent
crates/platform-win32/src/menu.rs       # メニューの選択項目の線
crates/perf/src/                        # 色の写し、既存の判定、E317〜E322
about.hbs、配布物の README の元          # ライセンスと出典
docs/                                   # 上の一覧の改訂
```

**Structure Decision**: 既存の層の中だけで変える。新しいクレート・描画の関数（trait）は作らない。

## 実装の順序

1. **0.2.0 の比較用のビルドを先に作る**。変更の前に A 同士を測り、ばらつきを確かめる。
2. 配色の値と、パレット・コントラストの検査（先に検査を書く）。E2E の色の写しも同時に更新する。
3. ここで 1 回測る。色だけなら描画の量は変わらないので、差が出たら測り方を疑う。
4. 線と枠（タブ、選択行、メニュー、二重の枠、分割線、影の削除、つまみ）。
5. E2E、ライセンスと出典、設計書。
6. 0.2.0 との比較、正式測定、PO の画面の確認。

## Complexity Tracking

なし（憲章の違反なし）。
