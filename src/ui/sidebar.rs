use std::collections::HashSet;
use std::path::Path;

use egui::{
    Align, Color32, CornerRadius, CursorIcon, Frame, Key, Label, Layout, Margin, Modifiers,
    Response, RichText, ScrollArea, Sense, Stroke, TextEdit, Ui, vec2,
};

use crate::git::worktree::{TreeRoot, join_rel};
use crate::git::{ChangeKind, DiffSource, FileChange};
use crate::theme;
use crate::ui::icons::{self, Glyph};
use crate::ui::{
    DirListing, FileTreeState, RepoUiState, UiCommand, file_location_menu, section_label,
};
use crate::worker::GitActionKind;

/// Rows drawn per directory. The tree is not virtualized, so a huge folder
/// (`node_modules`) would otherwise be laid out in full on every frame.
const MAX_TREE_ROWS_PER_DIR: usize = 300;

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
    commands: &mut Vec<UiCommand>,
) {
    let frame = Frame::NONE
        .fill(theme::BG_SIDEBAR)
        .inner_margin(Margin::symmetric(10, 8))
        .stroke(Stroke::new(1.0, theme::BORDER));

    let resp = egui::Panel::left("sidebar")
        .resizable(true)
        .default_size(*sidebar_width)
        .size_range(240.0..=680.0)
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
                            show_repo_card(ui, repo, is_active, commands);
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
            show_repo_card_header(ui, repo, commands);

            if let Some(err) = &repo.entry.error {
                ui.label(RichText::new(err).small().color(theme::STATUS_ERROR));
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

fn show_repo_card_header(ui: &mut Ui, repo: &mut RepoUiState, commands: &mut Vec<UiCommand>) {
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
            if icons::glyph_button(ui, Glyph::Folder, vec2(18.0, 18.0), tree_color, tree_tooltip)
                .clicked()
            {
                commands.push(UiCommand::ToggleFileTree(repo_root.clone()));
            }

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

    ui.add(
        Label::new(
            RichText::new(&status.branch)
                .size(11.0)
                .color(theme::TEXT_MUTED),
        )
        .truncate(),
    );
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
        for change in &status.staged {
            show_change_row(ui, &repo_root, &repo_name, change, true, commands);
        }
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
            });
        });
        let working = status
            .conflicted
            .iter()
            .chain(&status.unstaged)
            .chain(&status.untracked);
        for change in working {
            show_change_row(ui, &repo_root, &repo_name, change, false, commands);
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

    let ctrl_enter = msg_resp.has_focus()
        && ui.input(|i| {
            i.modifiers.matches_logically(Modifiers::COMMAND) && i.key_pressed(Key::Enter)
        });

    let has_message = !repo.commit_message.trim().is_empty();
    let can_commit = !repo.action_busy && staged_count > 0 && has_message;

    let btn_label = if repo.action_busy {
        "Working...".to_owned()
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
            action: GitActionKind::Commit(repo.commit_message.clone()),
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
    tree_header(ui, "FILES", "Create a file in the repository root", &tree, commands);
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
        tree_note(ui, indent, &format!("{hidden} more not shown"), theme::TEXT_MUTED);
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
        let arrow_resp =
            icons::glyph_button(ui, arrow, vec2(16.0, 16.0), theme::TEXT_MUTED, "Expand/Collapse");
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

fn show_change_row(
    ui: &mut Ui,
    repo_root: &Path,
    repo_name: &str,
    change: &FileChange,
    staged: bool,
    commands: &mut Vec<UiCommand>,
) {
    let (file_name, parent_dir) = icons::short_file_dir(&change.path);
    let status_color = theme::change_color(change.status);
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
            let dir_resp = ui.add(
                Label::new(
                    RichText::new(dir)
                        .size(11.0)
                        .color(theme::TEXT_MUTED),
                )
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
                        action: GitActionKind::UnstageFile(change.path.clone()),
                    });
                }
            } else {
                if icons::glyph_button(
                    ui,
                    Glyph::Plus,
                    vec2(18.0, 18.0),
                    theme::STATUS_ADDED,
                    "Stage file",
                )
                .clicked()
                {
                    commands.push(UiCommand::RunAction {
                        repo_root: repo_root.to_path_buf(),
                        action: GitActionKind::StageFile(change.path.clone()),
                    });
                }
                if icons::glyph_button(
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
