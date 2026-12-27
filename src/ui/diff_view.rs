use std::path::Path;

use egui::text::CCursorRange;
use egui::text_edit::TextEditState;
use egui::{
    Align, Align2, Color32, CornerRadius, CursorIcon, FontId, Frame, Id, Key, Label, Layout,
    Margin, Modifiers, Painter, Rect, RichText, ScrollArea, Sense, Stroke, TextEdit, TextStyle, Ui,
    UiBuilder, pos2, vec2,
};

use gitdeck::herdr::model::Terminal;

use crate::git::hunk::{HunkAction, HunkRef};
use crate::git::{
    ChangeKind, DiffDocument, DiffLineKind, DiffRow, DiffSideLine, DiffSource, FileChange,
    InlineRow,
};
use crate::highlight;
use crate::theme;
use crate::ui::agent_term;
use crate::ui::agent_view;
use crate::ui::editor_view;
use crate::ui::icons::{self, Glyph};
use crate::ui::image_view;
use crate::ui::panes::effective_split;
use crate::ui::search_highlight::{self, Needle};
use crate::ui::search_view;
use crate::ui::text_edits::replace_matches;
use crate::ui::{
    AgentTabState, OpenTab, RepoUiState, Side, TabMode, TabScope, UiCommand, file_location_menu,
};
use crate::worker::{GitActionKind, OpenTarget};

#[allow(clippy::too_many_arguments)]
pub fn show_pane(
    ui: &mut Ui,
    side: Side,
    tabs: &mut [OpenTab],
    active: Option<u64>,
    focused: bool,
    split_diff: bool,
    font_size: f32,
    herdr_terminals: &[Terminal],
    commands: &mut Vec<UiCommand>,
) {
    show_tab_bar(ui, side, tabs, active, focused, herdr_terminals, commands);
    let Some(idx) = tabs.iter().position(|t| Some(t.id) == active) else {
        return;
    };
    let tab = &mut tabs[idx];
    give_keyboard(ui.ctx(), tab);
    // An id of the tab's own keeps its scroll position when it moves to the other side.
    let mut body = ui.new_child(
        UiBuilder::new()
            .scope_id(Id::unique(("tab_body", tab.id)))
            .max_rect(ui.available_rect_before_wrap()),
    );
    show_tab_body(
        &mut body,
        idx,
        tab,
        split_diff,
        font_size,
        herdr_terminals,
        commands,
    );
}

/// The keyboard goes to the terminal or the editor of a tab that was just shown. Any
/// other tab takes it away from the terminal that had it.
fn give_keyboard(ctx: &egui::Context, tab: &mut OpenTab) {
    // A dialog keeps the keyboard to itself until the frame after it closes.
    if !tab.just_shown || ctx.memory(|m| m.top_modal_layer().is_some()) {
        return;
    }
    // A file being opened gets it once there is something to write on.
    tab.just_shown = tab.loading && tab.mode == TabMode::Edit;
    if let Some(search) = &tab.search {
        focus_and_select(ctx, search_view::field_id(tab.id), &search.query.text);
        return;
    }
    let target = match &tab.agent {
        Some(agent) => Some(agent_term::terminal_id(&agent.address)),
        None if tab.mode == TabMode::Edit && tab.editor.is_some() && !tab.loading => {
            editor_view::start_at_the_top(ctx, tab.id);
            Some(editor_view::editor_id(tab.id))
        }
        None => None,
    };
    ctx.memory_mut(|m| match (target, m.focused()) {
        (Some(id), _) => m.request_focus(id),
        (None, Some(id)) => m.surrender_focus(id),
        (None, None) => {}
    });
}

fn show_tab_body(
    ui: &mut Ui,
    idx: usize,
    tab: &mut OpenTab,
    split_diff: bool,
    font_size: f32,
    herdr_terminals: &[Terminal],
    commands: &mut Vec<UiCommand>,
) {
    if let Some(agent) = tab.agent.as_mut() {
        let terminal = herdr_terminals.iter().find(|t| t.address == agent.address);
        agent_view::show_agent_tab(ui, agent, terminal, font_size, commands);
        return;
    }
    if let Some(search) = tab.search.as_mut() {
        search_view::show_search_tab(ui, tab.id, search, font_size, commands);
        return;
    }
    // Kept even if it is saved before the next result opens.
    tab.passing &= !tab.is_dirty();

    // Sub-header / breadcrumb + actions
    tab.show_split(effective_split(split_diff, ui.available_width()));
    show_tab_subheader(ui, idx, tab, commands);

    // Optional search bar (Ctrl+F)
    if tab.search_open {
        if tab.search_key != tab.search_key() {
            recompute_search_matches(tab);
        }
        show_search_bar(ui, tab);
    }

    if tab.loading {
        ui.centered_and_justified(|ui| {
            ui.label(RichText::new("Loading diff...").color(theme::TEXT_MUTED));
        });
        return;
    }

    if let Some(err) = &tab.error {
        ui.centered_and_justified(|ui| {
            ui.vertical_centered(|ui| {
                ui.label(
                    RichText::new("Failed to load diff")
                        .strong()
                        .color(theme::STATUS_ERROR),
                );
                ui.add_space(4.0);
                ui.label(RichText::new(err).small().color(theme::TEXT_MUTED));
            });
        });
        return;
    }

    if tab.mode == TabMode::Edit {
        editor_view::show_editor_view(ui, idx, tab, font_size, commands);
        return;
    }

    if tab.mode == TabMode::Preview {
        show_markdown_preview(ui, tab, font_size);
        return;
    }

    let Some(doc) = tab.doc.as_ref() else {
        return;
    };

    if let Some(image) = tab.image.as_mut() {
        image_view::show_image_view(ui, tab.id, image);
        return;
    }

    if doc.is_binary {
        ui.centered_and_justified(|ui| {
            ui.vertical_centered(|ui| {
                ui.label(
                    RichText::new(format!(
                        "Binary file ({}) — diff view skipped",
                        format_bytes(doc.file_size_bytes)
                    ))
                    .color(theme::TEXT_PRIMARY),
                );
                if tab.source.shows_working_copy() {
                    ui.add_space(6.0);
                    if ui.button("Open with Default App").clicked() {
                        commands.push(UiCommand::OpenFile {
                            repo_root: tab.repo_root.clone(),
                            path: tab.source.file_path().to_owned(),
                            target: OpenTarget::DefaultApp,
                        });
                    }
                }
            });
        });
        return;
    }

    if doc.is_too_large {
        ui.centered_and_justified(|ui| {
            ui.vertical_centered(|ui| {
                ui.label(
                    RichText::new(format!(
                        "Large file ({}) exceeds 2 MB auto-diff limit",
                        format_bytes(doc.file_size_bytes)
                    ))
                    .color(theme::STATUS_MODIFIED),
                );
                ui.add_space(6.0);
                if ui.button("Load anyway").clicked() {
                    commands.push(UiCommand::OpenDiff {
                        repo_root: tab.repo_root.clone(),
                        repo_name: tab.repo_name.clone(),
                        source: tab.source.clone(),
                        force_large: true,
                        start_in_edit: false,
                    });
                }
            });
        });
        return;
    }

    if doc.rows.is_empty() {
        ui.centered_and_justified(|ui| {
            ui.label(
                RichText::new("File is empty or has no textual differences.")
                    .color(theme::TEXT_MUTED),
            );
        });
        return;
    }

    let needle = tab.visible_needle();
    let current_match = tab
        .search_open
        .then(|| tab.search_matches.get(tab.search_idx).copied())
        .flatten();
    let mut scroll_to_row = tab.scroll_to_row.take();
    let mut h_scroll = tab.h_scroll;
    let hunks = HunkButtons::of(tab, doc);
    if tab.split_diff {
        show_split_diff(
            ui,
            tab.id,
            &doc.rows,
            &tab.left_highlighted,
            &tab.right_highlighted,
            &mut scroll_to_row,
            &needle,
            current_match,
            font_size,
            &mut h_scroll,
            hunks.as_ref(),
            commands,
        );
    } else {
        show_inline_diff(
            ui,
            tab.id,
            &doc.inline_rows,
            &tab.left_highlighted,
            &tab.right_highlighted,
            &mut scroll_to_row,
            &needle,
            current_match,
            font_size,
            &mut h_scroll,
            hunks.as_ref(),
            commands,
        );
    }
    tab.h_scroll = h_scroll;
}

