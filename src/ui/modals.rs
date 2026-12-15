use std::path::{Path, PathBuf};

use egui::{Color32, Context, Id, Key, Modal, RichText, ScrollArea, TextEdit, Ui, vec2};

use gitdeck::dictation::model::{DownloadProgress, models_root};

use crate::git::ChangeKind;
use crate::git::hunk::HunkAction;
use crate::git::worktree::{TreeRoot, join_rel};
use crate::theme;
use crate::ui::palette::show_palette;
use crate::ui::{ModalState, UiCommand};
use crate::worker::GitActionKind;

const FOCUS_PROGRAM: &str = "new_agent_focus_program";

/// The next New Agent dialog puts the cursor in Program, even if a terminal had it,
/// so Enter launches it.
pub fn focus_new_agent_program(ctx: &egui::Context) {
    ctx.data_mut(|d| d.insert_temp(Id::unique(FOCUS_PROGRAM), true));
}

pub fn show_modals(ctx: &Context, modal: &mut Option<ModalState>, commands: &mut Vec<UiCommand>) {
    let Some(state) = modal.as_mut() else {
        return;
    };

    let mut close = false;
    let esc = ctx.input(|i| i.key_pressed(Key::Escape));

    match state {
        ModalState::Palette(palette) => close = show_palette(ctx, palette, commands),
        ModalState::DictationModel { address, progress } => {
            let address = address.clone();
            let downloading = matches!(
                progress,
                Some(DownloadProgress::Bytes { .. } | DownloadProgress::Verifying)
            );
            let resp =
                Modal::new(Id::unique("dictation_model_modal")).show(ctx, |ui| {
                    ui.set_min_width(420.0);
                    ui.label(
                        RichText::new("Download the voice model")
                            .strong()
                            .size(15.0)
                            .color(theme::TEXT_BRIGHT),
                    );
                    ui.add_space(6.0);
                    let place = models_root()
                        .map(|p| p.display().to_string())
                        .unwrap_or_else(|| "your data folder".to_owned());
                    ui.label(
                        RichText::new(format!(
                            "Dictation transcribes on this computer; nothing you say leaves it. \
                         It needs a speech model: about 490 MB to download (640 MB on disk), \
                         once, from github.com/k2-fsa/sherpa-onnx, kept in {place}."
                        ))
                        .color(theme::TEXT_PRIMARY),
                    );
                    ui.add_space(10.0);
                    match progress {
                        Some(DownloadProgress::Bytes { done, total }) => {
                            let mb = |b: &u64| *b as f32 / 1_000_000.0;
                            ui.add(
                                egui::ProgressBar::new(mb(done) / mb(total).max(1.0))
                                    .text(format!("{:.0} / {:.0} MB", mb(done), mb(total))),
                            );
                        }
                        Some(DownloadProgress::Verifying) => {
                            ui.label(RichText::new("Checking the files…").color(theme::TEXT_MUTED));
                        }
                        Some(DownloadProgress::Failed(err)) => {
                            ui.label(RichText::new(err.as_str()).color(theme::STATUS_DELETED));
                        }
                        None | Some(DownloadProgress::Done(_)) => {}
                    }
                    if !downloading {
                        ui.add_space(12.0);
                        ui.horizontal(|ui| {
                            if ui.button("Cancel").clicked() {
                                close = true;
                            }
                            let label = if progress.is_some() {
                                "Retry"
                            } else {
                                "Download"
                            };
                            if ui
                                .add(
                                    egui::Button::new(RichText::new(label).color(theme::ON_ACCENT))
                                        .fill(theme::ACCENT),
                                )
                                .clicked()
                            {
                                commands.push(UiCommand::DownloadDictationModel(address.clone()));
                            }
                        });
                    }
                });
            if !downloading && (resp.backdrop_response.clicked() || esc) {
                close = true;
            }
        }
        ModalState::ConfirmDiscard {
            repo_root,
            change,
            is_dir,
            is_symlink,
        } => {
            let resp = Modal::new(Id::unique("confirm_discard_modal")).show(ctx, |ui| {
                ui.set_min_width(390.0);
                ui.label(
                    RichText::new("Discard Changes")
                        .strong()
                        .size(15.0)
                        .color(theme::TEXT_BRIGHT),
                );
                ui.add_space(6.0);
                let action_desc = if change.status == ChangeKind::Untracked {
                    if *is_symlink {
                        "This untracked symlink will be permanently removed (target is untouched):"
                    } else if *is_dir {
                        "This untracked directory and ALL files inside it will be permanently deleted:"
                    } else {
                        "This untracked file will be permanently deleted from disk:"
                    }
                } else {
                    "Working-tree changes in this file will be permanently discarded:"
                };
                ui.label(RichText::new(action_desc).color(theme::TEXT_PRIMARY));
                ui.add_space(4.0);
                ui.label(
                    RichText::new(&change.path)
                        .monospace()
                        .color(theme::STATUS_MODIFIED),
                );
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if ui.button("Cancel").clicked() {
                        close = true;
                    }
                    if ui
                        .add(
                            egui::Button::new(RichText::new("Discard").color(theme::ON_ACCENT))
                                .fill(theme::STATUS_DELETED),
                        )
                        .clicked()
                    {
                        commands.push(UiCommand::RunAction {
                            repo_root: repo_root.clone(),
                            action: GitActionKind::DiscardFile(change.clone()),
                        });
                        close = true;
                    }
                });
            });
            if resp.backdrop_response.clicked() || esc {
                close = true;
            }
        }
        ModalState::ConfirmDiscardHunk { repo_root, hunk } => {
            let discard = UiCommand::RunAction {
                repo_root: repo_root.clone(),
                action: GitActionKind::Hunk(HunkAction::Discard, hunk.clone()),
            };
            close = show_choice(
                ctx,
                "Discard Hunk",
                &format!(
                    "This change in \"{}\" will be permanently discarded.",
                    hunk.path
                ),
                [("Discard Hunk", theme::STATUS_DELETED, discard)],
                commands,
            );
        }
        ModalState::ConfirmResolve {
            repo_root,
            path,
            side,
            operation,
        } => {
            let resolve = UiCommand::RunAction {
                repo_root: repo_root.clone(),
                action: GitActionKind::ResolveConflict {
                    path: path.clone(),
                    side: *side,
                },
            };
            close = show_choice(
                ctx,
                "Resolve Conflict",
                &format!(
                    "\"{path}\" will be replaced by {}. Anything already merged by hand in it is lost.",
                    side.describe(*operation)
                ),
                [("Replace File", theme::STATUS_DELETED, resolve)],
                commands,
            );
        }
        ModalState::ConfirmAbort {
            repo_root,
            repo_name,
            operation,
        } => {
            let abort = UiCommand::RunAction {
                repo_root: repo_root.clone(),
                action: GitActionKind::AbortOperation(*operation),
            };
            close = show_choice(
                ctx,
                &format!("Abort {}", operation.command()),
                &format!(
                    "\"{repo_name}\" goes back to how it was before. Conflicts you already resolved are lost."
                ),
                [("Abort", theme::STATUS_DELETED, abort)],
                commands,
            );
        }
        ModalState::ConfirmOverwrite { tab_id, title } => {
            close = show_choice(
                ctx,
                "File Changed on Disk",
                &format!(
                    "\"{title}\" was changed or deleted by another program (an agent, for example) since you started editing. Which version do you want?"
                ),
                [
                    (
                        "Overwrite with Mine",
                        theme::STATUS_DELETED,
                        UiCommand::OverwriteFile(*tab_id),
                    ),
                    (
                        "Drop My Edits",
                        theme::STATUS_DELETED,
                        UiCommand::ReloadFromDisk(*tab_id),
                    ),
                ],
                commands,
            );
        }
        ModalState::ConfirmQuit { dirty_count } => {
            close = show_choice(
                ctx,
                "Unsaved Changes",
                &format!("{dirty_count} tab(s) have unsaved edits. Save them before quitting?"),
                [
                    (
                        "Discard & Quit",
                        theme::STATUS_DELETED,
                        UiCommand::QuitWithoutSaving,
                    ),
                    ("Save All & Quit", theme::ACCENT, UiCommand::SaveAllAndQuit),
                ],
                commands,
            );
        }
        ModalState::ConfirmCloseTab { tab_id, title } => {
            let id = *tab_id;
            let resp = Modal::new(Id::unique("confirm_close_tab_modal")).show(ctx, |ui| {
                ui.set_min_width(380.0);
                ui.label(
                    RichText::new("Unsaved Changes")
                        .strong()
                        .size(15.0)
                        .color(theme::TEXT_BRIGHT),
                );
                ui.add_space(6.0);
                ui.label(
                    RichText::new(format!("Save edits to \"{title}\" before closing?"))
                        .color(theme::TEXT_PRIMARY),
                );
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if ui.button("Cancel").clicked() {
                        close = true;
                    }
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("Discard Edits").color(theme::ON_ACCENT),
                            )
                            .fill(theme::STATUS_DELETED),
                        )
                        .clicked()
                    {
                        commands.push(UiCommand::ForceCloseTabIds(vec![id]));
                        close = true;
                    }
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("Save & Close").color(theme::ON_ACCENT),
                            )
                            .fill(theme::ACCENT),
                        )
                        .clicked()
                    {
                        commands.push(UiCommand::SaveAndCloseTabIds(vec![id]));
                        close = true;
                    }
                });
            });
            if resp.backdrop_response.clicked() || esc {
                close = true;
            }
        }
        ModalState::ConfirmCloseTabs { tab_ids } => {
            let ids = tab_ids.clone();
            let resp = Modal::new(Id::unique("confirm_close_tabs_modal")).show(ctx, |ui| {
                ui.set_min_width(400.0);
                ui.label(
                    RichText::new("Unsaved Changes")
                        .strong()
                        .size(15.0)
                        .color(theme::TEXT_BRIGHT),
                );
                ui.add_space(6.0);
                ui.label(
                    RichText::new(format!(
                        "{} tab(s) have unsaved edits. Save them before closing?",
                        ids.len()
                    ))
                    .color(theme::TEXT_PRIMARY),
                );
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if ui.button("Cancel").clicked() {
                        close = true;
                    }
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("Discard Edits").color(theme::ON_ACCENT),
                            )
                            .fill(theme::STATUS_DELETED),
                        )
                        .clicked()
                    {
                        commands.push(UiCommand::ForceCloseTabIds(ids.clone()));
                        close = true;
                    }
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("Save All & Close").color(theme::ON_ACCENT),
                            )
                            .fill(theme::ACCENT),
                        )
                        .clicked()
                    {
                        commands.push(UiCommand::SaveAndCloseTabIds(ids.clone()));
                        close = true;
                    }
                });
            });
            if resp.backdrop_response.clicked() || esc {
                close = true;
            }
        }
        ModalState::ConfirmCloseWorkspace {
            target,
            dirty_count,
        } => {
            let target_path = target.clone();
            let resp = Modal::new(Id::unique("confirm_close_ws_modal")).show(ctx, |ui| {
                ui.set_min_width(400.0);
                ui.label(
                    RichText::new("Unsaved Buffers in Workspace")
                        .strong()
                        .size(15.0)
                        .color(theme::TEXT_BRIGHT),
                );
                ui.add_space(6.0);
                ui.label(
                    RichText::new(format!(
                        "{dirty_count} open buffer(s) have unsaved changes. Save before switching?"
                    ))
                    .color(theme::TEXT_PRIMARY),
                );
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if ui.button("Cancel").clicked() {
                        close = true;
                    }
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("Discard & Switch").color(theme::ON_ACCENT),
                            )
                            .fill(theme::STATUS_DELETED),
                        )
                        .clicked()
                    {
                        commands.push(UiCommand::ForceOpenWorkspace(target_path.clone()));
                        close = true;
                    }
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("Save All & Switch").color(theme::ON_ACCENT),
                            )
                            .fill(theme::ACCENT),
                        )
                        .clicked()
                    {
                        commands.push(UiCommand::SaveAllAndOpenWorkspace(target_path.clone()));
                        close = true;
                    }
                });
            });
            if resp.backdrop_response.clicked() || esc {
                close = true;
            }
        }
        ModalState::CreateBranch {
            repo_root,
            name,
            base,
        } => {
            let resp = Modal::new(Id::unique("create_branch_modal")).show(ctx, |ui| {
                ui.set_min_width(360.0);
                ui.label(
                    RichText::new("Create & Switch Branch")
                        .strong()
                        .size(15.0)
                        .color(theme::TEXT_BRIGHT),
                );
                ui.add_space(8.0);
                ui.label(RichText::new("Branch name:").small());
                let name_resp = ui.add(
                    TextEdit::singleline(name)
                        .desired_width(340.0)
                        .hint_text("feat/my-branch"),
                );
                ui.add_space(6.0);
                ui.label(RichText::new("Base ref (optional, defaults to HEAD):").small());
                let base_resp = ui.add(
                    TextEdit::singleline(base)
                        .desired_width(340.0)
                        .hint_text("develop"),
                );
                ui.add_space(12.0);

                let valid = !name.trim().is_empty();
                let enter = (name_resp.lost_focus() || base_resp.lost_focus())
                    && ui.input(|i| i.key_pressed(Key::Enter));

                ui.horizontal(|ui| {
                    if ui.button("Cancel").clicked() {
                        close = true;
                    }
                    if ui
                        .add_enabled(
                            valid,
                            egui::Button::new(
                                RichText::new("Create Branch").color(theme::ON_ACCENT),
                            )
                            .fill(if valid {
                                theme::ACCENT
                            } else {
                                theme::BG_INPUT
                            }),
                        )
                        .clicked()
                        || (valid && enter)
                    {
                        let base_opt = {
                            let b = base.trim();
                            if b.is_empty() {
                                None
                            } else {
                                Some(b.to_owned())
                            }
                        };
                        commands.push(UiCommand::RunAction {
                            repo_root: repo_root.clone(),
                            action: GitActionKind::CreateBranch {
                                name: name.trim().to_owned(),
                                base: base_opt,
                            },
                        });
                        close = true;
                    }
                });
            });
            if resp.backdrop_response.clicked() || esc {
                close = true;
            }
        }
        ModalState::NewAgent {
            project,
            folder,
            program,
            task,
            global_prompt,
            project_prompt,
        } => {
            let resp = Modal::new(Id::unique("new_agent_modal")).show(ctx, |ui| {
                ui.set_min_width(420.0);
                ui.label(
                    RichText::new("New Herdr Agent")
                        .strong()
                        .size(15.0)
                        .color(theme::TEXT_BRIGHT),
                );
                ui.add_space(4.0);
                ui.label(RichText::new("Folder:").small());
                ui.add(TextEdit::singleline(folder).desired_width(400.0));
                let folder_path = PathBuf::from(folder.trim());
                let folder_ok = folder_path.is_dir();
                if !folder_ok {
                    ui.label(
                        RichText::new("Not an existing folder")
                            .small()
                            .color(theme::STATUS_ERROR),
                    );
                }
                ui.add_space(6.0);
                ui.label(RichText::new("Program:").small());
                let program_resp = ui.add(
                    TextEdit::singleline(program)
                        .desired_width(400.0)
                        .hint_text("claude"),
                );
                let focus_asked = ui
                    .ctx()
                    .data_mut(|d| d.remove_temp::<bool>(Id::unique(FOCUS_PROGRAM)))
                    .unwrap_or(false);
                if focus_asked || ui.memory(|m| m.focused().is_none()) {
                    program_resp.request_focus();
                }
                let enter = program_resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                ui.add_space(6.0);
                ui.label(RichText::new("First message (optional):").small());
                ui.add(
                    TextEdit::multiline(task)
                        .desired_width(400.0)
                        .desired_rows(3)
                        .hint_text("What should it work on?"),
                );
                ui.add_space(6.0);
                let copied = show_agent_prompt(ui, project, global_prompt, project_prompt);
                let save_prompts = UiCommand::SaveAgentPrompts {
                    project: project.clone(),
                    global: global_prompt.clone(),
                    project_text: project_prompt.clone(),
                };
                if copied {
                    commands.push(save_prompts.clone());
                }
                ui.add_space(12.0);

                let argv: Vec<String> = program.split_whitespace().map(str::to_owned).collect();
                let valid = !argv.is_empty() && folder_ok;
                ui.horizontal(|ui| {
                    if ui.button("Cancel").clicked() {
                        close = true;
                    }
                    if ui
                        .add_enabled(
                            valid,
                            egui::Button::new(RichText::new("Launch").color(theme::ON_ACCENT))
                                .fill(if valid {
                                    theme::ACCENT
                                } else {
                                    theme::BG_INPUT
                                }),
                        )
                        .clicked()
                        || (valid && enter)
                    {
                        commands.push(save_prompts);
                        commands.push(UiCommand::LaunchAgent {
                            project: project.clone(),
                            folder: folder_path.clone(),
                            argv,
                            task: Some(task.trim().to_owned()).filter(|t| !t.is_empty()),
                        });
                        close = true;
                    }
                });
            });
            if resp.backdrop_response.clicked() || esc {
                close = true;
            }
        }
        ModalState::ConfirmKill { address, name } => {
            let resp = Modal::new(Id::unique("confirm_kill_modal")).show(ctx, |ui| {
                ui.set_min_width(380.0);
                ui.label(
                    RichText::new(format!("Kill {name}?"))
                        .strong()
                        .size(15.0)
                        .color(theme::TEXT_BRIGHT),
                );
                ui.add_space(6.0);
                ui.label(
                    RichText::new(
                        "The agent stops and its terminal is removed from Herdr. Claude can pick the conversation up again with `claude --resume`.",
                    )
                    .color(theme::TEXT_PRIMARY),
                );
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if ui.button("Cancel").clicked() {
                        close = true;
                    }
                    let kill = egui::Button::new(RichText::new("Kill").color(theme::ON_ACCENT))
                        .fill(theme::STATUS_DELETED);
                    if ui.add(kill).clicked() {
                        commands.push(UiCommand::KillTerminal(address.clone()));
                        close = true;
                    }
                });
            });
            if resp.backdrop_response.clicked() || esc {
                close = true;
            }
        }
        ModalState::RenameTerminal { address, name } => {
            let resp = Modal::new(Id::unique("rename_terminal_modal")).show(ctx, |ui| {
                ui.set_min_width(360.0);
                ui.label(
                    RichText::new(format!("Rename {address}"))
                        .strong()
                        .size(15.0)
                        .color(theme::TEXT_BRIGHT),
                );
                ui.add_space(8.0);
                ui.label(
                    RichText::new("Shown on the tab and in the sidebar. Leave it empty to go back to the default.")
                        .small(),
                );
                let name_resp = ui.add(
                    TextEdit::singleline(name)
                        .desired_width(340.0)
                        .hint_text("dev server"),
                );
                let enter = name_resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                name_resp.request_focus();
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if ui.button("Cancel").clicked() {
                        close = true;
                    }
                    let save = egui::Button::new(RichText::new("Rename").color(theme::ON_ACCENT))
                        .fill(theme::ACCENT);
                    if ui.add(save).clicked() || enter {
                        commands.push(UiCommand::SetTerminalTitle {
                            address: address.clone(),
                            title: name.trim().to_owned(),
                        });
                        close = true;
                    }
                });
            });
            if resp.backdrop_response.clicked() || esc {
                close = true;
            }
        }
        ModalState::NewFile { tree, dir, name } => {
            let resp = Modal::new(Id::unique("new_file_modal")).show(ctx, |ui| {
                ui.set_min_width(360.0);
                ui.label(
                    RichText::new("New File")
                        .strong()
                        .size(15.0)
                        .color(theme::TEXT_BRIGHT),
                );
                ui.add_space(8.0);
                let location = if dir.is_empty() {
                    match tree {
                        TreeRoot::Workspace(_) => "File name (in workspace root):".to_owned(),
                        TreeRoot::Repo(_) => "File name (in repository root):".to_owned(),
                    }
                } else {
                    format!("File name (in {dir}/):")
                };
                ui.label(RichText::new(location).small());
                let name_resp = ui.add(
                    TextEdit::singleline(name)
                        .desired_width(340.0)
                        .hint_text(".env.local"),
                );
                let enter = name_resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                name_resp.request_focus();
                ui.add_space(12.0);

                let valid = !name.trim().is_empty();
                ui.horizontal(|ui| {
                    if ui.button("Cancel").clicked() {
                        close = true;
                    }
                    if ui
                        .add_enabled(
                            valid,
                            egui::Button::new(RichText::new("Create File").color(theme::ON_ACCENT))
                                .fill(if valid {
                                    theme::ACCENT
                                } else {
                                    theme::BG_INPUT
                                }),
                        )
                        .clicked()
                        || (valid && enter)
                    {
                        commands.push(UiCommand::CreateFile {
                            tree: tree.clone(),
                            path: join_rel(dir, name.trim()),
                        });
                        close = true;
                    }
                });
            });
            if resp.backdrop_response.clicked() || esc {
                close = true;
            }
        }
        ModalState::ConfirmDocker { action, target } => {
            let (heading, question) = match target {
                gitdeck::docker::Target::Container(name) => (
                    "Remove container",
                    format!(
                        "Remove \"{name}\"? It is stopped first if running; its data outside volumes is lost."
                    ),
                ),
                gitdeck::docker::Target::Project(name) => (
                    "Compose down",
                    format!(
                        "Stop and remove every container and network of \"{name}\"? Volumes are kept."
                    ),
                ),
                gitdeck::docker::Target::Image(name) => (
                    "Remove image",
                    format!(
                        "Remove the image \"{name}\"? Docker refuses while a container uses it."
                    ),
                ),
                gitdeck::docker::Target::DanglingImages => (
                    "Remove unused images",
                    "Remove every image with no tag (dangling)? Tagged images are kept.".to_owned(),
                ),
            };
            let resp = Modal::new(Id::unique("confirm_docker_modal")).show(ctx, |ui| {
                ui.set_min_width(380.0);
                ui.label(
                    RichText::new(heading)
                        .strong()
                        .size(15.0)
                        .color(theme::TEXT_BRIGHT),
                );
                ui.add_space(6.0);
                ui.label(RichText::new(question).color(theme::TEXT_PRIMARY));
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if ui.button("Cancel").clicked() {
                        close = true;
                    }
                    let confirm = egui::Button::new(RichText::new(heading).color(theme::ON_ACCENT))
                        .fill(theme::STATUS_DELETED);
                    if ui.add(confirm).clicked() {
                        commands.push(UiCommand::Docker(*action, target.clone()));
                        close = true;
                    }
                });
            });
            if resp.backdrop_response.clicked() || esc {
                close = true;
            }
        }
        ModalState::ErrorDetails { title, details } => {
            let resp = Modal::new(Id::unique("error_details_modal")).show(ctx, |ui| {
                ui.set_min_width(500.0);
                ui.set_max_width(680.0);
                ui.label(
                    RichText::new(title.as_str())
                        .strong()
                        .size(15.0)
                        .color(theme::STATUS_ERROR),
                );
                ui.add_space(6.0);
                ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                    let mut ro = details.as_str();
                    ui.add_sized(
                        vec2(ui.available_width(), 220.0),
                        TextEdit::multiline(&mut ro).font(egui::FontId::monospace(12.0)),
                    );
                });
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if ui.button("Copy Output").clicked() {
                        ctx.copy_text(details.clone());
                    }
                    if ui.button("Close").clicked() {
                        close = true;
                    }
                });
            });
            if resp.backdrop_response.clicked() || esc {
                close = true;
            }
        }
    }

    if close {
        *modal = None;
    }
}

