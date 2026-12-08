# Data Model: 複数ターミナルのタブ

すべて実行中だけ持ち、保存しない。

## 1. `ulide-term::list`

```rust
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct TermId(pub u32);          // 1 から。ウィンドウの中で使い回さない

pub struct Entry<T> {
    pub id: TermId,
    pub number: u32,                 // 表示の番号。使っていない最小の正の整数。閉じるまで不変
    opened_from: Option<TermId>,     // 加える直前に前面だったもの（起動の失敗で戻る先）
    pub value: T,
}

pub struct TermList<T> { items: Vec<Entry<T>>, active: usize, next_id: u32 }
```

不変条件：
- 空でなければ `active < items.len()`。空なら前面は無い。
- `number` は並びの中で重ならない。
- 並びは開いた順。

## 2. `app::terminal_flow`

```rust
pub(crate) struct Terminals {        // AppState.terminal: Option<Terminals>。最初に開くまで None
    list: TermList<TermTab>,
    closing: Vec<Session>,           // 並びから外し、終了を待っているもの
    view: TerminalView,              // 以下は共有（R-05）
    last_paint_us: Option<u64>,
    timer_armed: bool,
    drag: Option<Drag>,
    ime: Option<Composition>,
    ime_owner: Option<TermId>,       // R-10
    close_target: Option<TermId>,    // C-009 の対象（R-11）
    notifies: u32,
    frame_timer_fires: u32,
}
struct TermTab { session: Session, grid: (u16, u16), shell: String /* 開いたときのシェルのファイル名 */ }
```

## 3. `Session` の状態（`reopen` を消す）

```text
NotStarted --open--> Starting --spawned(Ok)--> Running --ended--> Exited(code)
                        |                         |                  |
                        +--spawned(Err)--> (並びから除く)             |
Starting / Running --close--> Closing --ended--> Closed（捨てる）      |
Exited --close--> Closed（すぐ捨てる） <------------------------------+
```

| 状態 | 置き場所 | 知らせ |
| -- | -- | -- |
| Starting・Running・Exited で前面、パネル表示中 | `list` | `Idle`／`Posted`／`Held`（描画中） |
| 同上で後ろ、またはパネル非表示 | `list` | `Held` |
| Closing | `closing` | `Held` |

## 4. `platform-win32`

```rust
pub struct Win32Pty {
    job: Arc<OnceLock<Job>>,                  // 外側。KILL_ON_JOB_CLOSE。最初の起動で作る
    sessions: Mutex<Vec<Weak<Shared>>>,       // R-03
    fail_next: AtomicBool,
}
struct Shared { window_job: Arc<OnceLock<Job>>, job: OnceLock<Job> /* 内側。制限なし */, /* ほかは今のまま */ }
```

`WindowJob` は `Job` に改名し、`Job::kill_on_close()`（外側）と `Job::plain()`（内側）で作り分ける。

## 5. 見出しの表示値（`ulide-ui`）

```rust
pub struct TermTabItem { pub id: u32, pub label: String, pub exited: bool }
```

`label` は「{number}: {シェルのファイル名}」。フォルダ・出力の内容は入れない（憲章 V）。

## 6. 測定用の要約（`TerminalProbe` の末尾に足す）

| 項目 | 内容 |
| -- | -- |
| `tabs` | `[番号, 状態, シェルの PID, 矩形 4 値]` の列（並びの順） |
| `active_number` | 前面の番号。無ければ 0 |
| `closing` | 終了待ちの数 |
| `add_rect` | 追加ボタンの矩形 |

既存の項目は前面のターミナルの値。並びが空なら `state` は `none`。