pub fn show_welcome_state(ui: &mut Ui, repos: &[RepoUiState], commands: &mut Vec<UiCommand>) {
    ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        ui.vertical_centered(|ui| {
            ui.add_space(24.0);
            ui.label(
                RichText::new("GitDeck")
                    .size(24.0)
                    .strong()
                    .color(theme::TEXT_BRIGHT),
            );
            ui.add_space(4.0);
            ui.label(
                RichText::new("Lightweight multi-repository Git review & quick editor")
                    .color(theme::TEXT_MUTED),
            );
            ui.add_space(16.0);

            if repos.is_empty() {
                if ui.button("Open Workspace Folder").clicked() {
                    commands.push(UiCommand::PickFolder);
                }
                ui.add_space(10.0);
                ui.label(
                    RichText::new("Select a parent directory containing one or more Git repos.")
                        .small()
                        .color(theme::TEXT_MUTED),
                );
            } else {
                let enabled_count = repos.iter().filter(|r| r.entry.enabled).count();
                let total_changes: usize = repos
                    .iter()
                    .filter(|r| r.entry.enabled)
                    .map(|r| r.entry.status.total_changes())
                    .sum();
                ui.label(
                    RichText::new(format!(
                        "{enabled_count} enabled repositories · {total_changes} pending changes"
                    ))
                    .color(theme::TEXT_PRIMARY),
                );
                ui.add_space(8.0);
                ui.label(
                    RichText::new(
                        "Click any file under Changes or a commit under History to inspect diffs.",
                    )
                    .small()
                    .color(theme::TEXT_MUTED),
                );
            }

            ui.add_space(18.0);
            show_shortcuts_card(ui);
        });
    });
}

/// Centered with room on both sides, so it reads as a card rather than a banner.
fn show_shortcuts_card(ui: &mut Ui) {
    const CARD_WIDTH: f32 = 560.0;
    const KEY_WIDTH: f32 = 170.0;
    let width = CARD_WIDTH.min(ui.available_width() - 48.0);
    ui.allocate_ui(egui::vec2(width, 0.0), |ui| {
        Frame::NONE
            .fill(theme::BG_SIDEBAR)
            .corner_radius(CornerRadius::same(6))
            .stroke(Stroke::new(1.0, theme::BORDER))
            .inner_margin(Margin::symmetric(20, 14))
            .show(ui, |ui| {
                ui.set_width(width - 40.0);
                ui.label(
                    RichText::new("Shortcuts")
                        .strong()
                        .color(theme::TEXT_BRIGHT),
                );
                ui.add_space(8.0);
                for (key, desc) in [
                    ("Ctrl+R", "Refresh all repositories"),
                    ("Ctrl+P", "Open a file by name, or name:line"),
                    ("Ctrl+Shift+F", "Search text in the whole workspace"),
                    ("F4 / Shift+F4", "Open the next / previous search result"),
                    ("Ctrl+S", "Save quick-edit buffer"),
                    ("Ctrl+F", "Find in the file, and replace while editing"),
                    ("Ctrl+G", "Go to a line of the file"),
                    ("Alt+Down / Alt+Up", "Jump to next / previous change"),
                    ("Tab / Shift+Tab", "Indent / unindent the selected lines"),
                    ("Ctrl+/", "Comment or uncomment the selected lines"),
                    ("Ctrl+Enter", "Commit staged changes"),
                    ("Ctrl+W", "Close active tab"),
                    (
                        "Ctrl+Shift+W",
                        "Close all tabs on this side (right-click a tab for more)",
                    ),
                    (
                        "Ctrl+Tab / Ctrl+Shift+Tab",
                        "Next / previous tab on this side",
                    ),
                    ("Ctrl+1 / Ctrl+2", "Go to the left / right side"),
                    ("Ctrl+Shift+M", "Move the tab to the other side"),
                    ("Ctrl+Shift+Enter", "Maximize this side, or show both again"),
                    ("Ctrl+Shift+A", "Go to the next agent that needs you"),
                    ("Ctrl+Shift+B", "Show or hide the sidebar"),
                    (
                        "Ctrl+Shift+Space",
                        "Start or stop dictating to the agent on screen",
                    ),
                    ("Ctrl+H", "Show or hide the History panel"),
                    ("Ctrl+Shift+T", "New terminal in the active repository"),
                    (
                        "Right-click",
                        "Actions on containers, compose projects and images",
                    ),
                ] {
                    ui.horizontal(|ui| {
                        let key_text = RichText::new(key)
                            .monospace()
                            .small()
                            .color(theme::STATUS_MODIFIED);
                        ui.allocate_ui_with_layout(
                            egui::vec2(KEY_WIDTH, 18.0),
                            egui::Layout::left_to_right(egui::Align::Center),
                            |ui| {
                                ui.set_min_width(KEY_WIDTH);
                                ui.label(key_text);
                            },
                        );
                        ui.label(RichText::new(desc).small().color(theme::TEXT_MUTED));
                    });
                }
            });
    });
}

fn show_tab_bar(
    ui: &mut Ui,
    side: Side,
    tabs: &[OpenTab],
    active: Option<u64>,
    focused: bool,
    herdr_terminals: &[Terminal],
    commands: &mut Vec<UiCommand>,
) {
    Frame::NONE
        .fill(theme::BG_HEADER)
        .stroke(Stroke::new(1.0, theme::BORDER))
        .inner_margin(Margin::symmetric(4, 0))
        .show(ui, |ui| {
            ScrollArea::horizontal()
                .id_salt(("tabs_bar_scroll", side))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        let of_side = || tabs.iter().enumerate().filter(|(_, t)| t.side == side);
                        for (idx, tab) in of_side() {
                            let is_active = active == Some(tab.id);
                            let bg = if is_active {
                                theme::BG_EDITOR
                            } else {
                                theme::BG_HEADER
                            };

                            let resp = Frame::NONE
                                .fill(bg)
                                .stroke(Stroke::new(1.0, theme::BORDER))
                                .inner_margin(Margin::symmetric(8, 5))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 5.0;
                                        if tab.is_file_tab() {
                                            icons::paint_file_icon(ui, tab.source.file_path());
                                        }
                                        let about = tab.agent.as_ref().and_then(|agent| {
                                            show_agent_dot(ui, agent, herdr_terminals)
                                        });
                                        let label_text = if tab.is_dirty() {
                                            format!("{} ●", tab.title)
                                        } else {
                                            tab.title.clone()
                                        };
                                        let color = if is_active {
                                            theme::TEXT_BRIGHT
                                        } else {
                                            theme::TEXT_PRIMARY
                                        };
                                        let mut title =
                                            RichText::new(label_text).size(12.0).color(color);
                                        if tab.passing {
                                            title = title.italics();
                                        }
                                        let label_resp = ui
                                            .add(Label::new(title).sense(Sense::click()))
                                            .on_hover_cursor(CursorIcon::PointingHand);
                                        if label_resp.double_clicked() {
                                            commands.push(UiCommand::KeepTab(tab.id));
                                        }
                                        let label_resp = match about {
                                            Some(about) => label_resp.on_hover_text(about),
                                            None => label_resp,
                                        };
                                        if label_resp.clicked() {
                                            commands.push(UiCommand::SelectTab(idx));
                                        }
                                        if label_resp.middle_clicked() {
                                            commands.push(UiCommand::CloseTab(idx));
                                        }
                                        label_resp.context_menu(|ui| {
                                            let after = of_side().filter(|(i, _)| *i > idx).count();
                                            let others = of_side().count() - 1;
                                            tab_context_menu(ui, idx, tab, others, after, commands);
                                        });
                                        if icons::glyph_button(
                                            ui,
                                            Glyph::Close,
                                            vec2(16.0, 16.0),
                                            theme::TEXT_MUTED,
                                            "Close tab (Ctrl+W)",
                                        )
                                        .clicked()
                                        {
                                            commands.push(UiCommand::CloseTab(idx));
                                        }
                                    });
                                })
                                .response;

                            if is_active {
                                if tab.just_shown {
                                    resp.scroll_to_me(None);
                                }
                                let accent = if focused {
                                    theme::ACCENT
                                } else {
                                    theme::BORDER_STRONG
                                };
                                ui.painter().hline(
                                    resp.rect.x_range(),
                                    resp.rect.top() + 1.0,
                                    Stroke::new(2.0, accent),
                                );
                            }
                            if resp.middle_clicked() {
                                commands.push(UiCommand::CloseTab(idx));
                            }
                        }
                    });
                });
        });
}

