//! 除外の判定（R-03、TBL-001 §5、BRL-011 1）。
//!
//! 設定の要素は 2 種類に分かれる。`/` を含まない要素は「名前」で、どの階層の項目名にも一致する。`/` を含む要素は
//! 「相対パス」で、ルートからの階層（要素数が同じ）に先頭から一致する。`*` は 1 階層の中の任意の文字列
//! （`**` の特別扱いは無く、`*` が 2 つ並んだだけ）。比較は `search::fold` 後（大文字小文字を区別しない）。
//! `.git` は設定にかかわらず常に除外する。

use crate::search::fold;

/// 1 階層ぶんの規則。
#[derive(Clone, Debug, PartialEq, Eq)]
enum Pattern {
    /// `*` を含まない（fold 済み）
    Literal(String),
    /// `*` を含む。連続する `*` は 1 つにまとめ、リテラルと `*` が交互に並ぶ
    Glob(Vec<GlobPart>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum GlobPart {
    Lit(String),
    Star,
}

impl Pattern {
    /// 1 階層の文字列（`/` を含まない）から作る。
    fn parse(s: &str) -> Pattern {
        let folded: String = s.chars().map(fold).collect();
        if !folded.contains('*') {
            return Pattern::Literal(folded);
        }
        let mut parts: Vec<GlobPart> = Vec::new();
        for (i, lit) in folded.split('*').enumerate() {
            if i > 0 && !matches!(parts.last(), Some(GlobPart::Star)) {
                parts.push(GlobPart::Star);
            }
            if !lit.is_empty() {
                parts.push(GlobPart::Lit(lit.to_string()));
            }
        }
        Pattern::Glob(parts)
    }

    /// `comp`（fold 前の 1 階層）が一致するか。
    fn matches(&self, comp: &str) -> bool {
        match self {
            // 確保なしの文字ごとの比較（既定の `.git` だけのときの経路）
            Pattern::Literal(l) => comp.chars().map(fold).eq(l.chars()),
            Pattern::Glob(parts) => {
                let folded: String = comp.chars().map(fold).collect();
                glob_match(parts, &folded)
            }
        }
    }
}

/// `*` は最左一致で十分（リテラルと `*` が交互に並ぶので、バックトラックは要らない）。
fn glob_match(parts: &[GlobPart], s: &str) -> bool {
    match parts.split_first() {
        None => s.is_empty(),
        Some((GlobPart::Lit(l), rest)) => s
            .strip_prefix(l.as_str())
            .is_some_and(|r| glob_match(rest, r)),
        Some((GlobPart::Star, rest)) => match rest.split_first() {
            None => true,
            Some((GlobPart::Lit(l), tail)) => {
                if tail.is_empty() {
                    // 最後のリテラルは末尾に一致させる
                    s.ends_with(l.as_str())
                } else {
                    s.find(l.as_str())
                        .is_some_and(|i| glob_match(tail, &s[i + l.len()..]))
                }
            }
            // 連続する `*` は parse でまとめてある
            Some((GlobPart::Star, _)) => glob_match(rest, s),
        },
    }
}

/// 除外の規則の集まり（BRL-011 1）。`Arc` でワークスペースが持ち、ジョブへ複製を渡す。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExcludeRules {
    /// `/` を含まない要素。先頭は常に `.git`
    names: Vec<Pattern>,
    /// `/` を含む要素を階層に分けたもの
    paths: Vec<Vec<Pattern>>,
}

impl Default for ExcludeRules {
    /// `.git` だけ（`from_list(&[])`）。
    fn default() -> Self {
        Self::from_list(&[])
    }
}

/// 設定の 1 要素が文法に合うか（空・先頭/末尾の `/`・空の階層・`..`・`\`・制御文字は不可）。
fn valid_item(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with('/')
        && !s.ends_with('/')
        && !s.contains('\\')
        && !s.chars().any(char::is_control)
        && s.split('/').all(|c| !c.is_empty() && c != "..")
}

impl ExcludeRules {
    /// 設定（TBL-001 §5）から作る。不正な要素は捨て、重複は 1 つにし、`.git` を先頭に置く。
    pub fn from_list(items: &[String]) -> ExcludeRules {
        let mut names = vec![Pattern::Literal(".git".to_string())];
        let mut paths: Vec<Vec<Pattern>> = Vec::new();
        for item in items {
            if !valid_item(item) {
                continue;
            }
            if item.contains('/') {
                let rule: Vec<Pattern> = item.split('/').map(Pattern::parse).collect();
                if !paths.contains(&rule) {
                    paths.push(rule);
                }
            } else {
                let p = Pattern::parse(item);
                if !names.contains(&p) {
                    names.push(p);
                }
            }
        }
        ExcludeRules { names, paths }
    }

