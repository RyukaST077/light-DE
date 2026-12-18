//! メニュー定義（T034）：contracts/keymap.md §3 と 00_Screen_Common §3.7。

use ulide_platform::ui::{PopupEntry, PopupMenu};
use ulide_ui::command::{Command, CommandContext};
use ulide_ui::keymap::{BINDINGS, MENUS, MenuItem, shortcut_text};
use ulide_ui::messages;

/// 項目の並びを「ラベル」または区切り線（None）で表す。
fn labels(menu: usize) -> Vec<Option<&'static str>> {
    MENUS[menu]
        .items
        .iter()
        .map(|i| match i {
            MenuItem::Item { label, .. } => Some(*label),
            MenuItem::Separator => None,
        })
        .collect()
}

fn sep_positions(menu: usize) -> Vec<usize> {
    MENUS[menu]
        .items
        .iter()
        .enumerate()
        .filter(|(_, i)| matches!(i, MenuItem::Separator))
        .map(|(n, _)| n)
        .collect()
}

#[test]
fn six_menus_with_titles_and_access_keys() {
    assert_eq!(MENUS.len(), 6);
    let want = [
        ("ファイル", 'F'),
        ("編集", 'E'),
        ("ワークスペース", 'W'),
        ("表示", 'V'),
        ("ターミナル", 'T'),
        ("Git", 'G'),
    ];
    for (m, (title, access)) in MENUS.iter().zip(want) {
        assert_eq!(m.title, title);
        assert_eq!(m.access, access);
    }
    // メニューバーの表示文言と一致する。
    for (i, m) in MENUS.iter().enumerate() {
        assert_eq!(
            messages::MENU_BAR_LABELS[i],
            format!("{}({})", m.title, m.access)
        );
    }
}

#[test]
fn item_counts_and_separator_positions() {
    // 項目数（区切り線を含む）と区切り線の位置（0 始まり）。
    let want: [(usize, &[usize]); 6] = [
        (13, &[4, 9, 11]),
        (13, &[2, 7, 10]),
        (4, &[]),
        (9, &[3, 6]),
        (6, &[3]),
        (28, &[3, 7, 14, 20, 26]),
    ];
    for (i, (n, seps)) in want.iter().enumerate() {
        assert_eq!(MENUS[i].items.len(), *n, "{}", MENUS[i].title);
        assert_eq!(sep_positions(i), *seps, "{}", MENUS[i].title);
    }
}