/// Paints the state of the agent in a tab and returns it in words. A shell has none.
fn show_agent_dot(
    ui: &mut Ui,
    agent: &AgentTabState,
    herdr_terminals: &[Terminal],
) -> Option<String> {
    let terminal = herdr_terminals.iter().find(|t| t.address == agent.address);
    let (color, about) = match terminal {
        Some(t) if t.is_agent() => {
            let program = t.foreground.as_ref().map_or("agent", |fg| fg.name.as_str());
            let state = t.agent_state();
            let label = theme::agent_state_label(state);
            (
                theme::agent_state_color(state),
                format!("{program} · {label}"),
            )
        }
        None if agent.finished => (theme::TEXT_MUTED, "finished".to_owned()),
        _ => return None,
    };
    let (rect, _) = ui.allocate_exact_size(vec2(8.0, 16.0), Sense::hover());
    ui.painter().circle_filled(rect.center(), 3.5, color);
    Some(format!("{} · {about}", agent.place))
}

fn tab_context_menu(
    ui: &mut Ui,
    idx: usize,
    tab: &OpenTab,
    others: usize,
    after: usize,
    commands: &mut Vec<UiCommand>,
) {
    let items = [
        ("Close", "Ctrl+W", true, UiCommand::CloseTab(idx)),
        (
            "Close Others",
            "",
            others > 0,
            UiCommand::CloseTabs(tab.side, TabScope::Others(idx)),
        ),
        (
            "Close to the Right",
            "",
            after > 0,
            UiCommand::CloseTabs(tab.side, TabScope::ToTheRight(idx)),
        ),
        (
            "Close Saved",
            "",
            true,
            UiCommand::CloseTabs(tab.side, TabScope::Saved),
        ),
        (
            "Close All",
            "Ctrl+Shift+W",
            true,
            UiCommand::CloseTabs(tab.side, TabScope::All),
        ),
    ];
    for (label, shortcut, enabled, command) in items {
        let button = egui::Button::new(label).shortcut_text(shortcut);
        if ui.add_enabled(enabled, button).clicked() {
            commands.push(command);
            ui.close();
        }
    }
    ui.separator();
    let move_button = egui::Button::new("Move to Other Side").shortcut_text("Ctrl+Shift+M");
    if ui.add(move_button).clicked() {
        commands.push(UiCommand::MoveTab(tab.id));
        ui.close();
    }
    if let Some(agent) = &tab.agent {
        ui.separator();
        if ui.button("Rename…").clicked() {
            commands.push(UiCommand::RenameTerminal(agent.address.clone()));
            ui.close();
        }
    }
    if tab.is_file_tab() {
        ui.separator();
        file_location_menu(
            ui,
            &tab.repo_root,
            tab.source.file_path(),
            tab.source.shows_working_copy(),
            commands,
        );
    }
}

fn show_tab_subheader(ui: &mut Ui, idx: usize, tab: &mut OpenTab, commands: &mut Vec<UiCommand>) {
    /// Below this the path and the buttons take a row each.
    const ONE_ROW_WIDTH: f32 = 620.0;
    let actions_layout = Layout::right_to_left(Align::Center);
    let too_narrow_for_split = !effective_split(true, ui.available_width());
    Frame::NONE
        .fill(theme::BG_EDITOR)
        .stroke(Stroke::new(1.0, theme::BORDER))
        .inner_margin(Margin::symmetric(10, 4))
        .show(ui, |ui| {
            if ui.available_width() < ONE_ROW_WIDTH {
                ui.horizontal(|ui| show_tab_path(ui, tab));
                let row = vec2(ui.available_width(), ui.spacing().interact_size.y);
                ui.allocate_ui_with_layout(row, actions_layout.with_main_wrap(true), |ui| {
                    show_tab_actions(ui, idx, tab, too_narrow_for_split, commands);
                });
                return;
            }
            ui.horizontal(|ui| {
                ui.with_layout(actions_layout, |ui| {
                    show_tab_actions(ui, idx, tab, too_narrow_for_split, commands);
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        show_tab_path(ui, tab);
                    });
                });
            });
        });
}

/// The file being shown and its line counts, in the room there is: the subtitle goes
/// first, then the start of the path.
fn show_tab_path(ui: &mut Ui, tab: &OpenTab) {
    let font = TextStyle::Small.resolve(ui.style());
    let gap = ui.spacing().item_spacing.x;
    let width = |text: &str| {
        let galley =
            ui.painter()
                .layout_no_wrap(text.to_owned(), font.clone(), theme::TEXT_PRIMARY);
        galley.size().x + gap
    };
    let counts = tab
        .doc
        .as_ref()
        .map(|doc| (format!("+{}", doc.additions), format!("-{}", doc.deletions)));
    let counts_width = counts
        .as_ref()
        .map_or(0.0, |(added, deleted)| width(added) + width(deleted));
    let room = ui.available_width() - counts_width;

    let full = format!("{}/{}", tab.repo_name, tab.source.file_path());
    let path = shorten_path(&full, |text| width(text) <= room);
    let subtitle = format!("({})", tab.subtitle);
    let subtitle_fits = width(&path) + width(&subtitle) <= room;

    let path_label = RichText::new(path).small().color(theme::TEXT_PRIMARY);
    ui.scope(|ui| {
        ui.set_max_width(room.max(0.0));
        ui.add(
            Label::new(path_label)
                .truncate()
                .show_tooltip_when_elided(false),
        )
        .on_hover_text(format!("{full} {subtitle}"));
    });
    if subtitle_fits {
        ui.label(RichText::new(subtitle).small().color(theme::TEXT_MUTED));
    }
    if let Some((added, deleted)) = counts {
        for (text, color) in [
            (added, theme::STATUS_ADDED),
            (deleted, theme::STATUS_DELETED),
        ] {
            ui.label(RichText::new(text).small().monospace().color(color));
        }
    }
}

