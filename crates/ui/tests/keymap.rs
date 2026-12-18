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
// 017：Ctrl+Shift+O はエディタの「対応する括弧へ」用に空ける（ビューへ渡す）。フォルダを開くは Ctrl+K Ctrl+O。
k!(
    k03_ctrl_shift_o_passes_to_view,
    0x4F,
    "CS",
    Editor,
    KeyAction::PassToView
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
    k46_undefined_ctrl_m_passes_to_view,
    0x4D,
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
    k48_ctrl_shift_oem3_is_new_terminal,
    0xC0,
    "CS",
    Editor,
    run(TerminalNew)
);
k!(
    k49_ctrl_shift_oem3_tree_is_new_terminal,
    0xC0,
    "CS",
    Tree,
    run(TerminalNew)
);
k!(
    k50_ctrl_shift_oem3_terminal_is_new_terminal,
    0xC0,
    "CS",
    Terminal,
    run(TerminalNew)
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

// 017 VS Code 互換のキー
k!(
    k72_ctrl_shift_t_editor_reopens_tab,
    0x54,
    "CS",
    Editor,
    run(TabReopenClosed)
);
k!(
    k73_ctrl_shift_t_tree_reopens_tab,
    0x54,
    "CS",
    Tree,
    run(TabReopenClosed)
);
k!(
    k74_ctrl_shift_t_terminal_reopens_tab,
    0x54,
    "CS",
    Terminal,
    run(TabReopenClosed)
);
k!(
    k75_ctrl_pageup_editor_prev_tab,
    0x21,
    "C",
    Editor,
    run(TabPrev)
);
k!(
    k76_ctrl_pagedown_editor_next_tab,
    0x22,
    "C",
    Editor,
    run(TabNext)
);
k!(
    k77_ctrl_pageup_terminal_prev_terminal,
    0x21,
    "C",
    Terminal,
    run(TerminalPrev)
);
k!(
    k78_ctrl_pagedown_terminal_next_terminal,
    0x22,
    "C",
    Terminal,
    run(TerminalNext)
);
k!(
    k79_ctrl_comma_editor_settings,
    0xBC,
    "C",
    Editor,
    run(AppSettings)
);
k!(
    k80_ctrl_comma_terminal_settings,
    0xBC,
    "C",
    Terminal,
    run(AppSettings)
);
k!(
    k81_ctrl_g_editor_goto_line,
    0x47,
    "C",
    Editor,
    run(EditGotoLine)
);
k!(
    k82_ctrl_g_tree_goto_line,
    0x47,
    "C",
    Tree,
    run(EditGotoLine)
);
k!(
    k83_ctrl_g_terminal_goes_to_shell,
    0x47,
    "C",
    Terminal,
    KeyAction::PassToShell
);
k!(
    k84_ctrl_slash_editor_toggles_comment,
    0xBF,
    "C",
    Editor,
    run(EditToggleComment)
);
k!(
    k85_ctrl_slash_tree_passes_to_view,
    0xBF,
    "C",
    Tree,
    KeyAction::PassToView
);
k!(
    k86_ctrl_slash_terminal_goes_to_shell,
    0xBF,
    "C",
    Terminal,
    KeyAction::PassToShell
);
k!(
    k87_ctrl_up_editor_scrolls_up,
    0x26,
    "C",
    Editor,
    run(ViewScrollLine(-1))
);
k!(
    k88_ctrl_down_editor_scrolls_down,
    0x28,
    "C",
    Editor,
    run(ViewScrollLine(1))
);
k!(
    k89_ctrl_up_tree_passes_to_view,
    0x26,
    "C",
    Tree,
    KeyAction::PassToView
);
k!(
    k90_ctrl_k_editor_passes_to_shell_chord,
    0x4B,
    "C",
    Editor,
    KeyAction::PassToView
);
k!(
    k91_ctrl_k_terminal_goes_to_shell,
    0x4B,
    "C",
    Terminal,
    KeyAction::PassToShell
);
k!(
    k92_ctrl_l_terminal_goes_to_shell,
    0x4C,
    "C",
    Terminal,
    KeyAction::PassToShell
);
k!(
    k93_ctrl_shift_oem3_terminal_keeps,
    0xC0,
    "CS",
    Terminal,
    run(TerminalNew)
);

#[test]
fn k94_chord2_ctrl_k_ctrl_o_is_open_folder() {
    use ulide_ui::keymap::{CHORD2, chord2_lookup, shortcut_text};
    assert_eq!(CHORD2.len(), 1);
    assert_eq!(chord2_lookup(chord(0x4F, "C")), Some(FileOpenFolder));
    assert_eq!(chord2_lookup(chord(0x4F, "CS")), None);
    assert_eq!(chord2_lookup(chord(0x4F, "")), None);
    assert_eq!(
        shortcut_text(FileOpenFolder).as_deref(),
        Some("Ctrl+K Ctrl+O")
    );
}

#[test]
fn k95_new_key_names() {
    assert_eq!(chord(0xBC, "C").display().as_deref(), Some("Ctrl+,"));
    assert_eq!(chord(0xBF, "C").display().as_deref(), Some("Ctrl+/"));
    assert_eq!(chord(0xDB, "C").display().as_deref(), Some("Ctrl+["));
    assert_eq!(chord(0xDD, "C").display().as_deref(), Some("Ctrl+]"));
    assert_eq!(chord(0x21, "C").display().as_deref(), Some("Ctrl+PageUp"));
    assert_eq!(chord(0x22, "C").display().as_deref(), Some("Ctrl+PageDown"));
}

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
        (0x4B, "C"),
        (0x47, "C"),
        (0x4C, "C"),
        (0xBF, "C"),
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

// ---- 019：複数ターミナルのキー（contracts/ui-app.md §1、R-09）。
// ツリー・エディタ・ターミナル × 変換中・変換中でない、の組で確かめる。

const AREAS: [Area; 3] = [Tree, Editor, Terminal];

/// `want(area)` が変換中でない各領域の期待。変換中は領域によらずビューへ渡す。
#[track_caller]
fn matrix(vk: u16, mods: &str, want: impl Fn(Area) -> KeyAction) {
    for area in AREAS {
        check(vk, mods, area, false, want(area));
        check(vk, mods, area, true, KeyAction::PassToView);
    }
}

#[test]
fn k100_ctrl_shift_oem3_is_new_terminal_everywhere() {
    matrix(0xC0, "CS", |_| run(TerminalNew));
}

#[test]
fn k101_ctrl_j_toggles_the_panel_everywhere() {
    matrix(0x4A, "C", |_| run(ViewToggleTerminal));
}

#[test]
fn k102_ctrl_oem3_still_toggles_the_panel_everywhere() {
    matrix(0xC0, "C", |_| run(ViewToggleTerminal));
}

#[test]
fn k103_ctrl_page_down_up_switch_terminals_only_in_the_terminal() {
    matrix(0x22, "C", |a| {
        run(if a == Terminal { TerminalNext } else { TabNext })
    });
    matrix(0x21, "C", |a| {
        run(if a == Terminal { TerminalPrev } else { TabPrev })
    });
}

#[test]
fn k104_ctrl_tab_in_the_terminal_still_moves_the_editor_tabs() {
    matrix(0x09, "C", |_| run(TabNext));
    matrix(0x09, "CS", |_| run(TabPrev));
}

#[test]
fn k105_shell_keys_next_to_the_new_ones_still_go_to_the_shell() {
    // Ctrl+K（2 段階の先頭）・Ctrl+Shift+J・Ctrl+Alt+J・修飾の違う PageDown・Ctrl+Shift+PageDown
    for (vk, mods) in [
        (0x4B, "C"),
        (0x4A, "CS"),
        (0x4A, "CA"),
        (0x4A, ""),
        (0x22, ""),
        (0x22, "CS"),
        (0x22, "CA"),
        (0x21, "CS"),
    ] {
        check(vk, mods, Terminal, false, KeyAction::PassToShell);
    }
}

#[test]
fn k106_new_keys_do_not_collide_with_the_two_stroke_keys() {
    use ulide_ui::keymap::{CHORD_LEAD, chord2_lookup};
    for (vk, mods) in [
        (0x4A, "C"),
        (0xC0, "CS"),
        (0xC0, "C"),
        (0x22, "C"),
        (0x21, "C"),
    ] {
        assert_ne!(chord(vk, mods), CHORD_LEAD);
        assert_eq!(chord2_lookup(chord(vk, mods)), None, "{vk:#X}");
    }
}

#[test]
fn k107_shortcut_texts_for_the_terminal_commands() {
    use ulide_ui::keymap::shortcut_text;
    assert_eq!(shortcut_text(TerminalNew).as_deref(), Some("Ctrl+Shift+@"));
    // 開閉の表示は先頭の Ctrl+@ のまま
    assert_eq!(shortcut_text(ViewToggleTerminal).as_deref(), Some("Ctrl+@"));
    assert_eq!(
        shortcut_text(TerminalNext).as_deref(),
        Some("Ctrl+PageDown")
    );
    assert_eq!(shortcut_text(TerminalPrev).as_deref(), Some("Ctrl+PageUp"));
}

#[test]
fn k108_next_and_prev_do_nothing_with_a_single_terminal() {
    use ulide_ui::command::CommandContext;
    for c in [TerminalNext, TerminalPrev] {
        for (n, want) in [(0, false), (1, false), (2, true)] {
            let cx = CommandContext {
                terminal_count: n,
                ..CommandContext::default()
            };
            assert_eq!(c.is_enabled(&cx), want, "{} n={n}", c.name());
        }
    }
}

// ---- 020：ターミナル専用のウィンドウ（contracts/ui-app.md §1：KW01・KW02）

#[test]
fn kw01_ctrl_alt_shift_oem3_opens_a_terminal_window_everywhere() {
    use ulide_ui::keymap::{BINDINGS, shortcut_text};
    matrix(0xC0, "CAS", |_| run(TerminalNewWindow));
    assert_eq!(BINDINGS.len(), 53);
    assert_eq!(TerminalNewWindow.name(), "terminal.new_window");
    assert_eq!(
        shortcut_text(TerminalNewWindow).as_deref(),
        Some("Ctrl+Alt+Shift+@")
    );
    // 2 段階のキーの先頭とは重ならない
    assert_ne!(chord(0xC0, "CAS"), ulide_ui::keymap::CHORD_LEAD);
}

#[test]
fn kw02_term_window_runs_only_the_listed_keys() {
    use ulide_ui::keymap::{BINDINGS, TERM_WINDOW_BINDINGS, term_window_lookup};
    let want = [
        (0xC0, "CS", TerminalNew),
        (0xC0, "CAS", TerminalNewWindow),
        (0x22, "C", TerminalNext),
        (0x09, "C", TerminalNext),
        (0x21, "C", TerminalPrev),
        (0x09, "CS", TerminalPrev),
        (0x43, "CS", TerminalCopy),
        (0x56, "CS", TerminalPaste),
    ];
    assert_eq!(TERM_WINDOW_BINDINGS.len(), want.len());
    let expect = |c: KeyChord| {
        want.iter()
            .find(|(v, m, _)| chord(*v, m) == c)
            .map_or(KeyAction::PassToShell, |(_, _, cmd)| run(*cmd))
    };
    // IDE の表の全部のキー：表にあるものだけコマンド、残りはシェルへ。変換中は実行しない
    for b in &BINDINGS {
        assert_eq!(
            term_window_lookup(b.chord, false),
            expect(b.chord),
            "{:?}",
            b.chord
        );
        assert_eq!(term_window_lookup(b.chord, true), KeyAction::PassToView);
    }
    for (v, m, cmd) in want {
        assert_eq!(term_window_lookup(chord(v, m), false), run(cmd));
        assert_eq!(term_window_lookup(chord(v, m), true), KeyAction::PassToView);
    }
    // 表にない近いキー・IDE 専用のキー（021・022 の Alt+F5 / Shift+Alt+F5 / Ctrl+Shift+D / Alt+F7 / Shift+Alt+F7 / Alt+G も含む）
    for (v, m) in [
        (0x4B, "C"),
        (0x75, ""),
        (0x25, "CS"),
        (0x4A, "C"),
        (0xC0, "C"),
        (0x44, "CS"),
        (0x74, "A"),
        (0x74, "SA"),
        (0x76, "A"),
        (0x76, "SA"),
        (0x47, "A"),
        (0x47, "CS"),
        (0x45, "CS"),
        (0x42, "CS"),
        (0x48, "CA"),
        (0x42, "CA"),
    ] {
        assert_eq!(
            term_window_lookup(chord(v, m), false),
            KeyAction::PassToShell
        );
    }
}

#[test]
fn git_alt_f5_and_shift_alt_f5_are_editor_or_tree_only() {
    use ulide_ui::keymap::{shortcut_text, vk};
    matrix(vk::F5, "A", |a| {
        if a == Terminal {
            KeyAction::PassToShell
        } else {
            run(GitNextChange)
        }
    });
    matrix(vk::F5, "SA", |a| {
        if a == Terminal {
            KeyAction::PassToShell
        } else {
            run(GitPrevChange)
        }
    });
    assert_eq!(shortcut_text(GitNextChange).as_deref(), Some("Alt+F5"));
    assert_eq!(
        shortcut_text(GitPrevChange).as_deref(),
        Some("Shift+Alt+F5")
    );
    assert_eq!(shortcut_text(GitRefresh), None);
}

#[test]
fn git_diff_and_conflict_shortcuts_are_editor_or_tree_only() {
    use ulide_ui::keymap::{shortcut_text, vk};
    matrix(vk::D, "CS", |a| {
        if a == Terminal {
            KeyAction::PassToShell
        } else {
            run(GitShowDiff)
        }
    });
    matrix(vk::F7, "A", |a| {
        if a == Terminal {
            KeyAction::PassToShell
        } else {
            run(GitNextConflict)
        }
    });
    matrix(vk::F7, "SA", |a| {
        if a == Terminal {
            KeyAction::PassToShell
        } else {
            run(GitPrevConflict)
        }
    });
    assert_eq!(shortcut_text(GitShowDiff).as_deref(), Some("Ctrl+Shift+D"));
    assert_eq!(shortcut_text(GitNextConflict).as_deref(), Some("Alt+F7"));
    assert_eq!(
        shortcut_text(GitPrevConflict).as_deref(),
        Some("Shift+Alt+F7")
    );
    for cmd in [
        GitAcceptCurrent,
        GitAcceptIncoming,
        GitAcceptBoth,
        GitDiscardFile,
    ] {
        assert_eq!(shortcut_text(cmd), None, "{}", cmd.name());
    }
}

#[test]
fn git_source_control_and_branch_shortcuts_are_editor_or_tree_only() {
    use ulide_ui::keymap::{shortcut_text, vk};
    for (v, cmd, text) in [
        (vk::G, ViewSourceControl, "Ctrl+Shift+G"),
        (vk::E, ViewExplorer, "Ctrl+Shift+E"),
        (vk::B, GitSwitchBranch, "Ctrl+Shift+B"),
    ] {
        matrix(v, "CS", |a| {
            if a == Terminal {
                KeyAction::PassToShell
            } else {
                run(cmd)
            }
        });
        assert_eq!(shortcut_text(cmd).as_deref(), Some(text));
    }
    for cmd in [
        GitStageFile,
        GitUnstageFile,
        GitStageAll,
        GitUnstageAll,
        GitCommit,
    ] {
        assert_eq!(shortcut_text(cmd), None, "{}", cmd.name());
    }
}

#[test]
fn git_history_and_blame_shortcuts_are_editor_or_tree_only() {
    use ulide_ui::keymap::{shortcut_text, term_window_lookup, vk};
    for (v, cmd, text) in [
        (vk::H, GitFileHistory, "Ctrl+Alt+H"),
        (vk::B, GitBlame, "Ctrl+Alt+B"),
    ] {
        matrix(v, "CA", |a| {
            if a == Terminal {
                KeyAction::PassToShell
            } else {
                run(cmd)
            }
        });
        assert_eq!(
            term_window_lookup(chord(v, "CA"), false),
            KeyAction::PassToShell
        );
        assert_eq!(
            term_window_lookup(chord(v, "CA"), true),
            KeyAction::PassToView
        );
        assert_eq!(shortcut_text(cmd).as_deref(), Some(text));
    }
    for cmd in [GitFetch, GitPull, GitPush, GitStash] {
        assert_eq!(shortcut_text(cmd), None, "{}", cmd.name());
    }
}
