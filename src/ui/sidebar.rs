use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use gitdeck::herdr::model::{AgentState, Terminal};

use egui::{
    Align, Color32, CornerRadius, CursorIcon, Frame, Key, Label, Layout, Margin, Modifiers,
    Response, RichText, ScrollArea, Sense, Stroke, TextEdit, Ui, vec2,
};

use crate::git::worktree::{TreeRoot, join_rel};
use crate::git::{ChangeKind, ConflictSide, DiffSource, FileChange, RepoOperation};
use crate::theme;
use crate::ui::containers::{DockerView, show_containers};
use crate::ui::icons::{self, Glyph};
use crate::ui::{
    DirListing, FileTreeState, RepoUiState, UiCommand, clickable_row, file_location_menu,
    section_label,
};
use crate::worker::GitActionKind;

/// Rows drawn per directory. The tree is not virtualized, so a huge folder
/// (`node_modules`) would otherwise be laid out in full on every frame.
const MAX_TREE_ROWS_PER_DIR: usize = 300;
/// Room for a repository card's header with all it can show; narrower, its buttons were
/// cut off.
pub const MIN_SIDEBAR_WIDTH: f32 = 300.0;

/// What a file tree needs to know to draw its rows and route clicks.
struct TreeCtx<'a> {
    root: TreeRoot,
    /// Name shown on tabs opened from a repo tree.
    repo_name: &'a str,
    state: &'a FileTreeState,
    /// Workspace-relative directories that are repositories (workspace tree only).
    repo_dirs: HashSet<String>,
}

#[allow(clippy::too_many_arguments)]
pub fn show_sidebar(
    ui: &mut Ui,
    workspace: Option<&Path>,
    workspace_files: &FileTreeState,
    repos: &mut [RepoUiState],
    active_repo_root: Option<&Path>,
    only_changed_repos: &mut bool,
    sidebar_width: &mut f32,
    agents: &HashMap<PathBuf, Vec<Terminal>>,
    containers: Option<&DockerView>,
    agent_notifications: bool,
    commands: &mut Vec<UiCommand>,
) {
    let frame = Frame::NONE
        .fill(theme::BG_SIDEBAR)
        .inner_margin(Margin::symmetric(10, 8))
        .stroke(Stroke::new(1.0, theme::BORDER));

    let resp = egui::Panel::left("sidebar")
        .resizable(true)
        .default_size(*sidebar_width)
        .size_range(MIN_SIDEBAR_WIDTH..=680.0)
        .frame(frame)
        .show(ui, |ui| {
            let panel_rect = ui.max_rect();
            ui.advance_cursor_after_rect(panel_rect);
            let mut inner_ui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(panel_rect)
                    .layout(Layout::top_down(Align::Min)),
            );
            inner_ui.shrink_clip_rect(panel_rect);
            let ui = &mut inner_ui;

            show_view_switch(ui, containers.is_some(), commands);
            if let Some(view) = containers {
                show_containers(ui, view, commands);
                return;
            }

            ui.horizontal(|ui| {
                ui.label(section_label(format!("REPOSITORIES · {}", repos.len())));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if workspace.is_some() {
                        let (color, tooltip) = if workspace_files.visible {
                            (theme::ACCENT, "Hide workspace files")
                        } else {
                            (
                                theme::TEXT_MUTED,
                                "Browse every file in the opened folder, inside or outside repositories",
                            )
                        };
                        if icons::glyph_button(ui, Glyph::Folder, vec2(18.0, 18.0), color, tooltip)
                            .clicked()
                        {
                            commands.push(UiCommand::ToggleWorkspaceTree);
                        }
                    }
                    let filter_text = if *only_changed_repos { "changed" } else { "all" };
                    if ui
                        .selectable_label(*only_changed_repos, RichText::new(filter_text).small())
                        .on_hover_text("Show only repositories with changes")
                        .clicked()
                    {
                        *only_changed_repos = !*only_changed_repos;
                    }
                });
            });
            ui.add_space(4.0);
            let list = terminal_list(repos, workspace, agents);
            if !(list.agents.is_empty() && list.terminals.is_empty()) {
                show_terminals_panel(
                    ui,
                    &list,
                    panel_rect.height() / 2.0,
                    agent_notifications,
                    commands,
                );
                ui.add_space(8.0);
            }
            // A folder that is itself a repository already has its repository card.
            let workspace_is_a_repo =
                workspace.is_some_and(|w| repos.iter().any(|r| r.entry.root == w));
            if let Some(workspace) = workspace
                && !workspace_is_a_repo
            {
                show_workspace_card(ui, workspace, agents, commands);
                ui.add_space(8.0);
            }

            ScrollArea::vertical()
                .id_salt("repo_cards_scroll")
                .max_width(ui.available_width())
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 8.0;
                    if let Some(ws) = workspace
                        && workspace_files.visible
                    {
                        show_workspace_files(ui, ws, workspace_files, repos, commands);
                    }
                    let mut any_shown = false;
                    for repo in repos.iter_mut() {
                        if *only_changed_repos && repo.entry.status.total_changes() == 0 {
                            continue;
                        }
                        any_shown = true;
                        let is_active = active_repo_root == Some(repo.entry.root.as_path());
                        let card_id = repo.entry.root.clone();
                        ui.push_id(card_id, |ui| {
                            let repo_agents = agents
                                .get(&repo.entry.root)
                                .map(Vec::as_slice)
                                .unwrap_or_default();
                            show_repo_card(ui, repo, is_active, repo_agents, commands);
                        });
                    }
                    if !any_shown {
                        ui.label(
                            RichText::new("No repositories to show.")
                                .small()
                                .color(theme::TEXT_MUTED),
                        );
                    }
                });
        });

    let measured = resp.response.rect.width();
    if measured >= 220.0 {
        *sidebar_width = measured;
    }
}

