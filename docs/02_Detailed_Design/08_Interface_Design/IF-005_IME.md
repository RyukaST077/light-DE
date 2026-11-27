# IF-005 IME

← [05 §5A IF-005](../../01_Project_Design/05_Feature_List.md)、FNC-023、FR-039、ADR-004、AC-050 ／ 共通仕様 → [00_Interface_Common](00_Interface_Common.md) ／ 画面 → SCR-001（エディタ・ターミナル）、SCR-002・SCR-003・ツリーの名前入力（TextInput）、00_Screen_Common §3.8

## 1. 概要
日本語 IME による入力で、変換中の文字列を IDE が自分でカーソル位置に描き（インライン表示）、確定した文字列を挿入する。候補ウィンドウ・変換位置を OS の IME に伝え、カーソルの近くに出させる。

## 2. 接続情報
- **接続先**：OS の IME（IMM32 経由。TSF ベースの IME も IMM32 の互換層で動く）
- **API**：`WM_IME_SETCONTEXT`、`WM_IME_STARTCOMPOSITION`、`WM_IME_COMPOSITION`、`WM_IME_ENDCOMPOSITION`、`WM_IME_NOTIFY`、`WM_IME_REQUEST`、`ImmGetContext`／`ImmReleaseContext`、`ImmGetCompositionStringW`、`ImmSetCompositionWindow`、`ImmSetCandidateWindow`、`ImmNotifyIME`、`ImmAssociateContextEx`
- **方式**：メインウィンドウのウィンドウプロシージャ（UI スレッド）
- **権限**：—

## 3. リクエスト仕様（IDE → IME）
| 契機 | 呼び出し | 内容 |
| -- | -- | -- |
| `WM_IME_SETCONTEXT` | `DefWindowProcW` へ渡す前に `lParam` から `ISC_SHOWUICOMPOSITIONWINDOW` を外す | IME 標準の変換ウィンドウを出さない（IDE がインライン表示する） |
| `WM_IME_STARTCOMPOSITION`、キャレットの移動 | `ImmSetCompositionWindow(CFS_POINT, キャレット左上)`、`ImmSetCandidateWindow(CFS_EXCLUDE, ptCurrentPos=キャレット左下, rcArea=キャレットの行の矩形)` | 候補ウィンドウを現在行に重ならない位置に出させる（FR-039）。座標はクライアント座標の物理ピクセル |
| フォーカスの移動 | 入力を受け付けない領域（ツリーの通常時、ボタン）では `ImmAssociateContextEx(hwnd, NULL, 0)` で IME を外し、入力欄・エディタ・ターミナルでは `IACE_DEFAULT` で戻す | IME のオン／オフ状態は OS が保持する |
| 変換の中断 | タブの切り替え・マウスでの別位置クリック・Esc 以外のショートカット実行時に `ImmNotifyIME(NI_COMPOSITIONSTR, CPS_COMPLETE, 0)` | 変換中の文字列を確定させてから操作する（入力を失わない）（仮置き I-22: 取り消し（CPS_CANCEL）より利用者の入力を守る） |
| `WM_IME_REQUEST(IMR_QUERYCHARPOSITION)` | 指定された文字位置の画面座標を返す | IME が候補ウィンドウの位置を調整するため |
| `WM_IME_REQUEST(IMR_RECONVERTSTRING)` | 0 を返す（対応しない） | 仮置き I-14 |

## 4. レスポンス仕様（IME → IDE）
### 正常系
| 通知 | 取得する内容 | IDE の扱い |
| -- | -- | -- |
| `WM_IME_COMPOSITION`（`GCS_COMPSTR`） | 変換中文字列（`GCS_COMPSTR`）、文節の属性（`GCS_COMPATTR`）、文節の区切り（`GCS_COMPCLAUSE`）、変換中のカーソル位置（`GCS_CURSORPOS`） | `editor.ime_composition` でインライン表示を更新（バッファは変えない）。表示は 00_Screen_Common §3.8 |
| `WM_IME_COMPOSITION`（`GCS_RESULTSTR`） | 確定文字列 | `editor.input` で挿入（ターミナルではシェルへ UTF-8 で送る）。このメッセージは `DefWindowProcW` へ渡さない（`WM_IME_CHAR`／`WM_CHAR` が重ねて届くのを防ぐ） |
| `WM_IME_ENDCOMPOSITION` | — | インライン表示を消す |
| `WM_IME_NOTIFY`（`IMN_OPENCANDIDATE` 等） | — | `DefWindowProcW` へ渡す（候補ウィンドウは IME が描く） |

- 確定文字列の長さの上限は設けない（IME の仕様に従う）。サロゲートペア・結合文字を含めてそのまま挿入する（FR-040）。

### エラー系
| 契機 | 扱い |
| -- | -- |
| `ImmGetContext` が NULL（IME が無効なウィンドウ状態） | 何もしない（通常の `WM_CHAR` 入力で動作する） |
| `ImmGetCompositionStringW` が負の値（`IMM_ERROR_*`） | その通知を無視する |

## 5. エラー時の挙動・リカバリ
- IME の不具合で変換中文字列が残った場合も、バッファは確定文字列でしか変わらないため、内容の破損は起きない。インライン表示は `WM_IME_ENDCOMPOSITION`、フォーカス喪失（`WM_KILLFOCUS`）で必ず消す。
- 受入は Windows 標準の日本語 IME で行う（AC-050）。他社製 IME は IMM32 の互換範囲で動作するが受入の対象外。
