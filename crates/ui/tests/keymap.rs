//! キー対応表（T033）：contracts/keymap.md §1 の K01〜K61（単位 #9 の K62〜K67 を含む）を 1 行 1 ケースで確認する。

use ulide_ui::command::Command::{self, *};
use ulide_ui::keymap::{KeyAction, KeyChord, lookup};
use ulide_ui::shell::Area::{self, *};

/// `mods` は "C"（Ctrl）・"S"（Shift）・"A"（Alt）の組み合わせ（空＝修飾なし）。
fn chord(vk: u16, mods: &str) -> KeyChord {
    KeyChord {
        vk,
        ctrl: mods.contains('C'),
        shift: mods.contains('S'),
        alt: mods.contains('A'),
    }
}

fn run(c: Command) -> KeyAction {
    KeyAction::Run(c)
}

fn conflict_key(vk: u16, area: Area, conflict: bool, busy: bool) -> Option<Command> {
    use ulide_platform::ui::KeyEvent;
    use ulide_ui::command::CommandContext;
    use ulide_ui::keymap::conflict_shortcut;
    conflict_shortcut(
        area,
        &KeyEvent {
            vk,
            alt: true,
            ctrl: false,
            shift: false,
            repeat: false,
            composing: false,
        },
        &CommandContext {
            active_conflict: conflict,
            conflict_busy: busy,
            ..CommandContext::default()
        },
    )
}

#[test]
fn k68_alt_k_keeps_the_edited_contents() {
    assert_eq!(conflict_key(0x4B, Editor, true, false), Some(ConflictKeep));
}

#[test]
fn k69_alt_r_reloads_from_disk() {
    assert_eq!(
        conflict_key(0x52, Editor, true, false),
        Some(ConflictReload)
    );
}

#[test]
fn k70_alt_k_and_r_do_not_run_without_conflict() {
    for vk in [0x4B, 0x52] {
        assert_eq!(conflict_key(vk, Editor, false, false), None);
    }
}

#[test]
fn k71_conflict_keys_do_not_run_outside_editor_or_while_reloading() {
    for vk in [0x4B, 0x52] {
        for area in [Tree, Terminal, MenuBar] {
            assert_eq!(conflict_key(vk, area, true, false), None);
        }
        assert_eq!(conflict_key(vk, Editor, true, true), None);
    }
}

#[track_caller]
fn check(vk: u16, mods: &str, area: Area, composing: bool, want: KeyAction) {
    assert_eq!(
        lookup(area, chord(vk, mods), composing),
        want,
        "vk={vk:#04X} mods={mods:?} area={area:?}"
    );
}

macro_rules! k {
    ($name:ident, $vk:expr, $mods:expr, $area:expr, $want:expr) => {
        #[test]
        fn $name() {
            check($vk, $mods, $area, false, $want);
        }
    };
}