fn text_action(ui: &mut Ui, text: &str, tooltip: &str) -> Response {
    ui.add(
        Label::new(RichText::new(text).size(11.0).color(theme::TEXT_MUTED)).sense(Sense::click()),
    )
    .on_hover_cursor(CursorIcon::PointingHand)
    .on_hover_text(tooltip)
}

fn show_repo_card(
    ui: &mut Ui,
    repo: &mut RepoUiState,
    is_active: bool,
    agents: &[Terminal],
    commands: &mut Vec<UiCommand>,
) {
    let (fill, border) = if is_active {
        (theme::BG_RAISED, theme::ACCENT)
    } else {
        (Color32::TRANSPARENT, theme::BORDER)
    };

    Frame::NONE
        .fill(fill)
        .stroke(Stroke::new(1.0, border))
        .corner_radius(CornerRadius::same(3))
        .inner_margin(Margin::same(8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 4.0;
            show_repo_card_header(ui, repo, agents, commands);

            if let Some(err) = &repo.entry.error {
                ui.label(RichText::new(err).small().color(theme::STATUS_ERROR));
            }

            if repo.entry.enabled {
                show_pending_work(ui, repo, commands);
            }

            let has_changes = repo.entry.status.total_changes() > 0;
            if repo.entry.enabled && has_changes && repo.changes_expanded {
                show_repo_card_changes(ui, repo, commands);
            }
            if repo.files.visible {
                show_repo_card_files(ui, repo, commands);
            }
        });
}

/// What the repo has waiting besides its changes: a merge or rebase half done, a stash.
fn show_pending_work(ui: &mut Ui, repo: &RepoUiState, commands: &mut Vec<UiCommand>) {
    let status = &repo.entry.status;
    let repo_root = &repo.entry.root;
    if let Some(operation) = status.operation {
        let conflicts = status.conflicted.len();
        let detail = if conflicts > 0 {
            format!("{} · {conflicts} in conflict", operation.command())
        } else {
            format!("{} · ready to continue", operation.command())
        };
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(detail)
                    .size(11.0)
                    .color(theme::STATUS_MODIFIED),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if text_action(ui, "abort", "Go back to how the repository was before").clicked() {
                    commands.push(UiCommand::RequestAbort {
                        repo_root: repo_root.clone(),
                        repo_name: repo.entry.name.clone(),
                        operation,
                    });
                }
                if conflicts == 0
                    && text_action(ui, "continue", "Finish with the resolved files").clicked()
                {
                    commands.push(UiCommand::RunAction {
                        repo_root: repo_root.clone(),
                        action: GitActionKind::ContinueOperation(operation),
                    });
                }
            });
        });
    }
    if status.stash_count > 0 {
        ui.horizontal(|ui| {
            ui.label(section_label(format!("STASHED · {}", status.stash_count)));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if text_action(ui, "pop", "Bring back the latest stash").clicked() {
                    commands.push(UiCommand::RunAction {
                        repo_root: repo_root.clone(),
                        action: GitActionKind::StashPop,
                    });
                }
            });
        });
    }
}

fn show_repo_card_header(
    ui: &mut Ui,
    repo: &mut RepoUiState,
    agents: &[Terminal],
    commands: &mut Vec<UiCommand>,
) {
    let repo_root = repo.entry.root.clone();
    let status = &repo.entry.status;
    let changes = status.total_changes();
    let text_color = if repo.entry.enabled {
        theme::TEXT_BRIGHT
    } else {
        theme::TEXT_MUTED
    };

    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let mut enabled = repo.entry.enabled;
        if ui
            .checkbox(&mut enabled, "")
            .on_hover_text("Include repository in Changes & Watcher")
            .changed()
        {
            commands.push(UiCommand::SetRepoEnabled {
                repo_root: repo_root.clone(),
                enabled,
            });
        }

        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if icons::glyph_button(
                ui,
                Glyph::Refresh,
                vec2(18.0, 18.0),
                theme::TEXT_MUTED,
                "Refresh repository status",
            )
            .clicked()
            {
                commands.push(UiCommand::RefreshRepo(repo_root.clone()));
            }

            let (tree_color, tree_tooltip) = if repo.files.visible {
                (theme::ACCENT, "Hide files")
            } else {
                (theme::TEXT_MUTED, "Browse and edit any file")
            };
            if icons::glyph_button(
                ui,
                Glyph::Folder,
                vec2(18.0, 18.0),
                tree_color,
                tree_tooltip,
            )
            .clicked()
            {
                commands.push(UiCommand::ToggleFileTree(repo_root.clone()));
            }

            if icons::glyph_button(
                ui,
                Glyph::Plus,
                vec2(18.0, 18.0),
                theme::TEXT_MUTED,
                "Launch a Herdr agent here",
            )
            .clicked()
            {
                commands.push(UiCommand::OpenNewAgentModal(repo_root.clone()));
            }
            terminal_button(ui, &repo_root, commands);
            show_agent_badge(ui, agents);

            if changes > 0 && repo.entry.enabled {
                let arrow = if repo.changes_expanded {
                    Glyph::ChevronDown
                } else {
                    Glyph::ChevronRight
                };
                if icons::glyph_button(
                    ui,
                    arrow,
                    vec2(16.0, 18.0),
                    theme::TEXT_MUTED,
                    "Collapse/Expand changes",
                )
                .clicked()
                {
                    repo.changes_expanded = !repo.changes_expanded;
                }
                Frame::NONE
                    .fill(theme::ACCENT)
                    .corner_radius(CornerRadius::same(3))
                    .inner_margin(Margin::symmetric(6, 0))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(changes.to_string())
                                .size(11.0)
                                .strong()
                                .color(theme::ON_ACCENT),
                        );
                    });
            } else if repo.entry.enabled {
                ui.label(RichText::new("clean").size(11.0).color(theme::TEXT_MUTED));
            }

            if status.ahead > 0 || status.behind > 0 {
                ui.label(
                    RichText::new(format!("↑{} ↓{}", status.ahead, status.behind))
                        .size(11.0)
                        .color(theme::TEXT_MUTED),
                );
            }

            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                let name_resp = ui
                    .add(
                        Label::new(
                            RichText::new(&repo.entry.name)
                                .size(13.0)
                                .strong()
                                .color(text_color),
                        )
                        .truncate()
                        .sense(Sense::click()),
                    )
                    .on_hover_cursor(CursorIcon::PointingHand);
                if name_resp.clicked() {
                    commands.push(UiCommand::SelectActiveRepo(repo_root.clone()));
                }
            });
        });
    });

    let branch = status.branch.clone();
    let detached = status.detached;
    show_branch_chip(ui, &branch, detached, repo.entry.enabled);
}

