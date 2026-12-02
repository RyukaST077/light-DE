//! 削除の計画と決定表（BRL-010、R-06、data-model §2.2）。
//!
//! 確認・再確認の文言（C-007・C-008）は `ulide_ui::messages` が `DeletePlan` から組み立てる。

use std::path::Path;

use ulide_platform::fs::Paths;

use super::tree::escape_display;
use crate::tabs::Tabs;

/// 確認の文言に使う削除の対象（BRL-010）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeletePlan {
    /// 項目の名前（S-13 の置き換え済み）
    pub name_display: String,
    /// 表示用のフルパス（`\\?\` を外し、S-13 の置き換え済み）
    pub path_display: String,
    pub is_dir: bool,
    /// 対象と同じ・配下のパスを持つ未保存（`is_dirty`）のタブの数
    pub unsaved_tabs: usize,
}

/// 削除の次の手（BRL-010 の決定表 C1〜C3）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeleteStep {
    /// C1：取り消した
    DoNothing,
    /// 承認した：ごみ箱への移動を試す
    Recycle,
    /// C2：ごみ箱へ移した（ツリーから除く・タブを「ディスク上に無し」）
    Done,
    /// C3：ごみ箱に移せない → 完全に削除するかを確かめる（SCR-013。承認でだけ `delete_permanent`）
    AskPermanent,
}

/// 表示用のパス（`\\?\C:\…` → `C:\…`、`\\?\UNC\srv\…` → `\\srv\…`）。S-13 の置き換え済み。
fn display_path(p: &Path) -> String {
    let full = p.to_string_lossy();
    let s: &str = &full;
    let s = if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else {
        match s.strip_prefix(r"\\?\") {
            Some(rest) if rest.as_bytes().get(1) == Some(&b':') => rest.to_string(),
            _ => s.to_string(),
        }
    };
    escape_display(&s).into_owned()
}

/// 削除の確認に使う計画（R-06）。`target` は項目の実パス（`Tree::path_of`）。未保存のタブは
/// `target` と同じ、または区切り文字までの前方一致（`same_path` の規則）で配下のパスを持つものだけ数える
/// （`src2\x.rs` は `src` の配下でない。無題・保存済み・「ディスク上に無し」で未編集のタブは数えない）。
pub fn plan(target: &Path, is_dir: bool, tabs: &Tabs, paths: &dyn Paths) -> DeletePlan {
    let name = target
        .file_name()
        .map(|n| n.to_string_lossy())
        .unwrap_or_default();
    let unsaved_tabs = tabs
        .tabs_under(target, paths)
        .into_iter()
        .filter(|&id| tabs.get(id).is_some_and(|t| t.is_dirty()))
        .count();
    DeletePlan {
        name_display: escape_display(&name).into_owned(),
        path_display: display_path(target),
        is_dir,
        unsaved_tabs,
    }
}