/// Drops folders from the start of a path until it fits; the file name always stays.
fn shorten_path(path: &str, fits: impl Fn(&str) -> bool) -> String {
    let parts: Vec<&str> = path.split('/').collect();
    let full = parts.join(" / ");
    if fits(&full) {
        return full;
    }
    (1..parts.len())
        .map(|dropped| format!("… / {}", parts[dropped..].join(" / ")))
        .find(|text| fits(text))
        .unwrap_or_else(|| parts[parts.len() - 1].to_owned())
}

/// A side too narrow to split offers only `Inline`, so clicking it there says nothing
/// about how the user likes their diffs.
fn remember_split(split: bool, too_narrow_for_split: bool) -> Option<UiCommand> {
    (!too_narrow_for_split).then_some(UiCommand::SetSplitDiff(split))
}

fn show_tab_actions(
    ui: &mut Ui,
    idx: usize,
    tab: &mut OpenTab,
    too_narrow_for_split: bool,
    commands: &mut Vec<UiCommand>,
) {
    let split_diff = tab.split_diff;
    // Quick Git action buttons for working-tree / staged tabs
    match &tab.source {
        DiffSource::Unstaged { path } | DiffSource::Untracked { path } => {
            let is_untracked = matches!(tab.source, DiffSource::Untracked { .. });
            if ui
                .button(
                    RichText::new("Discard")
                        .small()
                        .color(theme::STATUS_DELETED),
                )
                .clicked()
            {
                commands.push(UiCommand::RequestDiscard {
                    repo_root: tab.repo_root.clone(),
                    change: FileChange {
                        path: path.clone(),
                        orig_path: None,
                        status: if is_untracked {
                            ChangeKind::Untracked
                        } else {
                            ChangeKind::Modified
                        },
                        staged: false,
                    },
                });
            }
            if ui
                .button(RichText::new("Stage").small().color(theme::STATUS_ADDED))
                .clicked()
            {
                commands.push(UiCommand::RunAction {
                    repo_root: tab.repo_root.clone(),
                    action: GitActionKind::StageFile(path.clone()),
                });
            }
        }
        DiffSource::Staged { path, orig_path } => {
            if ui.button(RichText::new("Unstage").small()).clicked() {
                commands.push(UiCommand::RunAction {
                    repo_root: tab.repo_root.clone(),
                    action: GitActionKind::UnstageFile {
                        path: path.clone(),
                        orig_path: orig_path.clone(),
                    },
                });
            }
        }
        DiffSource::CommitFile { .. }
        | DiffSource::WorkingFile { .. }
        | DiffSource::LooseFile { .. } => {}
    }

    // Mode toggle: Split | Inline | Edit | Preview
    if tab.markdown_source().is_some()
        && ui
            .selectable_label(
                tab.mode == TabMode::Preview,
                RichText::new("Preview").small(),
            )
            .on_hover_text("Rendered Markdown, including unsaved edits")
            .clicked()
    {
        tab.mode = TabMode::Preview;
    }
    if tab.editor.is_some() {
        if ui
            .selectable_label(tab.mode == TabMode::Edit, RichText::new("Edit").small())
            .clicked()
        {
            tab.mode = TabMode::Edit;
        }
    } else if tab.source.is_working_tree_editable()
        && tab
            .doc
            .as_ref()
            .is_some_and(|d| !d.is_valid_utf8 && !d.is_binary && !d.is_too_large)
    {
        ui.label(
            RichText::new("Non-UTF8 (read-only)")
                .small()
                .color(theme::TEXT_MUTED),
        );
    }

    if ui
        .selectable_label(
            tab.mode == TabMode::Diff && !split_diff,
            RichText::new("Inline").small(),
        )
        .clicked()
    {
        tab.mode = TabMode::Diff;
        commands.extend(remember_split(false, too_narrow_for_split));
    }
    let split_label = egui::Button::selectable(
        tab.mode == TabMode::Diff && split_diff,
        RichText::new("Split").small(),
    );
    if ui
        .add_enabled(!too_narrow_for_split, split_label)
        .on_disabled_hover_text("This side is too narrow for a split diff")
        .clicked()
    {
        tab.mode = TabMode::Diff;
        commands.extend(remember_split(true, too_narrow_for_split));
    }

    if tab.mode == TabMode::Diff {
        if ui
            .button(RichText::new("Find").small())
            .on_hover_text("Find in diff (Ctrl+F)")
            .clicked()
        {
            if tab.search_open {
                close_search(tab);
            } else {
                toggle_search(ui.ctx(), tab);
            }
        }

        let has_hunks = tab.doc.as_ref().is_some_and(|doc| {
            if split_diff {
                !doc.hunk_starts.is_empty()
            } else {
                !doc.inline_hunk_starts.is_empty()
            }
        });
        if has_hunks {
            if ui
                .button(RichText::new("Next").small())
                .on_hover_text("Next change hunk (Alt+Down)")
                .clicked()
            {
                tab.step_hunk(true);
            }
            if ui
                .button(RichText::new("Prev").small())
                .on_hover_text("Previous change hunk (Alt+Up)")
                .clicked()
            {
                tab.step_hunk(false);
            }
        }
    } else if tab.is_dirty() && ui.button(RichText::new("Save").small()).clicked() {
        commands.push(UiCommand::SaveTab(idx));
    }
}

/// Rendered Markdown of the tab. Relative image paths resolve against the file's
/// folder; remote images are not fetched.
fn show_markdown_preview(ui: &mut Ui, tab: &mut OpenTab, font_size: f32) {
    let text = match (&tab.editor, &tab.preview_text) {
        (Some(editor), _) => editor.text.as_str(),
        (None, Some(text)) => text.as_str(),
        (None, None) => "",
    };
    let file_dir = tab
        .repo_root
        .join(tab.source.file_path())
        .parent()
        .map(|dir| format!("file://{}/", dir.display()))
        .unwrap_or_else(|| "file://".to_owned());
    let needle = tab.visible_needle();
    let cache = &mut tab.preview_cache;
    let target_y = &mut tab.search_target_y;
    let retry = &mut tab.search_jump_retry;

    let mut scroll = ScrollArea::vertical()
        .id_salt(("markdown_preview", tab.id))
        .auto_shrink([false, false]);
    let fresh_jump = tab.scroll_to_row.take();
    let jump = fresh_jump.or(retry.take());
    if let Some(offset) = jump {
        let y = search_highlight::line_fraction(text, offset) * tab.search_content_h;
        *target_y = Some(y);
        scroll = scroll.vertical_scroll_offset((y - ui.available_height() * 0.35).max(0.0));
    }

    let output = scroll.show(ui, |ui| {
        let origin = ui.max_rect().top();
        let slot = search_highlight::begin(ui);
        Frame::NONE
            .inner_margin(Margin::symmetric(24, 16))
            .show(ui, |ui| {
                let style = ui.style_mut();
                style.url_in_tooltip = true;
                // The app theme paints all text one color; Markdown needs bold and
                // links to stand out (the default font has no bold face).
                style.visuals.override_text_color = None;
                style.visuals.hyperlink_color = theme::ACCENT;
                style.visuals.widgets.active.fg_stroke.color = Color32::WHITE;
                for (text_style, size) in [
                    (TextStyle::Body, font_size + 1.0),
                    (TextStyle::Monospace, font_size),
                    (TextStyle::Small, font_size - 2.0),
                ] {
                    if let Some(font) = style.text_styles.get_mut(&text_style) {
                        font.size = size;
                    }
                }
                ui.set_max_width(ui.available_width().min(900.0));
                egui_commonmark::CommonMarkViewer::new()
                    .default_implicit_uri_scheme(file_dir)
                    .max_image_width(Some(860))
                    .show(ui, cache, text);
            });
        if !search_highlight::follow_current(ui, slot, &needle, origin, target_y, jump.is_some()) {
            *retry = fresh_jump;
        }
    });
    tab.search_content_h = output.content_size.y;
}

