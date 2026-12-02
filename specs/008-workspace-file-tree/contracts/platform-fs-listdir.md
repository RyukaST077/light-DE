# Contract: platform の追加（フォルダの列挙・測定の窓口）

## 1. `FsOps::list_dir`（M-020 §5、M-028 §4.4、IF-009 §3.4、R-02）

```rust
pub struct DirEntry { pub name: OsString, pub is_dir: bool, pub is_reparse: bool }
fn list_dir(&self, p: &Path, chunk: &mut dyn FnMut(Vec<DirEntry>)) -> Result<(), PlatformError>;
```

- 1 階層だけ。`.`・`..` を含まない。順序は OS のまま（並べ替えは呼び出し側）。
- 5,000 件たまるごとに `chunk`、最後に残りを渡す。0 件なら `chunk` を呼ばない。
- 失敗：`PermissionDenied`（`ERROR_ACCESS_DENIED`）、`NotFound`（`ERROR_FILE_NOT_FOUND`・`ERROR_PATH_NOT_FOUND`・`ERROR_DIRECTORY`）、その他 `Io`。`code` は OS のエラーコード、`path` は `p`。
- ワーカースレッドから呼ぶ。UI スレッドで呼んではならない。

### platform-win32（`crates/platform-win32/src/fs.rs`）

`FindFirstFileExW(<p>\*, FindExInfoBasic, …, FindExSearchNameMatch, NULL, FIND_FIRST_EX_LARGE_FETCH)` → `FindNextFileW` → `FindClose`（`Drop` で必ず閉じる）。`ERROR_NO_MORE_FILES` で終わり、`ERROR_FILE_NOT_FOUND`（空のドライブのルート等で項目 0）は `Ok`。`p` は呼び出し側が `Paths::normalize` 済み（260 文字超は `\\?\`）。

### FakeFs（`crates/platform/src/fake.rs`）

`put_dir(p)`、`deny_dir(p)`（列挙で `PermissionDenied`）、`put_link_dir(p, target)`（`is_reparse = true`、列挙は `target` の中身）、`fail_dir(p, kind)`。`put` したファイルの親フォルダは暗黙に存在する。列挙の呼び出し回数を数える（`list_calls()`）。

| ID | 準備 | 期待 |
| -- | -- | -- |
| D01 | FakeFs：`a/x.txt`、`a/b/` | `list_dir(a)` → 1 回の `chunk` で `x.txt`（file）・`b`（dir） |
| D02 | FakeFs：12,001 項目 | `chunk` 3 回（5,000・5,000・2,001） |
| D03 | FakeFs：空のフォルダ | `chunk` 0 回、`Ok` |
| D04 | FakeFs：`deny_dir` | `Err(PermissionDenied)`、`chunk` 0 回 |
| D05 | FakeFs：無いパス | `Err(NotFound)` |
| D06 | FakeFs：`put_link_dir` | `is_reparse = true`、`is_dir = true` |
| D07 | win32（一時フォルダ）：ファイル 3・フォルダ 1・ジャンクション 1 | 名前と種類が一致、`.`・`..` 無し |
| D08 | win32：読み取り拒否のフォルダ（`icacls /deny (RD)`） | `Err(PermissionDenied)`、`code = 5` |
| D09 | win32：無いフォルダ | `Err(NotFound)` |
| D10 | win32：パス 300 文字の深いフォルダ（`\\?\`） | 列挙できる |
| D11 | win32：ファイルを `p` に渡す | `Err(NotFound)`（`ERROR_DIRECTORY`） |
| D12 | win32：日本語・U+202E を含む名前 | 名前が UTF-16 から正しく戻る |

## 2. 測定の窓口（`crates/platform/src/ui.rs`、`ULIDE_PERF_READY` のときだけ）

- `PerfMark { TreeListed, IndexDone, Candidates }`、`Window::mark_perf(&self, m: PerfMark) {}`（既定は何もしない）。platform-win32 は受け取ったら、次の `WM_PAINT` の `EndPaint` の直後の QPC を種類ごとに 1 つ上書きで保持する。
- `WindowHandler::probe_tree() -> Option<TreeProbe>`、`probe_quick_open() -> Option<QuickOpenProbe>`（既定 `None`。型は data-model §1.2）。
- `layout_owner::QUICK_OPEN_INPUT = 0xFFFF_FF03`。表の予約域に「`0xFFFF_FF04`：ツリーの名前入力（単位 #9）」を書き、`text_owners_never_collide_with_other_owners` のテストに `QUICK_OPEN_INPUT` を足す。
- probe の JSON の書き出しは contracts/perf-cli.md §4。

## 3. 設計書への注記

M-020 §5（`DirEntry` から `unreadable` を外した理由、`mark_perf`、`probe_tree`・`probe_quick_open`）、M-028 §4.4（`ERROR_DIRECTORY` → `NotFound`、項目 0 の扱い）。
