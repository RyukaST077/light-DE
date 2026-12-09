//! 設定（TBL-001、BRL-016、ADR-012）：読み込み・検証・書き出し・差分。
//!
//! OS・GUI に依存しない（憲章 原則 IV）。ファイルの読み取り結果（`ReadOutcome`）と、フォントの有無の判定
//! （`font_exists`）は app が渡す。TOML は自前の小さな読み取り（`toml`、R-01）で扱う。

pub mod toml;

use crate::Eol;
use toml::Value;

/// 設定ファイル名（`%LOCALAPPDATA%\UltraLightIDE\` の下）
pub const FILE_NAME: &str = "settings.toml";
/// ファイルサイズの上限（超過は形式不正：BRL-016 C2）
pub const MAX_FILE: u64 = 64 * 1024;
/// フォントの既定値
pub const DEFAULT_FONT: &str = "Cascadia Mono";
/// 既定のフォントが無いときの代替
pub const FALLBACK_FONT: &str = "Consolas";

const DEFAULT_SIZE: u8 = 11;
const SIZE_RANGE: std::ops::RangeInclusive<i64> = 6..=72;
const MAX_FONT_CHARS: usize = 64;
const MAX_SHELL_CHARS: usize = 260;
const MAX_EXCLUDE_ITEMS: usize = 100;
const MAX_EXCLUDE_CHARS: usize = 260;

/// テーマの選択。`System` は OS のアプリモードに従い、ファイルには書かない。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThemeChoice {
    System,
    Light,
    Dark,
}

/// フォントの指定。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FontChoice {
    pub family: String,
    pub size_pt: u8,
}

impl FontChoice {
    fn default_font() -> FontChoice {
        FontChoice {
            family: DEFAULT_FONT.to_string(),
            size_pt: DEFAULT_SIZE,
        }
    }
}

/// 検証済みの設定。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    pub theme: ThemeChoice,
    pub editor_font: FontChoice,
    pub new_file_eol: Eol,
    pub terminal_font: FontChoice,
    pub shell: String,
    pub exclude: Vec<String>,
    pub git_status: bool,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            theme: ThemeChoice::System,
            editor_font: FontChoice::default_font(),
            new_file_eol: Eol::Lf,
            terminal_font: FontChoice::default_font(),
            shell: "cmd.exe".to_string(),
            exclude: Vec::new(),
            git_status: true,
        }
    }
}

/// ファイルの読み取り結果（app が `FsOps` の結果から作る）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReadOutcome {
    NotFound,
    Failed,
    TooLarge,
    Bytes(Vec<u8>),
}

/// 形式不正（C2）の理由。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BrokenKind {
    Read,
    TooLarge,
    NotUtf8,
    Syntax { line: u32 },
    Version,
}

/// 読み込み時の通知。`W002` は不正だった項目名（重複なし・出現順・全件）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Notice {
    None,
    W001(BrokenKind),
    W002(Vec<String>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoadResult {
    pub settings: Settings,
    pub notice: Notice,
}

fn broken(k: BrokenKind) -> LoadResult {
    LoadResult {
        settings: Settings::default(),
        notice: Notice::W001(k),
    }
}

/// 除外対象の 1 要素が文法に合うか（TBL-001 §5）。空・先頭/末尾の `/`・空の階層・`..`・`\`・制御文字は不可。
pub fn valid_exclude_item(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with('/')
        && !s.ends_with('/')
        && !s.contains('\\')
        && !s.chars().any(char::is_control)
        && s.split('/').all(|c| !c.is_empty() && c != "..")
}

fn char_len_in(s: &str, max: usize) -> bool {
    let n = s.chars().count();
    (1..=max).contains(&n)
}

fn shell_ok(s: &str) -> bool {
    char_len_in(s, MAX_SHELL_CHARS) && !s.chars().any(|c| c.is_control() || c == '"')
}

fn exclude_item_ok(s: &str) -> bool {
    char_len_in(s, MAX_EXCLUDE_CHARS) && valid_exclude_item(s)
}

/// 設定ファイルの内容から `Settings` を作る（BRL-016 C1〜C3）。どんな入力でも panic しない。
///
/// `font_exists` は既定のフォント名と違うときだけ呼ぶ。
pub fn load(read: ReadOutcome, font_exists: &dyn Fn(&str) -> bool) -> LoadResult {
    let bytes = match read {
        ReadOutcome::NotFound => {
            return LoadResult {
                settings: Settings::default(),
                notice: Notice::None,
            };
        }
        ReadOutcome::Failed => return broken(BrokenKind::Read),
        ReadOutcome::TooLarge => return broken(BrokenKind::TooLarge),
        ReadOutcome::Bytes(b) => b,
    };
    if bytes.len() as u64 > MAX_FILE {
        return broken(BrokenKind::TooLarge);
    }
    let body = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes);
    let Ok(src) = std::str::from_utf8(body) else {
        return broken(BrokenKind::NotUtf8);
    };
    let entries = match toml::parse(src) {
        Ok(e) => e,
        Err(e) => return broken(BrokenKind::Syntax { line: e.line }),
    };
    if entries
        .iter()
        .any(|(k, v)| k == "schema_version" && *v != Value::Int(1))
    {
        return broken(BrokenKind::Version);
    }
    let mut s = Settings::default();
    let mut bad: Vec<String> = Vec::new();
    for (key, v) in &entries {
        if !apply(&mut s, key, v, font_exists) {
            bad.push(key.clone());
        }
    }
    let notice = if bad.is_empty() {
        Notice::None
    } else {
        Notice::W002(bad)
    };
    LoadResult {
        settings: s,
        notice,
    }
}