/// Typing in the field replaces what it has.
fn focus_and_select(ctx: &egui::Context, field: Id, text: &str) {
    let mut state = TextEditState::load(ctx, field).unwrap_or_default();
    let all = CCursorRange::select_all_str(text);
    state.cursor.set_char_range(Some(all));
    state.store(ctx, field);
    ctx.memory_mut(|m| m.request_focus(field));
}

fn find_id(tab_id: u64) -> Id {
    Id::unique(("find", tab_id))
}

fn replace_id(tab_id: u64) -> Id {
    Id::unique(("replace", tab_id))
}

/// Opens the find bar, or gives it the keyboard. Closes it when it already had it.
pub fn toggle_search(ctx: &egui::Context, tab: &mut OpenTab) {
    let fields = [find_id(tab.id), replace_id(tab.id)];
    if tab.search_open && ctx.memory(|m| fields.iter().any(|id| m.has_focus(*id))) {
        close_search(tab);
    } else {
        tab.search_open = true;
        tab.search_focus = true;
    }
}

fn close_search(tab: &mut OpenTab) {
    tab.search_open = false;
    // Gives the keyboard back.
    tab.just_shown = true;
}

/// Replaces the current match and goes to the next one, or replaces all of them.
fn replace(ctx: &egui::Context, tab: &mut OpenTab, all: bool) {
    let needle_len = tab.needle().len();
    let matches = std::mem::take(&mut tab.search_matches);
    let Some(editor) = tab.editor.as_mut().filter(|_| !matches.is_empty()) else {
        return;
    };
    let current = tab.search_idx.min(matches.len() - 1);
    let chosen = if all {
        &matches
    } else {
        &matches[current..=current]
    };
    let edit = replace_matches(&editor.text, chosen, needle_len, &tab.replace_with);
    editor_view::apply_edit(ctx, editor_view::editor_id(tab.id), &mut editor.text, edit);
    editor.edited();
    recompute_search_matches(tab);
    if !all {
        let after = matches[current] + tab.replace_with.len();
        let next = tab.search_matches.iter().position(|&at| at >= after);
        tab.go_to_match(next.unwrap_or(0));
    }
}

/// Enter in a field of the find bar: forward, or backward with Shift. Taken before the
/// field sees it, because it would let go of the keyboard.
fn take_enter(ctx: &egui::Context, id: Id) -> Option<bool> {
    if !ctx.memory(|m| m.has_focus(id)) {
        return None;
    }
    ctx.input_mut(|i| {
        if i.consume_key(Modifiers::SHIFT, Key::Enter) {
            Some(false)
        } else {
            i.consume_key(Modifiers::NONE, Key::Enter).then_some(true)
        }
    })
}

fn show_search_bar(ui: &mut Ui, tab: &mut OpenTab) {
    let ctx = ui.ctx().clone();
    let (find, replacement) = (find_id(tab.id), replace_id(tab.id));
    // Escape has already taken the keyboard from the field.
    let was_typing =
        ctx.memory(|m| m.had_focus_last_frame(find) || m.had_focus_last_frame(replacement));
    if was_typing && ctx.input(|i| i.key_pressed(Key::Escape)) {
        close_search(tab);
        return;
    }
    if let Some(forward) = take_enter(&ctx, find) {
        tab.step_match(forward);
    }
    if take_enter(&ctx, replacement).is_some() {
        replace(&ctx, tab, false);
    }

    let editing = tab.mode == TabMode::Edit && tab.editor.is_some();
    Frame::NONE
        .fill(theme::BG_HEADER)
        .inner_margin(Margin::symmetric(10, 4))
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Find:").small());
                let resp = ui.add(
                    TextEdit::singleline(&mut tab.search_query)
                        .id(find)
                        .desired_width(240.0)
                        .hint_text("Text to find..."),
                );
                if std::mem::take(&mut tab.search_focus) {
                    focus_and_select(&ctx, find, &tab.search_query);
                }
                let case = RichText::new("Aa").small().monospace();
                let case = ui.toggle_value(&mut tab.search_case, case);
                if resp.changed() || case.on_hover_text("Match case").changed() {
                    recompute_search_matches(tab);
                    tab.go_to_match(0);
                }
                if editing {
                    ui.add(
                        TextEdit::singleline(&mut tab.replace_with)
                            .id(replacement)
                            .desired_width(180.0)
                            .hint_text("Replace with..."),
                    );
                }

                let total = tab.search_matches.len();
                if total > 0 && tab.search_idx >= total {
                    tab.search_idx = total - 1;
                }
                let status = if tab.search_query.is_empty() {
                    String::new()
                } else if total == 0 {
                    "0 matches".to_owned()
                } else {
                    format!("{} / {}", tab.search_idx + 1, total)
                };
                ui.label(RichText::new(status).small().color(theme::TEXT_MUTED));

                if total > 0 {
                    let button = |ui: &mut Ui, text: &str, hint: &str| {
                        ui.button(RichText::new(text).small())
                            .on_hover_text(hint)
                            .clicked()
                    };
                    if button(ui, "Prev", "Shift+Enter") {
                        tab.step_match(false);
                    }
                    if button(ui, "Next", "Enter") {
                        tab.step_match(true);
                    }
                    if editing {
                        let one = button(ui, "Replace", "Enter in the second field");
                        let all = button(ui, "Replace all", "Ctrl+Z undoes all of them");
                        if one || all {
                            replace(&ctx, tab, all);
                            // The editor gets the keyboard, for Ctrl+Z.
                            tab.just_shown = true;
                        }
                    }
                }

                if ui
                    .button(RichText::new("×").small())
                    .on_hover_text("Close (Esc)")
                    .clicked()
                {
                    close_search(tab);
                }
            });
        });
}

impl OpenTab {
    /// Side by side or inline. Hunks and matches are rows, which differ between the two.
    pub fn show_split(&mut self, split: bool) {
        if self.split_diff == split {
            return;
        }
        self.split_diff = split;
        self.current_hunk = 0;
        if !self.search_query.is_empty() {
            recompute_search_matches(self);
        }
    }
}

pub fn recompute_search_matches(tab: &mut OpenTab) {
    if tab.search_key.0 != tab.mode {
        // A pending jump holds a row index in Diff and a byte offset otherwise.
        tab.scroll_to_row = None;
        tab.search_jump_retry = None;
    }
    tab.search_key = tab.search_key();
    tab.search_matches.clear();
    tab.search_target_y = None;
    let needle = tab.needle();
    if needle.is_empty() {
        return;
    }
    match tab.mode {
        TabMode::Edit => {
            if let Some(editor) = &tab.editor {
                tab.search_matches = needle.find_in(&editor.text);
            }
            return;
        }
        TabMode::Preview => {
            if let Some(text) = tab.markdown_source() {
                tab.search_matches = needle.find_in(text);
            }
            return;
        }
        TabMode::Diff => {}
    }
    let Some(doc) = &tab.doc else {
        return;
    };
    if tab.split_diff {
        for (idx, row) in doc.rows.iter().enumerate() {
            let hit_l = row.left.as_ref().is_some_and(|s| line_has(s, &needle));
            let hit_r = row.right.as_ref().is_some_and(|s| line_has(s, &needle));
            if hit_l || hit_r {
                tab.search_matches.push(idx);
            }
        }
    } else {
        for (idx, row) in doc.inline_rows.iter().enumerate() {
            let text: String = row.spans.iter().map(|s| s.text.as_str()).collect();
            if !needle.find_in(&text).is_empty() {
                tab.search_matches.push(idx);
            }
        }
    }
}