k!(k01_ctrl_n_new_file, 0x4E, "C", Editor, run(FileNew));
k!(k02_ctrl_o_open_file, 0x4F, "C", Editor, run(FileOpen));
k!(
    k03_ctrl_shift_o_open_folder,
    0x4F,
    "CS",
    Editor,
    run(FileOpenFolder)
);
k!(k04_ctrl_p_quick_open, 0x50, "C", Editor, run(FileQuickOpen));
k!(k05_ctrl_s_save, 0x53, "C", Editor, run(FileSave));
k!(
    k06_ctrl_shift_s_save_as,
    0x53,
    "CS",
    Editor,
    run(FileSaveAs)
);
k!(k07_ctrl_w_close_tab, 0x57, "C", Editor, run(TabClose));
k!(k08_ctrl_tab_next_tab, 0x09, "C", Editor, run(TabNext));
k!(
    k09_ctrl_shift_tab_prev_tab,
    0x09,
    "CS",
    Editor,
    run(TabPrev)
);
k!(k10_ctrl_z_undo, 0x5A, "C", Editor, run(EditUndo));
k!(k11_ctrl_y_redo, 0x59, "C", Editor, run(EditRedo));
k!(k12_ctrl_shift_z_redo, 0x5A, "CS", Editor, run(EditRedo));
k!(k13_ctrl_x_cut, 0x58, "C", Editor, run(EditCut));
k!(k14_ctrl_c_copy, 0x43, "C", Editor, run(EditCopy));
k!(k15_ctrl_v_paste, 0x56, "C", Editor, run(EditPaste));
k!(k16_ctrl_a_select_all, 0x41, "C", Editor, run(EditSelectAll));
k!(k17_ctrl_f_find, 0x46, "C", Editor, run(EditFind));
k!(k18_ctrl_h_replace, 0x48, "C", Editor, run(EditReplace));
k!(
    k19_ctrl_oem3_toggles_terminal,
    0xC0,
    "C",
    Editor,
    run(ViewToggleTerminal)
);
k!(
    k20_ctrl_b_toggles_tree,
    0x42,
    "C",
    Editor,
    run(ViewToggleTree)
);
k!(k21_f6_focus_next, 0x75, "", Editor, run(ViewFocusNext));
k!(
    k22_shift_f6_focus_prev,
    0x75,
    "S",
    Editor,
    run(ViewFocusPrev)
);
k!(
    k23_ctrl_shift_left_tree_shrinks,
    0x25,
    "CS",
    Tree,
    run(ViewResizePanel(-16))
);
k!(
    k24_ctrl_shift_right_tree_grows,
    0x27,
    "CS",
    Tree,
    run(ViewResizePanel(16))
);
k!(
    k25_ctrl_shift_left_terminal_shrinks,
    0x25,
    "CS",
    Terminal,
    run(ViewResizePanel(-16))
);
k!(
    k26_ctrl_shift_right_terminal_grows,
    0x27,
    "CS",
    Terminal,
    run(ViewResizePanel(16))
);
k!(
    k27_ctrl_shift_left_editor_is_word_select,
    0x25,
    "CS",
    Editor,
    KeyAction::PassToView
);
k!(k28_f2_tree_rename, 0x71, "", Tree, run(TreeRename));
k!(k29_delete_tree_delete, 0x2E, "", Tree, run(TreeDelete));
k!(
    k30_ctrl_alt_n_tree_new_file,
    0x4E,
    "CA",
    Tree,
    run(TreeNewFile)
);
k!(
    k31_ctrl_alt_shift_n_tree_new_folder,
    0x4E,
    "CAS",
    Tree,
    run(TreeNewFolder)
);
k!(
    k32_delete_editor_passes_to_view,
    0x2E,
    "",
    Editor,
    KeyAction::PassToView
);
k!(
    k33_ctrl_shift_c_terminal_copy,
    0x43,
    "CS",
    Terminal,
    run(TerminalCopy)
);
k!(
    k34_ctrl_shift_v_terminal_paste,
    0x56,
    "CS",
    Terminal,
    run(TerminalPaste)
);
k!(
    k35_alt_f4_exits_from_editor,
    0x73,
    "A",
    Editor,
    run(AppExit)
);
k!(
    k36_alt_f4_exits_from_terminal,
    0x73,
    "A",
    Terminal,
    run(AppExit)
);
k!(
    k37_ctrl_c_terminal_goes_to_shell,
    0x43,
    "C",
    Terminal,
    KeyAction::PassToShell
);
k!(
    k38_ctrl_b_terminal_goes_to_shell,
    0x42,
    "C",
    Terminal,
    KeyAction::PassToShell
);
k!(
    k39_ctrl_v_terminal_goes_to_shell,
    0x56,
    "C",
    Terminal,
    KeyAction::PassToShell
);
k!(
    k40_ctrl_oem3_terminal_toggles_terminal,
    0xC0,
    "C",
    Terminal,
    run(ViewToggleTerminal)
);
k!(
    k41_ctrl_tab_terminal_next_tab,
    0x09,
    "C",
    Terminal,
    run(TabNext)
);
k!(
    k42_f6_terminal_focus_next,
    0x75,
    "",
    Terminal,
    run(ViewFocusNext)
);
k!(
    k43_ctrl_b_tree_toggles_tree,
    0x42,
    "C",
    Tree,
    run(ViewToggleTree)
);

#[test]
fn k44_ctrl_n_while_composing_passes_to_view() {
    check(0x4E, "C", Editor, true, KeyAction::PassToView);
    // IME 変換中はどの領域でも・どのキーでもコマンドにならない。
    for area in [Tree, Editor, Terminal] {
        for (vk, mods) in [
            (0x4E, "C"),
            (0x75, ""),
            (0xC0, "C"),
            (0x73, "A"),
            (0x25, "CS"),
        ] {
            check(vk, mods, area, true, KeyAction::PassToView);
        }
    }
}

#[test]
fn k45_ctrl_shift_s_is_save_as_not_save() {
    let got = lookup(Editor, chord(0x53, "CS"), false);
    assert_eq!(got, run(FileSaveAs));
    assert_ne!(got, run(FileSave));
    // 修飾は完全一致：Ctrl+Alt+S・Shift+S は束縛なし。
    check(0x53, "CA", Editor, false, KeyAction::PassToView);
    check(0x53, "S", Editor, false, KeyAction::PassToView);
}

