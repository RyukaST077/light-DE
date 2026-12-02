# 外部変更の監視の試作（単位 #10 T002）

## 測定方法

Windows x64 の Release ビルドを次のコマンドで実行する。

```powershell
cargo run --release --locked --manifest-path prototype/fswatch/Cargo.toml
```

各ケースは一時フォルダを使い、終了時に作成したフォルダとファイルを片づける。監視は `FILE_LIST_DIRECTORY` と `FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE`、`FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED` で開く。監視ごとに I/O 完了ポート1つとスタック64 KiBの受信スレッド1本を使う。受信バッファをコピーし、次の I/O を発行してからコピーを解析する。通知後150 msまでの待ちは `GetQueuedCompletionStatus` のタイムアウトで行い、通知がなければ無期限に待つ。

大量変更は、完了をすぐに取り出す回と、完了の取り出しだけを変更の終了まで遅らせる回を測る。遅らせる回でも最初の `ReadDirectoryChangesW` は変更前に発行済み。64 KiB は再帰監視で1万ファイルの作成・削除、4 KiB は非再帰監視で千ファイルの作成を行う。CPUは受信スレッドのカーネル時間とユーザー時間の合計を `GetThreadTimes` で読み、メモリはプロセス全体のプライベートワーキングセット（PWS）を `PROCESS_MEMORY_COUNTERS_EX2.PrivateWorkingSetSize` で読む。PWS は起動前・監視の発行直後・通知の処理後に採取する。

参照：[ReadDirectoryChangesW](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-readdirectorychangesw) ・[GetQueuedCompletionStatus](https://learn.microsoft.com/en-us/windows/win32/api/ioapiset/nf-ioapiset-getqueuedcompletionstatus) ・[FILE_NOTIFY_INFORMATION](https://learn.microsoft.com/en-us/windows/win32/api/winnt/ns-winnt-file_notify_information) ・[CancelIoEx](https://learn.microsoft.com/en-us/windows/win32/api/ioapiset/nf-ioapiset-cancelioex)

## 実測結果

2026-12-02、Thirdwave RM5C-R36、Core i5-12400、Windows 11 Home 25H2 x64（26200.9974）、NTFS のローカル一時フォルダ。試作は終了コード 0、試験用の一時フォルダの残存は0件。

- 空のフォルダを監視し、変更のない5秒間の受信スレッド CPU は **0.00 ms**。50ファイルを12.10 msで作り、50件を1回で受け取った。最初の完了から送信まで **150.93 ms**、作成開始から受信まで151.21 ms。
- 同じケースのプロセス PWS は 557,056 → 716,800 → 716,800 B。監視を発行した後の増加は **156 KiB**（スレッドと受信用・再発行用の確保を含む）。監視スレッドだけの PWS は計測していない。

| 受信バッファと取得方法 | 変更処理の実時間 | 通知レコード | 完了パケット（0バイト） | `ERROR_NOTIFY_ENUM_DIR` | 受信スレッドの増分 CPU | 監視直後・処理後の PWS 増分 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 64 KiB、即時取得 | 2,784.84 ms | 20,000 | 19,946（0） | 0 | 62.50 ms | +144 / +160 KiB |
| 64 KiB、取得を遅延 | 2,371.45 ms | 1 | 2（1） | 0 | 0.00 ms | +148 / +160 KiB |
| 4 KiB、即時取得 | 142.64 ms | 1,000 | 1,000（0） | 0 | 0.00 ms | +20 / +24 KiB |
| 4 KiB、取得を遅延 | 202.22 ms | 1 | 2（1） | 0 | 0.00 ms | +24 / +28 KiB |

取得を遅らせると、最初の完了の1件は読めたが、次の完了は両サイズとも0バイトだった。CPU は OS の計測値で、小さい負荷では粒度のため 0.00 ms になりうる。測定中の PWS はプロセス全体の値なので、各増分には同じケースの監視開始前を使った。

原子的な上書きの通知順は次のとおり。作成と書き込みの後、バッファの送信を待つかどうかで、同じ通知列が1回または2回に分かれた。

| まとまり | 受信した順序 |
| --- | --- |
| 150 ms 内に上書き | 一時の追加 → 一時の更新 → 置換前ファイルの削除 → 一時の名前変更元 → 置換後ファイルの名前変更先 |
| 送信を待って上書き | 1回目は一時の追加 → 一時の更新。2回目は置換前ファイルの削除 → 一時の名前変更元 → 置換後ファイルの名前変更先 |

監視対象のフォルダを削除したときは、保留中の完了から `ERROR_ACCESS_DENIED`（5）を受け取った。監視対象を直接名前変更したときは500 ms以内に完了がなく、その後、移動先でのファイル作成を元の監視ハンドルが受け取った。親フォルダの非再帰監視では、同じ名前変更から旧名の `RenamedFrom` と新名の `RenamedTo` が届いた。対象の旧パスが消えたことを反映するには、開いた対象の通知に加え、親でのディレクトリ名の変更を同じ完了ポートとスレッドで受ける必要がある。