/// 決定表（BRL-010）。`confirmed`＝確認で「ごみ箱へ移動」を選んだ、`recyclable`＝移動の結果
/// （まだ試していなければ `None`、`Recycled` → `Some(true)`、`CannotRecycle` → `Some(false)`）。
pub fn decide(confirmed: bool, recyclable: Option<bool>) -> DeleteStep {
    match (confirmed, recyclable) {
        (false, _) => DeleteStep::DoNothing,
        (true, None) => DeleteStep::Recycle,
        (true, Some(true)) => DeleteStep::Done,
        (true, Some(false)) => DeleteStep::AskPermanent,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buffer::{Buffer, Eol};
    use crate::editor::{EditCmd, ViewMetrics};
    use crate::fileio::Loaded;
    use crate::tabs::TabId;
    use std::path::PathBuf;
    use std::time::Instant;
    use ulide_platform::fake::FakePaths;
    use ulide_platform::fs::Baseline;

    fn open(t: &mut Tabs, path: &str) -> TabId {
        let l = Loaded {
            buffer: Buffer::from_loaded("x".into(), false, 0, 0, Eol::Lf),
            read_only: false,
            baseline: Baseline::default(),
            final_path: PathBuf::from(path),
        };
        t.open_loaded(PathBuf::from(path), l)
    }

    fn dirty(t: &mut Tabs, id: TabId) {
        let xf = |_l: usize, _p: usize| 0.0f32;
        let pf = |_l: usize, _x: f32| 0usize;
        let v = ViewMetrics {
            page_lines: 10,
            x_of: &xf,
            pos_at_x: &pf,
        };
        let tab = t.get_mut(id).unwrap();
        tab.editor
            .apply(EditCmd::Insert("z".into()), &v, Instant::now())
            .expect("editable");
        t.on_edited(id);
    }

    /// 契約 §2 のタブ：`src\a.rs`（未保存）、`src\sub\b.rs`（保存済み）、`src2\c.rs`（未保存）、
    /// `d.rs`（未保存）、無題（未保存）。
    fn tabs() -> Tabs {
        let mut t = Tabs::with_startup(Eol::Lf);
        dirty(&mut t, TabId(1)); // 無題-1 を未保存にして置き換えさせない
        let a = open(&mut t, r"C:\ws\src\a.rs");
        dirty(&mut t, a);
        open(&mut t, r"C:\ws\src\sub\b.rs");
        let c = open(&mut t, r"C:\ws\src2\c.rs");
        dirty(&mut t, c);
        let d = open(&mut t, r"C:\ws\d.rs");
        dirty(&mut t, d);
        assert_eq!(t.len(), 5);
        t
    }

    #[test]
    fn dl01_to_dl04_decide() {
        // (ID, confirmed, recyclable, 期待)
        let cases = [
            ("DL01", false, None, DeleteStep::DoNothing),
            ("DL01", false, Some(true), DeleteStep::DoNothing),
            ("DL01", false, Some(false), DeleteStep::DoNothing),
            ("DL02", true, None, DeleteStep::Recycle),
            ("DL03", true, Some(true), DeleteStep::Done),
            ("DL04", true, Some(false), DeleteStep::AskPermanent),
        ];
        for (id, c, r, want) in cases {
            assert_eq!(decide(c, r), want, "{id}");
        }
    }

    #[test]
    fn dl05_to_dl08_plan() {
        let paths = FakePaths::new();
        let t = tabs();
        // (ID, 対象, フォルダか, 期待の未保存数)
        let cases = [
            ("DL05", r"C:\ws\src", true, 1),
            ("DL06", r"C:\WS\SRC", true, 1),
            ("DL07", r"C:\ws\d.rs", false, 1),
            ("DL08", r"C:\ws\src\sub", true, 0),
        ];
        for (id, target, is_dir, want) in cases {
            let p = plan(Path::new(target), is_dir, &t, &paths);
            assert_eq!(p.is_dir, is_dir, "{id}");
            assert_eq!(p.unsaved_tabs, want, "{id}");
            assert_eq!(p.path_display, target, "{id}");
        }
        let p = plan(Path::new(r"C:\ws\src"), true, &t, &paths);
        assert_eq!(p.name_display, "src");
    }

    #[test]
    fn plan_display_drops_verbatim_prefix_and_escapes() {
        let paths = FakePaths::new();
        let t = Tabs::with_startup(Eol::Lf);
        let p = plan(
            Path::new("\\\\?\\C:\\ws\\a\u{202E}b.txt"),
            false,
            &t,
            &paths,
        );
        assert_eq!(p.name_display, "a\\u{202E}b.txt");
        assert_eq!(p.path_display, "C:\\ws\\a\\u{202E}b.txt");
        assert_eq!(p.unsaved_tabs, 0);
        let p = plan(Path::new(r"\\?\UNC\srv\share\x"), true, &t, &paths);
        assert_eq!(p.path_display, r"\\srv\share\x");
    }
}
