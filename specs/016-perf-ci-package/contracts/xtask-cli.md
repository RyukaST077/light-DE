# Contract: `cargo xtask`（FNC-039・FNC-040、M-039）

```text
cargo xtask ci                          # 全段（§1）
cargo xtask scan                        # ソース検査
cargo xtask deps-direction              # crate の依存方向
cargo xtask decisions [--base <ref>]    # 判定記録の保護（既定：GITHUB_BASE_REF → origin/main → main）
cargo xtask audit                       # 依存監査（cargo-deny）
cargo xtask licenses                    # THIRD_PARTY_LICENSES.txt を生成
cargo xtask package [--check] [--version <v>]
cargo xtask perf <ulide-perf の引数…>   # ulide-perf を Release でビルドして同じ引数で呼ぶ
```

終了コード：0＝合格、1＝検査の失敗、2＝実行できなかった（外部ツール・git が無い、基点が解決できない等）。
失敗の位置は `<path>:<line>: <rule-id> <detail>`。

## 1. `ci` の段（順に実行し、失敗しても残りを続けて全部の結果を出す）

| # | 段 | 内容 |
| -- | -- | -- |
| 1 | fmt | `cargo fmt --all -- --check` |
| 2 | clippy | `cargo clippy --workspace --all-targets -- -D warnings` |
| 3 | test | `cargo test --workspace --no-fail-fast` |
| 4 | scan | §2 |
| 5 | deps-direction | §3 |
| 6 | decisions | §4 |
| 7 | audit | §5 |
| 8 | build | `cargo build --release -p ulide-app` |
| 9 | package-check | `package --check`（§6） |

各段の結果を標準エラーに 1 行（`[ok] fmt (3.2 s)` の形）、`GITHUB_STEP_SUMMARY` があれば表を追記。

## 2. `scan`

規則は data-model §2.2、`xtask/scan-rules.toml`。字句分割はコメント（`//`・`/* */` の入れ子）・文字列（`"…"`・`r#"…"#`・`b"…"`）・文字リテラル（`'a'`、ライフタイム `'a` と区別）を読み飛ばす。

単体テスト（S01〜）：コメント・ドキュメントコメント・文字列・生文字列の中は検出しない、識別子の前方一致、`std::net` のパス、例外のファイル、`forbid` の欠落、`Cargo.toml` の features。

## 3. `deps-direction`

`cargo metadata --format-version 1 --no-deps` の JSON。禁止辺は data-model §2.3。単体テスト（D01〜）：禁止辺の検出、許可された辺、`windows` への依存。

## 4. `decisions`

data-model §2.4。基点：`--base` → `GITHUB_BASE_REF`（`origin/<名前>`）→ `origin/main` → `main`。`git merge-base` が失敗したら 2。差分が無ければ「対象 0 件」で 0。

単体テスト（C01〜）：メタ情報の読み取り、必須項目の欠け（共通・種類別）、id とファイル名の不一致、連番の重複、テンプレートの変更は許可、M・D・R の検出。

## 5. `audit`

1. `cargo deny --manifest-path crates/app/Cargo.toml check licenses bans sources`（`deny.toml`）。
2. `cargo deny --manifest-path crates/app/Cargo.toml --format json check advisories`。診断の各行の `fields.advisory.cvss` から CVSS v3.x の基本値を計算し、≥ 7.0（またはベクトル無し・v3 以外）が 1 件でもあれば 1。7.0 未満の件数を表示。
3. cargo-deny が無ければ `cargo install --locked cargo-deny` を示して 2。

`deny.toml`：`[graph] targets = ["x86_64-pc-windows-msvc"]`、`exclude-dev = true`／`[licenses] allow = [ADR-014 の 7 つ]`、`unused-allowed-license = "allow"`（workspace の crate は `license = "MIT"` で同じ検査を受ける：DEP-005）／`[bans] deny = [reqwest, hyper, ureq, tokio, async-std, native-tls, openssl, openssl-sys, rustls, webview2, webview2-com, wry, tao, curl, isahc, surf]`／`[sources] unknown-registry = "deny"`、`unknown-git = "deny"`。

単体テスト（V01〜）：CVSS v3.1 の例（`AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H` → 9.8、`AV:L/AC:L/PR:L/UI:N/S:U/C:L/I:N/A:N` → 3.3、スコープ変更 `S:C` の例）、切り上げ（Roundup）、不正なベクトル → None。

## 6. `licenses`・`package`

- `licenses`：`cargo about generate --manifest-path crates/app/Cargo.toml about.hbs` の出力を BOM ＋ CRLF にして `target/package/THIRD_PARTY_LICENSES.txt`。見出しに `Generated: <UTC の日付> (Cargo.lock sha256: <16 進 64 桁>)`。cargo-about が無ければ 2。
- `package`：`target/package/` を作り直して 4 ファイルをそろえる → サイズ検査 → `--check` でなければ `tar -a -c -f target/ulide-<版>-x86_64-windows.zip -C target/package ulide.exe LICENSE THIRD_PARTY_LICENSES.txt README.txt` → `tar -t -f` で中身が 4 つで階層なしを確認。
  - `target/release/ulide.exe` が無ければ 2（`ci` では build の段の後に呼ぶ）。
  - `LICENSE` が無い：`--check` は警告（`[warn] LICENSE がありません（ルートに製品のライセンス文書（MIT：DEP-005）を置いてください）`）でサイズ検査を続ける、zip の作成は 1。
- 出力（標準出力の 1 行）：`{"kind":"package","exe_bytes":…,"install_bytes":…,"files":[…],"zip":<path|null>,"pass":…}`。

単体テスト（P01〜）：SHA-256 のテストベクトル（空文字列・`abc`・56 バイト）、BOM ＋ CRLF の変換（既存の CRLF を二重にしない）、サイズの上限ちょうど・1 バイト超。
