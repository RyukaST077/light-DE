# M-035 ui_theme

← FNC-033、FNC-024、SCR-001、SCR-004、IF-008、FR-027、FR-041、FR-054、FR-061、FR-062、ASM-061、ASM-102、AC-074、TBL-001 ／ 画面 → [00_Screen_Common](../07_Screen_Design/00_Screen_Common.md) §3.1（UI フォント）、§3.10（配色） ／ → M-013、M-022、M-029〜M-033

## 1. 概要
テーマ（ライト／ダーク）の決定と配色トークン、エディタ・ターミナル・UI のフォント指定を解決する。テーマ・フォントの変更時にウィンドウ全体を 1 回だけ描き直させる（再起動不要：AC-074）。OS 標準ダイアログには適用しない（ASM-102）。

## 2. パッケージ/配置
- **Package**: `ulide-ui`
- **File**: `crates/ui/src/theme.rs`

## 3. 依存関係
- M-013 settings：`appearance.theme`、`editor.*`、`terminal.*` のフォント名・サイズ
- `Display`（M-020、実装は M-021・M-022：IF-008）：OS のアプリモード、フォントの存在確認、タイトルバーのダークモード

## 4. 公開メソッド/関数定義
### 4.1 `resolve_theme`
#### 引数
| 引数名 | 型 | 必須 | 説明 |
| -- | -- | -- | -- |
| setting | `Option<ThemeSetting>` | 〇 | 設定の値（省略なら `None`） |
| os_light | `impl FnOnce() -> Option<bool>` | 〇 | OS のアプリモードの取得（IF-008。設定が省略のときだけ呼ぶ） |

#### 返り値
| 型 | 説明 |
| -- | -- |
| `&'static Theme` | `LIGHT` または `DARK` |

#### 処理フロー
1. 設定に値があればそれを使う。
2. 無ければ OS のアプリモード（起動時に 1 回だけ：仮置き S-23、I-16）。取得できなければライト。

### 4.2 `resolve_fonts`
| 引数名 | 型 | 必須 | 説明 |
| -- | -- | -- | -- |
| s | `&Settings` | 〇 | 設定 |
| exists | `impl Fn(&str) -> bool` | 〇 | DirectWrite のシステムフォントにファミリーがあるか（IF-008） |

- 返り値 `Fonts { editor: FontSpec, terminal: FontSpec, ui: FontSpec }`。
- エディタ・ターミナル：設定のファミリーが無ければ既定 `Cascadia Mono`、それも無ければ `Consolas`（TBL-001、仮置き D-06）。サイズは pt のまま持ち、px への換算（`pt × DPI / 72`）は M-022 が DPI ごとに行う（07 共通 §3.4）。
- UI：`Segoe UI` 9 pt、日本語のフォールバックは DirectWrite に任せる（仮置き S-01）。

### 4.3 `ansi_color`
| 引数名 | 型 | 必須 | 説明 |
| -- | -- | -- | -- |
| c | `TermColor`（M-018） | 〇 | `Indexed(0..=255)`／`Rgb(r,g,b)`／`DefaultFg`／`DefaultBg` |

- 0〜15＝テーマのパレット、16〜231＝6×6×6 の色立方体（各成分 `0, 95, 135, 175, 215, 255`）、232〜255＝灰色（`8 + 10 × (n − 232)`）、RGB はそのまま（BRL-014、07 共通 §3.10）。`DefaultFg`／`DefaultBg`＝トークン `fg`／`bg`。

### 4.4 `apply`
- テーマまたはフォントが変わったとき：(1) `Window::set_dark_titlebar(theme.is_dark)`（`DWMWA_USE_IMMERSIVE_DARK_MODE`）(2) M-022 のテキスト形式・グリフキャッシュの破棄を依頼 (3) M-030〜M-032 の行レイアウトキャッシュ・セル寸法を作り直す (4) ウィンドウ全体を無効化して 1 回描画。

## 5. 内部構造
配色の値は 07 共通 §3.10 の表をそのまま定数にする（`0xRRGGBB`）。

```rust
pub struct Theme {
    pub is_dark: bool,
    pub bg: Color, pub fg: Color, pub chrome_bg: Color, pub chrome_fg: Color, pub chrome_hover: Color,
    pub tab_active_bg: Color, pub selection: Color, pub current_line: Color,
    pub line_number: Color, pub line_number_current: Color, pub caret: Color, pub focus_border: Color,
    pub tree_selected_bg: Color, pub warning: Color, pub error: Color, pub conflict_bar_bg: Color,
    pub syntax_keyword: Color, pub syntax_string: Color, pub syntax_char: Color,
    pub syntax_comment: Color, pub syntax_number: Color,
    pub term_ansi: [Color; 16],
}
pub static LIGHT: Theme = Theme { is_dark: false, bg: rgb(0xFFFFFF), fg: rgb(0x1F1F1F), /* … 07 共通 §3.10 ライト列 */ };
pub static DARK: Theme  = Theme { is_dark: true,  bg: rgb(0x1E1E1E), fg: rgb(0xD4D4D4), /* … ダーク列 */ };
pub struct FontSpec { pub family: String, pub size_pt: f32 }
```

ターミナルの 16 色（07 共通 §3.10 の「One Half Light 相当」「Campbell 相当」の具体値）（仮置き M-53: Windows Terminal の同名配色の公開値。0〜7 が通常、8〜15 が明るい色）：

| 番号 | ライト（One Half Light） | ダーク（Campbell） |
| -- | -- | -- |
| 0〜7 | `#383A42` `#E45649` `#50A14F` `#C18301` `#0184BC` `#A626A4` `#0997B3` `#FAFAFA` | `#0C0C0C` `#C50F1F` `#13A10E` `#C19C00` `#0037DA` `#881798` `#3A96DD` `#CCCCCC` |
| 8〜15 | `#4F525D` `#DF6C75` `#98C379` `#E4C07A` `#61AFEF` `#C577DD` `#56B5C1` `#FFFFFF` | `#767676` `#E74856` `#16C60C` `#F9F1A5` `#3B78FF` `#B4009E` `#61D6D6` `#F2F2F2` |

- ターミナルの既定の前景・背景はエディタと同じ `fg`／`bg`（パレットの 0・7 ではない）。

## 6. エラーハンドリング
- OS のアプリモードが取得できない → ライト。フォントが見つからない → 既定、さらに `Consolas`。どちらもエラー表示はしない（起動時の設定の不正は M-013 の W-002 で通知済み）。
- `DwmSetWindowAttribute` の失敗は無視する（IF-008 §4）。
