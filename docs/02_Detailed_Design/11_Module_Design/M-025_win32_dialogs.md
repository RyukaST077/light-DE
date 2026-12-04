# M-025 win32_dialogs

← FNC-003、FNC-007、FNC-009、FNC-013、FNC-014、FNC-022、FNC-026、FNC-028、FNC-032、FNC-033、FNC-035、SCR-004、SCR-005、SCR-006、SCR-007、SCR-008、SCR-009、SCR-011、SCR-012、SCR-013、SCR-014、SCR-015、SCR-016、SCR-017、SCR-018、IF-007、ADR-018、ASM-102、RSK-101、仮置き S-20、S-43、S-44、I-04 ／ → [M-020](M-020_platform.md)、M-002、M-013、M-036

## 1. 概要
OS 標準のダイアログを実装する（`Dialogs` トレイト）。
- 確認・エラー（C-／E-）：`TaskDialogIndirect`（07 共通 §3.2.1）
- ファイル・フォルダ選択：IF-007（SCR-015〜017、SCR-004 の参照）
- 設定ダイアログ（SCR-004）：メモリ上のダイアログテンプレートと標準コントロール
文言は呼び出し側（M-036）が作り、このモジュールは表示と選択結果の返却だけを行う。テーマは適用しない（ASM-102）。

## 2. パッケージ/配置
- **Package**：`ulide-platform-win32`
- **File**：`crates/platform-win32/src/dialogs.rs`、`settings_dialog.rs`

## 3. 依存関係 (Dependencies)
- `windows`（`Win32_UI_Controls`（TaskDialog、アップダウン）、`Win32_UI_Shell`（`IFileOpenDialog`／`IFileSaveDialog`、`SHCreateItemFromParsingName`）、`Win32_System_Com`）
- M-021（親 `HWND`）、M-022（フォント一覧：`font_families`）

## 4. 公開メソッド/関数定義
### 4.1 `task(&TaskSpec) -> u32`
#### 概要
確認・エラーのダイアログを表示し、選ばれたボタンの ID を返す。
#### 引数
| 引数名 | 型 | 必須 | 説明 |
| -- | -- | -- | -- |
| spec | `&TaskSpec`（M-020 §5） | 〇 | アイコン、主文、補足、詳細（E- の展開領域：SCR-018）、ボタン（ID とアクセスキー付き文言）、既定ボタン、Esc・× の扱い |
#### 処理フロー
1. COM を初期化していなければ `CoInitializeEx(COINIT_APARTMENTTHREADED)`（I-04）。
2. `TASKDIALOGCONFIG`：`hwndParent`＝メインウィンドウ、`pszWindowTitle`＝製品名、`pszMainIcon`＝`TD_WARNING_ICON`／`TD_ERROR_ICON`／`TD_INFORMATION_ICON`、`pszMainInstruction`、`pszContent`、`pszExpandedInformation`（あれば）、`pButtons`（カスタムボタン）、`nDefaultButton`、`dwFlags`＝`TDF_POSITION_RELATIVE_TO_WINDOW`（＋ `spec.on_cancel` があれば `TDF_ALLOW_DIALOG_CANCELLATION`）。
3. `TaskDialogIndirect` の戻り値が `IDCANCEL` なら `spec.on_cancel` の ID を返す（仮置き M-45: キャンセルボタンが無いダイアログの Esc・× も意味を決めておく。SCR-007 は「後で確認する」（S-43）、SCR-018 は OK）。
#### 主な使い方（呼び出し側：M-002、M-016）
| 画面 | ボタン（ID） | 既定 | Esc・× |
| -- | -- | -- | -- |
| SCR-005（C-001） | 保存して終了(S)／保存せずに終了(N)／キャンセル | 保存して終了 | キャンセル |
| SCR-006（C-002）、SCR-014（C-009） | 終了する(E)・閉じる(C)／キャンセル | キャンセル | キャンセル |
| SCR-007（C-003） | 復元する(R)／破棄する(D) | 復元する | 後で確認する |
| SCR-008（C-004） | 保存して閉じる(S)／保存せずに閉じる(N)／キャンセル | 保存して閉じる | キャンセル |
| SCR-009（C-005）、SCR-011（C-006） | 上書きする(O)／キャンセル | キャンセル | キャンセル |
| SCR-012（C-007）、SCR-013（C-008） | ごみ箱へ移動(D)・完全に削除する(D)／キャンセル | キャンセル | キャンセル |
| SCR-018（E-） | OK | OK | OK |

### 4.2 `pick(&PickSpec) -> Result<PickResult, PlatformError>`
#### 処理フロー（IF-007 §3、§4）
1. `CoCreateInstance(CLSID_FileOpenDialog／CLSID_FileSaveDialog)`。
2. `GetOptions` に IF-007 §3 のオプションを加えて `SetOptions`（`save_file` は `FOS_OVERWRITEPROMPT` を外す：S-44）。`SetTitle`、`SetFileTypes`、`SetFolder`（`SHCreateItemFromParsingName` が失敗したら省略）、`SetFileName`。`SetClientGuid` は呼ばない。
3. `Show(hwnd)`：`HRESULT_FROM_WIN32(ERROR_CANCELLED)` → `Cancelled`。`S_OK` → `GetResult` → `GetDisplayName(SIGDN_FILESYSPATH)` → `CoTaskMemFree`。
4. その他の失敗は `Internal`（E-901）。