/// The checked-out branch as a tinted chip with a branch glyph, so it stands out in the card.
/// A detached HEAD is drawn in the warning color.
fn show_branch_chip(ui: &mut Ui, branch: &str, detached: bool, enabled: bool) {
    let color = if !enabled {
        theme::TEXT_MUTED
    } else if detached {
        theme::STATUS_MODIFIED
    } else {
        theme::ACCENT
    };
    let fill = if enabled {
        theme::BG_SELECTION
    } else {
        theme::BG_RAISED
    };
    let hover = if detached {
        format!("Detached HEAD at {branch}")
    } else {
        format!("Current branch: {branch}")
    };
    Frame::NONE
        .fill(fill)
        .stroke(Stroke::new(1.0, color.gamma_multiply(0.45)))
        .corner_radius(CornerRadius::same(3))
        .inner_margin(Margin::symmetric(6, 2))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
                icons::paint_glyph(ui.painter(), rect, Glyph::Branch, color);
                ui.add(
                    Label::new(
                        RichText::new(branch)
                            .monospace()
                            .size(12.0)
                            .strong()
                            .color(color),
                    )
                    .truncate(),
                );
            });
        })
        .response
        .on_hover_text(hover);
}

fn show_agent_badge(ui: &mut Ui, agents: &[Terminal]) {
    let reporting: Vec<AgentState> = agents
        .iter()
        .filter(|t| t.is_agent())
        .map(Terminal::agent_state)
        .collect();
    let Some(worst) = reporting.iter().copied().max_by_key(|s| s.severity()) else {
        return;
    };
    Frame::NONE
        .fill(theme::agent_state_color(worst))
        .corner_radius(CornerRadius::same(3))
        .inner_margin(Margin::symmetric(6, 0))
        .show(ui, |ui| {
            ui.label(
                RichText::new(format!(
                    "{} agent{}",
                    reporting.len(),
                    if reporting.len() == 1 { "" } else { "s" }
                ))
                .size(11.0)
                .strong()
                .color(theme::ON_ACCENT),
            );
        })
        .response
        .on_hover_text(format!(
            "Herdr: most urgent is {}",
            theme::agent_state_label(worst)
        ));
}

/// Every live terminal of the workspace, each with the repository or folder it works in.
pub(crate) struct TerminalList<'a> {
    pub agents: Vec<(&'a Terminal, String)>,
    pub terminals: Vec<(&'a Terminal, String)>,
}

/// Agents that need the user go first. The rest keep their place whatever they do, so a
/// row does not move away from the pointer.
pub(crate) fn terminal_list<'a>(
    repos: &[RepoUiState],
    workspace: Option<&Path>,
    agents: &'a HashMap<PathBuf, Vec<Terminal>>,
) -> TerminalList<'a> {
    let place_of = |root: &PathBuf| {
        repos
            .iter()
            .find(|r| &r.entry.root == root)
            .map(|r| r.entry.name.clone())
            .or_else(|| {
                workspace
                    .filter(|w| *w == root.as_path())
                    .and_then(|w| w.file_name())
                    .map(|n| n.to_string_lossy().into_owned())
            })
            .unwrap_or_else(|| root.display().to_string())
    };
    let mut all: Vec<(&Terminal, String)> = agents
        .iter()
        .flat_map(|(root, terms)| {
            let place = place_of(root);
            terms.iter().map(move |t| (t, place.clone()))
        })
        .collect();
    all.sort_by_cached_key(|(t, place)| {
        (
            t.agent_state() != AgentState::NeedsYou,
            place.clone(),
            t.created_ms,
            t.address.clone(),
        )
    });
    let (agents, terminals) = all.into_iter().partition(|(t, _)| t.is_agent());
    TerminalList { agents, terminals }
}

fn show_terminals_panel(
    ui: &mut Ui,
    list: &TerminalList,
    max_height: f32,
    agent_notifications: bool,
    commands: &mut Vec<UiCommand>,
) {
    Frame::NONE
        .fill(theme::BG_RAISED)
        .stroke(Stroke::new(1.0, theme::BORDER))
        .corner_radius(CornerRadius::same(4))
        .inner_margin(Margin::symmetric(8, 4))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ScrollArea::vertical()
                .id_salt("terminals_panel_scroll")
                .max_height(max_height)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    if !list.agents.is_empty() {
                        ui.horizontal(|ui| {
                            ui.label(section_label(format!("AGENTS · {}", list.agents.len())));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                show_notifications_bell(ui, agent_notifications, commands);
                            });
                        });
                    }
                    for (index, (terminal, place)) in list.agents.iter().enumerate() {
                        show_terminal_row(ui, terminal, place, Some(index), commands);
                    }
                    if !list.terminals.is_empty() {
                        let count = list.terminals.len();
                        ui.label(section_label(format!("TERMINALS · {count}")));
                    }
                    for (terminal, place) in &list.terminals {
                        show_terminal_row(ui, terminal, place, None, commands);
                    }
                });
        });
}

