# Contract: `ulide-core::close_flow` の終了の流れ（M-016 §4.1〜§4.4）

```rust
pub enum ExitStep {
    AskUnsaved(Vec<TabId>),        // C-001（並び順）
    SaveTab(TabId),
    AskRunning,                    // C-002
    Terminate { discard: bool },
    Abort,
}
pub enum ExitAnswer {
    SaveAnd, DiscardAnd, Proceed, Cancel,
    Saved { still_dirty: bool }, SaveFailed, SaveCancelled,
}
pub enum ExitPhase { AskingUnsaved, Saving, AskingRunning, Done }

impl ExitFlow {
    /// unsaved：確認の対象のタブ（タブバーの並び順）。running：いま実行中のターミナルがあるか
    pub fn start(unsaved: Vec<TabId>, running: bool) -> (ExitFlow, ExitStep);
    /// running はこの応答の時点の判定（SCR-006 §4 の再判定）。使わない応答では無視する
    pub fn on_answer(&mut self, a: ExitAnswer, running: bool) -> ExitStep;
    pub fn phase(&self) -> ExitPhase;
    pub fn is_done(&self) -> bool;
    /// 保存中のタブ（`Saving` のときだけ Some）
    pub fn saving(&self) -> Option<TabId>;
}
```

- 遷移は data-model §1.3 の表のとおり。`Done` の後の `on_answer` は常に `Abort`。
- 状態と合わない応答（例：`AskingUnsaved` で `Saved`、`AskingRunning` で `SaveAnd`）は `Abort` にして `Done`（防御、`TabCloseFlow` と同じ）。

## 単体テスト（表駆動、NFR-019：BRL-006 の C1〜C4 を網羅）

| ID | 開始（未保存, running） | 応答の列（running） | Step の列 |
| -- | -- | -- | -- |
| X01 | ([], false) | — | `Terminate{false}`（C1） |
| X02 | ([], true) | Proceed | `AskRunning` → `Terminate{false}`（C3） |
| X03 | ([], true) | Cancel | `AskRunning` → `Abort` |
| X04 | ([A], false) | SaveAnd, Saved{false} (false) | `AskUnsaved([A])` → `SaveTab(A)` → `Terminate{false}`（C2） |
| X05 | ([A], false) | DiscardAnd (false) | `AskUnsaved` → `Terminate{true}` |
| X06 | ([A], false) | Cancel | `AskUnsaved` → `Abort` |
| X07 | ([A,B], false) | SaveAnd, Saved{false}, Saved{false} | `SaveTab(A)` → `SaveTab(B)` → `Terminate{false}`（並び順） |
| X08 | ([A,B], false) | SaveAnd, SaveFailed | `SaveTab(A)` → `Abort`（B は保存しない） |
| X09 | ([A,B], false) | SaveAnd, Saved{false}, SaveCancelled | … → `Abort` |
| X10 | ([A], false) | SaveAnd, Saved{still_dirty:true} | `SaveTab(A)` → `Abort` |
| X11 | ([A], true) | DiscardAnd (true), Proceed | `AskUnsaved` → `AskRunning` → `Terminate{true}`（C4） |
| X12 | ([A], true) | DiscardAnd (true), Cancel | → `AskRunning` → `Abort`（discard を捨てる） |
| X13 | ([A], true) | DiscardAnd (false) | → `Terminate{true}`（その間にコマンドが終わった：再判定） |
| X14 | ([A], true) | SaveAnd, Saved{false} (true), Proceed | → `SaveTab(A)` → `AskRunning` → `Terminate{false}` |
| X15 | ([A], false) | SaveAnd, Saved{false} (true) | → `AskRunning`（保存の間にコマンドが始まった） |
| X16 | 各状態 | 状態と合わない応答 | `Abort`、`Done` の後は常に `Abort` |
