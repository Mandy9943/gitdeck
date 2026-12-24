use std::path::{Path, PathBuf};

use egui::epaint::CubicBezierShape;
use egui::{
    Align, Color32, ComboBox, CornerRadius, CursorIcon, Frame, Label, Layout, Margin, Rect,
    RichText, ScrollArea, Sense, Stroke, TextEdit, Ui, pos2, vec2,
};

use crate::git::{CommitNode, DiffSource, GitRef, RefKind};
use crate::theme;
use crate::ui::icons::{self, Glyph};
use crate::ui::{CommitFilesState, RepoUiState, UiCommand, file_location_menu, section_label};

const LANE_SPACING: f32 = 12.0;
const ROW_HEIGHT: f32 = 24.0;
const MAX_REF_PILLS: usize = 3;

pub fn show_history_dock(
    ui: &mut Ui,
    repos: &mut [RepoUiState],
    active_repo_root: Option<&Path>,
    open: &mut bool,
    height: &mut f32,
    commands: &mut Vec<UiCommand>,
) {
    let frame = Frame::NONE
        .fill(theme::BG_SIDEBAR)
        .inner_margin(Margin::symmetric(10, 6))
        .stroke(Stroke::new(1.0, theme::BORDER));

    // Separate ids: a shared one would restore the collapsed height when the dock reopens.
    let panel = if *open {
        egui::Panel::bottom("history_dock")
            .resizable(true)
            .default_size(*height)
            .size_range(120.0..=600.0)
    } else {
        egui::Panel::bottom("history_dock_collapsed")
            .resizable(false)
            .exact_size(32.0)
    };

    let was_open = *open;
    let resp = panel.frame(frame).show(ui, |ui| {
        // Short content (loading, empty history) must not shrink the resizable dock.
        ui.set_min_height(ui.available_height());
        show_graph_section(ui, repos, active_repo_root, open, commands);
    });
    if was_open {
        *height = resp.response.rect.height().clamp(120.0, 600.0);
    }
}