fn line_has(side: &DiffSideLine, needle: &Needle) -> bool {
    let text: String = side.spans.iter().map(|s| s.text.as_str()).collect();
    !needle.find_in(&text).is_empty()
}

fn handle_horizontal_scroll(ui: &Ui, h_scroll: &mut f32) {
    if ui.rect_contains_pointer(ui.available_rect_before_wrap()) {
        let delta_x = ui.input(|i| {
            if i.modifiers.shift {
                i.smooth_scroll_delta.y
            } else {
                i.smooth_scroll_delta.x
            }
        });
        if delta_x.abs() > 0.0 {
            *h_scroll = (*h_scroll - delta_x).clamp(0.0, 2400.0);
        }
    }
}

/// Buttons on the first row of each hunk, to act on that hunk alone.
struct HunkButtons<'a> {
    repo_root: &'a Path,
    path: &'a str,
    orig_path: Option<&'a str>,
    fingerprint: u64,
    /// First row of each hunk, in order.
    starts: &'a [usize],
    staged: bool,
    can_discard: bool,
}

impl<'a> HunkButtons<'a> {
    fn of(tab: &'a OpenTab, doc: &'a DiffDocument) -> Option<Self> {
        let (path, orig_path, staged) = match &tab.source {
            DiffSource::Unstaged { path } => (path, None, false),
            DiffSource::Staged { path, orig_path } => (path, orig_path.as_deref(), true),
            _ => return None,
        };
        doc.is_valid_utf8.then_some(Self {
            repo_root: &tab.repo_root,
            path,
            orig_path,
            fingerprint: doc.fingerprint,
            starts: if tab.split_diff {
                &doc.hunk_starts
            } else {
                &doc.inline_hunk_starts
            },
            staged,
            // Discarding rewrites the file, under edits that are not saved yet.
            can_discard: !staged && !tab.is_dirty(),
        })
    }