    /// `rel_dir`（`/` 区切り、ルートは `""`）の直下の `name` を除外するか。
    pub fn is_excluded(&self, rel_dir: &str, name: &str) -> bool {
        if self.names.iter().any(|p| p.matches(name)) {
            return true;
        }
        if self.paths.is_empty() {
            return false;
        }
        let depth = if rel_dir.is_empty() {
            1
        } else {
            rel_dir.bytes().filter(|&b| b == b'/').count() + 2
        };
        self.paths.iter().any(|rule| {
            rule.len() == depth
                && rel_dir
                    .split('/')
                    .filter(|c| !c.is_empty())
                    .chain(std::iter::once(name))
                    .zip(rule)
                    .all(|(comp, p)| p.matches(comp))
        })
    }

    /// 規則の数（`.git` を含む：X20）。
    pub fn len(&self) -> usize {
        self.names.len() + self.paths.len()
    }

    /// 常に false（`.git` が入っている）。`len` と対。
    pub fn is_empty(&self) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(items: &[&str]) -> ExcludeRules {
        let v: Vec<String> = items.iter().map(|s| s.to_string()).collect();
        ExcludeRules::from_list(&v)
    }

    #[test]
    fn x01_git_always() {
        assert!(rules(&[]).is_excluded("", ".git"));
    }
    #[test]
    fn x02_git_any_level_any_case() {
        assert!(rules(&[]).is_excluded("a/b", ".GIT"));
    }
    #[test]
    fn x03_github_not_excluded() {
        assert!(!rules(&[]).is_excluded("", ".github"));
    }
    #[test]
    fn x04_target_shown_by_default() {
        assert!(!rules(&[]).is_excluded("", "target"));
    }
    #[test]
    fn x05_target_when_listed() {
        assert!(rules(&["target"]).is_excluded("", "target"));
    }
    #[test]
    fn x06_name_any_level_any_case() {
        assert!(rules(&["target"]).is_excluded("crates/app", "Target"));
    }
    #[test]
    fn x07_glob_suffix() {
        assert!(rules(&["*.log"]).is_excluded("", "build.log"));
    }
    #[test]
    fn x08_glob_needs_dot() {
        assert!(!rules(&["*.log"]).is_excluded("", "log"));
    }
    #[test]
    fn x09_glob_anchored_end() {
        assert!(!rules(&["*.log"]).is_excluded("", "a.log.txt"));
    }
    #[test]
    fn x10_path_rule() {
        assert!(rules(&["docs/generated"]).is_excluded("docs", "generated"));
    }
    #[test]
    fn x11_path_rule_from_root() {
        assert!(!rules(&["docs/generated"]).is_excluded("x/docs", "generated"));
    }
    #[test]
    fn x12_path_rule_not_name() {
        assert!(!rules(&["docs/generated"]).is_excluded("", "generated"));
    }
    #[test]
    fn x13_path_glob() {
        assert!(rules(&["src/*.tmp"]).is_excluded("src", "a.tmp"));
    }
    #[test]
    fn x14_star_one_level() {
        assert!(!rules(&["src/*.tmp"]).is_excluded("src/sub", "a.tmp"));
    }
    #[test]
    fn x15_many_stars() {
        assert!(rules(&["a*b*c"]).is_excluded("", "aXXbYc"));
        assert!(!rules(&["a*b*c"]).is_excluded("", "aXXbY"));
        // 最左一致で足りることの確認（途中の b を飛ばす必要がある）
        assert!(rules(&["a*b*c"]).is_excluded("", "abbbc"));
        assert!(rules(&["*a*a*b"]).is_excluded("", "aaab"));
        assert!(!rules(&["*a*a*b"]).is_excluded("", "ab"));
    }
    #[test]
    fn x16_star_all() {
        assert!(rules(&["*"]).is_excluded("", "anything"));
    }
    #[test]
    fn x17_invalid_items_dropped() {
        let r = rules(&["/target", "target/", "..", "a\\b", "x\u{1}", ""]);
        assert!(!r.is_excluded("", "target"));
        assert_eq!(r.len(), 1);
        // 階層の中の `..`・空の階層も捨てる
        assert_eq!(rules(&["a/../b", "a//b"]).len(), 1);
    }
    #[test]
    fn x18_double_star_is_two_stars() {
        assert!(rules(&["**"]).is_excluded("", "a"));
        // 1 階層だけ（`/` をまたがない）
        assert!(!rules(&["**/x"]).is_excluded("", "x"));
    }
    #[test]
    fn x19_fullwidth_fold() {
        assert!(rules(&["ＴＡＲＧＥＴ"]).is_excluded("", "ｔａｒｇｅｔ"));
    }
    #[test]
    fn x20_dedupe() {
        assert_eq!(rules(&["target", "target"]).len(), 2);
        assert_eq!(rules(&[".git", "GIT", ".GIT"]).len(), 2);
        assert_eq!(ExcludeRules::default().len(), 1);
        assert!(!ExcludeRules::default().is_empty());
        assert_eq!(rules(&["a/b", "A/B"]).len(), 2);
    }
}
