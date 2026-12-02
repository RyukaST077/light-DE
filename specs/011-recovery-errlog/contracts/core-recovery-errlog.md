# Contract: core の退避・エラーログ（表駆動テスト）

`cargo test -p ulide-core`。時刻は `Instant` の基準 `t0` からの差（ms）で書く。ファイルは `ulide_platform::fake::FakeFs`。
型は [data-model.md](../data-model.md) §2。原則 IV・spec FR-034（BRL-007・BRL-008 は NFR-019 の対象）。

## 1. `recovery::schedule`（SC01〜SC30）

`TabView { id, dirty, revision }`。「発火」は `on_timer(now, tabs)`。

| ID | 前提 | 操作 | 期待 |
| -- | -- | -- | -- |
| SC01 | 空 | `on_edit(1, 0)` | `Set(5000)` |
| SC02 | SC01 | `on_edit(1, 300)`、`on_edit(1, 900)` | どちらも `Keep`（張り直さない） |
| SC03 | SC02 | 発火 `5000`（tab1 dirty） | `write=[]`、`Set(900)`（期限 5900） |
| SC04 | SC03 | 発火 `5900` | `write=[1]`、`Kill`（他に期限なし） |
| SC05 | SC04 | `on_written(1, rev, cur=rev, 6000)` | `changed=false`、`Kill`、`pending=0` |
| SC06 | SC04 | 書き込み中に `on_edit(1, 5950)` → `on_written(1, r, cur=r+1, 6000)` | `changed=true`、`Set(4950)`（期限 10950） |
| SC07 | 期限 `5000` の残り 10 ms | 発火 `4990` | `write=[1]`（`TIMER_SLACK` 16 ms の内） |
| SC08 | 期限の残り 20 ms | 発火 `4980` | `write=[]`、`Set(20)` |
| SC09 | tab1・tab2 を `0`・`2000` に編集 | 発火 `5000` | `write=[1]`、`Set(2000)` |
| SC10 | SC09 | 発火 `7000` | `write=[2]` |
| SC11 | tab1 を編集、`dirty=false`（Undo で保存済みへ）、エントリ無し | 発火 `5000` | `write=[]`、`remove=[]`、`changed=false` |
| SC12 | tab1 エントリあり（書き込み済み）→ 編集 → `dirty=false` | 発火 | `remove=[1]`、`has_entry=false`（A-004） |
| SC13 | 書き込み中に期限が来た | 発火 | `write=[]`、完了の後に判定（`Kill` か次の期限） |
| SC14 | 書き込み中 | `on_failed(1, 6000)` | `fail=1`、`Set(5000)`（再試行 11000） |
| SC15 | 失敗 1〜6 回目 | `on_failed` を続ける | 再試行の間隔 5,10,20,40,60,60 秒 |
| SC16 | `fail=3` | `on_edit(1, t)` | `retry_at=None`、期限は `t+5000` |
| SC17 | `fail>0` | `on_written` | `fail=0` |
| SC18 | 編集なしで 60 秒 | 発火が無い | タイマーは `Kill` のまま、`write` 0 回（AC-009 の論理） |
| SC19 | tab1 書き込み済み | `forget(1)` | `true`（削除が要る） |
| SC20 | tab1 未書き込み・書き込み中でない | `forget(1)` | `false` |
| SC21 | tab1 書き込み中（初回） | `forget(1)` | `true`（`has_entry` は書き込み中の初回を含む） |
| SC22 | `TabView` に無いタブ（閉じた） | 発火 | `forget` と同じ扱い、書かない |
| SC23 | `set_entries(1000)`、新しいタブ 9 | 発火 | `write=[]`、`over_limit=true`（W-102） |
| SC24 | SC23、既存のエントリのタブ 3 | 発火 | `write=[3]`（既存の更新は上限に関係しない） |
| SC25 | `on_dir_failed(t)` | — | `DirState::Failed`、`Set(5000)`、次の発火で再び `write` を返す |
| SC26 | `DirState::Failed` で `on_edit` | — | 次の期限は通常の 5 秒 |
| SC27 | `pending_now` | tab1 changed・dirty、tab2 changed・!dirty、tab3 !changed | `[1]` |
| SC28 | 既定の設定（`SNAPSHOT_MAX_WAIT=Some(5s)`：A-001 の PO 判断）で 300 ms ごとに 20 秒編集 | 発火のたび | 最初の編集から 5 秒ごとに `write`（連続入力の間も。失う編集は常に直前 5 秒以内：NFR-011）。SC02〜SC04 は最大待ちを外した設定（`with_max_wait(None)`）で「最後の編集から 5 秒」の規則を見る |
| SC29 | 最大待ちを外した設定（`with_max_wait(None)`）で 300 ms ごとに 20 秒編集 | 発火のたび | `write` 0 回、最後の編集から 5 秒後に 1 回（BRL-007 1。切り替えが効くこと） |
| SC30 | 1,000 タブを編集（`on_edit` 1,000 回） | 所要 | 1 回 ≤ 1 µs（`TabMap`〔`Vec<(u32, TabSnap)>` の線形探索〕の更新だけ。`#[ignore]` の計測テスト、Release。実装：deviations.md #27） |

