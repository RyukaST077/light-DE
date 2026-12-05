# Contract: キー対応表とメニューの差分（`specs/001-app-shell-skeleton/contracts/keymap.md` への追補、0.2.0）

## 1. 変更

| キー | 0.1.0 | 0.2.0 |
|---|---|---|
| Ctrl+Shift+O | フォルダーを開く | 割り当てなし |
| Ctrl+K → Ctrl+O | — | フォルダーを開く（ターミナル以外） |
| Ctrl+Shift+T | ターミナルの開閉 | 閉じたタブを開き直す（全体、ターミナルでも） |
| Ctrl+Shift+@（US：Ctrl+Shift+`） | — | ターミナルの開閉（全体、ターミナルでも） |

## 2. 追加

| キー | コマンド | 対象 |
|---|---|---|
| Ctrl+G | `edit.goto_line` | エディタ・ツリー |
| Ctrl+/（VK_OEM_2） | `edit.toggle_comment`（EditCmd） | エディタ |
| Alt+↑ / Alt+↓ | `MoveLines` | エディタ |
| Shift+Alt+↑ / ↓ | `CopyLines` | エディタ |
| Ctrl+Shift+K | `DeleteLines` | エディタ |
| Ctrl+L | `SelectLine` | エディタ |
| Ctrl+Enter / Ctrl+Shift+Enter | `InsertLine` | エディタ |
| Ctrl+]（VK_OEM_6） / Ctrl+[（VK_OEM_4） | `Indent` | エディタ |
| Ctrl+↑ / Ctrl+↓ | `view.scroll_line` | エディタ |
| Ctrl+PageUp / Ctrl+PageDown | `tab.prev` / `tab.next` | 全体（ターミナルでも） |
| Ctrl+,（VK_OEM_COMMA） | `app.settings` | 全体（ターミナルでも） |

行の編集（`EditCmd` で表すもの）は、今のエディタのキー（`EditorView::on_key`）と同じ経路で `EditCmd` を返す。キー対応表の `Command` にはしない
（メニューから呼ぶ `edit.toggle_comment` だけは `Command` も持つ）。

## 3. メニュー

| メニュー | 項目 | 表示するキー |
|---|---|---|
| ファイル | フォルダを開く(F)… | Ctrl+K Ctrl+O |
| ファイル | 閉じたタブを開き直す(R)（追加） | Ctrl+Shift+T |
| ファイル | 設定(T)… | Ctrl+, |
| 編集 | 行へ移動(G)…（追加） | Ctrl+G |
| 編集 | 行コメントの切り替え(M)（追加） | Ctrl+/ |

表示名：`VK_OEM_2` は「/」、`VK_OEM_4` は「[」、`VK_OEM_6` は「]」、`VK_OEM_COMMA` は「,」、`VK_PRIOR` は「PageUp」、`VK_NEXT` は「PageDown」。
メニューの表示はアクセスキーの文字を既存の項目と重ねない（実装で確かめる）。

## 4. ターミナルにフォーカスがあるとき IDE が処理するキー（M-034 §4.3 の追補）

既存（Ctrl+@、Ctrl+Tab/Shift+Tab、F6/Shift+F6、Alt+F4）＋ Ctrl+Shift+@、Ctrl+Shift+T、Ctrl+PageUp/PageDown、Ctrl+,。
ほかの新しいキー（Ctrl+K、Ctrl+G、Ctrl+L、Ctrl+/ など）はシェルへ渡す。
