use egui::{Color32, CornerRadius, Margin, Stroke, Visuals};
use gitdeck::herdr::model::AgentState;

use crate::git::{ChangeKind, RefKind};

pub const BG_EDITOR: Color32 = Color32::from_rgb(0x0D, 0x0F, 0x0E);
pub const BG_SIDEBAR: Color32 = Color32::from_rgb(0x13, 0x16, 0x15);
pub const BG_HEADER: Color32 = BG_SIDEBAR;
pub const BG_DARKEST: Color32 = Color32::from_rgb(0x0A, 0x0C, 0x0B);
pub const BG_RAISED: Color32 = Color32::from_rgb(0x1A, 0x1F, 0x1D);
pub const BG_INPUT: Color32 = Color32::from_rgb(0x26, 0x30, 0x2B);
pub const BG_HOVER: Color32 = BG_RAISED;
pub const BG_SELECTION: Color32 = Color32::from_rgb(0x1F, 0x33, 0x27);
pub const BORDER: Color32 = BG_INPUT;
pub const BORDER_STRONG: Color32 = Color32::from_rgb(0x33, 0x44, 0x3B);

pub const ACCENT: Color32 = Color32::from_rgb(0x7E, 0xE7, 0x87);
/// Text drawn on top of an ACCENT fill.
pub const ON_ACCENT: Color32 = Color32::from_rgb(0x0D, 0x0F, 0x0E);
pub const TEXT_PRIMARY: Color32 = Color32::from_rgb(0xD3, 0xDB, 0xD6);
pub const TEXT_BRIGHT: Color32 = Color32::from_rgb(0xF1, 0xF5, 0xF2);
pub const TEXT_MUTED: Color32 = Color32::from_rgb(0x86, 0x94, 0x8C);

pub const STATUS_MODIFIED: Color32 = Color32::from_rgb(0xE2, 0xC0, 0x8D);
/// Changed lines in the editor; the amber of the file lists reads as a warning there.
pub const MARK_MODIFIED: Color32 = Color32::from_rgb(0x5B, 0xA8, 0xF5);
pub const STATUS_ADDED: Color32 = Color32::from_rgb(0x7E, 0xE7, 0x87);
pub const STATUS_UNTRACKED: Color32 = Color32::from_rgb(0x6F, 0xD3, 0xE8);
pub const STATUS_DELETED: Color32 = Color32::from_rgb(0xF0, 0x85, 0x7A);
pub const STATUS_CONFLICTED: Color32 = Color32::from_rgb(0xE4, 0x67, 0x67);
pub const STATUS_ERROR: Color32 = Color32::from_rgb(0xF1, 0x4C, 0x4C);
pub const STATUS_SUCCESS: Color32 = Color32::from_rgb(0x4E, 0xC9, 0xB0);

pub fn agent_state_color(state: AgentState) -> Color32 {
    match state {
        AgentState::NeedsYou => STATUS_ERROR,
        AgentState::Working => STATUS_MODIFIED,
        AgentState::Done => STATUS_ADDED,
        AgentState::Idle => TEXT_MUTED,
        AgentState::NoStatus => TEXT_MUTED,
    }
}

pub fn agent_state_label(state: AgentState) -> &'static str {
    match state {
        AgentState::NeedsYou => "needs you",
        AgentState::Working => "working",
        AgentState::Done => "done",
        AgentState::Idle => "idle",
        AgentState::NoStatus => "no status",
    }
}

pub const DIFF_ADD_BG: Color32 = Color32::from_rgb(0x12, 0x26, 0x1A);
pub const DIFF_ADD_WORD_BG: Color32 = Color32::from_rgb(0x1F, 0x4A, 0x2C);
pub const DIFF_DEL_BG: Color32 = Color32::from_rgb(0x2A, 0x15, 0x17);
pub const DIFF_DEL_WORD_BG: Color32 = Color32::from_rgb(0x5A, 0x22, 0x26);
pub const DIFF_SPACER_BG: Color32 = Color32::from_rgb(0x11, 0x14, 0x13);
pub const DIFF_SPACER_HATCH: Color32 = Color32::from_rgb(0x1E, 0x25, 0x22);
pub const DIFF_GUTTER_ADD: Color32 = Color32::from_rgb(0x3F, 0xA7, 0x56);
pub const DIFF_GUTTER_DEL: Color32 = Color32::from_rgb(0xC2, 0x50, 0x4A);
pub const DIFF_SEARCH_MATCH: Color32 = Color32::from_rgb(0x4A, 0x3C, 0x14);
pub const SEARCH_HIT: Color32 = Color32::from_rgb(0x8A, 0x6A, 0x12);
pub const SEARCH_HIT_CURRENT: Color32 = Color32::from_rgb(0xD9, 0x7A, 0x1A);
pub const SEARCH_HIT_CURRENT_BORDER: Color32 = Color32::from_rgb(0xFF, 0xD2, 0x6A);

