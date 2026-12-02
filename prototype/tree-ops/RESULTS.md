# 単位 #9 T002 試作の結果（treeops-proto）

製品コードではない（配布物に含めない）。`cargo run --release`（このフォルダ）で実行。画面・フォーカス・入力は使わない。
親プロセスが一時フォルダ（`%TEMP%\ulide-treeops-<乱数>`）・`subst`・ごみ箱の後始末を持ち、測定は子プロセスで行う
（スタックあふれで子が落ちても後始末は必ず走る）。2026-11-30、Windows 11 Home 10.0.26200、windows 0.61.3。
2 回実行し、数値はほぼ同じ（下は 2 回目、括弧は 1 回目）。

## (1) ごみ箱を使えないドライブ（`subst Z: <一時フォルダ>\norecycle`）

| 確認 | 結果 |
| -- | -- |
| `SHQueryRecycleBinW("Z:\")` | **失敗** `0x80070003`（ERROR_PATH_NOT_FOUND）。`C:\` は成功 |
| `PreDeleteItem` の flags（ファイル・フォルダとも） | `0x202`（`TSF_DELETE_RECYCLE_IF_POSSIBLE`＝`0x80` が**無い**）。通常のドライブでは `0x282` |
| sink が `HRESULT_FROM_WIN32(ERROR_CANCELLED)` を返したとき | `PerformOperations` ＝ `0x800704C7`、`PostDeleteItem` の hr も `0x800704C7`、**ファイル・フォルダ（中身も）は残る** |
| `GetAnyOperationsAborted` | **false**（中止を返しても立たない）→ 判定は sink の `cannot` で行う |

→ **2 段のどちらでも `CannotRecycle` にできる**。RB07・E172・E173 は `subst` で実施（SKIP にしない）。
`subst Z: /d` で外し、`subst` の一覧が空であることを確認。

## (2) 10,000 ファイルのフォルダのごみ箱への移動（スタック 256 KiB の STA スレッド）

- 成功：`PerformOperations` S_OK、中止なし、`PreDeleteItem` は最上位の 1 回だけ（flags `0x282`）、`PostDeleteItem` は
  `0x00270008`（COPYENGINE_S_DONT_PROCESS_CHILDREN：成功）。所要 **1,305 ms**（1,352 ms）。
- スタックの使用（確保されたページ）の最大 **64 KiB**／予約 256 KiB（参考：メインスレッドは 44 KiB）。あふれなし。
  → **256 KiB に決定**（1 MiB は不要）。
- 小さなファイル：最初の 1 回 91 ms（275 ms。COM・シェルの DLL の読み込みを含む）、続く 20 回の合計 514 ms（約 25 ms／回）。

## (3) メモリとスレッドの数（子プロセス全体。PWS＝PrivateWorkingSetSize、PU＝PrivateUsage、KiB）

| 時点 | スレッド | PWS | PU |
| -- | -- | -- | -- |
| 開始時 | 4 | 920 | 1,332 |
| 小さなファイルの初回の直後（1 秒後も同じ） | 10 | 2,520 | 3,264 |
| ＋20 回の直後 | 10 | 2,788 | 3,556 |
| ＋20 回の 35 秒後 | 9 | 2,500 | 3,172 |
| ＋20 回の 65 秒後 | 6 | 2,448 | 3,080 |
| 10,000 ファイルの直後（別の子） | 19 | 3,636 | 5,112 |
| ＋20 回の直後・5 秒後 | 19 | 3,988 | 5,220 |
| ＋20 回の 35 秒後 | 9 | 3,496 | 4,408 |
| ＋20 回の 65 秒後 | 6 | 3,444 | 4,316 |

- 初回の移動で PWS ＋約 1.6 MB（DLL・COM の状態。以後はほぼ増えない：20 回で＋0.3 MB）。大きなフォルダの後は＋約 2.5 MB が残る。
- **自前の STA スレッドは join で消えるが、シェル（コピーエンジン）がスレッドプールのワーカーを作り、数十秒残る**
  （初回の直後 ＋6、10,000 ファイルの後 ＋15。35 秒で大半、65 秒で開始時＋2 まで減る）。製品のコードからは止められない。
- 2 回目以降の呼び出しの前後ではスレッドの数は変わらない（10 → 10）。
  → RB08・TO9 は「1 回目の呼び出しの直後」と比べると失敗する。**1 回の慣らしの後の呼び出しの前後で比べる**か、
  **60 秒程度の後で比べる**（OS のスレッドプールの終了待ち）形にする必要がある。

## (4) ごみ箱の後始末（`crates/perf/src/recyclebin.rs` の RecycleGuard 用）

| 方式 | 結果 |
| -- | -- |
| 列挙 A：`<ドライブ>:\$Recycle.Bin\<SID>\$I*` を読む（SID は `OpenProcessToken`→`GetTokenInformation(TokenUser)`→`ConvertSidToStringSidW`） | 42/42 件（3 ms）。COM 不要。`$I` 版 2：0 版(i64=2) 8 大きさ 16 削除時刻 24 文字数(u32) 28 UTF-16 の元の完全なパス。`$R` は同じ接尾辞 |
| 列挙 B：`SHGetKnownFolderItem(FOLDERID_RecycleBinFolder)`→`BindToHandler(BHID_EnumItems)`→`IShellItem2::GetString(PKEY_Recycle_DeletedFrom={9B174B33-40FF-11D2-A27E-00C04FC30871},2)`（元のフォルダ） | 42/42 件（74 ms）。`SIGDN_FILESYSPATH` が `$R` のパス、`SIGDN_NORMALDISPLAY` が元の完全なパス。A と 42/42 一致 |
| 復元 A：`MoveFileExW($R, 元のパス, 0)` → `$I` を削除 | 成功。元の場所に戻り、ごみ箱（シェルの一覧）からも消える |
| 復元 B：`IFileOperation::MoveItem`（ごみ箱の項目 → 元のフォルダ、画面なしのフラグ） | 戻るが **`$I` が残る**（孤児）。使わない |
| 「元に戻す」（`undelete` の動詞） | 画面を出す恐れがあるため試していない（不要） |
| 完全削除：`$R`（フォルダなら `remove_dir_all`）と `$I` を消す | 41/41 件（10,000 ファイルのフォルダを含め 0.6〜1.1 秒） |

→ **RecycleGuard は列挙 A ＋ 復元 A ＋ `$R`／`$I` の削除**（COM・シェルの feature が不要。元のパスが試験用のフォルダの配下の
ものだけを対象にする）。利用者の他の項目（15 件）は数えただけで触れていない（実行の前後で 15 件のまま）。

## 後始末の確認（2 回とも）

- ごみ箱の試験用の項目：`$I` 0 件・シェルの一覧 0 件
- `subst` の一覧：空
- 一時フォルダ：削除済み