追加の確認（番号は振らない）：`on_submitted` で復元したタブが書き込み中・エントリありになり結果を受ける、`any_over_limit`・`dir_state` の値、`on_written`／`on_failed` が常に最早の期限から `Set`／`Kill` を再計算する、失敗後の `on_edit` で張られたタイマーが新しい期限より遅ければ `Set(期限-now)`、`DirState::Failed` 中の編集で `NotYet` に戻る（実装：deviations.md #5・14）。

## 2. `recovery::manifest`（MF01〜MF20）

| ID | 入力 | 期待 |
| -- | -- | -- |
| MF01 | TBL-002 §2.4 の例と同じ値 | `write_manifest` の出力が例と同じキー・値（`new_eol` の行が加わる） |
| MF02 | MF01 の出力 | `parse_manifest` で同じ値（往復） |
| MF03 | `original_path = C:\a"b\c.rs`（`"`・`\`）、表示名に U+0007・U+007F | エスケープされ、往復で同じ |
| MF04 | `original_path = None`（新規） | `original_path` の行が無い、`new_file = true` |
| MF05 | `disk_mtime` が FILETIME で 100 ns の端数あり | 7 桁の小数で書き、往復で同じ FILETIME（`SnapshotEntry.disk_mtime: Option<u64>` は FILETIME のまま）（実装：deviations.md #3） |
| MF06 | 3 桁の小数の `disk_mtime`（TBL-002 の例） | 読める |
| MF07 | 1 MiB + 1 バイト | `TooLarge` |
| MF08 | `instance_id` がフォルダ名と違う | `IdMismatch` |
| MF09 | ルートの `instance_id` が無い | `MissingRoot("instance_id")`（ルートの必須はこれだけ。`app_version`・`written_at` が無くても有効で、省略時は `""`・0）（実装：deviations.md #3） |
| MF10 | エントリの `fnv1a64` が 15 桁 | そのエントリだけ無効（invalid=1）、他は有効 |
| MF11 | エントリに必須の `tab_id` が無い | そのエントリだけ無効 |
| MF12 | 知らないキー（ルート・エントリ） | 無視して有効 |
| MF13 | コメント行・空行・CRLF の改行 | 有効 |
| MF14 | 閉じていない文字列 | `Syntax { line }` |
| MF15 | 同じ `tab_id` が 2 つ | 2 つ目を無効 |
| MF16 | エントリ 1,001 件 | 1,001 件目以降を無効 |
| MF17 | `new_eol` が無い（古い形式） | `new_eol = None` で有効 |
| MF18 | `new_eol = "cr"` | そのエントリを無効 |
| MF19 | 整数の範囲外（`tab_id = 0`、`byte_len = -1`） | そのエントリを無効 |
| MF20 | `\u0041` 等のエスケープ、`\n` | 正しく読む |

追加の確認（番号は振らない）：`file` キーが `tab-<id>.bin` と違うエントリは無効、未知の表は読み飛ばす、`MAX_ENTRIES` は manifest にも定義（実装：deviations.md #3）。

## 3. `recovery::store`（ST01〜ST34、FakeFs）

`data = C:/d/UltraLightIDE`。`snap(tab, text)` は `SnapItem`（`Buffer::from_text`）。`snapshot_batch(items: impl AsRef<[SnapItem]>, now_ms)` は `Vec`・配列・スライスのどれでも渡せる（実装：deviations.md #16）。

| ID | 操作 | 期待 |
| -- | -- | -- |
| ST01 | `Store::new` | ファイルシステムへの呼び出し 0 回 |
| ST02 | `snapshot_batch([snap(1,"abc")])` | `recovery/<id>/`・`lock`（共有なしで開いたまま）・`tab-1.bin`＝`abc`・`manifest.toml`（エントリ 1、`byte_len=3`、`fnv1a64`）。呼び出しの順は `create_dir` → `create_lock` → `tab-1.bin` → `manifest.toml` |
| ST03 | BOM 付きのタブ | `tab-1.bin` に BOM が無く、`bom=true` |
| ST04 | 2 タブを 1 回で | 内容 2 回 → 目録 1 回 |
| ST05 | 2 回目の `snapshot_batch`（同じタブ） | `create_dir`・`create_lock` を呼ばない、内容と目録を置き換え |
| ST06 | `instance_id` の形 | `^\d{8}T\d{6}Z-\d+-[0-9a-f]{8}$`、ロックの内容 `pid=<n> started=<ISO>` |
| ST07 | 10 MB のタブ | `write_atomic_parts` の部分の数＝チャンクの数（連結しない：R-07）、ハッシュは `fnv1a(全体)` と同じ |
| ST08 | `create_dir` が 1 回だけ失敗 | 作り直して成功 |
| ST09 | `create_dir` が続けて失敗（`PermissionDenied`） | `DirFailed(PermissionDenied)`、ディスクに何も残らない |
| ST10 | `tab-2.bin` の書き込みだけ失敗（DiskFull） | `[Written 1, Failed 2]`、目録はタブ 1 だけ |
| ST11 | 目録の書き込みが失敗 | 全タブ `Failed`、前の目録が残る（原子的） |
| ST12 | `remove([1])` | 目録（1 を除く）→ `tab-1.bin` の削除の順。戻り値は失敗の数（NotFound は数えない）。目録の書き込みに失敗したら内容の削除を飛ばす（実装：deviations.md #6） |
| ST13 | `remove` で目録が空になった | 空の目録を書く（フォルダは残す） |
| ST14 | `finish(false)` | ロックを閉じ、フォルダを削除、`recovery/` が空なら削除 |
| ST15 | `finish(false)`、`recovery/` に他のフォルダ | 自分のフォルダだけ削除 |
| ST16 | `finish(true)` | ロックを閉じるだけ（フォルダ・目録・内容は残る） |
| ST17 | フォルダを作っていない `finish(false)` | 呼び出し 0 回 |
| ST18 | `scan`：`recovery/` に `A`（ロック使用中）・`B`（ロック開ける・目録 2 件）・自分 | 候補は `B` の 2 件、`A` に触らない（AC-011） |
| ST19 | `scan`：`B` のロックを確保したまま、2 つ目の `Store` が `scan` | 2 つ目は `B` を `InUse` として対象外 |
| ST20 | `scan`：ロックが無く目録あり | `create_lock` で確保して候補 |
| ST21 | `scan`：ロックも目録も無いフォルダ | `delete_permanent`、候補 0 |
| ST22 | `scan`：ロックが開ける・目録が無い | フォルダを削除 |
| ST23 | `scan`：目録が壊れている | `invalid=1`、`invalid_dir=B`、ファイルは残る、ロックを閉じる |
| ST24 | `scan`：エントリの `.bin` の大きさが違う・無い | そのエントリを `invalid` に数え、他は候補 |
| ST25 | `scan`：候補の並び | `saved_at` の古い順（フォルダをまたぐ） |
| ST26 | `scan`：有効 0・無効 0 | フォルダを削除、ロックを閉じる |
| ST27 | `read_entry`：正しい | `text`＝内容、`entry`。NotFound・TooLarge は `Invalid`（W-103）、それ以外の IO は `Io`（実装：deviations.md #8） |
| ST28 | `read_entry`：ハッシュが違う | `Invalid`、ファイルは残る |
| ST29 | `read_entry`：UTF-8 でない | `Invalid` |
| ST30 | `read_entry`：50 MB 超のエントリ | 読める（上限は `byte_len`。TBL-003 §4） |
| ST31 | `discard` | 元の目録（エントリを除く）→ 内容の削除 |
| ST32 | 全エントリを `discard` → `release` | 元のフォルダを削除、ロックを閉じる（`entries` が空・`left=0`・`unparsed=0` のときだけ。有効 0・無効ありのフォルダは確保を解いて残す）（実装：deviations.md #8） |
| ST33 | 一部だけ処理して `release`（Esc） | 何も削除せずロックを閉じる。次の `scan` で残りが候補 |
| ST34 | 他のフォルダの削除の失敗 | 無視（次の起動で再試行） |

追加の確認（番号は振らない）：書き込みが `NotFound` ならフォルダの消失とみて 1 回だけ作り直す、`instance_id()`・`entry_count()`、目録の読み込みの NotFound 以外の失敗は壊れた目録として数える（実装：deviations.md #6・8）。

## 4. `errlog`（EL01〜EL24）

| ID | 入力 | 期待 |
| -- | -- | -- |
| EL01 | `Record{Error, "fileio", "save_failed", PermissionDenied, 0x80070005, path}` | `2026-11-27T01:23:45.678Z ERROR [fileio] save_failed kind=PermissionDenied code=0x80070005 path="C:\work\a.rs"\n`（TBL-004 §2.2） |
| EL02 | `detail = Kv("keys", 3)` | `detail="keys=3"`（`Keys(vec!["a","b"])` は `keys=a,b`。detail は 256 バイトで切る）（実装：deviations.md #4） |
| EL03 | `detail = Text("thread=ulide-worker-io")`、フレーム 2 | 本体の行の後に `  #0 ulide.exe+0x1a2b3c\n  #1 …` |
| EL04 | パスに `"` と LF | `\"`・`\n` にエスケープ |
| EL05 | 1,500 バイトのパス | 1,024 バイト以内で末尾 `…`（UTF-8 の境界で切る） |
| EL06 | フレーム 64 個＋長いパスで 2,048 超 | 2,048 バイト以内、末尾 ` truncated=1\n` |
| EL07 | フレーム 80 個 | 64 個まで |
| EL08 | `Detail` の型 | `String` を入れられない（コンパイルの失敗を `trybuild` を使わずに型の定義で保証：`Detail` に `String` を持つ値が無いことをテストで列挙） |
| EL09 | 同じ (module,event,kind,path) を 0 s・30 s | 2 回目は `admit=false` |
| EL10 | EL09 の後 61 s | `admit=true` |
| EL11 | パスだけ違う | 両方 `admit=true` |
| EL12 | 257 種類 | 表は 256 件、最も古いものを忘れる |
| EL13 | `ErrLog::new` | スレッド 0、FakeFs の呼び出し 0 |
| EL14 | 最初の `record` | スレッドが 1 本、`append_locked` が 1 回 |
| EL15 | `record` の後に `flush(200ms)` | 書き終わっている |
| EL16 | ローテーション：`error.log` が 499,990 バイト、記録 100 バイト | `error.log` → `error.1.log`（前の `error.1.log` は置き換え）、新しい `error.log` に 1 行 |
| EL17 | `error.log` が 499,800 バイト、記録 100 バイト | 追記（ローテーションしない） |
| EL18 | 1 MB を超える量を記録（各 200 バイト × 6,000） | `error.log` と `error.1.log` が各 ≤ 500,000、合計 ≤ 1,000,000、最後の記録が `error.log` の最後の行（AC-014 の論理） |
| EL19 | `append_locked` が `Locked`（200 ms で取れない） | 捨てる、`dropped += 1`、通知しない |
| EL20 | データ領域が `None` | 何も書かない、`dropped += 1` |
| EL21 | `write_sync` | 呼んだスレッドで `append_locked` が 1 回、待ち行列を使わない（実装では待ち行列は `Mutex<VecDeque>`：deviations.md #27）。重複抑止を通さない（同じパニックも必ず記録）（実装：deviations.md #4） |
| EL22 | スレッドの本体がパニック | スレッドが終わり、以降の `record` は捨てて `dropped` に数える（IDE は続く）（実装：deviations.md #4） |
| EL23 | 2 つの `ErrLog`（2 つのウィンドウの模擬）が 1,000 件ずつ交互に | 行が混ざらない（FakeFs の `append_locked` は 1 回の追記を不可分に扱う。Win32 は PW の試験） |
| EL24 | 秘密の文字列 `ZQX-SECRET-7781` を含むファイルの保存の失敗を記録（パスには含まない） | 出力に秘密の文字列が無い（記録の型が内容を持てないことの確認） |

## 5. `clock`（CK01〜CK06、`crates/platform` の tests）

| ID | 入力 | 期待 |
| -- | -- | -- |
| CK01 | `iso8601_utc(0)` | `1970-01-01T00:00:00.000Z` |
| CK02 | 2026-11-27T01:30:12.004Z の ms | 往復で同じ |
| CK03 | うるう年 2028-02-29、2100-03-01 | 正しい |
| CK04 | `parse_iso8601_utc("2026-13-01T…")` | `None` |
| CK05 | `utc_parts` | 年月日時分秒 |
| CK06 | FILETIME ⇔ unix ms ⇔ 7 桁の ISO の往復 | 同じ FILETIME（`iso8601_utc_100ns`・`parse_iso8601_utc_100ns`）（実装：deviations.md #2） |