k!(
    k46_undefined_ctrl_j_passes_to_view,
    0x4A,
    "C",
    Editor,
    KeyAction::PassToView
);
k!(
    k47_ctrl_z_tree_is_editor_only,
    0x5A,
    "C",
    Tree,
    KeyAction::PassToView
);
// Ctrl+@ の代替（101 配列＋日本語 IME で Ctrl+@ が届かないため。M-034 §4.2）
k!(
    k48_ctrl_shift_t_toggles_terminal,
    0x54,
    "CS",
    Editor,
    run(ViewToggleTerminal)
);
k!(
    k49_ctrl_shift_t_tree_toggles_terminal,
    0x54,
    "CS",
    Tree,
    run(ViewToggleTerminal)
);
k!(
    k50_ctrl_shift_t_terminal_toggles_terminal,
    0x54,
    "CS",
    Terminal,
    run(ViewToggleTerminal)
);
k!(
    k51_ctrl_t_terminal_goes_to_shell,
    0x54,
    "C",
    Terminal,
    KeyAction::PassToShell
);

#[test]
fn k52_toggle_terminal_shortcut_text_stays_ctrl_at() {
    // 表示は先頭の束縛（Ctrl+@）のまま。
    assert_eq!(
        ulide_ui::keymap::shortcut_text(ViewToggleTerminal).as_deref(),
        Some("Ctrl+@")
    );
}

// 単位 #4（contracts/core-tabs.md §6 の K48〜K51。この表の K48〜K52 は先に使われているため K53〜K56）
k!(k53_ctrl_w_tree_closes_tab, 0x57, "C", Tree, run(TabClose));
k!(
    k54_ctrl_shift_tab_tree_prev_tab,
    0x09,
    "CS",
    Tree,
    run(TabPrev)
);
k!(
    k55_ctrl_w_terminal_goes_to_shell,
    0x57,
    "C",
    Terminal,
    KeyAction::PassToShell
);
k!(
    k56_ctrl_shift_tab_terminal_prev_tab,
    0x09,
    "CS",
    Terminal,
    run(TabPrev)
);

// 単位 #8（specs/008-workspace-file-tree/contracts/ui-tree-quickopen.md §1）：ツリーのキーは `TreeView` が処理する
k!(
    k57_down_tree_passes_to_view,
    0x28,
    "",
    Tree,
    KeyAction::PassToView
);
k!(
    k58_enter_tree_passes_to_view,
    0x0D,
    "",
    Tree,
    KeyAction::PassToView
);
k!(
    k59_letter_tree_passes_to_view,
    0x52,
    "",
    Tree,
    KeyAction::PassToView
);
k!(
    k60_ctrl_p_tree_quick_open,
    0x50,
    "C",
    Tree,
    run(FileQuickOpen)
);
k!(
    k61_ctrl_shift_o_terminal_goes_to_shell,
    0x4F,
    "CS",
    Terminal,
    KeyAction::PassToShell
);

// 単位 #9（specs/009-tree-file-ops/contracts/ui-app-fileops.md §1）：ツリーの操作のキー。表は変えない
k!(k62_f2_tree_rename, 0x71, "", Tree, run(TreeRename));
k!(k63_delete_tree_delete, 0x2E, "", Tree, run(TreeDelete));
k!(
    k64_ctrl_alt_n_tree_new_file,
    0x4E,
    "CA",
    Tree,
    run(TreeNewFile)
);
k!(
    k65_ctrl_alt_shift_n_tree_new_folder,
    0x4E,
    "CAS",
    Tree,
    run(TreeNewFolder)
);
k!(
    k66_delete_editor_passes_to_view,
    0x2E,
    "",
    Editor,
    KeyAction::PassToView
);
k!(
    k67_f2_editor_is_unbound,
    0x71,
    "",
    Editor,
    KeyAction::PassToView
);

// ---- 表全体の整合（K 表の補足） ----

#[test]
fn terminal_passes_other_keys_to_shell() {
    // §4.3 に無いものはシェルへ（Ctrl＋英字・普通の文字・矢印・Delete 等）。
    for (vk, mods) in [
        (0x4E, "C"),
        (0x4F, "C"),
        (0x53, "C"),
        (0x57, "C"),
        (0x5A, "C"),
        (0x59, "C"),
        (0x58, "C"),
        (0x41, "C"),
        (0x46, "C"),
        (0x48, "C"),
        (0x50, "C"),
        (0x41, ""),
        (0x25, ""),
        (0x2E, ""),
        (0x0D, ""),
        (0x71, ""), // F2 はツリー専用
    ] {
        check(vk, mods, Terminal, false, KeyAction::PassToShell);
    }
}

#[test]
fn bindings_are_unique_per_scope_and_chord() {
    use ulide_ui::keymap::BINDINGS;
    for (i, a) in BINDINGS.iter().enumerate() {
        for b in &BINDINGS[i + 1..] {
            assert!(
                a.chord != b.chord || a.scope != b.scope,
                "重複: {:?} {:?}",
                a.chord,
                a.scope
            );
        }
    }
}