fn show_graph_section(
    ui: &mut Ui,
    repos: &mut [RepoUiState],
    active_repo_root: Option<&Path>,
    open: &mut bool,
    commands: &mut Vec<UiCommand>,
) {
    let repos_empty = repos.is_empty();
    let enabled_repos: Vec<(PathBuf, String)> = repos
        .iter()
        .filter(|r| r.entry.enabled)
        .map(|r| (r.entry.root.clone(), r.entry.name.clone()))
        .collect();

    let selected_root = active_repo_root
        .filter(|r| enabled_repos.iter().any(|(p, _)| p.as_path() == *r))
        .map(Path::to_path_buf)
        .or_else(|| enabled_repos.first().map(|(p, _)| p.clone()));
    let mut selected_repo = selected_root
        .as_ref()
        .and_then(|root| repos.iter_mut().find(|r| &r.entry.root == root));

    ui.horizontal(|ui| {
        let arrow = if *open {
            Glyph::ChevronDown
        } else {
            Glyph::ChevronRight
        };
        if icons::glyph_button(
            ui,
            arrow,
            vec2(18.0, 18.0),
            theme::TEXT_MUTED,
            "Toggle History",
        )
        .clicked()
        {
            *open = !*open;
        }
        ui.label(section_label("HISTORY"));

        if !*open {
            return;
        }
        let Some(repo) = selected_repo.as_deref_mut() else {
            return;
        };
        let repo_root = repo.entry.root.clone();

        let mut chosen = repo_root.clone();
        ComboBox::from_id_salt("graph_repo_select")
            .selected_text(RichText::new(&repo.entry.name).small())
            .width(180.0)
            .show_ui(ui, |ui| {
                for (path, name) in &enabled_repos {
                    ui.selectable_value(&mut chosen, path.clone(), name);
                }
            });
        if chosen != repo_root {
            commands.push(UiCommand::SelectActiveRepo(chosen));
        }

        let mut all_branches = repo.graph.all_branches;
        if ui
            .checkbox(&mut all_branches, RichText::new("all branches").small())
            .on_hover_text("Show commits from all branches (--all)")
            .changed()
        {
            commands.push(UiCommand::ToggleAllBranches {
                repo_root: repo_root.clone(),
                all_branches,
            });
        }

        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if icons::glyph_button(
                ui,
                Glyph::Close,
                vec2(18.0, 18.0),
                theme::TEXT_MUTED,
                "Hide History (ctrl+h)",
            )
            .clicked()
            {
                commands.push(UiCommand::ToggleHistory);
            }
            if ui
                .add_enabled(
                    !repo.graph.loading && repo.graph.has_more,
                    egui::Button::new(RichText::new("+200").small()),
                )
                .on_hover_text("Load 200 older commits")
                .clicked()
            {
                commands.push(UiCommand::LoadLog {
                    repo_root,
                    append: true,
                });
            }
            ui.add(
                TextEdit::singleline(&mut repo.graph.search)
                    .desired_width(ui.available_width().min(280.0))
                    .hint_text("Search commits, author, hash..."),
            );
        });
    });

    if !*open {
        return;
    }
    let (Some(repo), Some(selected_root)) = (selected_repo, selected_root) else {
        ui.label(
            RichText::new(if repos_empty {
                "No repositories in this workspace."
            } else {
                "Enable a repository to inspect its history."
            })
            .small()
            .color(theme::TEXT_MUTED),
        );
        return;
    };

    if let Some(err) = &repo.graph.error {
        ui.label(RichText::new(err).small().color(theme::STATUS_ERROR));
    }

    if repo.graph.loading && repo.graph.commits.is_empty() {
        ui.label(
            RichText::new("Loading commit graph...")
                .small()
                .color(theme::TEXT_MUTED),
        );
        return;
    }

    if repo.graph.commits.is_empty() {
        ui.label(
            RichText::new("No commits yet.")
                .small()
                .color(theme::TEXT_MUTED),
        );
        return;
    }

    let needle = repo.graph.search.trim().to_ascii_lowercase();
    let max_lanes = repo
        .graph
        .commits
        .iter()
        .map(|c| {
            let mut m = c.lane + 1;
            for seg in &c.active_lanes {
                m = m.max(seg.lane + 1);
            }
            for e in &c.connections {
                m = m.max(e.from_lane + 1).max(e.to_lane + 1);
            }
            m
        })
        .max()
        .unwrap_or(1)
        .min(8);
    let graph_col_w = (max_lanes as f32 * LANE_SPACING + 12.0).max(24.0);

    ScrollArea::vertical()
        .id_salt(("graph_scroll", &selected_root))
        .max_width(ui.available_width())
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;

            for commit in &repo.graph.commits {
                if !needle.is_empty()
                    && !commit.subject.to_ascii_lowercase().contains(&needle)
                    && !commit.author.to_ascii_lowercase().contains(&needle)
                    && !commit.short_hash.to_ascii_lowercase().contains(&needle)
                {
                    continue;
                }

                let is_expanded =
                    repo.graph.expanded_commit.as_deref() == Some(commit.hash.as_str());
                let row_w = ui.available_width();
                let (row_rect, row_resp) =
                    ui.allocate_exact_size(vec2(row_w, ROW_HEIGHT), Sense::click());
                let row_resp = row_resp.on_hover_cursor(CursorIcon::PointingHand);

                if ui.is_rect_visible(row_rect) {
                    if is_expanded {
                        ui.painter()
                            .rect_filled(row_rect, CornerRadius::ZERO, theme::BG_SELECTION);
                    } else if row_resp.hovered() {
                        ui.painter()
                            .rect_filled(row_rect, CornerRadius::ZERO, theme::BG_HOVER);
                    }

                    // Draw swimlanes only when not filtering (filtered rows aren't contiguous)
                    let graph_rect =
                        Rect::from_min_size(row_rect.min, vec2(graph_col_w, row_rect.height()));
                    if needle.is_empty() {
                        let clipped = ui.painter().with_clip_rect(graph_rect);
                        paint_commit_lanes(&clipped, graph_rect, commit);
                    } else {
                        let dot_pos = pos2(graph_rect.left() + 10.0, graph_rect.center().y);
                        ui.painter().circle_filled(
                            dot_pos,
                            3.5,
                            theme::lane_color(commit.color_idx),
                        );
                    }

                    let content_rect = Rect::from_min_max(
                        pos2(
                            row_rect.left() + if needle.is_empty() { graph_col_w } else { 22.0 },
                            row_rect.top(),
                        ),
                        pos2(row_rect.right() - 4.0, row_rect.bottom()),
                    );
                    ui.scope_builder(egui::UiBuilder::new().max_rect(content_rect), |ui| {
                        ui.horizontal_centered(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;

                            ui.label(
                                RichText::new(&commit.short_hash)
                                    .size(11.0)
                                    .color(theme::TEXT_MUTED),
                            );
                            for git_ref in commit.refs.iter().take(MAX_REF_PILLS) {
                                paint_ref_pill(ui, git_ref);
                            }

                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(
                                    RichText::new(&commit.date_relative)
                                        .size(10.5)
                                        .color(theme::TEXT_MUTED),
                                );
                                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                    ui.add(
                                        Label::new(
                                            RichText::new(&commit.subject).size(12.0).color(
                                                if is_expanded {
                                                    theme::TEXT_BRIGHT
                                                } else {
                                                    theme::TEXT_PRIMARY
                                                },
                                            ),
                                        )
                                        .truncate(),
                                    );
                                });
                            });
                        });
                    });
                }

                if row_resp.clicked() {
                    commands.push(UiCommand::ToggleCommitExpand {
                        repo_root: selected_root.clone(),
                        hash: commit.hash.clone(),
                    });
                }

                row_resp.on_hover_ui(|ui| {
                    ui.label(&commit.subject);
                    if !commit.refs.is_empty() {
                        let ref_names: Vec<&str> =
                            commit.refs.iter().map(|r| r.name.as_str()).collect();
                        ui.label(
                            RichText::new(ref_names.join(", "))
                                .small()
                                .color(theme::STATUS_ADDED),
                        );
                    }
                    ui.label(
                        RichText::new(format!(
                            "{} · {} · {}",
                            commit.short_hash, commit.author, commit.date_iso
                        ))
                        .small()
                        .color(theme::TEXT_MUTED),
                    );
                });

                if is_expanded {
                    Frame::NONE
                        .fill(theme::BG_EDITOR)
                        .inner_margin(Margin::symmetric(10, 6))
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new(format!(
                                    "{} · {} · {}",
                                    commit.short_hash, commit.author, commit.date_iso
                                ))
                                .size(11.0)
                                .color(theme::TEXT_MUTED),
                            );
                            ui.add_space(3.0);

                            match repo.graph.commit_files.get(&commit.hash) {
                                None | Some(CommitFilesState::Loading) => {
                                    ui.label(
                                        RichText::new("Loading changed files...")
                                            .small()
                                            .color(theme::TEXT_MUTED),
                                    );
                                }
                                Some(CommitFilesState::Error(e)) => {
                                    ui.label(RichText::new(e).small().color(theme::STATUS_ERROR));
                                }
                                Some(CommitFilesState::Loaded(files)) => {
                                    if files.is_empty() {
                                        ui.label(
                                            RichText::new("(No changed files)")
                                                .small()
                                                .color(theme::TEXT_MUTED),
                                        );
                                    } else {
                                        for f in files {
                                            let (file_name, parent_dir) =
                                                icons::short_file_dir(&f.path);
                                            let status_color = theme::change_color(f.status);
                                            let row_resp = ui
                                                .horizontal(|ui| {
                                                    icons::paint_file_icon(ui, &f.path);
                                                    let resp = ui
                                                        .add(
                                                            Label::new(
                                                                RichText::new(file_name)
                                                                    .size(12.0)
                                                                    .color(theme::TEXT_BRIGHT),
                                                            )
                                                            .sense(Sense::click()),
                                                        )
                                                        .on_hover_cursor(CursorIcon::PointingHand);
                                                    if let Some(dir) = parent_dir {
                                                        ui.add(
                                                            Label::new(
                                                                RichText::new(dir)
                                                                    .size(11.0)
                                                                    .color(theme::TEXT_MUTED),
                                                            )
                                                            .truncate(),
                                                        );
                                                    }
                                                    ui.with_layout(
                                                        Layout::right_to_left(Align::Center),
                                                        |ui| {
                                                            ui.label(
                                                                RichText::new(
                                                                    f.status.short_code(),
                                                                )
                                                                .monospace()
                                                                .size(11.0)
                                                                .color(status_color),
                                                            );
                                                        },
                                                    );
                                                    resp
                                                })
                                                .inner;

                                            if row_resp.clicked() {
                                                commands.push(UiCommand::OpenDiff {
                                                    repo_root: selected_root.clone(),
                                                    repo_name: repo.entry.name.clone(),
                                                    source: DiffSource::CommitFile {
                                                        hash: commit.hash.clone(),
                                                        parent_hash: commit
                                                            .parents
                                                            .first()
                                                            .cloned(),
                                                        path: f.path.clone(),
                                                        orig_path: f.orig_path.clone(),
                                                    },
                                                    force_large: false,
                                                    start_in_edit: false,
                                                });
                                            }
                                            row_resp.context_menu(|ui| {
                                                file_location_menu(
                                                    ui,
                                                    &selected_root,
                                                    &f.path,
                                                    false,
                                                    commands,
                                                );
                                            });
                                        }
                                    }
                                }
                            }
                        });
                }
            }
        });
}

