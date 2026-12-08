# Data Model: ターミナル専用のウィンドウ

すべて実行中だけ持ち、保存しない。

## 1. 起動の種類（`app::startup`、純関数）

```rust
pub enum StartMode {
    Ide,
    TerminalWindow { cwd: PathBuf },   // 空ならホーム（シェルの起動側が決める）
}
pub fn parse(args: impl Iterator<Item = OsString>) -> StartMode;   // 先頭の exe 名は除いて渡す
```

| 引数 | 結果 |
| -- | -- |
| なし、`--terminal-window` で始まらない | `Ide`（今と同じ。ほかの引数は無視） |
| `--terminal-window <絶対パス>` | `TerminalWindow { cwd }` |
| `--terminal-window` だけ、相対パス、空 | `TerminalWindow { cwd: 空 }` |

2 つ目より後の引数は見ない。フォルダの有無は、シェルの起動のときに制御スレッドが確かめる（無ければホーム：PW12）。

## 2. `platform::launch`

```rust
pub trait WindowLauncher: Send + Sync {
    /// 待たずに戻る。結果は別のスレッドから 1 回だけ `done` へ。
    fn open_terminal_window(&self, cwd: PathBuf, done: Box<dyn FnOnce(Result<(), PlatformError>) + Send>);
}
```

## 3. `ui::Shell`

- `term_only: bool`（作るときに決め、変わらない）。不変条件：`term_only` なら `panels.tree_visible == false`、`panels.term_visible == true`、`focus ∈ {Terminal, MenuBar}`。

## 4. `app::AppState`

| 項目 | 型 | 意味 |
| -- | -- | -- |
| `term_cwd` | `Option<PathBuf>` | 専用ウィンドウの作業フォルダ。`Some` なら専用ウィンドウ。`working_dir` は、これがあれば使う |
| `launcher` | `Option<Arc<dyn WindowLauncher>>` | 無ければ（試験）何もしない |
| `launch_errors` | `Arc<Mutex<Vec<PlatformError>>>` | 起動の失敗。`notified` で取り出して E-302 を出す |

## 5. 専用ウィンドウの状態

```text
作成 → 最初の resized でターミナル 1 を起動 → 使用中 ⇄ 確認中（C-002・C-009）
起動の失敗（並びが空） → E-301 → OK → 閉じる
最後の 1 つを閉じた → 閉じる
× ・Alt+F4 → 実行中なら C-002 → 閉じる
閉じる → ウィンドウを破棄 → シェルを最大 3.5 秒待つ → プロセスの終了
```
