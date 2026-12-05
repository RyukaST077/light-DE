# Contract: キー対応表とメニュー（FR-063、ASM-059、00_Screen_Common §3.6・§3.7、M-034）

> 0.2.0 の変更は specs/017-vscode-keybindings/contracts/keymap.md を参照（2026-12-06）。K03・K48〜K50 とメニューの該当行はそれに合わせて直した。

`crates/ui/src/keymap.rs` の静的な表が満たすべき対応。表駆動の単体テスト（`crates/ui/tests/keymap.rs`、または `keymap.rs` 内の `#[cfg(test)]`）は **下表の全行** を 1 行 1 ケースで確認する（SC-007、AC-076 のキー対応部分）。

## 1. キー → コマンド

`vk` は Win32 の仮想キーコード。修飾は完全一致。「領域」はフォーカス中の `Area`。

| # | キー | vk | 修飾 | 領域 | 期待する `KeyAction` |
| -- | -- | -- | -- | -- | -- |
| K01 | Ctrl+N | 0x4E | C | Editor | Run(FileNew) |
| K02 | Ctrl+O | 0x4F | C | Editor | Run(FileOpen) |
| K03 | Ctrl+Shift+O（0.2.0 で割り当てなし。Ctrl+K → Ctrl+O に変更） | 0x4F | C+S | Editor | PassToView |
| K04 | Ctrl+P | 0x50 | C | Editor | Run(FileQuickOpen) |
| K05 | Ctrl+S | 0x53 | C | Editor | Run(FileSave) |
| K06 | Ctrl+Shift+S | 0x53 | C+S | Editor | Run(FileSaveAs) |
| K07 | Ctrl+W | 0x57 | C | Editor | Run(TabClose) |
| K08 | Ctrl+Tab | 0x09 | C | Editor | Run(TabNext) |
| K09 | Ctrl+Shift+Tab | 0x09 | C+S | Editor | Run(TabPrev) |
| K10 | Ctrl+Z | 0x5A | C | Editor | Run(EditUndo) |
| K11 | Ctrl+Y | 0x59 | C | Editor | Run(EditRedo) |
| K12 | Ctrl+Shift+Z | 0x5A | C+S | Editor | Run(EditRedo) |
| K13 | Ctrl+X | 0x58 | C | Editor | Run(EditCut) |
| K14 | Ctrl+C | 0x43 | C | Editor | Run(EditCopy) |
| K15 | Ctrl+V | 0x56 | C | Editor | Run(EditPaste) |
| K16 | Ctrl+A | 0x41 | C | Editor | Run(EditSelectAll) |
| K17 | Ctrl+F | 0x46 | C | Editor | Run(EditFind) |
| K18 | Ctrl+H | 0x48 | C | Editor | Run(EditReplace) |
| K19 | Ctrl+@（VK_OEM_3） | 0xC0 | C | Editor | Run(ViewToggleTerminal) |
| K20 | Ctrl+B | 0x42 | C | Editor | Run(ViewToggleTree) |
| K21 | F6 | 0x75 | — | Editor | Run(ViewFocusNext) |
| K22 | Shift+F6 | 0x75 | S | Editor | Run(ViewFocusPrev) |
| K23 | Ctrl+Shift+← | 0x25 | C+S | Tree | Run(ViewResizePanel(-16)) |
| K24 | Ctrl+Shift+→ | 0x27 | C+S | Tree | Run(ViewResizePanel(+16)) |
| K25 | Ctrl+Shift+← | 0x25 | C+S | Terminal | Run(ViewResizePanel(-16)) |
| K26 | Ctrl+Shift+→ | 0x27 | C+S | Terminal | Run(ViewResizePanel(+16)) |
| K27 | Ctrl+Shift+← | 0x25 | C+S | Editor | PassToView（エディタでは単語選択：単位 #2） |
| K28 | F2 | 0x71 | — | Tree | Run(TreeRename) |
| K29 | Delete | 0x2E | — | Tree | Run(TreeDelete) |
| K30 | Ctrl+Alt+N | 0x4E | C+A | Tree | Run(TreeNewFile) |
| K31 | Ctrl+Alt+Shift+N | 0x4E | C+A+S | Tree | Run(TreeNewFolder) |
| K32 | Delete | 0x2E | — | Editor | PassToView |
| K33 | Ctrl+Shift+C | 0x43 | C+S | Terminal | Run(TerminalCopy) |
| K34 | Ctrl+Shift+V | 0x56 | C+S | Terminal | Run(TerminalPaste) |
| K35 | Alt+F4 | 0x73 | A | Editor | Run(AppExit) |
| K36 | Alt+F4 | 0x73 | A | Terminal | Run(AppExit) |
| K37 | Ctrl+C | 0x43 | C | Terminal | PassToShell |
| K38 | Ctrl+B | 0x42 | C | Terminal | PassToShell |
| K39 | Ctrl+V | 0x56 | C | Terminal | PassToShell |
| K40 | Ctrl+@ | 0xC0 | C | Terminal | Run(ViewToggleTerminal) |
| K41 | Ctrl+Tab | 0x09 | C | Terminal | Run(TabNext) |
| K42 | F6 | 0x75 | — | Terminal | Run(ViewFocusNext) |
| K43 | Ctrl+B | 0x42 | C | Tree | Run(ViewToggleTree) |
| K44 | Ctrl+N（IME 変換中） | 0x4E | C | Editor | PassToView（composing=true） |
| K45 | Ctrl+Shift+S と Ctrl+S の区別 | 0x53 | C+S | Editor | Run(FileSaveAs)（FileSave ではない） |
| K46 | 未定義（Ctrl+J） | 0x4A | C | Editor | PassToView |
| K47 | Ctrl+Z | 0x5A | C | Tree | PassToView（エディタ専用） |
| K48 | Ctrl+Shift+T（0.2.0 で閉じたタブを開き直す。ターミナルの代替は Ctrl+Shift+@） | 0x54 | CS | Editor | Run(TabReopenClosed) |
| K49 | Ctrl+Shift+T | 0x54 | CS | Tree | Run(TabReopenClosed) |
| K50 | Ctrl+Shift+T | 0x54 | CS | Terminal | Run(TabReopenClosed) |
| K51 | Ctrl+T | 0x54 | C | Terminal | PassToShell |
| K52 | （表示） | — | — | — | shortcut_text(ViewToggleTerminal) は Ctrl+@ のまま |