### 4.3 `settings(&mut dyn SettingsHandler) -> SettingsClosed`
#### 概要
SCR-004 の設定ダイアログをモーダルで表示する。検証・反映・保存は `SettingsHandler`（M-002 経由で M-013）が行う。
#### 処理フロー
1. メモリ上に `DLGTEMPLATEEX` を組み立てる（`DS_SETFONT | DS_SHELLFONT | DS_MODALFRAME | WS_CAPTION | WS_SYSMENU`、フォント Segoe UI 9 pt、サイズ・配置は §5 の表：仮置き M-46）。
2. `DialogBoxIndirectParamW(hinst, template, hwnd, dlg_proc, handler へのポインタ)`。
3. `WM_INITDIALOG`：`handler.current()` の値を各コントロールへ入れる。フォントのコンボボックスは `font_families()` を等幅 → その他の順に、それぞれ名前順で入れる（S-38）。アップダウンは `UDM_SETRANGE32(6, 72)`。［適用］は無効にする。
4. 値の変更（`EN_CHANGE`、`CBN_SELCHANGE`）：［適用］を有効にする。
5. ［参照］：§4.2 を `OpenFile`（種類「実行ファイル (*.exe)」）で呼び、選ばれたらシェルの欄へ入れる。
6. ［適用］・［OK］：全コントロールの値を `SettingsInput` に集め `handler.apply(input)`。
   - `Err(Invalid { field, .. })`：`handler` 側が E-401 を表示済み。該当コントロールへ `SetFocus`・全選択し、ダイアログに留まる（S-20）。
   - `Ok(SaveFailed)`：E-402 は表示済み。［OK］ならダイアログを閉じる。
   - `Ok(Applied)`：［OK］なら `EndDialog(IDOK)`、［適用］なら［適用］を無効に戻す。
7. ［既定に戻す］：`handler.reset()` の戻り値（既定値）を各コントロールへ入れる（反映・保存は `handler` が行う：S-39）。
8. ［キャンセル］・Esc・×：`EndDialog(IDCANCEL)`。
- 単位 #13 の注記（specs/014-settings-theme-font、R-04、R-11）：設定ダイアログと呼び出し側のやり取りは `SettingsHandler` トレイトではなく、`DialogRequest::Settings` ＋ `WindowHandler::settings_apply`／`settings_reset`（戻り値 `SettingsReply`）で行い、既存の後回しのダイアログの仕組みに乗せる。ダイアログの tag は 18、コントロール ID は 1001〜1013、テンプレートはメモリ上の `DLGTEMPLATEEX`（`crates/platform-win32/src/settings_dialog.rs`）。

## 5. 内部構造 (Struct/Member)
```rust
pub trait SettingsHandler {
    fn current(&self) -> SettingsInput;
    fn font_families(&self) -> Vec<FontFamily>;            // M-022 §4.7
    fn apply(&mut self, v: SettingsInput) -> Result<ApplyOutcome, InvalidField>;
    fn reset(&mut self) -> SettingsInput;
}
pub struct SettingsInput {
    pub theme: ThemeChoice,                 // FollowOs / Light / Dark
    pub editor_font: String, pub editor_size: String,     // 文字列のまま渡し、検証は M-013
    pub new_file_eol: Eol,
    pub term_font: String, pub term_size: String,
    pub shell: String,
    pub exclude: String,                    // 複数行のまま（行への分割・検証は M-013）
}
pub enum ApplyOutcome { Applied, SaveFailed }
pub struct InvalidField { pub control: SettingsControl }
```

コントロール（DLU、仮置き M-46: SCR-004 §1 の配置を 1 案として固定し、表示確認で調整する）：

| ID | 種別 | 位置 x,y,w,h |
| -- | -- | -- |
| `IDC_THEME` | COMBOBOX（`CBS_DROPDOWNLIST`） | 110,14,150,100 |
| `IDC_EDITOR_FONT`／`IDC_TERM_FONT` | COMBOBOX（`CBS_DROPDOWNLIST \| WS_VSCROLL`） | 110,44／110,98,150,160 |
| `IDC_EDITOR_SIZE`／`IDC_TERM_SIZE` | EDIT（`ES_NUMBER`）＋ `UPDOWN_CLASS`（`UDS_SETBUDDYINT \| UDS_ALIGNRIGHT`） | 110,60／110,114,40,12 |
| `IDC_EOL` | COMBOBOX | 110,76,60,40 |
| `IDC_SHELL` ／ `IDC_SHELL_BROWSE` | EDIT（`ES_AUTOHSCROLL`、最大 260 文字）／BUTTON | 110,130,180,12 ／ 294,129,50,14 |
| `IDC_EXCLUDE` | EDIT（`ES_MULTILINE \| ES_WANTRETURN \| WS_VSCROLL`） | 14,170,330,80 |
| `IDC_RESET`、`IDOK`、`IDCANCEL`、`IDC_APPLY` | BUTTON | 下端 1 行 |

## 6. エラーハンドリング
- `TaskDialogIndirect` の失敗（comctl32 v6 を読めない等）：`MessageBoxW` で同じ主文・補足を表示する（仮置き M-47: 確認を出せずに操作が進むことを防ぐ縮退）。ボタンは 3 択（SCR-005、SCR-008）を `MB_YESNOCANCEL`（はい＝保存して〜、いいえ＝保存せずに〜）、2 択を `MB_OKCANCEL | MB_DEFBUTTON2`（OK＝実行、既定はキャンセル）、SCR-007 を `MB_YESNO`（はい＝復元）、エラーを `MB_OK` に対応付ける。エラーログに ERROR。
- キャンセルのボタンは共通ボタン `TDCBF_CANCEL_BUTTON`（`IDCANCEL`）で出し、Esc・× と同じ ID にする。
- `pick` の失敗：`Internal`（E-901：S-47）。
- 設定ダイアログの作成失敗：`Internal`（E-901）。
