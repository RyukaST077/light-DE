//! 未保存の編集とディスク上の変更が競合したときの案内と操作。

use ulide_platform::ui::{FontRole, PointDip, RectDip, Renderer};

use crate::messages::{BTN_KEEP, BTN_RELOAD, C010_TEXT};
use crate::shell::fit_text;
use crate::{Command, Theme};

pub(crate) const HEIGHT: f32 = 32.0;
const EDGE: f32 = 3.0;
const PAD: f32 = 6.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConflictBtn {
    Keep,
    Reload,
}

impl ConflictBtn {
    pub(crate) fn command(self) -> Command {
        match self {
            Self::Keep => Command::ConflictKeep,
            Self::Reload => Command::ConflictReload,
        }
    }
}

/// バーと二つのボタンの当たり判定（SCR-010）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ConflictBar {
    pub rect: RectDip,
    pub keep: RectDip,
    pub reload: RectDip,
    pub busy: bool,
    pub(crate) hover: Option<ConflictBtn>,
    pub(crate) pressed: Option<ConflictBtn>,
}

impl ConflictBar {
    pub fn layout(rect: RectDip, busy: bool) -> Self {
        let width = (rect.w - PAD * 3.0 - EDGE).max(0.0);
        let keep_width = 128.0_f32.min(width * 0.47);
        let reload_width = 154.0_f32.min(width - keep_width);
        let reload = RectDip {
            x: rect.right() - PAD.min(rect.w) - reload_width,
            y: rect.y + PAD.min(rect.h / 2.0),
            w: reload_width,
            h: (rect.h - PAD * 2.0).max(0.0),
        };
        let keep = RectDip {
            x: (reload.x - PAD - keep_width).max(rect.x),
            w: keep_width,
            ..reload
        };
        Self {
            rect,
            keep,
            reload,
            busy,
            hover: None,
            pressed: None,
        }
    }

    pub fn hit(&self, p: PointDip) -> Option<ConflictBtn> {
        if self.busy {
            None
        } else if self.keep.contains(p) {
            Some(ConflictBtn::Keep)
        } else if self.reload.contains(p) {
            Some(ConflictBtn::Reload)
        } else {
            None
        }
    }