/// A question with Cancel and one button per choice. True when it was answered.
fn show_choice<const N: usize>(
    ctx: &Context,
    title: &str,
    question: &str,
    choices: [(&str, Color32, UiCommand); N],
    commands: &mut Vec<UiCommand>,
) -> bool {
    let mut answered = false;
    let resp = Modal::new(Id::unique("choice_modal")).show(ctx, |ui| {
        ui.set_min_width(400.0);
        ui.set_max_width(480.0);
        ui.label(
            RichText::new(title)
                .strong()
                .size(15.0)
                .color(theme::TEXT_BRIGHT),
        );
        ui.add_space(6.0);
        ui.label(RichText::new(question).color(theme::TEXT_PRIMARY));
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            answered |= ui.button("Cancel").clicked();
            for (label, fill, command) in choices {
                let button =
                    egui::Button::new(RichText::new(label).color(theme::ON_ACCENT)).fill(fill);
                if ui.add(button).clicked() {
                    commands.push(command);
                    answered = true;
                }
            }
        });
    });
    answered || resp.backdrop_response.clicked() || ctx.input(|i| i.key_pressed(Key::Escape))
}

/// The prompt Claude agents get on launch: editable, and copyable for agents that
/// cannot take it as a flag. True when copied, so the edits are kept.
fn show_agent_prompt(ui: &mut Ui, project: &Path, global: &mut String, own: &mut String) -> bool {
    let mut copied = false;
    egui::CollapsingHeader::new(RichText::new("Agent prompt").small())
        .id_salt("new_agent_prompt")
        .show(ui, |ui| {
            ui.label(
                RichText::new(
                    "Claude gets it on launch. For other agents, copy it and paste it in.",
                )
                .small()
                .color(theme::TEXT_MUTED),
            );
            ui.add_space(4.0);
            ui.label(RichText::new("All projects:").small());
            ui.add(
                TextEdit::multiline(global)
                    .desired_width(400.0)
                    .desired_rows(4),
            );
            let name = project
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            ui.label(RichText::new(format!("Only {name}:")).small());
            ui.add(
                TextEdit::multiline(own)
                    .desired_width(400.0)
                    .desired_rows(2)
                    .hint_text("Added under the one above"),
            );
            if ui.button("Copy prompt").clicked() {
                ui.ctx()
                    .copy_text(crate::config::combine_agent_prompts(global, own));
                copied = true;
            }
        });
    copied
}