fn show_notifications_bell(ui: &mut Ui, on: bool, commands: &mut Vec<UiCommand>) {
    let (color, tooltip) = if on {
        (
            theme::ACCENT,
            "Desktop notices when an agent needs you or finishes: on",
        )
    } else {
        (
            theme::TEXT_MUTED,
            "Desktop notices when an agent needs you or finishes: off",
        )
    };
    if icons::glyph_button(ui, Glyph::Bell, vec2(18.0, 18.0), color, tooltip).clicked() {
        commands.push(UiCommand::ToggleAgentNotifications);
    }
}

/// `index` is the agent's place in the list: Alt+1…9 opens the first nine.
fn show_terminal_row(
    ui: &mut Ui,
    terminal: &Terminal,
    place: &str,
    index: Option<usize>,
    commands: &mut Vec<UiCommand>,
) {
    let state = terminal.agent_state();
    let resp = clickable_row(ui, |ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let (dot, _) = ui.allocate_exact_size(vec2(8.0, 16.0), Sense::hover());
        if terminal.is_agent() {
            ui.painter()
                .circle_filled(dot.center(), 3.5, theme::agent_state_color(state));
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if let Some(index) = index.filter(|i| *i < 9) {
                ui.label(
                    RichText::new(format!("Alt+{}", index + 1))
                        .size(10.0)
                        .color(theme::TEXT_MUTED.gamma_multiply(0.7)),
                );
            }
            if terminal.is_agent() {
                ui.label(
                    RichText::new(theme::agent_state_label(state))
                        .size(11.0)
                        .color(theme::agent_state_color(state)),
                );
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.add(
                    Label::new(RichText::new(place).size(12.0).color(theme::TEXT_BRIGHT))
                        .truncate(),
                );
                let program = terminal
                    .foreground
                    .as_ref()
                    .map_or("", |fg| fg.name.as_str());
                let name = format!("{} {program}", terminal.display_name());
                ui.add(
                    Label::new(RichText::new(name).size(11.0).color(theme::TEXT_MUTED)).truncate(),
                );
            });
        });
    })
    .on_hover_text(terminal.work_dir());
    if let Some(detail) = terminal.waiting_detail() {
        ui.add(Label::new(RichText::new(detail).size(11.0).color(theme::STATUS_ERROR)).truncate());
    }
    if resp.clicked() {
        commands.push(UiCommand::OpenAgent {
            address: terminal.address.clone(),
        });
    }
    resp.context_menu(|ui| terminal_menu(ui, &terminal.address, commands));
}

fn terminal_menu(ui: &mut Ui, address: &str, commands: &mut Vec<UiCommand>) {
    let address = address.to_owned();
    if ui.button("Open").clicked() {
        commands.push(UiCommand::OpenAgent {
            address: address.clone(),
        });
    }
    if ui.button("Rename…").clicked() {
        commands.push(UiCommand::RenameTerminal(address.clone()));
    }
    ui.separator();
    if ui.button("Kill…").clicked() {
        commands.push(UiCommand::ConfirmKill(address));
    }
}

/// The opened folder itself: where an orchestrator agent usually runs, above its repos.
fn show_workspace_card(
    ui: &mut Ui,
    workspace: &Path,
    agents: &HashMap<PathBuf, Vec<Terminal>>,
    commands: &mut Vec<UiCommand>,
) {
    let workspace_agents = agents.get(workspace).map(Vec::as_slice).unwrap_or_default();
    Frame::NONE
        .fill(theme::BG_RAISED)
        .stroke(Stroke::new(1.0, theme::BORDER))
        .corner_radius(CornerRadius::same(4))
        .inner_margin(Margin::symmetric(8, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                // Buttons first, so a long folder name is cut instead of pushing them out.
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if icons::glyph_button(
                        ui,
                        Glyph::Plus,
                        vec2(18.0, 18.0),
                        theme::TEXT_MUTED,
                        "New Herdr agent in this folder or a subfolder",
                    )
                    .clicked()
                    {
                        commands.push(UiCommand::OpenNewAgentModal(workspace.to_path_buf()));
                    }
                    terminal_button(ui, workspace, commands);
                    show_agent_badge(ui, workspace_agents);
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        let name = workspace
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_else(|| workspace.display().to_string());
                        ui.add(
                            Label::new(RichText::new(name).color(theme::TEXT_BRIGHT)).truncate(),
                        );
                        ui.add(
                            Label::new(RichText::new("workspace").small().color(theme::TEXT_MUTED))
                                .truncate(),
                        );
                    });
                });
            });
        });
}

fn show_view_switch(ui: &mut Ui, containers: bool, commands: &mut Vec<UiCommand>) {
    ui.horizontal(|ui| {
        if ui.selectable_label(!containers, "Repositories").clicked() && containers {
            commands.push(UiCommand::ShowContainers(false));
        }
        if ui.selectable_label(containers, "Containers").clicked() && !containers {
            commands.push(UiCommand::ShowContainers(true));
        }
    });
    ui.add_space(6.0);
}

fn terminal_button(ui: &mut Ui, folder: &Path, commands: &mut Vec<UiCommand>) {
    let tooltip = "New terminal here (ctrl+shift+t)";
    if icons::glyph_button(
        ui,
        Glyph::Terminal,
        vec2(18.0, 18.0),
        theme::TEXT_MUTED,
        tooltip,
    )
    .clicked()
    {
        commands.push(UiCommand::NewTerminal(folder.to_path_buf()));
    }
}

