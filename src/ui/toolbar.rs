use std::path::{Path, PathBuf};

use egui::{
    Align, Frame, Key, Layout, Margin, Popup, PopupCloseBehavior, RichText, Stroke, TextEdit, Ui,
    vec2,
};

use crate::theme;
use crate::ui::icons::{self, Glyph};
use crate::ui::{RepoUiState, UiCommand};
use crate::worker::GitActionKind;

#[allow(clippy::too_many_arguments)]
pub fn show_toolbar(
    ui: &mut Ui,
    workspace: Option<&Path>,
    workspace_input: &mut String,
    recent_workspaces: &[PathBuf],
    repos: &[RepoUiState],
    active_repo_root: Option<&Path>,
    branch_filter: &mut String,
    font_size: f32,
    discovering: bool,
    fetching_all: bool,
    sidebar_visible: bool,
    commands: &mut Vec<UiCommand>,
) {
    let frame = Frame::NONE
        .fill(theme::BG_HEADER)
        .inner_margin(Margin::symmetric(8, 5))
        .stroke(Stroke::new(1.0, theme::BORDER));

    egui::Panel::top("toolbar").frame(frame).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;

            let sidebar_color = if sidebar_visible {
                theme::ACCENT
            } else {
                theme::TEXT_MUTED
            };
            let tooltip = "Show or hide the sidebar (Ctrl+Shift+B)";
            let size = vec2(18.0, 18.0);
            if icons::glyph_button(ui, Glyph::Sidebar, size, sidebar_color, tooltip).clicked() {
                commands.push(UiCommand::ToggleSidebar);
            }
            ui.scope(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                ui.label(RichText::new("git").strong().color(theme::TEXT_BRIGHT));
                ui.label(RichText::new("deck").strong().color(theme::ACCENT));
            });

            if ui
                .button("Open Folder")
                .on_hover_text("Select a workspace or parent directory with repos")
                .clicked()
            {
                commands.push(UiCommand::PickFolder);
            }

            // Workspace selector popup
            let ws_label = workspace
                .and_then(|p| p.file_name().and_then(|n| n.to_str()))
                .map(str::to_owned)
                .unwrap_or_else(|| "Select Workspace...".to_owned());

            let ws_btn = ui
                .button(RichText::new(ws_label).color(theme::TEXT_BRIGHT))
                .on_hover_text(
                    workspace
                        .map(|p| p.display().to_string())
                        .unwrap_or_else(|| "Choose or type a workspace path".to_owned()),
                );

            if ws_btn.clicked()
                && let Some(ws) = workspace
            {
                *workspace_input = ws.display().to_string();
            }

            Popup::menu(&ws_btn)
                .width(420.0)
                .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
                .show(|ui| {
                    ui.label(
                        RichText::new("Open path directly:")
                            .small()
                            .color(theme::TEXT_MUTED),
                    );
                    ui.horizontal(|ui| {
                        let resp = ui.add(
                            TextEdit::singleline(workspace_input)
                                .desired_width(340.0)
                                .hint_text("~/projects/..."),
                        );
                        let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                        if (ui.button("Go").clicked() || enter)
                            && !workspace_input.trim().is_empty()
                        {
                            commands.push(UiCommand::OpenWorkspace(PathBuf::from(
                                workspace_input.trim(),
                            )));
                            Popup::close_all(ui.ctx());
                        }
                    });

                    if !recent_workspaces.is_empty() {
                        ui.separator();
                        ui.label(
                            RichText::new("Recent workspaces")
                                .small()
                                .color(theme::TEXT_MUTED),
                        );
                        for recent in recent_workspaces {
                            let label = recent.display().to_string();
                            let is_cur = workspace == Some(recent.as_path());
                            if ui.selectable_label(is_cur, &label).clicked() {
                                commands.push(UiCommand::OpenWorkspace(recent.clone()));
                                Popup::close_all(ui.ctx());
                            }
                        }
                    }
                });

            if icons::glyph_button(
                ui,
                Glyph::Refresh,
                vec2(24.0, 22.0),
                theme::TEXT_PRIMARY,
                "Refresh all repositories (Ctrl+R)",
            )
            .clicked()
            {
                commands.push(UiCommand::RefreshAll);
            }
            let fetch_label = if fetching_all {
                "Fetching..."
            } else {
                "Fetch all"
            };
            if ui
                .add_enabled(!fetching_all, egui::Button::new(fetch_label))
                .on_hover_text("git fetch --all --prune in every enabled repository")
                .clicked()
            {
                commands.push(UiCommand::FetchAll);
            }

            ui.separator();

            // Active repository branch dropdown + Fetch / Pull / Push
            let active_repo =
                active_repo_root.and_then(|root| repos.iter().find(|r| r.entry.root == root));

            if let Some(repo) = active_repo {
                ui.label(RichText::new("›").color(theme::TEXT_MUTED));
                ui.label(
                    RichText::new(&repo.entry.name)
                        .strong()
                        .color(theme::TEXT_BRIGHT),
                );
                let branch_name = if repo.entry.status.branch.is_empty() {
                    "HEAD"
                } else {
                    &repo.entry.status.branch
                };
                let branch_color = if repo.entry.status.detached {
                    theme::STATUS_MODIFIED
                } else {
                    theme::ACCENT
                };
                let (glyph_rect, _) =
                    ui.allocate_exact_size(egui::vec2(14.0, 14.0), egui::Sense::hover());
                icons::paint_glyph(ui.painter(), glyph_rect, Glyph::Branch, branch_color);
                let branch_btn = ui
                    .add(
                        egui::Button::new(
                            RichText::new(branch_name)
                                .monospace()
                                .strong()
                                .color(branch_color),
                        )
                        .fill(theme::BG_SELECTION)
                        .stroke(Stroke::new(1.0, branch_color.gamma_multiply(0.6))),
                    )
                    .on_hover_text("Switch branch or create new branch");

                if branch_btn.clicked() {
                    branch_filter.clear();
                    commands.push(UiCommand::OpenBranchDropdown(repo.entry.root.clone()));
                }

                Popup::menu(&branch_btn)
                    .width(300.0)
                    .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
                    .show(|ui| {
                        ui.horizontal(|ui| {
                            ui.add(
                                TextEdit::singleline(branch_filter)
                                    .desired_width(190.0)
                                    .hint_text("Filter branches..."),
                            );
                            if ui.button("+ New").clicked() {
                                commands.push(UiCommand::OpenCreateBranchModal(
                                    repo.entry.root.clone(),
                                ));
                                Popup::close_all(ui.ctx());
                            }
                        });
                        ui.separator();

                        if repo.branches_loading && repo.branches.is_empty() {
                            ui.label(RichText::new("Loading branches...").color(theme::TEXT_MUTED));
                        } else {
                            let needle = branch_filter.trim().to_ascii_lowercase();
                            egui::ScrollArea::vertical()
                                .max_height(280.0)
                                .show(ui, |ui| {
                                    for br in &repo.branches {
                                        if !needle.is_empty()
                                            && !br.name.to_ascii_lowercase().contains(&needle)
                                        {
                                            continue;
                                        }
                                        let tag = if br.is_remote { "remote" } else { "local" };
                                        let label = if br.is_current {
                                            format!("* {}  ({tag})", br.name)
                                        } else {
                                            format!("  {}  ({tag})", br.name)
                                        };
                                        if ui.selectable_label(br.is_current, label).clicked()
                                            && !br.is_current
                                        {
                                            commands.push(UiCommand::RunAction {
                                                repo_root: repo.entry.root.clone(),
                                                action: GitActionKind::SwitchBranch {
                                                    name: br.name.clone(),
                                                    is_remote: br.is_remote,
                                                },
                                            });
                                            Popup::close_all(ui.ctx());
                                        }
                                    }
                                });
                        }
                    });

                if ui
                    .button("Fetch")
                    .on_hover_text("git fetch --all --prune")
                    .clicked()
                {
                    commands.push(UiCommand::RunAction {
                        repo_root: repo.entry.root.clone(),
                        action: GitActionKind::Fetch,
                    });
                }
                let pull_label = if repo.entry.status.behind > 0 {
                    format!("Pull ↓{}", repo.entry.status.behind)
                } else {
                    "Pull".to_owned()
                };
                if ui.button(pull_label).on_hover_text("git pull").clicked() {
                    commands.push(UiCommand::RunAction {
                        repo_root: repo.entry.root.clone(),
                        action: GitActionKind::Pull,
                    });
                }
                let ahead = repo.entry.status.ahead;
                let push_btn = if ahead > 0 {
                    egui::Button::new(
                        RichText::new(format!("Push ↑{ahead}"))
                            .strong()
                            .color(theme::ON_ACCENT),
                    )
                    .fill(theme::ACCENT)
                } else {
                    egui::Button::new("Push")
                };
                if ui
                    .add(push_btn)
                    .on_hover_text("git push (auto -u if no upstream)")
                    .clicked()
                {
                    commands.push(UiCommand::RunAction {
                        repo_root: repo.entry.root.clone(),
                        action: GitActionKind::Push,
                    });
                }
            }

            // Right-aligned view controls + summary badge
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let enabled_repos: Vec<&RepoUiState> =
                    repos.iter().filter(|r| r.entry.enabled).collect();
                let total_changes: usize = enabled_repos
                    .iter()
                    .map(|r| r.entry.status.total_changes())
                    .sum();

                let summary = if discovering {
                    "Scanning...".to_owned()
                } else {
                    format!("{} repos · {} changes", enabled_repos.len(), total_changes)
                };
                ui.label(RichText::new(summary).small().color(theme::TEXT_MUTED));

                if ui
                    .button("A+")
                    .on_hover_text("Increase code font size")
                    .clicked()
                {
                    commands.push(UiCommand::AdjustFontSize(1.0));
                }
                ui.label(
                    RichText::new(format!("{:.0}px", font_size))
                        .small()
                        .color(theme::TEXT_MUTED),
                );
                if ui
                    .button("A-")
                    .on_hover_text("Decrease code font size")
                    .clicked()
                {
                    commands.push(UiCommand::AdjustFontSize(-1.0));
                }
            });
        });
    });
}
