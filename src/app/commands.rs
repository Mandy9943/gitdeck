use super::*;

impl GitDeckApp {
    pub(super) fn process_commands(&mut self, commands: Vec<UiCommand>, ctx: &egui::Context) {
        let mut need_watcher_sync = false;

        for cmd in commands {
            match cmd {
                UiCommand::OpenNewAgentModal(folder) => {
                    self.modal = Some(ModalState::NewAgent {
                        global_prompt: self.config.agent_prompt_global().to_owned(),
                        project_prompt: self.config.agent_prompt_project(&folder).to_owned(),
                        folder: folder.display().to_string(),
                        project: folder,
                        program: "claude".to_owned(),
                        task: String::new(),
                    });
                    modals::focus_new_agent_program(ctx);
                }
                UiCommand::SaveAgentPrompts {
                    project,
                    global,
                    project_text,
                } => {
                    self.config
                        .set_agent_prompts(&project, &global, &project_text);
                    self.config.save();
                }
                UiCommand::LaunchAgent {
                    project,
                    folder,
                    argv,
                    task,
                } => {
                    let prompt = self.config.agent_prompt_for(&project);
                    let argv = gitdeck::herdr::herdr_app::with_briefing(&argv, &prompt);
                    // Herdr names a new space after it: the repo's name, else the folder's.
                    let repo_name = self
                        .repos
                        .iter()
                        .find(|r| r.entry.root == folder)
                        .map(|r| r.entry.name.clone())
                        .or_else(|| folder.file_name().map(|n| n.to_string_lossy().into_owned()))
                        .unwrap_or_default();
                    self.herdr.request(HerdrRequest::LaunchAgent {
                        repo_name,
                        folder,
                        argv,
                        task,
                    });
                }
                UiCommand::OpenAgent { address } => self.open_agent_tab(address),
                UiCommand::ToggleHistory => {
                    self.config.history_visible = !self.config.history_visible;
                    self.config.save();
                }
                UiCommand::ToggleSidebar => {
                    self.config.sidebar_visible = !self.config.sidebar_visible;
                    self.config.save();
                }
                UiCommand::ToggleAgentNotifications => {
                    self.config.agent_notifications = !self.config.agent_notifications;
                    self.config.save();
                    if !self.config.agent_notifications {
                        self.notices.withdraw();
                    }
                }
                UiCommand::AttachImages(address) => {
                    self.worker.send(WorkerRequest::PickImages { address });
                }
                UiCommand::ToggleDictation(address) => self.toggle_dictation(address, ctx),
                UiCommand::DownloadDictationModel(address) => {
                    self.download_dictation_model(address, ctx);
                }
                UiCommand::AgentInterrupt(address) => {
                    self.herdr.request(HerdrRequest::Interrupt { address });
                }
                UiCommand::ShowContainers(show) => {
                    self.config.show_containers(show);
                    self.config.save();
                    self.docker.set_shown(show);
                }
                UiCommand::Docker(action, target) => self.docker.run(action, target),
                UiCommand::ConfirmDocker(action, target) => {
                    self.modal = Some(ModalState::ConfirmDocker { action, target });
                }
                UiCommand::DockerLogs(target) => {
                    self.open_docker_terminal(gitdeck::docker::logs_argv(&target));
                }
                UiCommand::DockerShell(name) => {
                    self.open_docker_terminal(gitdeck::docker::shell_argv(&name));
                }
                UiCommand::NewTerminal(folder) => {
                    let argv = Vec::new();
                    self.herdr.request(HerdrRequest::OpenShell { folder, argv });
                }
                UiCommand::RenameTerminal(address) => {
                    let name = self
                        .herdr_terminals
                        .iter()
                        .find(|t| t.address == address)
                        .and_then(|t| t.custom_title())
                        .unwrap_or_default()
                        .to_owned();
                    self.modal = Some(ModalState::RenameTerminal { address, name });
                }
                UiCommand::ConfirmKill(address) => {
                    let terminal = self.herdr_terminals.iter().find(|t| t.address == address);
                    if terminal.is_some_and(Terminal::is_agent) {
                        let name =
                            terminal.map_or(address.clone(), |t| t.display_name().to_owned());
                        self.modal = Some(ModalState::ConfirmKill { address, name });
                    } else {
                        self.herdr.request(HerdrRequest::Kill { address });
                    }
                }
                UiCommand::SetTerminalTitle { address, title } => {
                    self.herdr.request(HerdrRequest::Rename { address, title });
                }
                UiCommand::KillTerminal(address) => {
                    self.herdr.request(HerdrRequest::Kill { address });
                }
                UiCommand::AgentFocusInHerdr(address) => {
                    self.herdr.request(HerdrRequest::FocusInHerdr { address });
                }
                UiCommand::PickFolder => {
                    self.worker.send(WorkerRequest::PickFolder {
                        initial_dir: self.workspace.clone(),
                    });
                }
                UiCommand::OpenWorkspace(path) => {
                    self.request_open_workspace(path);
                }
                UiCommand::ForceOpenWorkspace(path) => {
                    self.force_open_workspace(path);
                }
                UiCommand::SaveAllAndOpenWorkspace(path) => {
                    if self.save_all_tabs() {
                        self.force_open_workspace(path);
                    }
                }
                UiCommand::RefreshAll => {
                    self.refresh_all_enabled();
                }
                UiCommand::RefreshRepo(repo_root) => {
                    self.refresh_repo_status(&repo_root);
                    if self.active_repo_root.as_deref() == Some(repo_root.as_path()) {
                        self.request_log(&repo_root, false);
                    }
                    self.refresh_open_working_tabs(Some(&repo_root));
                    self.refresh_file_tree(&TreeRoot::Repo(repo_root));
                }
                UiCommand::SetRepoEnabled { repo_root, enabled } => {
                    if let Some(repo) = self.repos.iter_mut().find(|r| r.entry.root == repo_root) {
                        repo.entry.enabled = enabled;
                        if let Some(ws) = &self.workspace {
                            self.config
                                .set_repo_enabled(ws, &repo.entry.rel_path, enabled);
                            self.config.save();
                        }
                    }
                    if enabled {
                        self.refresh_repo_status(&repo_root);
                        if self.active_repo_root.is_none() {
                            self.active_repo_root = Some(repo_root.clone());
                            self.request_log(&repo_root, false);
                        }
                    }
                    need_watcher_sync = true;
                }
                UiCommand::SelectActiveRepo(repo_root) => {
                    self.active_repo_root = Some(repo_root.clone());
                    let should_load = self
                        .repos
                        .iter()
                        .find(|r| r.entry.root == repo_root)
                        .is_some_and(|r| r.graph.commits.is_empty() && !r.graph.loading);
                    if should_load {
                        self.request_log(&repo_root, false);
                    }
                }
                UiCommand::LoadLog { repo_root, append } => {
                    self.request_log(&repo_root, append);
                }
                UiCommand::ToggleAllBranches {
                    repo_root,
                    all_branches,
                } => {
                    if let Some(repo) = self.repos.iter_mut().find(|r| r.entry.root == repo_root) {
                        repo.graph.all_branches = all_branches;
                        repo.graph.limit = 200;
                    }
                    self.request_log(&repo_root, false);
                }
                UiCommand::ToggleCommitExpand { repo_root, hash } => {
                    if let Some(repo) = self.repos.iter_mut().find(|r| r.entry.root == repo_root) {
                        if repo.graph.expanded_commit.as_deref() == Some(hash.as_str()) {
                            repo.graph.expanded_commit = None;
                        } else {
                            repo.graph.expanded_commit = Some(hash.clone());
                            if !repo.graph.commit_files.contains_key(&hash) {
                                repo.graph
                                    .commit_files
                                    .insert(hash.clone(), CommitFilesState::Loading);
                                self.worker.send(WorkerRequest::LoadCommitFiles {
                                    generation: self.generation,
                                    repo_root,
                                    hash,
                                });
                            }
                        }
                    }
                }
                UiCommand::OpenDiff {
                    repo_root,
                    repo_name,
                    source,
                    force_large,
                    start_in_edit,
                } => {
                    self.open_or_focus_tab(
                        repo_root,
                        repo_name,
                        source,
                        force_large,
                        start_in_edit,
                        NewTab::Default,
                    );
                }
                UiCommand::RunAction { repo_root, action } => {
                    if let Some(repo) = self.repos.iter_mut().find(|r| r.entry.root == repo_root) {
                        // Two at once would overwrite each other's index. Fetch and push
                        // do not touch it, and can take minutes.
                        if action.changes_checkout() {
                            if repo.action_busy {
                                let text = format!("{} is still busy; try again", repo.entry.name);
                                self.push_toast(text, None, true);
                                continue;
                            }
                            repo.action_busy = true;
                        }
                        repo.status_seq = repo.status_seq.wrapping_add(1);
                        self.worker.send(WorkerRequest::RunAction {
                            generation: self.generation,
                            status_seq: repo.status_seq,
                            repo_root,
                            action,
                        });
                    }
                }
                UiCommand::RequestDiscard { repo_root, change } => {
                    let (is_dir, is_symlink) = if change.status == ChangeKind::Untracked {
                        match resolve_repo_path(&repo_root, &change.path, true)
                            .and_then(|p| fs::symlink_metadata(&p).map_err(|e| e.to_string()))
                        {
                            Ok(meta) => {
                                let sym = meta.file_type().is_symlink();
                                (!sym && meta.is_dir(), sym)
                            }
                            Err(_) => (false, false),
                        }
                    } else {
                        (false, false)
                    };
                    self.modal = Some(ModalState::ConfirmDiscard {
                        repo_root,
                        change,
                        is_dir,
                        is_symlink,
                    });
                }
                UiCommand::RequestDiscardHunk { repo_root, hunk } => {
                    self.modal = Some(ModalState::ConfirmDiscardHunk { repo_root, hunk });
                }
                UiCommand::RequestResolve {
                    repo_root,
                    path,
                    side,
                    operation,
                } => {
                    self.modal = Some(ModalState::ConfirmResolve {
                        repo_root,
                        path,
                        side,
                        operation,
                    });
                }
                UiCommand::RequestAbort {
                    repo_root,
                    repo_name,
                    operation,
                } => {
                    self.modal = Some(ModalState::ConfirmAbort {
                        repo_root,
                        repo_name,
                        operation,
                    });
                }
                UiCommand::FetchAll => {
                    let repo_roots: Vec<PathBuf> = self
                        .repos
                        .iter()
                        .filter(|r| r.entry.enabled)
                        .map(|r| r.entry.root.clone())
                        .collect();
                    if !self.fetching_all && !repo_roots.is_empty() {
                        self.fetching_all = true;
                        self.worker.send(WorkerRequest::FetchAll {
                            generation: self.generation,
                            repo_roots,
                        });
                    }
                }
                UiCommand::OverwriteFile(tab_id) => self.overwrite_file(tab_id),
                UiCommand::ReloadFromDisk(tab_id) => self.reload_from_disk(tab_id),
                UiCommand::SaveAllAndQuit => {
                    if self.save_all_tabs() {
                        self.quit(ctx);
                    }
                }
                UiCommand::QuitWithoutSaving => self.quit(ctx),
                UiCommand::OpenBranchDropdown(repo_root) => {
                    if let Some(repo) = self.repos.iter_mut().find(|r| r.entry.root == repo_root) {
                        repo.branches_loading = true;
                    }
                    self.worker.send(WorkerRequest::ListBranches {
                        generation: self.generation,
                        repo_root,
                    });
                }
                UiCommand::OpenCreateBranchModal(repo_root) => {
                    self.modal = Some(ModalState::CreateBranch {
                        repo_root,
                        name: String::new(),
                        base: String::new(),
                    });
                }
                UiCommand::PaneClicked(side) => self.panes.focus(side),
                UiCommand::MoveTab(id) => self.panes.move_to_other(&mut self.tabs, id),
                UiCommand::SelectTab(idx) => {
                    if let Some(id) = self.tabs.get(idx).map(|t| t.id) {
                        self.show_tab(id);
                    }
                }
                UiCommand::CloseTab(idx) => {
                    if let Some(tab) = self.tabs.get(idx) {
                        if tab.is_dirty() {
                            self.modal = Some(ModalState::ConfirmCloseTab {
                                tab_id: tab.id,
                                title: tab.title.clone(),
                            });
                        } else {
                            self.force_close_tab_ids(&[tab.id]);
                        }
                    }
                }
                UiCommand::CloseTabs(side, scope) => {
                    self.close_tabs(side, scope);
                }
                UiCommand::ForceCloseTabIds(ids) => {
                    self.force_close_tab_ids(&ids);
                }
                UiCommand::SaveAndCloseTabIds(ids) => {
                    // A tab that fails to save stays open; save_tab already showed why.
                    let saved: Vec<u64> = ids
                        .into_iter()
                        .filter(|id| {
                            self.tabs
                                .iter()
                                .position(|t| t.id == *id)
                                .is_some_and(|idx| self.save_tab(idx))
                        })
                        .collect();
                    self.force_close_tab_ids(&saved);
                }
                UiCommand::SaveTab(idx) => {
                    self.save_tab(idx);
                }
                UiCommand::RevertTab(idx) => {
                    if let Some(tab) = self.tabs.get_mut(idx)
                        && let Some(editor) = tab.editor.as_mut()
                    {
                        editor.revert();
                        // The file may have changed while the edits kept it from reloading.
                        tab.reload();
                    }
                }
                UiCommand::SetSplitDiff(split) => {
                    self.config.split_diff = split;
                    self.config.save();
                }
                UiCommand::AdjustFontSize(delta) => {
                    self.config.font_size = (self.config.font_size + delta).clamp(10.0, 22.0);
                    self.config.save();
                }
                UiCommand::ShowErrorDetails { title, details } => {
                    self.modal = Some(ModalState::ErrorDetails { title, details });
                }
                UiCommand::OpenFile {
                    repo_root,
                    path,
                    target,
                } => {
                    self.worker.send(WorkerRequest::OpenFile {
                        repo_root,
                        path,
                        target,
                    });
                }
                UiCommand::OpenFound {
                    file,
                    line,
                    other_side,
                } => {
                    let side = self.side_for_file(other_side);
                    self.open_found(file, line, NewTab::On(side));
                }
                UiCommand::RunSearch => self.run_search(),
                UiCommand::OpenHit { hit, beside } => self.open_hit(hit, beside),
                UiCommand::KeepTab(id) => {
                    if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
                        tab.passing = false;
                    }
                }
                UiCommand::GoToLine(line) => self.go_to_line(line),
                UiCommand::OpenPath { path, line } => self.open_clicked_path(path, line),
                UiCommand::ToggleFileTree(repo_root) => {
                    let tree = TreeRoot::Repo(repo_root);
                    if let Some(state) = self.tree_state_mut(&tree) {
                        state.visible = !state.visible;
                    }
                    self.refresh_file_tree(&tree);
                }
                UiCommand::ToggleWorkspaceTree => {
                    self.workspace_files.visible = !self.workspace_files.visible;
                    self.refresh_workspace_tree();
                }
                UiCommand::ToggleTreeDir { tree, dir } => {
                    let generation = self.generation;
                    if let Some(state) = self.tree_state_mut(&tree)
                        && !state.expanded.remove(&dir)
                    {
                        state.expanded.insert(dir.clone());
                        state.dirs.insert(dir.clone(), DirListing::Loading);
                        self.worker.send(WorkerRequest::ListDir {
                            generation,
                            tree,
                            dir,
                        });
                    }
                }
                UiCommand::RequestNewFile { tree, dir } => {
                    self.modal = Some(ModalState::NewFile {
                        tree,
                        dir,
                        name: String::new(),
                    });
                }
                UiCommand::CreateFile { tree, path } => {
                    self.create_file(tree, path);
                }
                UiCommand::OpenWorkspaceFile { path } => {
                    let start_in_edit = !gitdeck::media::is_markdown_path(&path);
                    self.open_workspace_file(path, start_in_edit);
                }
            }
        }

        if need_watcher_sync {
            self.sync_watcher(ctx);
        }
    }
}