    pub fn paint(&self, r: &mut dyn Renderer, theme: &Theme) {
        r.fill_rect(self.rect, theme.conflict_bar_bg);
        r.fill_rect(
            RectDip {
                w: EDGE.min(self.rect.w),
                ..self.rect
            },
            theme.warning,
        );
        let line = r.measure_text("Ag", FontRole::Ui).h;
        let start = self.rect.x + EDGE + PAD;
        let text = fit_text(r, C010_TEXT, (self.keep.x - start - PAD).max(0.0));
        if line <= self.rect.h {
            r.draw_text(
                &text,
                FontRole::Ui,
                PointDip {
                    x: start,
                    y: self.rect.y + (self.rect.h - line) / 2.0,
                },
                theme.chrome_fg,
            );
        }
        for (button, rect, label) in [
            (ConflictBtn::Keep, self.keep, BTN_KEEP),
            (ConflictBtn::Reload, self.reload, BTN_RELOAD),
        ] {
            if rect.w == 0.0 || rect.h == 0.0 {
                continue;
            }
            let bg = if self.hover == Some(button) && !self.busy {
                theme.chrome_hover
            } else {
                theme.chrome_bg
            };
            r.fill_rect(rect, bg);
            r.stroke_rect(rect, theme.warning, 1.0);
            let label = fit_text(r, label, (rect.w - 2.0 * PAD).max(0.0));
            let width = r.measure_text(&label, FontRole::Ui).w;
            if line <= self.rect.h {
                let color = if self.busy {
                    theme.line_number
                } else {
                    theme.chrome_fg
                };
                r.draw_text(
                    &label,
                    FontRole::Ui,
                    PointDip {
                        x: rect.x + (rect.w - width).max(0.0) / 2.0,
                        y: rect.y + (rect.h - line) / 2.0,
                    },
                    color,
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{LIGHT, Shell};
    use ulide_platform::fake::{DrawOp, RecordingRenderer};
    use ulide_platform::ui::{MouseButton, MouseEvent, MouseKind};

    fn setup(width: f32, busy: bool) -> ConflictBar {
        ConflictBar::layout(
            RectDip {
                x: 0.0,
                y: 52.0,
                w: width,
                h: HEIGHT,
            },
            busy,
        )
    }

    fn center(rect: RectDip) -> PointDip {
        PointDip {
            x: rect.x + rect.w / 2.0,
            y: rect.y + rect.h / 2.0,
        }
    }

    #[test]
    fn cb01_conflict_appears_directly_below_the_tabs() {
        let mut shell = Shell::new(&LIGHT);
        shell.set_conflict_bar(Some(false));
        let layout = shell.current_layout();
        let rect = layout.conflict.unwrap();
        assert_eq!(rect.y, layout.tabbar.bottom());
        assert_eq!(rect.h, HEIGHT);
        assert_eq!(layout.editor.y, rect.bottom());
    }

    #[test]
    fn cb02_hiding_conflict_restores_the_prior_editor_rect() {
        let mut shell = Shell::new(&LIGHT);
        let prior = *shell.current_layout();
        shell.set_conflict_bar(Some(false));
        shell.set_conflict_bar(None);
        assert_eq!(*shell.current_layout(), prior);
    }

    #[test]
    fn cb03_bar_paints_background_warning_edge_text_and_two_buttons() {
        let bar = setup(800.0, false);
        let mut renderer = RecordingRenderer::new();
        bar.paint(&mut renderer, &LIGHT);
        assert!(renderer.ops.contains(&DrawOp::FillRect {
            r: bar.rect,
            c: LIGHT.conflict_bar_bg
        }));
        assert!(renderer.ops.contains(&DrawOp::FillRect {
            r: RectDip {
                w: EDGE,
                ..bar.rect
            },
            c: LIGHT.warning
        }));
        for text in [C010_TEXT, BTN_KEEP, BTN_RELOAD] {
            assert!(
                renderer
                    .ops
                    .iter()
                    .any(|op| matches!(op, DrawOp::DrawText { s, .. } if s == text))
            );
        }
        assert_eq!(bar.reload.right(), bar.rect.right() - PAD);
    }

    #[test]
    fn cb04_narrow_bar_ellipsizes_the_message_and_preserves_buttons() {
        let bar = setup(400.0, false);
        let mut renderer = RecordingRenderer::new();
        bar.paint(&mut renderer, &LIGHT);
        assert!(
            renderer
                .ops
                .iter()
                .any(|op| matches!(op, DrawOp::DrawText { s, .. } if s.ends_with('…')))
        );
        assert!(bar.keep.right() < bar.reload.x && bar.reload.right() <= bar.rect.right());
    }

    fn click(shell: &mut Shell, rect: RectDip) -> Option<Command> {
        let point = center(rect);
        let down = MouseEvent {
            kind: MouseKind::Down,
            pos: point,
            button: MouseButton::Left,
            ctrl: false,
            shift: false,
            time_ms: 0,
        };
        shell.on_mouse(&down);
        shell
            .on_mouse(&MouseEvent {
                kind: MouseKind::Up,
                ..down
            })
            .command
    }

    #[test]
    fn cb05_keep_hit_routes_to_keep_command() {
        let mut shell = Shell::new(&LIGHT);
        shell.set_conflict_bar(Some(false));
        let rect = shell.conflict_bar().unwrap().keep;
        assert_eq!(click(&mut shell, rect), Some(Command::ConflictKeep));
    }

    #[test]
    fn cb06_reload_hit_routes_to_reload_command() {
        let mut shell = Shell::new(&LIGHT);
        shell.set_conflict_bar(Some(false));
        let rect = shell.conflict_bar().unwrap().reload;
        assert_eq!(click(&mut shell, rect), Some(Command::ConflictReload));
    }

    #[test]
    fn cb07_busy_disables_hit_and_dims_labels() {
        let bar = setup(800.0, true);
        assert_eq!(bar.hit(center(bar.keep)), None);
        assert_eq!(bar.hit(center(bar.reload)), None);
        let mut renderer = RecordingRenderer::new();
        bar.paint(&mut renderer, &LIGHT);
        assert!(renderer.ops.iter().any(|op| matches!(op, DrawOp::DrawText { s, c, .. } if s == BTN_KEEP && *c == LIGHT.line_number)));
    }

    #[test]
    fn cb08_hover_uses_the_normal_hover_background() {
        let mut bar = setup(800.0, false);
        bar.hover = bar.hit(center(bar.reload));
        let mut renderer = RecordingRenderer::new();
        bar.paint(&mut renderer, &LIGHT);
        assert!(renderer.ops.contains(&DrawOp::FillRect {
            r: bar.reload,
            c: LIGHT.chrome_hover
        }));
    }

    #[test]
    fn cb10_shared_messages_match_the_screen_design() {
        use crate::messages::*;
        assert_eq!(C010_TEXT, "このファイルは IDE の外で変更されました。");
        assert_eq!(BTN_KEEP, "IDE の内容を保持(K)");
        assert_eq!(BTN_RELOAD, "ディスクから再読み込み(R)");
        assert!(W201_TEXT.starts_with("フォルダの変更を監視できません。"));
        assert_eq!(
            i001("a.txt"),
            "「a.txt」を IDE の外での変更に合わせて再読み込みしました。"
        );
        assert_eq!(ROOT_MISSING, "（ディスク上に無し）");
    }
}