#[test]
fn item_labels_match_design() {
    let l = |v: &[&'static str]| v.iter().map(|s| Some(*s)).collect::<Vec<_>>();
    // ファイル
    let f = labels(0);
    assert_eq!(
        f.iter().flatten().copied().collect::<Vec<_>>(),
        [
            "新規作成(N)",
            "ファイルを開く(O)…",
            "フォルダを開く(F)…",
            "ファイル名で開く(P)…",
            "保存(S)",
            "名前を付けて保存(A)…",
            "タブを閉じる(C)",
            "閉じたタブを開き直す(R)",
            "設定(T)…",
            "終了(X)"
        ]
    );
    assert_eq!(
        labels(2),
        l(&[
            "新しいファイル(N)…",
            "新しいフォルダ(D)…",
            "名前の変更(R)",
            "削除(L)"
        ])
    );
    assert_eq!(
        labels(3),
        [
            Some("ファイルツリー(T)"),
            Some("ソース管理(G)"),
            Some("ターミナル(M)"),
            None,
            Some("次のタブ(N)"),
            Some("前のタブ(P)"),
            None,
            Some("次の領域へ(F)"),
            Some("前の領域へ(B)")
        ]
    );
    assert_eq!(
        labels(4),
        [
            Some("新しいターミナル(N)"),
            Some("新しいターミナルウィンドウ(W)"),
            Some("ターミナルを閉じる(C)"),
            None,
            Some("コピー(Y)"),
            Some("貼り付け(P)")
        ]
    );
    assert_eq!(
        labels(5),
        [
            Some("ソース管理を表示(S)"),
            Some("ブランチの切替／作成(B)..."),
            Some("状態の更新(R)"),
            None,
            Some("フェッチ(F)"),
            Some("プル(I)"),
            Some("プッシュ(O)"),
            None,
            Some("このファイルをステージ(A)"),
            Some("このファイルをアンステージ(U)"),
            Some("すべての変更をステージ(E)"),
            Some("すべての変更をアンステージ(L)"),
            Some("コミット(M)..."),
            Some("Stash の保存／一覧(T)..."),
            None,
            Some("差分を表示(D)"),
            Some("このファイルの履歴を表示(H)"),
            Some("このファイルの Blame を表示(W)"),
            Some("次の変更箇所へ移動(N)"),
            Some("前の変更箇所へ移動(P)"),
            None,
            Some("次のコンフリクトへ移動(C)"),
            Some("前のコンフリクトへ移動(V)"),
            Some("現在の変更を採用(1)"),
            Some("取り込む変更を採用(2)"),
            Some("両方の変更を採用(3)"),
            None,
            Some("このファイルの変更を破棄(X)..."),
        ]
    );
    // 編集
    assert_eq!(
        labels(1).iter().flatten().count(),
        10,
        "編集メニューのコマンド数"
    );
}

#[test]
fn access_key_is_in_label_and_unique_per_menu() {
    for m in &MENUS {
        let mut seen = Vec::new();
        for it in m.items {
            if let MenuItem::Item { label, access, .. } = it {
                assert!(
                    access.is_ascii_alphanumeric(),
                    "{}: {access} は英数字ではない",
                    m.title
                );
                assert!(
                    label.contains(&format!("({access})")),
                    "{label} にアクセスキー ({access}) が無い"
                );
                assert!(!seen.contains(access), "{}: {access} が重複", m.title);
                seen.push(*access);
            }
        }
    }
}

/// メニュー項目のショートカット表示がキー対応表と一致する。
#[test]
fn shortcuts_match_bindings() {
    for m in &MENUS {
        for it in m.items {
            let MenuItem::Item { cmd, shortcut, .. } = it else {
                continue;
            };
            let from_bindings = shortcut_text(*cmd);
            assert_eq!(
                shortcut.map(str::to_owned),
                from_bindings,
                "{} / {}",
                m.title,
                cmd.name()
            );
        }
    }
    // 表記の確認。
    assert_eq!(
        shortcut_text(Command::ViewToggleTerminal).as_deref(),
        Some("Ctrl+@")
    );
    assert_eq!(
        shortcut_text(Command::FileOpenFolder).as_deref(),
        Some("Ctrl+K Ctrl+O")
    );
    assert_eq!(
        shortcut_text(Command::TreeNewFolder).as_deref(),
        Some("Ctrl+Alt+Shift+N")
    );
    assert_eq!(shortcut_text(Command::AppExit).as_deref(), Some("Alt+F4"));
    assert_eq!(
        shortcut_text(Command::ViewFocusPrev).as_deref(),
        Some("Shift+F6")
    );
    assert_eq!(shortcut_text(Command::TabNext).as_deref(), Some("Ctrl+Tab"));
    assert_eq!(
        shortcut_text(Command::TreeDelete).as_deref(),
        Some("Delete")
    );
    assert_eq!(shortcut_text(Command::EditRedo).as_deref(), Some("Ctrl+Y"));
    assert_eq!(
        shortcut_text(Command::AppSettings).as_deref(),
        Some("Ctrl+,")
    );
    assert_eq!(
        shortcut_text(Command::TabReopenClosed).as_deref(),
        Some("Ctrl+Shift+T")
    );
    assert_eq!(
        shortcut_text(Command::EditGotoLine).as_deref(),
        Some("Ctrl+G")
    );
    assert_eq!(
        shortcut_text(Command::EditToggleComment).as_deref(),
        Some("Ctrl+/")
    );
    assert_eq!(shortcut_text(Command::TerminalClose), None);
    assert_eq!(shortcut_text(Command::GitRefresh), None);
    assert_eq!(
        shortcut_text(Command::GitShowDiff).as_deref(),
        Some("Ctrl+Shift+D")
    );
    assert_eq!(
        shortcut_text(Command::GitNextChange).as_deref(),
        Some("Alt+F5")
    );
    assert_eq!(
        shortcut_text(Command::GitPrevChange).as_deref(),
        Some("Shift+Alt+F5")
    );
    assert_eq!(
        shortcut_text(Command::GitNextConflict).as_deref(),
        Some("Alt+F7")
    );
    assert_eq!(
        shortcut_text(Command::GitPrevConflict).as_deref(),
        Some("Shift+Alt+F7")
    );
    assert_eq!(shortcut_text(Command::GitAcceptCurrent), None);
    assert_eq!(shortcut_text(Command::GitAcceptIncoming), None);
    assert_eq!(shortcut_text(Command::GitAcceptBoth), None);
    assert_eq!(shortcut_text(Command::GitDiscardFile), None);
    assert_eq!(
        shortcut_text(Command::ViewSourceControl).as_deref(),
        Some("Ctrl+Shift+G")
    );
    assert_eq!(
        shortcut_text(Command::ViewExplorer).as_deref(),
        Some("Ctrl+Shift+E")
    );
    assert_eq!(
        shortcut_text(Command::GitSwitchBranch).as_deref(),
        Some("Ctrl+Shift+B")
    );
    assert_eq!(shortcut_text(Command::GitStageFile), None);
    assert_eq!(shortcut_text(Command::GitUnstageFile), None);
    assert_eq!(shortcut_text(Command::GitStageAll), None);
    assert_eq!(shortcut_text(Command::GitUnstageAll), None);
    assert_eq!(shortcut_text(Command::GitCommit), None);
    assert_eq!(shortcut_text(Command::GitFetch), None);
    assert_eq!(shortcut_text(Command::GitPull), None);
    assert_eq!(shortcut_text(Command::GitPush), None);
    assert_eq!(shortcut_text(Command::GitStash), None);
    assert_eq!(
        shortcut_text(Command::GitFileHistory).as_deref(),
        Some("Ctrl+Alt+H")
    );
    assert_eq!(
        shortcut_text(Command::GitBlame).as_deref(),
        Some("Ctrl+Alt+B")
    );
    assert!(!BINDINGS.is_empty());
}

#[test]
fn only_twenty_items_enabled_in_this_unit() {
    let cx = CommandContext::for_this_unit();
    let mut enabled = Vec::new();
    for m in &MENUS {
        for it in m.items {
            if let MenuItem::Item { cmd, .. } = it
                && cmd.is_enabled(&cx)
            {
                enabled.push(*cmd);
            }
        }
    }
    assert_eq!(
        enabled,
        [
            // 単位 #3：［ファイル］の新規作成・開く・保存・名前を付けて保存
            Command::FileNew,
            Command::FileOpen,
            // 単位 #8：［フォルダを開く］［ファイル名で開く］（ワークスペースが無くても有効：FR-022）
            Command::FileOpenFolder,
            Command::FileQuickOpen,
            Command::FileSave,
            Command::FileSaveAs,
            // 単位 #4：［タブを閉じる］（タブ 1 個以上）。［次のタブ］［前のタブ］はタブ 2 個以上なのでここでは無効
            Command::TabClose,
            Command::TabReopenClosed,
            Command::AppSettings,
            Command::AppExit,
            // 単位 #2（FR-018）：［編集］の元に戻す・やり直し・すべて選択
            Command::EditUndo,
            Command::EditRedo,
            // 単位 #5：切り取り・コピー・貼り付け
            Command::EditCut,
            Command::EditCopy,
            Command::EditPaste,
            Command::EditSelectAll,
            // 単位 #7：検索・置換
            Command::EditFind,
            Command::EditReplace,
            // 017：行へ移動・行コメントの切り替え
            Command::EditGotoLine,
            Command::EditToggleComment,
            Command::ViewToggleTree,
            Command::ViewSourceControl,
            Command::ViewToggleTerminal,
            Command::ViewFocusNext,
            Command::ViewFocusPrev,
            // 単位 #12（TF29）：未起動は［新しいターミナル］だけ（［閉じる］［コピー］［貼り付け］はセッションがあるとき）
            Command::TerminalNew,
            // 020：専用ウィンドウを開くのは常に有効
            Command::TerminalNewWindow,
            // 021・022・023：［Git］の表示切替とタブ対象コマンドはタブがあるとき有効（ワークスペース対象は未開のため無効）
            Command::ViewSourceControl,
            Command::GitStageFile,
            Command::GitUnstageFile,
            Command::GitShowDiff,
            Command::GitFileHistory,
            Command::GitBlame,
            Command::GitNextChange,
            Command::GitPrevChange,
            Command::GitNextConflict,
            Command::GitPrevConflict,
            Command::GitAcceptCurrent,
            Command::GitAcceptIncoming,
            Command::GitAcceptBoth,
            Command::GitDiscardFile,
        ]
    );
}

#[test]
fn next_prev_tab_items_enabled_with_two_tabs() {
    // 単位 #4：［次のタブ］［前のタブ］はタブ 2 個以上で有効
    let cx = CommandContext {
        tab_count: 2,
        ..CommandContext::for_this_unit()
    };
    let mut enabled = Vec::new();
    for m in &MENUS {
        for it in m.items {
            if let MenuItem::Item { cmd, .. } = it
                && cmd.is_enabled(&cx)
                && matches!(cmd, Command::TabNext | Command::TabPrev)
            {
                enabled.push(*cmd);
            }
        }
    }
    assert_eq!(enabled, [Command::TabNext, Command::TabPrev]);
}

// ---- PopupMenu への変換（Shell::open_menu_at） ----

fn popup(index: usize) -> PopupMenu {
    use ulide_platform::fake::RecordingRenderer;
    use ulide_platform::ui::{RectDip, SizeDip};
    use ulide_ui::Shell;
    use ulide_ui::theme::LIGHT;
    let mut s = Shell::new(&LIGHT);
    s.set_client_size(SizeDip {
        w: 1200.0,
        h: 800.0,
    });
    let mut rr = RecordingRenderer::new();
    s.paint(
        &mut rr,
        RectDip {
            x: 0.0,
            y: 0.0,
            w: 1200.0,
            h: 800.0,
        },
    );
    let m = s
        .open_menu_at(index, &CommandContext::for_this_unit())
        .expect("メニューが開く");
    // 見出しの左下に置く。
    assert_eq!(m.anchor.x, s.menu_title_ranges()[index].0);
    assert_eq!(m.anchor.y, 26.0);
    m
}

#[test]
fn popup_conversion_ids_are_one_based_serials_of_command_items() {
    for (i, menu) in MENUS.iter().enumerate() {
        let p = popup(i);
        assert_eq!(p.items.len(), menu.items.len());
        let mut next = 1;
        for (entry, def) in p.items.iter().zip(menu.items) {
            match (entry, def) {
                (PopupEntry::Separator, MenuItem::Separator) => {}
                (
                    PopupEntry::Item {
                        id,
                        label,
                        access,
                        shortcut,
                        enabled,
                    },
                    MenuItem::Item {
                        label: dl,
                        access: da,
                        shortcut: ds,
                        cmd,
                    },
                ) => {
                    assert_eq!(*id, next);
                    next += 1;
                    assert_eq!(label, dl);
                    assert_eq!(*access, Some(*da));
                    assert_eq!(shortcut.as_deref(), *ds);
                    assert_eq!(*enabled, cmd.is_enabled(&CommandContext::for_this_unit()));
                }
                other => panic!("対応しない項目: {other:?}"),
            }
        }
    }
}

#[test]
fn popup_enabled_set_for_this_unit() {
    let mut enabled = Vec::new();
    for i in 0..MENUS.len() {
        for e in popup(i).items {
            if let PopupEntry::Item {
                label,
                enabled: true,
                ..
            } = e
            {
                enabled.push(label);
            }
        }
    }
    assert_eq!(
        enabled,
        [
            "新規作成(N)",
            "ファイルを開く(O)…",
            "フォルダを開く(F)…",
            "ファイル名で開く(P)…",
            "保存(S)",
            "名前を付けて保存(A)…",
            "タブを閉じる(C)",
            "閉じたタブを開き直す(R)",
            "設定(T)…",
            "終了(X)",
            "元に戻す(U)",
            "やり直し(R)",
            "切り取り(T)",
            "コピー(C)",
            "貼り付け(P)",
            "すべて選択(A)",
            "検索(F)",
            "置換(H)",
            "行へ移動(G)…",
            "行コメントの切り替え(M)",
            "ファイルツリー(T)",
            "ソース管理(G)",
            "ターミナル(M)",
            "次の領域へ(F)",
            "前の領域へ(B)",
            "新しいターミナル(N)",
            "新しいターミナルウィンドウ(W)",
            "ソース管理を表示(S)",
            "このファイルをステージ(A)",
            "このファイルをアンステージ(U)",
            "差分を表示(D)",
            "このファイルの履歴を表示(H)",
            "このファイルの Blame を表示(W)",
            "次の変更箇所へ移動(N)",
            "前の変更箇所へ移動(P)",
            "次のコンフリクトへ移動(C)",
            "前のコンフリクトへ移動(V)",
            "現在の変更を採用(1)",
            "取り込む変更を採用(2)",
            "両方の変更を採用(3)",
            "このファイルの変更を破棄(X)...",
        ]
    );
}

/// ［ワークスペース］の 4 項目のコマンドと有効・無効。
fn workspace_menu_enabled(cx: &CommandContext) -> Vec<(Command, bool)> {
    let ws = MENUS
        .iter()
        .find(|m| m.access == 'W')
        .expect("ワークスペースのメニュー");
    ws.items
        .iter()
        .filter_map(|it| match it {
            MenuItem::Item { cmd, .. } => Some((*cmd, cmd.is_enabled(cx))),
            MenuItem::Separator => None,
        })
        .collect()
}

#[test]
fn cm05_workspace_menu_items_follow_cm01_to_cm04() {
    // 単位 #9（contracts/ui-app-fileops.md CM05）：［ワークスペース］の 4 項目の有効・無効は CM01〜CM04 と同じ。
    use Command::{TreeDelete, TreeNewFile, TreeNewFolder, TreeRename};
    use ulide_ui::TreeSel;
    let item = CommandContext {
        workspace_open: true,
        tree_selection: TreeSel::Item,
        ..CommandContext::for_this_unit()
    };
    let cases = [
        // CM01：項目を選択
        (item, [true, true, true, true]),
        // CM02：ルートを選択
        (
            CommandContext {
                tree_selection: TreeSel::Root,
                ..item
            },
            [true, true, false, false],
        ),
        // CM03：操作中（A-001）
        (
            CommandContext {
                tree_busy: true,
                ..item
            },
            [false; 4],
        ),
        // CM04：ワークスペースなし
        (CommandContext::for_this_unit(), [false; 4]),
    ];
    for (cx, want) in cases {
        let got = workspace_menu_enabled(&cx);
        let cmds: Vec<Command> = got.iter().map(|(c, _)| *c).collect();
        assert_eq!(cmds, [TreeNewFile, TreeNewFolder, TreeRename, TreeDelete]);
        let en: Vec<bool> = got.iter().map(|(_, e)| *e).collect();
        assert_eq!(en, want, "{cx:?}");
    }
    assert!(Command::FileOpenFolder.is_enabled(&item) && Command::FileQuickOpen.is_enabled(&item));
}

// ---- 020：ターミナル専用のウィンドウのメニュー（contracts/ui-app.md §2：MW01〜MW03）

fn term_window_shell() -> ulide_ui::Shell {
    use ulide_platform::fake::RecordingRenderer;
    use ulide_platform::ui::{RectDip, SizeDip};
    let mut s = ulide_ui::Shell::new_terminal_only(&ulide_ui::theme::LIGHT);
    s.set_client_size(SizeDip { w: 960.0, h: 600.0 });
    let mut rr = RecordingRenderer::new();
    s.paint(
        &mut rr,
        RectDip {
            x: 0.0,
            y: 0.0,
            w: 960.0,
            h: 600.0,
        },
    );
    s
}

#[test]
fn term_window_menu_is_one_terminal_menu_with_close_window() {
    use ulide_ui::keymap::TERM_WINDOW_MENUS;
    assert_eq!(TERM_WINDOW_MENUS.len(), 1);
    let m = &TERM_WINDOW_MENUS[0];
    assert_eq!((m.title, m.access), ("ターミナル", 'T'));
    assert_eq!(messages::TERM_WINDOW_MENU_LABELS[0], "ターミナル(T)");
    let got: Vec<_> = m
        .items
        .iter()
        .map(|i| match i {
            MenuItem::Item {
                label,
                shortcut,
                cmd,
                ..
            } => Some((*label, *shortcut, *cmd)),
            MenuItem::Separator => None,
        })
        .collect();
    assert_eq!(
        got,
        [
            Some((
                "新しいターミナル(N)",
                Some("Ctrl+Shift+@"),
                Command::TerminalNew
            )),
            Some((
                "新しいターミナルウィンドウ(W)",
                Some("Ctrl+Alt+Shift+@"),
                Command::TerminalNewWindow
            )),
            Some(("ターミナルを閉じる(C)", None, Command::TerminalClose)),
            Some(("ウィンドウを閉じる(X)", Some("Alt+F4"), Command::AppExit)),
            None,
            Some(("コピー(Y)", Some("Ctrl+Shift+C"), Command::TerminalCopy)),
            Some(("貼り付け(P)", Some("Ctrl+Shift+V"), Command::TerminalPaste)),
        ]
    );
    // 表示のショートカットは IDE の表と一致する（専用ウィンドウだけの束縛は表示が同じ）
    for it in m.items {
        if let MenuItem::Item { shortcut, cmd, .. } = it
            && !matches!(cmd, Command::TerminalNext | Command::TerminalPrev)
        {
            assert_eq!(shortcut.map(str::to_owned), shortcut_text(*cmd), "{cmd:?}");
        }
    }
}

#[test]
fn mw01_term_window_opens_only_the_terminal_menu() {
    use ulide_platform::ui::KeyEvent;
    use ulide_ui::{InputResult, MenuBarState, Shell};
    let cx = CommandContext::for_this_unit();
    let ke = |vk: u16, mods: &str| KeyEvent {
        vk,
        ctrl: mods.contains('C'),
        shift: mods.contains('S'),
        alt: mods.contains('A'),
        repeat: false,
        composing: false,
    };
    let down = |s: &mut Shell, vk, mods| -> InputResult { s.on_key_down(&ke(vk, mods), &cx) };
    let items = |r: &InputResult| r.open_menu.as_ref().expect("メニューが開く").items.len();

    // Alt+T
    let mut s = term_window_shell();
    let r = down(&mut s, 0x54, "A");
    assert!(r.handled);
    assert_eq!(items(&r), 7);
    assert_eq!(s.menu_bar_state(), MenuBarState::Open { index: 0 });
    // F10 → Enter
    let mut s = term_window_shell();
    down(&mut s, 0x79, "");
    assert_eq!(s.menu_bar_state(), MenuBarState::Focused { index: 0 });
    let r = down(&mut s, 0x0D, "");
    assert_eq!(items(&r), 7);
    // Alt 単独 → ←→ でも同じ見出し
    let mut s = term_window_shell();
    down(&mut s, 0x12, "A");
    s.on_key_up(&ke(0x12, ""), &cx);
    assert_eq!(s.menu_bar_state(), MenuBarState::Focused { index: 0 });
    for vk in [0x25, 0x27] {
        down(&mut s, vk, "");
        assert_eq!(s.menu_bar_state(), MenuBarState::Focused { index: 0 });
    }
    // ポップアップの ←→ も同じメニューを開き直す
    down(&mut s, 0x28, "");
    let r = s.on_menu_result(ulide_platform::ui::MenuOutcome::MoveRight, &cx);
    assert_eq!(items(&r), 7);
}

#[test]
fn mw02_term_window_alt_f_e_w_v_g_do_not_open_a_menu() {
    use ulide_platform::ui::KeyEvent;
    use ulide_ui::MenuBarState;
    let cx = CommandContext::for_this_unit();
    for vk in [0x46, 0x45, 0x57, 0x56, 0x47] {
        let mut s = term_window_shell();
        let r = s.on_key_down(
            &KeyEvent {
                vk,
                ctrl: false,
                shift: false,
                alt: true,
                repeat: false,
                composing: false,
            },
            &cx,
        );
        assert!(r.open_menu.is_none() && !r.handled, "vk={vk:#X}");
        assert_eq!(s.menu_bar_state(), MenuBarState::Inactive);
    }
}

#[test]
fn mw03_focus_returns_to_the_terminal_after_esc_and_after_running_an_item() {
    use ulide_platform::ui::{KeyEvent, MenuOutcome};
    use ulide_ui::Area;
    let cx = CommandContext::for_this_unit();
    let ke = |vk: u16, alt: bool| KeyEvent {
        vk,
        ctrl: false,
        shift: false,
        alt,
        repeat: false,
        composing: false,
    };
    // Esc（メニューバーの見出しを選択中）
    let mut s = term_window_shell();
    s.on_key_down(&ke(0x79, false), &cx);
    assert_eq!(s.focus(), Area::MenuBar);
    s.on_key_down(&ke(0x1B, false), &cx);
    assert_eq!(s.focus(), Area::Terminal);
    // ポップアップを取り消す → 見出し → Esc
    s.on_key_down(&ke(0x54, true), &cx);
    s.on_menu_result(MenuOutcome::Cancelled, &cx);
    assert_eq!(s.focus(), Area::MenuBar);
    s.on_key_down(&ke(0x1B, false), &cx);
    assert_eq!(s.focus(), Area::Terminal);
    // 項目の実行（［新しいターミナルウィンドウ］は 2 番目）
    s.on_key_down(&ke(0x54, true), &cx);
    let r = s.on_menu_result(MenuOutcome::Selected(2), &cx);
    assert_eq!(r.commands, [Command::TerminalNewWindow]);
    assert_eq!(s.focus(), Area::Terminal);
}