/// Draws the rows of a list that are inside the visible area and leaves room for the
/// others. Every row must be as tall as its buttons.
fn show_visible_rows<T>(ui: &mut Ui, rows: &[T], mut add_row: impl FnMut(&mut Ui, &T)) {
    let row_height = ui.spacing().interact_size.y + ui.spacing().item_spacing.y;
    let rows_above = |y: f32| ((y - ui.cursor().top()) / row_height).max(0.0);
    let first = (rows_above(ui.clip_rect().top()).floor() as usize).min(rows.len());
    let last = (rows_above(ui.clip_rect().bottom()).ceil() as usize).clamp(first, rows.len());
    let hidden_below = rows.len() - last;

    // Skipped rows still use up their automatic ids, so the ids below do not change.
    ui.skip_ahead_auto_ids(first);
    ui.add_space(first as f32 * row_height);
    for row in &rows[first..last] {
        add_row(ui, row);
    }
    ui.skip_ahead_auto_ids(hidden_below);
    ui.add_space(hidden_below as f32 * row_height);
}

fn show_repo_card_changes(ui: &mut Ui, repo: &mut RepoUiState, commands: &mut Vec<UiCommand>) {
    let repo_root = repo.entry.root.clone();
    let repo_name = repo.entry.name.clone();
    let status = &repo.entry.status;
    let staged_count = status.staged.len();
    let working_count = status.working_changes_count();

    if staged_count > 0 {
        ui.add_space(2.0);
        ui.horizontal(|ui| {
            ui.label(section_label(format!("STAGED · {staged_count}")));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if text_action(ui, "unstage all", "Unstage all changes").clicked() {
                    commands.push(UiCommand::RunAction {
                        repo_root: repo_root.clone(),
                        action: GitActionKind::UnstageAll,
                    });
                }
            });
        });
        show_visible_rows(ui, &status.staged, |ui, change| {
            show_change_row(
                ui,
                &repo_root,
                &repo_name,
                change,
                true,
                status.operation,
                commands,
            );
        });
    }

    if working_count > 0 {
        ui.add_space(2.0);
        ui.horizontal(|ui| {
            ui.label(section_label(format!("CHANGES · {working_count}")));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if text_action(ui, "stage all", "Stage all changes").clicked() {
                    commands.push(UiCommand::RunAction {
                        repo_root: repo_root.clone(),
                        action: GitActionKind::StageAll,
                    });
                }
                if status.conflicted.is_empty()
                    && text_action(
                        ui,
                        "stash",
                        "Put away all changes, untracked files included",
                    )
                    .clicked()
                {
                    commands.push(UiCommand::RunAction {
                        repo_root: repo_root.clone(),
                        action: GitActionKind::StashPush,
                    });
                }
            });
        });
        for changes in [&status.conflicted, &status.unstaged, &status.untracked] {
            show_visible_rows(ui, changes, |ui, change| {
                show_change_row(
                    ui,
                    &repo_root,
                    &repo_name,
                    change,
                    false,
                    status.operation,
                    commands,
                );
            });
        }
    }

    ui.add_space(4.0);
    let box_w = ui.available_width();
    let msg_resp = ui.add(
        TextEdit::multiline(&mut repo.commit_message)
            .id_salt("commit_message")
            .desired_width(box_w)
            .desired_rows(2)
            .hint_text(format!("Commit message for \"{}\"", status.branch)),
    );

    let can_amend = repo.can_amend();
    repo.amend &= can_amend;
    ui.add_enabled(
        can_amend,
        egui::Checkbox::new(
            &mut repo.amend,
            RichText::new("Amend last commit").size(11.0),
        ),
    )
    .on_hover_text("An empty message keeps the one it has")
    .on_disabled_hover_text(
        "The last commit is already pushed, or a merge or rebase is in progress",
    );

    let ctrl_enter = msg_resp.has_focus()
        && ui.input(|i| {
            i.modifiers.matches_logically(Modifiers::COMMAND) && i.key_pressed(Key::Enter)
        });

    let has_message = !repo.commit_message.trim().is_empty();
    let can_commit = !repo.action_busy
        && if repo.amend {
            staged_count > 0 || has_message
        } else {
            staged_count > 0 && has_message
        };

    let btn_label = if repo.action_busy {
        "Working...".to_owned()
    } else if repo.amend {
        "Amend last commit · Ctrl+Enter".to_owned()
    } else if staged_count == 0 {
        "Nothing staged".to_owned()
    } else {
        let noun = if staged_count == 1 { "file" } else { "files" };
        format!("Commit {staged_count} staged {noun} · Ctrl+Enter")
    };
    let (btn_fill, btn_text) = if can_commit {
        (theme::ACCENT, theme::ON_ACCENT)
    } else {
        (theme::BG_INPUT, theme::TEXT_MUTED)
    };
    let commit_btn = ui.add_enabled(
        can_commit,
        egui::Button::new(RichText::new(btn_label).strong().color(btn_text))
            .fill(btn_fill)
            .min_size(vec2(box_w, 24.0)),
    );
    if can_commit && (commit_btn.clicked() || ctrl_enter) {
        commands.push(UiCommand::RunAction {
            repo_root,
            action: GitActionKind::Commit {
                message: repo.commit_message.clone(),
                amend: repo.amend,
            },
        });
    }
}

fn show_repo_card_files(ui: &mut Ui, repo: &RepoUiState, commands: &mut Vec<UiCommand>) {
    let tree = TreeCtx {
        root: TreeRoot::Repo(repo.entry.root.clone()),
        repo_name: &repo.entry.name,
        state: &repo.files,
        repo_dirs: HashSet::new(),
    };
    ui.add_space(2.0);
    tree_header(
        ui,
        "FILES",
        "Create a file in the repository root",
        &tree,
        commands,
    );
    show_tree_dir(ui, &tree, "", 0, commands);
}