    fn show(&self, ui: &mut Ui, row_rect: Rect, row: usize, commands: &mut Vec<UiCommand>) {
        let Ok(index) = self.starts.binary_search(&row) else {
            return;
        };
        let hunk = || HunkRef {
            path: self.path.to_owned(),
            orig_path: self.orig_path.map(str::to_owned),
            index,
            fingerprint: self.fingerprint,
        };
        let run = |action| UiCommand::RunAction {
            repo_root: self.repo_root.to_path_buf(),
            action: GitActionKind::Hunk(action, hunk()),
        };
        // A child of its own, so the buttons do not move the rows below.
        let mut buttons = ui.new_child(
            UiBuilder::new()
                .id_salt(("hunk_buttons", index))
                .max_rect(row_rect.shrink2(vec2(6.0, 1.0)))
                .layout(Layout::right_to_left(Align::Center)),
        );
        buttons.spacing_mut().button_padding = vec2(5.0, 0.0);
        buttons.spacing_mut().interact_size.y = row_rect.height() - 2.0;
        let mut button = |text: &str, color| {
            let label = RichText::new(text).size(10.5).color(color);
            buttons
                .add(egui::Button::new(label).fill(theme::BG_RAISED))
                .clicked()
        };
        if self.staged {
            if button("Unstage hunk", theme::TEXT_PRIMARY) {
                commands.push(run(HunkAction::Unstage));
            }
            return;
        }
        if self.can_discard && button("Discard hunk", theme::STATUS_DELETED) {
            commands.push(UiCommand::RequestDiscardHunk {
                repo_root: self.repo_root.to_path_buf(),
                hunk: hunk(),
            });
        }
        if button("Stage hunk", theme::STATUS_ADDED) {
            commands.push(run(HunkAction::Stage));
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn show_split_diff(
    ui: &mut Ui,
    tab_id: u64,
    rows: &[DiffRow],
    left_hl: &[Vec<(Color32, String)>],
    right_hl: &[Vec<(Color32, String)>],
    scroll_to_row: &mut Option<usize>,
    needle: &Needle,
    current_match: Option<usize>,
    font_size: f32,
    h_scroll: &mut f32,
    hunks: Option<&HunkButtons>,
    commands: &mut Vec<UiCommand>,
) {
    let row_height = (font_size + 5.0).ceil();

    handle_horizontal_scroll(ui, h_scroll);

    let mut scroll = ScrollArea::vertical()
        .id_salt(("split_diff_scroll", tab_id))
        .auto_shrink([false, false]);

    if let Some(target_row) = scroll_to_row.take() {
        let view_h = ui.available_height();
        let target_y = (target_row as f32 * row_height - view_h * 0.35).max(0.0);
        scroll = scroll.vertical_scroll_offset(target_y);
    }

    scroll.show_rows(ui, row_height, rows.len(), |ui, row_range| {
        ui.spacing_mut().item_spacing.y = 0.0;
        let total_w = ui.available_width();
        let half_w = ((total_w - 2.0) * 0.5).max(120.0);
        let gutter_w = 50.0;

        for idx in row_range {
            let row = &rows[idx];
            let (rect, resp) = ui.allocate_exact_size(vec2(total_w, row_height), Sense::click());
            if !ui.is_rect_visible(rect) {
                continue;
            }

            let left_rect = Rect::from_min_size(rect.min, vec2(half_w, row_height));
            let divider_x = rect.left() + half_w;
            let right_rect = Rect::from_min_size(
                pos2(divider_x + 2.0, rect.top()),
                vec2((total_w - half_w - 2.0).max(120.0), row_height),
            );

            paint_split_side(
                ui,
                left_rect,
                gutter_w,
                row.left.as_ref(),
                left_hl,
                needle,
                current_match == Some(idx),
                font_size,
                *h_scroll,
            );

            ui.painter().line_segment(
                [
                    pos2(divider_x + 1.0, rect.top()),
                    pos2(divider_x + 1.0, rect.bottom()),
                ],
                Stroke::new(1.0, theme::BORDER),
            );

            paint_split_side(
                ui,
                right_rect,
                gutter_w,
                row.right.as_ref(),
                right_hl,
                needle,
                current_match == Some(idx),
                font_size,
                *h_scroll,
            );

            if let Some(hunks) = hunks {
                hunks.show(ui, rect, idx, commands);
            }
            if resp.secondary_clicked() {
                let text = row
                    .right
                    .as_ref()
                    .or(row.left.as_ref())
                    .map(|s| {
                        s.spans
                            .iter()
                            .map(|sp| sp.text.as_str())
                            .collect::<String>()
                    })
                    .unwrap_or_default();
                ui.ctx().copy_text(text);
            }
        }
    });
}

#[allow(clippy::too_many_arguments)]
fn paint_split_side(
    ui: &Ui,
    side_rect: Rect,
    gutter_w: f32,
    side: Option<&DiffSideLine>,
    hl_lines: &[Vec<(Color32, String)>],
    needle: &Needle,
    is_current_row: bool,
    font_size: f32,
    h_scroll: f32,
) {
    let painter = ui.painter();
    let Some(line) = side else {
        painter.rect_filled(side_rect, CornerRadius::ZERO, theme::DIFF_SPACER_BG);
        paint_diagonal_hatch(&painter.with_clip_rect(side_rect), side_rect);
        return;
    };

    let (row_bg, gutter_accent, emph_bg) = match line.kind {
        DiffLineKind::Context => (theme::BG_EDITOR, None, Color32::TRANSPARENT),
        DiffLineKind::Added => (
            theme::DIFF_ADD_BG,
            Some(theme::DIFF_GUTTER_ADD),
            theme::DIFF_ADD_WORD_BG,
        ),
        DiffLineKind::Removed => (
            theme::DIFF_DEL_BG,
            Some(theme::DIFF_GUTTER_DEL),
            theme::DIFF_DEL_WORD_BG,
        ),
    };

    let is_search_hit = line_has(line, needle);
    let bg = if is_search_hit {
        theme::DIFF_SEARCH_MATCH
    } else {
        row_bg
    };
    painter.rect_filled(side_rect, CornerRadius::ZERO, bg);

    // Gutter marker stripe + line number
    let gutter_rect = Rect::from_min_size(side_rect.min, vec2(gutter_w, side_rect.height()));
    if let Some(accent) = gutter_accent {
        let marker = Rect::from_min_size(side_rect.min, vec2(3.0, side_rect.height()));
        painter.rect_filled(marker, CornerRadius::ZERO, accent);
    }

    if let Some(ln) = line.line_no {
        let sign = match line.kind {
            DiffLineKind::Added => "+",
            DiffLineKind::Removed => "-",
            DiffLineKind::Context => " ",
        };
        painter.text(
            pos2(gutter_rect.right() - 6.0, gutter_rect.center().y),
            Align2::RIGHT_CENTER,
            format!("{ln} {sign}"),
            FontId::monospace((font_size - 1.5).max(9.0)),
            match line.kind {
                DiffLineKind::Added => theme::STATUS_ADDED,
                DiffLineKind::Removed => theme::STATUS_DELETED,
                DiffLineKind::Context => theme::TEXT_MUTED,
            },
        );
    }

    // Syntax + word-diff highlighted code clipped to code rect
    let code_rect = Rect::from_min_max(
        pos2(gutter_rect.right() + 4.0, side_rect.top()),
        side_rect.max,
    );
    let hl_tokens = line
        .line_no
        .and_then(|ln| ln.checked_sub(1))
        .and_then(|idx| hl_lines.get(idx))
        .map(Vec::as_slice);

    let job = highlight::build_diff_line_job(hl_tokens, &line.spans, font_size, emph_bg);
    let galley = ui.fonts_mut(|f| f.layout_job(job));
    let code_painter = painter.with_clip_rect(code_rect);
    let text_pos = pos2(
        code_rect.left() - h_scroll,
        code_rect.center().y - galley.size().y * 0.5,
    );
    let hits = search_highlight::galley_matches(&galley, text_pos, needle, code_rect);
    search_highlight::paint_hits(&code_painter, &hits, is_current_row);
    code_painter.galley(text_pos, galley, theme::TEXT_PRIMARY);
}

#[allow(clippy::too_many_arguments)]
fn show_inline_diff(
    ui: &mut Ui,
    tab_id: u64,
    rows: &[InlineRow],
    left_hl: &[Vec<(Color32, String)>],
    right_hl: &[Vec<(Color32, String)>],
    scroll_to_row: &mut Option<usize>,
    needle: &Needle,
    current_match: Option<usize>,
    font_size: f32,
    h_scroll: &mut f32,
    hunks: Option<&HunkButtons>,
    commands: &mut Vec<UiCommand>,
) {
    let row_height = (font_size + 5.0).ceil();

    handle_horizontal_scroll(ui, h_scroll);

    let mut scroll = ScrollArea::vertical()
        .id_salt(("inline_diff_scroll", tab_id))
        .auto_shrink([false, false]);

    if let Some(target_row) = scroll_to_row.take() {
        let view_h = ui.available_height();
        let target_y = (target_row as f32 * row_height - view_h * 0.35).max(0.0);
        scroll = scroll.vertical_scroll_offset(target_y);
    }

    scroll.show_rows(ui, row_height, rows.len(), |ui, row_range| {
        ui.spacing_mut().item_spacing.y = 0.0;
        let total_w = ui.available_width();
        let gutter_w = 96.0;

        for idx in row_range {
            let row = &rows[idx];
            let (rect, resp) = ui.allocate_exact_size(vec2(total_w, row_height), Sense::click());
            if !ui.is_rect_visible(rect) {
                continue;
            }

            let painter = ui.painter();
            let (row_bg, accent, emph_bg, hl_source, ln_for_hl) = match row.kind {
                DiffLineKind::Context => (
                    theme::BG_EDITOR,
                    None,
                    Color32::TRANSPARENT,
                    right_hl,
                    row.new_line,
                ),
                DiffLineKind::Added => (
                    theme::DIFF_ADD_BG,
                    Some(theme::DIFF_GUTTER_ADD),
                    theme::DIFF_ADD_WORD_BG,
                    right_hl,
                    row.new_line,
                ),
                DiffLineKind::Removed => (
                    theme::DIFF_DEL_BG,
                    Some(theme::DIFF_GUTTER_DEL),
                    theme::DIFF_DEL_WORD_BG,
                    left_hl,
                    row.old_line,
                ),
            };

            let is_search_hit = !needle.is_empty() && {
                let text: String = row.spans.iter().map(|s| s.text.as_str()).collect();
                !needle.find_in(&text).is_empty()
            };

            painter.rect_filled(
                rect,
                CornerRadius::ZERO,
                if is_search_hit {
                    theme::DIFF_SEARCH_MATCH
                } else {
                    row_bg
                },
            );

            if let Some(col) = accent {
                painter.rect_filled(
                    Rect::from_min_size(rect.min, vec2(3.0, rect.height())),
                    CornerRadius::ZERO,
                    col,
                );
            }

            let old_str = row
                .old_line
                .map(|n| format!("{n:>4}"))
                .unwrap_or_else(|| "    ".to_owned());
            let new_str = row
                .new_line
                .map(|n| format!("{n:>4}"))
                .unwrap_or_else(|| "    ".to_owned());
            let sign = match row.kind {
                DiffLineKind::Added => "+",
                DiffLineKind::Removed => "-",
                DiffLineKind::Context => " ",
            };

            painter.text(
                pos2(rect.left() + 8.0, rect.center().y),
                Align2::LEFT_CENTER,
                format!("{old_str} {new_str} {sign}"),
                FontId::monospace((font_size - 1.5).max(9.0)),
                match row.kind {
                    DiffLineKind::Added => theme::STATUS_ADDED,
                    DiffLineKind::Removed => theme::STATUS_DELETED,
                    DiffLineKind::Context => theme::TEXT_MUTED,
                },
            );

            let code_rect = Rect::from_min_max(pos2(rect.left() + gutter_w, rect.top()), rect.max);
            let hl_tokens = ln_for_hl
                .and_then(|ln| ln.checked_sub(1))
                .and_then(|i| hl_source.get(i))
                .map(Vec::as_slice);
            let job = highlight::build_diff_line_job(hl_tokens, &row.spans, font_size, emph_bg);
            let galley = ui.fonts_mut(|f| f.layout_job(job));
            let code_painter = painter.with_clip_rect(code_rect);
            let text_pos = pos2(
                code_rect.left() - *h_scroll,
                code_rect.center().y - galley.size().y * 0.5,
            );
            let hits = search_highlight::galley_matches(&galley, text_pos, needle, code_rect);
            search_highlight::paint_hits(&code_painter, &hits, current_match == Some(idx));
            code_painter.galley(text_pos, galley, theme::TEXT_PRIMARY);

            if let Some(hunks) = hunks {
                hunks.show(ui, rect, idx, commands);
            }
            if resp.secondary_clicked() {
                let line_text: String = row.spans.iter().map(|s| s.text.as_str()).collect();
                ui.ctx().copy_text(line_text);
            }
        }
    });
}

fn paint_diagonal_hatch(painter: &Painter, rect: Rect) {
    let step = 8.0;
    let h = rect.height();
    let stroke = Stroke::new(1.0, theme::DIFF_SPACER_HATCH);
    let mut x = rect.left() - h;
    while x < rect.right() {
        painter.line_segment([pos2(x, rect.bottom()), pos2(x + h, rect.top())], stroke);
        x += step;
    }
}

pub fn format_bytes(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.2} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::EditorBuffer;
    use egui::Event;

    #[test]
    fn switching_the_diff_layout_recomputes_hunk_and_matches() {
        let source = DiffSource::Unstaged {
            path: "a.txt".into(),
        };
        let doc = crate::git::diff::build_diff_document(
            "a.txt".into(),
            String::new(),
            "/w".into(),
            "a.txt".into(),
            source.clone(),
            "a\nold\nx\n",
            "a\nnew\nx\n",
            8,
            true,
        );
        let mut tab = OpenTab::new_loading(1, "/w".into(), "w".into(), source, false);
        tab.doc = Some(doc);
        tab.search_open = true;
        tab.search_query = "x".into();
        recompute_search_matches(&mut tab);
        assert_eq!(tab.search_matches, vec![2]);
        tab.current_hunk = 1;
        tab.show_split(false);
        assert_eq!(tab.current_hunk, 0);
        assert_eq!(tab.search_matches, vec![3], "the line moved down one row");
    }

    /// An editor holding `text`, with the find bar open on `query`.
    fn finding(text: &str, query: &str) -> (egui::Context, OpenTab) {
        let source = DiffSource::WorkingFile {
            path: "a.rs".into(),
        };
        let mut tab = OpenTab::new_loading(1, "/w".into(), "w".into(), source, true);
        tab.loading = false;
        tab.editor = Some(EditorBuffer::from_text(text.to_owned()));
        tab.search_query = query.to_owned();
        let ctx = egui::Context::default();
        toggle_search(&ctx, &mut tab);
        draw(&ctx, &mut tab, Vec::new());
        draw(&ctx, &mut tab, Vec::new());
        (ctx, tab)
    }

    fn draw(ctx: &egui::Context, tab: &mut OpenTab, events: Vec<Event>) {
        let input = egui::RawInput {
            events,
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            give_keyboard(ui.ctx(), tab);
            show_tab_body(ui, 0, tab, false, 13.0, &[], &mut Vec::new());
        });
        output.textures_delta.clear();
    }

    fn press(key: Key, modifiers: Modifiers) -> Vec<Event> {
        vec![Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }]
    }