/// 1 キーを反映する。不正（未知のキー・型違い・範囲外）なら `false`（既定値のまま）。
fn apply(s: &mut Settings, key: &str, v: &Value, font_exists: &dyn Fn(&str) -> bool) -> bool {
    let font = |v: &Value| match v {
        Value::Str(f)
            if char_len_in(f, MAX_FONT_CHARS) && (f == DEFAULT_FONT || font_exists(f)) =>
        {
            Some(f.clone())
        }
        _ => None,
    };
    let size = |v: &Value| match v {
        Value::Int(n) if SIZE_RANGE.contains(n) => u8::try_from(*n).ok(),
        _ => None,
    };
    match key {
        "schema_version" => true,
        "appearance.theme" => match v {
            Value::Str(t) if t == "light" => set(&mut s.theme, ThemeChoice::Light),
            Value::Str(t) if t == "dark" => set(&mut s.theme, ThemeChoice::Dark),
            _ => false,
        },
        "editor.font_family" => font(v).is_some_and(|f| set(&mut s.editor_font.family, f)),
        "editor.font_size" => size(v).is_some_and(|n| set(&mut s.editor_font.size_pt, n)),
        "editor.new_file_eol" => match v {
            Value::Str(t) if t == "lf" => set(&mut s.new_file_eol, Eol::Lf),
            Value::Str(t) if t == "crlf" => set(&mut s.new_file_eol, Eol::CrLf),
            _ => false,
        },
        "terminal.font_family" => font(v).is_some_and(|f| set(&mut s.terminal_font.family, f)),
        "terminal.font_size" => size(v).is_some_and(|n| set(&mut s.terminal_font.size_pt, n)),
        "terminal.shell" => match v {
            Value::Str(t) if shell_ok(t.trim()) => set(&mut s.shell, t.trim().to_string()),
            _ => false,
        },
        "workspace.exclude" => match v {
            Value::Array(items) => {
                let mut ok = items.len() <= MAX_EXCLUDE_ITEMS;
                for it in items.iter().take(MAX_EXCLUDE_ITEMS) {
                    match it {
                        Value::Str(t) if exclude_item_ok(t) => push_unique(&mut s.exclude, t),
                        _ => ok = false,
                    }
                }
                ok
            }
            _ => false,
        },
        "git.status" => match v {
            Value::Bool(b) => set(&mut s.git_status, *b),
            _ => false,
        },
        _ => false,
    }
}

fn set<T>(slot: &mut T, v: T) -> bool {
    *slot = v;
    true
}

fn push_unique(list: &mut Vec<String>, s: &str) {
    if !list.iter().any(|x| x == s) {
        list.push(s.to_string());
    }
}

/// 設定画面の入力値（文字のまま）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Form {
    pub theme: ThemeChoice,
    pub editor_font: String,
    pub editor_size: String,
    pub new_file_eol: Eol,
    pub terminal_font: String,
    pub terminal_size: String,
    pub shell: String,
    /// 1 行 1 要素（`\r\n` か `\n` 区切り）
    pub exclude: String,
}

/// 検証で不正だった入力欄。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    EditorFont,
    EditorSize,
    TerminalFont,
    TerminalSize,
    Shell,
    ExcludeCount,
    /// 元の行番号（1 始まり、空行も数える）
    ExcludeLine(u32),
}

fn parse_size(s: &str) -> Option<u8> {
    let t = s.trim();
    if t.is_empty() || t.len() > 2 || !t.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let n: u8 = t.parse().ok()?;
    SIZE_RANGE.contains(&i64::from(n)).then_some(n)
}