/// The whole opened folder, including files that belong to no repository.
fn show_workspace_files(
    ui: &mut Ui,
    workspace: &Path,
    state: &FileTreeState,
    repos: &[RepoUiState],
    commands: &mut Vec<UiCommand>,
) {
    let repo_dirs = repos
        .iter()
        .filter_map(|r| r.entry.root.strip_prefix(workspace).ok())
        .filter_map(|rel| rel.to_str())
        .filter(|rel| !rel.is_empty())
        .map(str::to_owned)
        .collect();
    let name = workspace
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("workspace");
    let tree = TreeCtx {
        root: TreeRoot::Workspace(workspace.to_path_buf()),
        repo_name: name,
        state,
        repo_dirs,
    };
    Frame::NONE
        .stroke(Stroke::new(1.0, theme::BORDER))
        .corner_radius(CornerRadius::same(3))
        .inner_margin(Margin::same(8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 4.0;
            tree_header(
                ui,
                &format!("WORKSPACE · {name}"),
                "Create a file in the workspace root",
                &tree,
                commands,
            );
            show_tree_dir(ui, &tree, "", 0, commands);
        });
}

fn tree_header(
    ui: &mut Ui,
    title: &str,
    new_file_tooltip: &str,
    tree: &TreeCtx<'_>,
    commands: &mut Vec<UiCommand>,
) {
    ui.horizontal(|ui| {
        ui.add(Label::new(section_label(title)).truncate());
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if text_action(ui, "new file", new_file_tooltip).clicked() {
                commands.push(UiCommand::RequestNewFile {
                    tree: tree.root.clone(),
                    dir: String::new(),
                });
            }
        });
    });
}

fn show_tree_dir(
    ui: &mut Ui,
    tree: &TreeCtx<'_>,
    dir: &str,
    depth: usize,
    commands: &mut Vec<UiCommand>,
) {
    let indent = depth as f32 * 12.0;
    let entries = match tree.state.dirs.get(dir) {
        Some(DirListing::Loaded(entries)) => entries,
        Some(DirListing::Error(err)) => {
            tree_note(ui, indent, err, theme::STATUS_ERROR);
            return;
        }
        Some(DirListing::Loading) | None => {
            tree_note(ui, indent, "Loading...", theme::TEXT_MUTED);
            return;
        }
    };
    if entries.is_empty() {
        tree_note(ui, indent, "(empty)", theme::TEXT_MUTED);
        return;
    }

    for entry in entries.iter().take(MAX_TREE_ROWS_PER_DIR) {
        let path = join_rel(dir, &entry.name);
        if entry.is_dir {
            let expanded = tree.state.expanded.contains(&path);
            show_tree_dir_row(ui, tree, &path, &entry.name, indent, expanded, commands);
            if expanded {
                show_tree_dir(ui, tree, &path, depth + 1, commands);
            }
        } else {
            show_tree_file_row(ui, tree, &path, &entry.name, indent, commands);
        }
    }
    if entries.len() > MAX_TREE_ROWS_PER_DIR {
        let hidden = entries.len() - MAX_TREE_ROWS_PER_DIR;
        tree_note(
            ui,
            indent,
            &format!("{hidden} more not shown"),
            theme::TEXT_MUTED,
        );
    }
}

fn tree_note(ui: &mut Ui, indent: f32, text: &str, color: Color32) {
    ui.horizontal(|ui| {
        ui.add_space(indent + 16.0);
        ui.add(Label::new(RichText::new(text).size(11.0).color(color)).truncate());
    });
}

fn tree_name_label(ui: &mut Ui, name: &str, hover: &str) -> Response {
    ui.add(
        Label::new(RichText::new(name).size(12.5).color(theme::TEXT_BRIGHT))
            .truncate()
            .sense(Sense::click()),
    )
    .on_hover_cursor(CursorIcon::PointingHand)
    .on_hover_text(hover)
}

fn show_tree_dir_row(
    ui: &mut Ui,
    tree: &TreeCtx<'_>,
    path: &str,
    name: &str,
    indent: f32,
    expanded: bool,
    commands: &mut Vec<UiCommand>,
) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 3.0;
        ui.add_space(indent);
        let arrow = if expanded {
            Glyph::ChevronDown
        } else {
            Glyph::ChevronRight
        };
        let arrow_resp = icons::glyph_button(
            ui,
            arrow,
            vec2(16.0, 16.0),
            theme::TEXT_MUTED,
            "Expand/Collapse",
        );
        let name_resp = tree_name_label(ui, name, path);
        if tree.repo_dirs.contains(path) {
            ui.label(RichText::new("repo").size(10.5).color(theme::ACCENT))
                .on_hover_text("Git repository");
        }
        if arrow_resp.clicked() || name_resp.clicked() {
            commands.push(UiCommand::ToggleTreeDir {
                tree: tree.root.clone(),
                dir: path.to_owned(),
            });
        }
        name_resp.context_menu(|ui| {
            if ui.button("New File...").clicked() {
                commands.push(UiCommand::RequestNewFile {
                    tree: tree.root.clone(),
                    dir: path.to_owned(),
                });
                ui.close();
            }
            ui.separator();
            file_location_menu(ui, tree.root.path(), path, false, commands);
        });
    });
}

fn show_tree_file_row(
    ui: &mut Ui,
    tree: &TreeCtx<'_>,
    path: &str,
    name: &str,
    indent: f32,
    commands: &mut Vec<UiCommand>,
) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 3.0;
        ui.add_space(indent);
        icons::paint_file_icon(ui, path);
        let name_resp = tree_name_label(ui, name, path);
        if name_resp.clicked() {
            commands.push(match &tree.root {
                TreeRoot::Repo(repo_root) => UiCommand::OpenDiff {
                    repo_root: repo_root.clone(),
                    repo_name: tree.repo_name.to_owned(),
                    source: DiffSource::WorkingFile {
                        path: path.to_owned(),
                    },
                    force_large: false,
                    start_in_edit: !gitdeck::media::is_markdown_path(path),
                },
                TreeRoot::Workspace(_) => UiCommand::OpenWorkspaceFile {
                    path: path.to_owned(),
                },
            });
        }
        name_resp.context_menu(|ui| {
            file_location_menu(ui, tree.root.path(), path, true, commands);
        });
    });
}