    fn typed(text: &str) -> Vec<Event> {
        vec![Event::Text(text.to_owned())]
    }

    fn text(tab: &OpenTab) -> &str {
        &tab.editor.as_ref().unwrap().text
    }

    #[test]
    fn matches_go_round_in_both_directions() {
        let (_, mut tab) = finding("a b a a", "a");
        tab.step_match(false);
        assert_eq!((tab.search_idx, tab.scroll_to_row), (2, Some(6)));
        tab.step_match(true);
        assert_eq!((tab.search_idx, tab.scroll_to_row), (0, Some(0)));
    }

    #[test]
    fn the_find_bar_is_used_from_the_keyboard() {
        let (ctx, mut tab) = finding("one x\ntwo x\nthree x", "one");
        draw(&ctx, &mut tab, typed("x"));
        assert_eq!(tab.search_query, "x", "typing replaces the last search");
        draw(&ctx, &mut tab, press(Key::Enter, Modifiers::NONE));
        assert_eq!(tab.search_idx, 1);
        draw(&ctx, &mut tab, press(Key::Enter, Modifiers::SHIFT));
        draw(&ctx, &mut tab, press(Key::Enter, Modifiers::SHIFT));
        assert_eq!(tab.search_idx, 2, "the field kept the keyboard");
        draw(&ctx, &mut tab, press(Key::Escape, Modifiers::NONE));
        assert!(!tab.search_open);
        draw(&ctx, &mut tab, Vec::new());
        draw(&ctx, &mut tab, typed("y"));
        assert_eq!(text(&tab), "one x\ntwo x\nthree xy", "from the match");
    }

    #[test]
    fn a_file_opened_to_edit_gets_the_keyboard_once_loaded() {
        let (_, mut tab) = finding("one\ntwo", "");
        let ctx = egui::Context::default();
        tab.search_open = false;
        tab.loading = true;
        tab.just_shown = true;
        draw(&ctx, &mut tab, Vec::new());
        draw(&ctx, &mut tab, Vec::new());
        tab.loading = false;
        draw(&ctx, &mut tab, Vec::new());
        draw(&ctx, &mut tab, typed("x"));
        assert_eq!(text(&tab), "xone\ntwo", "at the start");
    }

    #[test]
    fn a_closed_dialog_gives_the_keyboard_back() {
        let (ctx, mut tab) = finding("one", "");
        close_search(&mut tab);
        draw(&ctx, &mut tab, Vec::new());
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            egui::Modal::new(Id::unique("dialog")).show(ui.ctx(), |ui| ui.label("Sure?"));
        });
        output.textures_delta.clear();
        tab.just_shown = true;
        draw(&ctx, &mut tab, Vec::new());
        draw(&ctx, &mut tab, Vec::new());
        draw(&ctx, &mut tab, typed("x"));
        assert!(text(&tab).contains('x'));
    }

    #[test]
    fn replacing_goes_on_to_the_next_match() {
        let (ctx, mut tab) = finding("a b a a", "a");
        tab.replace_with = "aa".to_owned();
        replace(&ctx, &mut tab, false);
        assert_eq!(text(&tab), "aa b a a");
        assert_eq!(tab.search_matches[tab.search_idx], 5, "not its own result");
        replace(&ctx, &mut tab, false);
        assert_eq!(text(&tab), "aa b aa a");
    }

    #[test]
    fn only_what_was_typed_is_replaced() {
        let replaced = |from: &str, query: &str, match_case: bool| {
            let (ctx, mut tab) = finding(from, query);
            tab.search_case = match_case;
            recompute_search_matches(&mut tab);
            tab.replace_with = "x".to_owned();
            replace(&ctx, &mut tab, true);
            text(&tab).to_owned()
        };
        assert_eq!(replaced("foo a foo", "foo ", false), "xa foo");
        assert_eq!(replaced("user User", "user", false), "x x");
        assert_eq!(replaced("user User", "user", true), "x User");
        assert_eq!(replaced("user User", "User", true), "user x");
    }

    #[test]
    fn replace_all_is_undone_at_once() {
        let (ctx, mut tab) = finding("uno Uno ñ uno", "uno");
        tab.replace_with = "dos".to_owned();
        replace(&ctx, &mut tab, true);
        assert_eq!(text(&tab), "dos dos ñ dos");
        tab.just_shown = true;
        draw(&ctx, &mut tab, Vec::new());
        assert!(tab.search_matches.is_empty());
        draw(&ctx, &mut tab, press(Key::Z, Modifiers::COMMAND));
        assert_eq!(text(&tab), "uno Uno ñ uno");
        draw(&ctx, &mut tab, Vec::new());
        assert_eq!(tab.search_matches.len(), 3, "of the same length as before");
    }

    #[test]
    fn a_long_path_loses_its_first_folders_and_never_the_file_name() {
        let up_to = |max: usize| move |text: &str| text.chars().count() <= max;
        let path = "demo/src/ui/panes.rs";
        assert_eq!(shorten_path(path, up_to(40)), "demo / src / ui / panes.rs");
        assert_eq!(shorten_path(path, up_to(20)), "… / ui / panes.rs");
        assert_eq!(shorten_path(path, up_to(3)), "panes.rs");
    }

    #[test]
    fn going_back_to_the_diff_in_a_narrow_side_keeps_the_saved_preference() {
        assert!(remember_split(false, true).is_none());
        assert!(matches!(
            remember_split(false, false),
            Some(UiCommand::SetSplitDiff(false))
        ));
    }
}