fn paint_ref_pill(ui: &mut Ui, git_ref: &GitRef) {
    let color = theme::ref_color(&git_ref.kind);
    let is_head = git_ref.kind == RefKind::Head;
    let (fill, stroke, text) = if is_head {
        (theme::ACCENT, Stroke::NONE, theme::ON_ACCENT)
    } else {
        (
            Color32::TRANSPARENT,
            Stroke::new(1.0, color.gamma_multiply(0.55)),
            color,
        )
    };
    Frame::NONE
        .fill(fill)
        .stroke(stroke)
        .corner_radius(CornerRadius::same(3))
        .inner_margin(Margin::symmetric(5, 0))
        .show(ui, |ui| {
            let mut label = RichText::new(truncate_ref_name(&git_ref.name, 40))
                .size(10.5)
                .color(text);
            if is_head {
                label = label.strong();
            }
            ui.label(label);
        });
}

fn truncate_ref_name(name: &str, max_chars: usize) -> String {
    let mut chars = name.chars();
    let collected: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{collected}…")
    } else {
        collected
    }
}

fn lane_x(left: f32, lane: usize) -> f32 {
    left + 8.0 + (lane as f32) * LANE_SPACING
}

fn paint_commit_lanes(painter: &egui::Painter, rect: egui::Rect, commit: &CommitNode) {
    let y_top = rect.top();
    let y_mid = rect.center().y;
    let y_bot = rect.bottom();

    for seg in &commit.active_lanes {
        let x = lane_x(rect.left(), seg.lane);
        painter.line_segment(
            [pos2(x, y_top), pos2(x, y_bot)],
            Stroke::new(1.8, theme::lane_color(seg.color_idx)),
        );
    }

    for edge in &commit.incoming_edges {
        let x1 = lane_x(rect.left(), edge.from_lane);
        let x2 = lane_x(rect.left(), edge.to_lane);
        let stroke = Stroke::new(1.8, theme::lane_color(edge.color_idx));
        if edge.from_lane == edge.to_lane {
            painter.line_segment([pos2(x1, y_top), pos2(x2, y_mid)], stroke);
        } else {
            let curve = CubicBezierShape::from_points_stroke(
                [
                    pos2(x1, y_top),
                    pos2(x1, y_mid - 2.0),
                    pos2(x2, y_top + 2.0),
                    pos2(x2, y_mid),
                ],
                false,
                Color32::TRANSPARENT,
                stroke,
            );
            painter.add(curve);
        }
    }

    for edge in &commit.connections {
        let x1 = lane_x(rect.left(), edge.from_lane);
        let x2 = lane_x(rect.left(), edge.to_lane);
        let stroke = Stroke::new(1.8, theme::lane_color(edge.color_idx));
        if edge.from_lane == edge.to_lane {
            painter.line_segment([pos2(x1, y_mid), pos2(x2, y_bot)], stroke);
        } else {
            let curve = CubicBezierShape::from_points_stroke(
                [
                    pos2(x1, y_mid),
                    pos2(x1, y_bot - 2.0),
                    pos2(x2, y_mid + 2.0),
                    pos2(x2, y_bot),
                ],
                false,
                Color32::TRANSPARENT,
                stroke,
            );
            painter.add(curve);
        }
    }

    let node_x = lane_x(rect.left(), commit.lane);
    let node_pos = pos2(node_x, y_mid);
    let color = theme::lane_color(commit.color_idx);
    if commit.is_head {
        painter.circle_filled(node_pos, 5.0, theme::BG_SIDEBAR);
        painter.circle_stroke(node_pos, 5.0, Stroke::new(2.0, color));
    } else {
        painter.circle_filled(node_pos, 3.6, color);
        painter.circle_stroke(node_pos, 3.6, Stroke::new(1.0, theme::BG_SIDEBAR));
    }
}