pub const GRAPH_LANE_COLORS: [Color32; 8] = [
    Color32::from_rgb(0xE0, 0x86, 0x38), // orange (main/develop)
    Color32::from_rgb(0x37, 0x94, 0xFF), // blue
    Color32::from_rgb(0x4E, 0xC9, 0xB0), // teal
    Color32::from_rgb(0xC5, 0x86, 0xC0), // purple
    Color32::from_rgb(0x9C, 0xDC, 0xFE), // cyan
    Color32::from_rgb(0xB5, 0xCE, 0xA8), // sage green
    Color32::from_rgb(0xDC, 0xDC, 0xAA), // warm yellow
    Color32::from_rgb(0xF4, 0x70, 0x67), // coral
];

pub fn lane_color(idx: usize) -> Color32 {
    GRAPH_LANE_COLORS[idx % GRAPH_LANE_COLORS.len()]
}

pub fn change_color(kind: ChangeKind) -> Color32 {
    match kind {
        ChangeKind::Modified => STATUS_MODIFIED,
        ChangeKind::Added | ChangeKind::Renamed | ChangeKind::Copied => STATUS_ADDED,
        ChangeKind::Untracked => STATUS_UNTRACKED,
        ChangeKind::Deleted => STATUS_DELETED,
        ChangeKind::Conflicted => STATUS_CONFLICTED,
    }
}

/// Outline and text color of a ref pill. HEAD is the exception: it is drawn filled with ACCENT.
pub fn ref_color(kind: &RefKind) -> Color32 {
    match kind {
        RefKind::Head => ACCENT,
        RefKind::LocalBranch => Color32::from_rgb(0x9B, 0xE9, 0xA8),
        RefKind::RemoteBranch => Color32::from_rgb(0xE9, 0xA8, 0x69),
        RefKind::Tag => Color32::from_rgb(0xC9, 0xA7, 0xE8),
    }
}

pub fn apply_theme(ctx: &egui::Context) {
    let mut visuals = Visuals::dark();
    visuals.dark_mode = true;
    visuals.interact_cursor = Some(egui::CursorIcon::PointingHand);
    visuals.panel_fill = BG_SIDEBAR;
    visuals.window_fill = BG_SIDEBAR;
    visuals.extreme_bg_color = BG_DARKEST;
    visuals.faint_bg_color = BG_EDITOR;
    visuals.override_text_color = Some(TEXT_PRIMARY);
    visuals.selection.bg_fill = BG_SELECTION;
    visuals.selection.stroke = Stroke::new(1.0, ACCENT);
    visuals.window_stroke = Stroke::new(1.0, BORDER);
    visuals.window_corner_radius = CornerRadius::same(2);

    visuals.widgets.noninteractive.bg_fill = BG_SIDEBAR;
    visuals.widgets.noninteractive.weak_bg_fill = BG_SIDEBAR;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, BORDER);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT_PRIMARY);

    visuals.widgets.inactive.bg_fill = BG_INPUT;
    visuals.widgets.inactive.weak_bg_fill = BG_RAISED;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, BORDER_STRONG);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, TEXT_PRIMARY);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(2);

    visuals.widgets.hovered.bg_fill = BORDER_STRONG;
    visuals.widgets.hovered.weak_bg_fill = BG_HOVER;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, ACCENT);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, TEXT_BRIGHT);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(2);

    visuals.widgets.active.bg_fill = BG_SELECTION;
    visuals.widgets.active.weak_bg_fill = BG_SELECTION;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0, ACCENT);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0, TEXT_BRIGHT);
    visuals.widgets.active.corner_radius = CornerRadius::same(2);

    visuals.widgets.open.bg_fill = BG_INPUT;
    visuals.widgets.open.bg_stroke = Stroke::new(1.0, ACCENT);

    ctx.set_theme(egui::ThemePreference::Dark);
    ctx.set_visuals_of(egui::Theme::Dark, visuals);

    ctx.style_mut_of(egui::Theme::Dark, |style| {
        style.spacing.item_spacing = egui::vec2(6.0, 4.0);
        style.spacing.button_padding = egui::vec2(7.0, 3.0);
        style.spacing.window_margin = Margin::same(10);
        style.spacing.scroll.bar_width = 8.0;
        style.spacing.scroll.floating = false;
        style.interaction.tooltip_delay = 0.35;
    });
}