- Alt 単独・F10・Alt＋英字・Shift+F10・アプリケーションキーは `lookup` を通らず `Shell::on_input` が処理する（§2）。
- ConflictKeep／ConflictReload（Alt+K／Alt+R）は単位 #10 で追加する。

## 2. メニューの起動キー（Shell::on_input）

| # | 操作 | 期待 |
| -- | -- | -- |
| M01 | Alt の押下→離し（間に他のキーなし） | MenuBar にフォーカス、index 0、下線表示 |
| M02 | F10 | M01 と同じ |
| M03 | Alt+F | ファイル(F) を開く（Open{0}） |
| M04 | Alt+E／W／V／T | 編集／ワークスペース／表示／ターミナル を開く（Open{1..4}） |
| M05 | MenuBar で → | index+1（4 の次は 0） |
| M06 | MenuBar で Esc | Inactive、直前の領域へフォーカス |
| M07 | Alt+F4 | AppExit（メニューは開かない） |

## 3. メニュー定義（00_Screen_Common §3.7）

| メニュー | 項目（`label(access)` ショートカット → コマンド） |
| -- | -- |
| ファイル(F) | 新規作成(N) Ctrl+N → FileNew ／ ファイルを開く(O)… Ctrl+O → FileOpen ／ フォルダを開く(F)… Ctrl+K Ctrl+O → FileOpenFolder ／ ファイル名で開く(P)… Ctrl+P → FileQuickOpen ／ ── ／ 保存(S) Ctrl+S → FileSave ／ 名前を付けて保存(A)… Ctrl+Shift+S → FileSaveAs ／ タブを閉じる(C) Ctrl+W → TabClose ／ ── ／ 閉じたタブを開き直す(R) Ctrl+Shift+T → TabReopenClosed ／ ── ／ 設定(T)… Ctrl+, → AppSettings ／ ── ／ 終了(X) Alt+F4 → AppExit |
| 編集(E) | 元に戻す(U) Ctrl+Z ／ やり直し(R) Ctrl+Y ／ ── ／ 切り取り(T) Ctrl+X ／ コピー(C) Ctrl+C ／ 貼り付け(P) Ctrl+V ／ すべて選択(A) Ctrl+A ／ ── ／ 検索(F) Ctrl+F ／ 置換(H) Ctrl+H |
| ワークスペース(W) | 新しいファイル(N)… Ctrl+Alt+N ／ 新しいフォルダ(D)… Ctrl+Alt+Shift+N ／ 名前の変更(R) F2 ／ 削除(L) Delete |
| 表示(V) | ファイルツリー(T) Ctrl+B → ViewToggleTree ／ ターミナル(M) Ctrl+@ → ViewToggleTerminal ／ ── ／ 次のタブ(N) Ctrl+Tab ／ 前のタブ(P) Ctrl+Shift+Tab ／ ── ／ 次の領域へ(F) F6 → ViewFocusNext ／ 前の領域へ(B) Shift+F6 → ViewFocusPrev |
| ターミナル(T) | ターミナルを開く(O) Ctrl+@ → TerminalOpen ／ ターミナルを閉じる(C) → TerminalClose ／ ── ／ コピー(Y) Ctrl+Shift+C ／ 貼り付け(P) Ctrl+Shift+V |

- この単位で **有効（選べる）** 項目：表示(V) の ファイルツリー・ターミナル・次の領域へ・前の領域へ、ファイル(F) の 終了。それ以外はすべてグレー（FR-025、A-003）。
- テスト：メニュー数 5、各メニューの項目数・区切り線の位置、各項目のショートカット表示が §1 の束縛と一致すること、有効項目の集合が上記と一致すること。
