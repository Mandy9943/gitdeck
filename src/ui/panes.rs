//! Splits the central area between the two sides and draws each one.

use egui::{CursorIcon, Frame, Margin, Rect, Sense, Stroke, Ui, UiBuilder, pos2, vec2};
use gitdeck::herdr::model::Terminal;

use crate::app::panes::Panes;
use crate::theme;
use crate::ui::diff_view::{show_pane, show_welcome_state};
use crate::ui::{OpenTab, RepoUiState, Side, UiCommand};

const MIN_PANE_WIDTH: f32 = 320.0;
const DIVIDER_WIDTH: f32 = 6.0;
/// Below this, the two halves of a diff are too short to read.
const MIN_SPLIT_DIFF_WIDTH: f32 = 720.0;

/// Width of each side, without the divider; None when both do not fit.
pub fn widths(total: f32, split: f32) -> Option<(f32, f32)> {
    let usable = total - DIVIDER_WIDTH;
    if usable < 2.0 * MIN_PANE_WIDTH {
        return None;
    }
    let left = (usable * split).clamp(MIN_PANE_WIDTH, usable - MIN_PANE_WIDTH);
    Some((left, usable - left))
}

pub fn effective_split(wanted: bool, width: f32) -> bool {
    wanted && width >= MIN_SPLIT_DIFF_WIDTH
}

#[allow(clippy::too_many_arguments)]
pub fn show_central_area(
    ui: &mut Ui,
    tabs: &mut [OpenTab],
    panes: &mut Panes,
    pane_split: &mut f32,
    repos: &[RepoUiState],
    split_diff: bool,
    font_size: f32,
    herdr_terminals: &[Terminal],
    commands: &mut Vec<UiCommand>,
) {
    let central_frame = Frame::NONE
        .fill(theme::BG_EDITOR)
        .inner_margin(Margin::ZERO);
    egui::CentralPanel::default()
        .frame(central_frame)
        .show(ui, |ui| {
            if tabs.is_empty() {
                show_welcome_state(ui, repos, commands);
                return;
            }
            let area = ui.max_rect();
            let sizes = widths(area.width(), *pane_split);
            panes.cramped = sizes.is_none();
            let mut show_side = |ui: &mut Ui, side: Side, rect: Rect| {
                // Before the pane's own commands: a click there may show a tab on the other side.
                if side != panes.focused() && pressed_in(ui, rect) {
                    commands.push(UiCommand::PaneClicked(side));
                }
                let mut pane_ui = ui.new_child(UiBuilder::new().id_salt(side).max_rect(rect));
                pane_ui.shrink_clip_rect(rect);
                show_pane(
                    &mut pane_ui,
                    side,
                    tabs,
                    panes.active(side),
                    panes.focused() == side,
                    split_diff,
                    font_size,
                    herdr_terminals,
                    commands,
                );
            };
            match sizes {
                Some((left, right)) if panes.visible().len() == 2 => {
                    let size = |width| vec2(width, area.height());
                    let right_min = pos2(area.right() - right, area.top());
                    show_side(ui, Side::Left, Rect::from_min_size(area.min, size(left)));
                    show_side(ui, Side::Right, Rect::from_min_size(right_min, size(right)));
                    show_divider(ui, area, left, pane_split);
                }
                _ => show_side(ui, panes.focused(), area),
            }
        });
}

/// A press on the pane itself, not on a menu or a dialog over it.
fn pressed_in(ui: &Ui, rect: Rect) -> bool {
    let pressed_at = ui.input(|i| {
        i.pointer
            .any_pressed()
            .then(|| i.pointer.interact_pos())
            .flatten()
    });
    pressed_at
        .is_some_and(|pos| rect.contains(pos) && ui.ctx().layer_id_at(pos) == Some(ui.layer_id()))
}

fn show_divider(ui: &mut Ui, area: Rect, left: f32, pane_split: &mut f32) {
    let rect = Rect::from_min_size(
        pos2(area.left() + left, area.top()),
        vec2(DIVIDER_WIDTH, area.height()),
    );
    let response = ui
        .interact(rect, ui.make_persistent_id("pane_divider"), Sense::drag())
        .on_hover_and_drag_cursor(CursorIcon::ResizeHorizontal);
    if response.dragged()
        && let Some(pointer) = response.interact_pointer_pos()
    {
        let usable = area.width() - DIVIDER_WIDTH;
        let wanted = (pointer.x - area.left() - DIVIDER_WIDTH / 2.0) / usable;
        let lowest = MIN_PANE_WIDTH / usable;
        *pane_split = wanted.clamp(lowest, 1.0 - lowest);
    }
    let color = if response.hovered() || response.dragged() {
        theme::ACCENT
    } else {
        theme::BORDER
    };
    ui.painter().rect_filled(rect, 0.0, theme::BG_HEADER);
    ui.painter()
        .vline(rect.center().x, rect.y_range(), Stroke::new(1.0, color));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_sides_keep_their_minimum_width() {
        assert_eq!(widths(1006.0, 0.5), Some((500.0, 500.0)));
        assert_eq!(widths(1006.0, 0.1), Some((320.0, 680.0)));
        assert_eq!(widths(1006.0, 0.95), Some((680.0, 320.0)));
        assert_eq!(widths(645.0, 0.5), None);
    }

    #[test]
    fn a_narrow_pane_shows_the_diff_inline() {
        assert!(effective_split(true, 720.0));
        assert!(!effective_split(true, 719.0));
        assert!(!effective_split(false, 2000.0));
    }
}