/// 入力値を検証して `Settings` にする（BRL-016 C4）。画面の上から順に、最初の不正で止める。
pub fn validate(form: &Form) -> Result<Settings, Field> {
    if !char_len_in(&form.editor_font, MAX_FONT_CHARS) {
        return Err(Field::EditorFont);
    }
    let editor_size = parse_size(&form.editor_size).ok_or(Field::EditorSize)?;
    if !char_len_in(&form.terminal_font, MAX_FONT_CHARS) {
        return Err(Field::TerminalFont);
    }
    let terminal_size = parse_size(&form.terminal_size).ok_or(Field::TerminalSize)?;
    let shell = form.shell.trim();
    if !shell_ok(shell) {
        return Err(Field::Shell);
    }
    let lines: Vec<(usize, &str)> = form
        .exclude
        .split('\n')
        .enumerate()
        .map(|(i, l)| (i + 1, l.trim()))
        .filter(|(_, l)| !l.is_empty())
        .collect();
    if lines.len() > MAX_EXCLUDE_ITEMS {
        return Err(Field::ExcludeCount);
    }
    let mut exclude: Vec<String> = Vec::with_capacity(lines.len());
    for (n, l) in lines {
        if !exclude_item_ok(l) {
            return Err(Field::ExcludeLine(u32::try_from(n).unwrap_or(u32::MAX)));
        }
        push_unique(&mut exclude, l);
    }
    Ok(Settings {
        theme: form.theme,
        editor_font: FontChoice {
            family: form.editor_font.clone(),
            size_pt: editor_size,
        },
        new_file_eol: form.new_file_eol,
        terminal_font: FontChoice {
            family: form.terminal_font.clone(),
            size_pt: terminal_size,
        },
        shell: shell.to_string(),
        exclude,
        git_status: true,
    })
}

/// `Settings` を入力値にする（除外対象は `\r\n` で連結）。
pub fn to_form(s: &Settings) -> Form {
    Form {
        theme: s.theme,
        editor_font: s.editor_font.family.clone(),
        editor_size: s.editor_font.size_pt.to_string(),
        new_file_eol: s.new_file_eol,
        terminal_font: s.terminal_font.family.clone(),
        terminal_size: s.terminal_font.size_pt.to_string(),
        shell: s.shell.clone(),
        exclude: s.exclude.join("\r\n"),
    }
}

/// 設定ファイルの内容（TBL-001 §2.1 の順序・LF・BOM なし）。`theme` が `System` のときは `[appearance]` を、
/// `git_status` が `true` のときは `[git]` を書かない。
pub fn serialize(s: &Settings) -> String {
    let mut o = String::with_capacity(512);
    o.push_str("# Ultra Lightweight IDE settings (UTF-8)\nschema_version = 1\n\n");
    match s.theme {
        ThemeChoice::System => {}
        ThemeChoice::Light => o.push_str("[appearance]\ntheme = \"light\"\n\n"),
        ThemeChoice::Dark => o.push_str("[appearance]\ntheme = \"dark\"\n\n"),
    }
    o.push_str("[editor]\nfont_family = ");
    toml::write_str(&mut o, &s.editor_font.family);
    o.push_str("\nfont_size = ");
    o.push_str(&s.editor_font.size_pt.to_string());
    o.push_str(match s.new_file_eol {
        Eol::Lf => "\nnew_file_eol = \"lf\"\n\n",
        Eol::CrLf => "\nnew_file_eol = \"crlf\"\n\n",
    });
    o.push_str("[terminal]\nfont_family = ");
    toml::write_str(&mut o, &s.terminal_font.family);
    o.push_str("\nfont_size = ");
    o.push_str(&s.terminal_font.size_pt.to_string());
    o.push_str("\nshell = ");
    toml::write_str(&mut o, &s.shell);
    o.push_str("\n\n[workspace]\nexclude = [");
    for (i, x) in s.exclude.iter().enumerate() {
        if i > 0 {
            o.push_str(", ");
        }
        toml::write_str(&mut o, x);
    }
    o.push_str("]\n");
    if !s.git_status {
        o.push_str("\n[git]\nstatus = false\n");
    }
    o
}

/// 変更のあった項目の集合。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Changes(u8);

impl Changes {
    pub const THEME: Changes = Changes(1);
    pub const EDITOR_FONT: Changes = Changes(2);
    pub const TERMINAL_FONT: Changes = Changes(4);
    pub const EXCLUDE: Changes = Changes(8);
    pub const SHELL: Changes = Changes(16);
    pub const EOL: Changes = Changes(32);
    pub const GIT_STATUS: Changes = Changes(64);

    pub fn contains(self, c: Changes) -> bool {
        self.0 & c.0 == c.0
    }

    pub fn is_empty(self) -> bool {
        self.0 == 0
    }
}

impl std::ops::BitOr for Changes {
    type Output = Changes;
    fn bitor(self, o: Changes) -> Changes {
        Changes(self.0 | o.0)
    }
}

/// 2 つの設定の差。
pub fn diff(old: &Settings, new: &Settings) -> Changes {
    let mut c = Changes::default();
    let mut mark = |changed: bool, bit: Changes| {
        if changed {
            c = c | bit;
        }
    };
    mark(old.theme != new.theme, Changes::THEME);
    mark(old.editor_font != new.editor_font, Changes::EDITOR_FONT);
    mark(
        old.terminal_font != new.terminal_font,
        Changes::TERMINAL_FONT,
    );
    mark(old.exclude != new.exclude, Changes::EXCLUDE);
    mark(old.shell != new.shell, Changes::SHELL);
    mark(old.new_file_eol != new.new_file_eol, Changes::EOL);
    mark(old.git_status != new.git_status, Changes::GIT_STATUS);
    c
}

#[cfg(test)]
mod tests;