fn show_conflict_sides(
    ui: &mut Ui,
    repo_root: &Path,
    path: &str,
    operation: Option<RepoOperation>,
    commands: &mut Vec<UiCommand>,
) {
    for (label, side) in [
        ("theirs", ConflictSide::Theirs),
        ("ours", ConflictSide::Ours),
    ] {
        let tooltip = format!("Keep {}", side.describe(operation));
        if text_action(ui, label, &tooltip).clicked() {
            commands.push(UiCommand::RequestResolve {
                repo_root: repo_root.to_path_buf(),
                path: path.to_owned(),
                side,
                operation,
            });
        }
    }
}

fn show_change_row(
    ui: &mut Ui,
    repo_root: &Path,
    repo_name: &str,
    change: &FileChange,
    staged: bool,
    operation: Option<RepoOperation>,
    commands: &mut Vec<UiCommand>,
) {
    let (file_name, parent_dir) = icons::short_file_dir(&change.path);
    let status_color = theme::change_color(change.status);
    let in_conflict = change.status == ChangeKind::Conflicted;
    let source = if staged {
        DiffSource::Staged {
            path: change.path.clone(),
            orig_path: change.orig_path.clone(),
        }
    } else if change.status == ChangeKind::Untracked {
        DiffSource::Untracked {
            path: change.path.clone(),
        }
    } else {
        DiffSource::Unstaged {
            path: change.path.clone(),
        }
    };

    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 5.0;
        ui.label(
            RichText::new(change.status.short_code())
                .size(11.5)
                .strong()
                .color(status_color),
        );
        icons::paint_file_icon(ui, &change.path);

        let name_resp = ui
            .add(
                Label::new(
                    RichText::new(file_name)
                        .size(12.5)
                        .color(theme::TEXT_BRIGHT),
                )
                .truncate()
                .sense(Sense::click()),
            )
            .on_hover_cursor(CursorIcon::PointingHand)
            .on_hover_text(change.path.as_str());

        if name_resp.clicked() {
            commands.push(UiCommand::OpenDiff {
                repo_root: repo_root.to_path_buf(),
                repo_name: repo_name.to_owned(),
                source: source.clone(),
                force_large: false,
                start_in_edit: false,
            });
        }
        name_resp.context_menu(|ui| {
            let exists_on_disk = change.status != ChangeKind::Deleted;
            file_location_menu(ui, repo_root, &change.path, exists_on_disk, commands);
        });

        if let Some(dir) = parent_dir {
            let dir_resp = ui
                .add(
                    Label::new(RichText::new(dir).size(11.0).color(theme::TEXT_MUTED))
                        .truncate()
                        .sense(Sense::click()),
                )
                .on_hover_cursor(CursorIcon::PointingHand);
            if dir_resp.clicked() {
                commands.push(UiCommand::OpenDiff {
                    repo_root: repo_root.to_path_buf(),
                    repo_name: repo_name.to_owned(),
                    source: source.clone(),
                    force_large: false,
                    start_in_edit: false,
                });
            }
        }

        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if staged {
                if icons::glyph_button(
                    ui,
                    Glyph::Minus,
                    vec2(18.0, 18.0),
                    theme::TEXT_PRIMARY,
                    "Unstage file",
                )
                .clicked()
                {
                    commands.push(UiCommand::RunAction {
                        repo_root: repo_root.to_path_buf(),
                        action: GitActionKind::UnstageFile {
                            path: change.path.clone(),
                            orig_path: change.orig_path.clone(),
                        },
                    });
                }
            } else {
                if icons::glyph_button(
                    ui,
                    Glyph::Plus,
                    vec2(18.0, 18.0),
                    theme::STATUS_ADDED,
                    if in_conflict {
                        "Mark as resolved"
                    } else {
                        "Stage file"
                    },
                )
                .clicked()
                {
                    commands.push(UiCommand::RunAction {
                        repo_root: repo_root.to_path_buf(),
                        action: GitActionKind::StageFile(change.path.clone()),
                    });
                }
                if in_conflict {
                    show_conflict_sides(ui, repo_root, &change.path, operation, commands);
                } else if icons::glyph_button(
                    ui,
                    Glyph::Discard,
                    vec2(18.0, 18.0),
                    theme::STATUS_DELETED,
                    "Discard working changes",
                )
                .clicked()
                {
                    commands.push(UiCommand::RequestDiscard {
                        repo_root: repo_root.to_path_buf(),
                        change: change.clone(),
                    });
                }
                if change.status != ChangeKind::Deleted
                    && icons::glyph_button(
                        ui,
                        Glyph::Edit,
                        vec2(18.0, 18.0),
                        theme::TEXT_MUTED,
                        "Open in quick editor",
                    )
                    .clicked()
                {
                    commands.push(UiCommand::OpenDiff {
                        repo_root: repo_root.to_path_buf(),
                        repo_name: repo_name.to_owned(),
                        source: source.clone(),
                        force_large: false,
                        start_in_edit: true,
                    });
                }
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use egui::{Context, RawInput, Rect, Shape, pos2};

    use super::*;
    use crate::git::{RepoEntry, RepoId, RepoStatus};

    #[test]
    fn agents_that_need_you_go_first_and_the_rest_stay_put() {
        let repos: Vec<RepoUiState> = ["api", "front", "web"]
            .map(|name| {
                let mut repo = repo_with_changes(0);
                repo.entry.name = name.to_owned();
                repo.entry.root = PathBuf::from(format!("/w/{name}"));
                repo
            })
            .into();
        let terminal = |address: &str, repo: &str, created_ms: u64, state| {
            let terminal: Terminal = serde_json::from_value(serde_json::json!({
                "address": address, "cwd": format!("/w/{repo}"), "state": "live",
                "argv": [if state == AgentState::NoStatus { "bash" } else { "claude" }],
                "created_ms": created_ms,
            }))
            .unwrap();
            let terminal = Terminal {
                inferred: Some(state),
                ..terminal
            };
            (PathBuf::from(format!("/w/{repo}")), vec![terminal])
        };
        let order = |front: AgentState| {
            let mut agents = HashMap::from([
                terminal("t1", "front", 1, front),
                terminal("t9", "web", 9, AgentState::NeedsYou),
                terminal("t5", "api", 5, AgentState::Idle),
            ]);
            let api = agents.get_mut(Path::new("/w/api")).unwrap();
            api.extend(terminal("t10", "api", 2, AgentState::Done).1);
            api.extend(terminal("t3", "api", 3, AgentState::NoStatus).1);
            let list = terminal_list(&repos, None, &agents);
            let addresses = |rows: &[(&Terminal, String)]| -> Vec<String> {
                rows.iter().map(|(t, _)| t.address.clone()).collect()
            };
            (addresses(&list.agents), addresses(&list.terminals))
        };
        let (agents, shells) = order(AgentState::Working);
        assert_eq!(agents, ["t9", "t10", "t5", "t1"]);
        assert_eq!(shells, ["t3"]);
        assert_eq!(order(AgentState::Done).0, agents);
    }

    fn repo_with_changes(count: usize) -> RepoUiState {
        let changes = |kind, status| {
            (0..count)
                .map(|i| FileChange {
                    path: format!("{kind}_{i}.txt"),
                    orig_path: None,
                    status,
                    staged: kind == "staged",
                })
                .collect::<Vec<_>>()
        };
        RepoUiState::new(RepoEntry {
            id: RepoId(0),
            name: "app".to_owned(),
            root: PathBuf::from("/app"),
            rel_path: String::new(),
            enabled: true,
            status: RepoStatus {
                staged: changes("staged", ChangeKind::Modified),
                conflicted: changes("conflicted", ChangeKind::Conflicted),
                unstaged: changes("unstaged", ChangeKind::Modified),
                ..Default::default()
            },
            loading: false,
            error: None,
        })
    }

    struct Drawn {
        /// Every file name painted, with its distance to the top of the list.
        names: HashMap<String, f32>,
        height: f32,
        /// Includes the widgets laid out outside the window, which egui does not paint.
        widgets: usize,
    }

    fn draw_changes(count: usize, window_height: f32, offset: f32) -> Drawn {
        let ctx = Context::default();
        theme::apply_theme(&ctx);
        let mut repo = repo_with_changes(count);
        let mut content = Rect::NOTHING;
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(
                pos2(0.0, 0.0),
                vec2(300.0, window_height),
            )),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            ScrollArea::vertical()
                .vertical_scroll_offset(offset)
                .show(ui, |ui| {
                    show_repo_card_changes(ui, &mut repo, &mut Vec::new());
                    content = ui.min_rect();
                });
        });
        output.textures_delta.clear();
        let names = output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                Shape::Text(text) => {
                    Some((text.galley.text().to_owned(), text.pos.y - content.top()))
                }
                _ => None,
            })
            .filter(|(text, _)| text.ends_with(".txt"))
            .collect();
        let widgets = ctx.viewport(|viewport| {
            let layers = viewport.prev_pass.widgets.layers();
            layers.map(|(_, widgets)| widgets.len()).sum()
        });
        Drawn {
            names,
            height: content.height(),
            widgets,
        }
    }

    #[test]
    fn a_full_card_header_fits_the_narrowest_sidebar() {
        let agent = |address: &str| -> Terminal {
            let terminal: Terminal = serde_json::from_value(serde_json::json!({
                "address": address, "cwd": "/app", "state": "live", "argv": ["claude"],
            }))
            .unwrap();
            Terminal {
                inferred: Some(AgentState::Working),
                ..terminal
            }
        };
        let agents = [agent("t1"), agent("t2")];
        let mut repo = repo_with_changes(40);
        repo.entry.name = "a-repository-with-a-long-name".to_owned();
        repo.entry.status.ahead = 12;
        repo.entry.status.behind = 130;
        let ctx = Context::default();
        theme::apply_theme(&ctx);
        let mut needed = 0.0;
        for _ in 0..2 {
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(50.0, 400.0))),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                let header = ui.vertical(|ui| {
                    show_repo_card_header(ui, &mut repo, &agents, &mut Vec::new());
                });
                needed = header.response.rect.width();
            });
            output.textures_delta.clear();
        }
        // The panel's and the card's margins and borders, and the scroll bar.
        let around = 2.0 * 10.0 + 2.0 * 9.0 + 8.0 + 6.0;
        assert!(
            needed + around <= MIN_SIDEBAR_WIDTH,
            "the header needs {needed}"
        );
    }

    #[test]
    fn a_long_change_list_draws_only_the_visible_rows_in_their_place() {
        let all = draw_changes(200, 20_000.0, 0.0);
        assert_eq!(all.names.len(), 600);

        for offset in [0.0, 3_000.0, 7_000.0] {
            let visible = draw_changes(200, 500.0, offset);
            assert!((visible.height - all.height).abs() < 1.0);
            assert!(visible.names.len() > 15);
            assert!(visible.widgets < all.widgets / 10);
            for (name, y) in visible.names {
                assert!((y - all.names[&name]).abs() < 1.0, "{name} moved");
            }
        }
    }
}
