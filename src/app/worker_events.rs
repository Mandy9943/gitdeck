use super::*;

impl GitDeckApp {
    pub(super) fn drain_worker_events(&mut self, ctx: &egui::Context) {
        let mut need_watcher_sync = false;
        let mut follow_up_logs: Vec<PathBuf> = Vec::new();

        while let Some(evt) = self.worker.try_recv() {
            match evt {
                WorkerEvent::ReposDiscovered {
                    generation,
                    root,
                    repos,
                } => {
                    if generation != self.generation {
                        continue;
                    }
                    self.discovering = false;
                    self.workspace_watcher.start(
                        root.clone(),
                        generation,
                        repos.clone(),
                        self.worker.event_sender(),
                        ctx.clone(),
                    );
                    self.apply_discovered_repos(&root, repos);
                    self.refresh_workspace_tree();
                    if let Some((file_gen, file)) = self.pending_file.take()
                        && file_gen == generation
                    {
                        self.open_workspace_file(file, false);
                    }
                    need_watcher_sync = true;
                }
                WorkerEvent::RepoStatusLoaded {
                    generation,
                    status_seq,
                    repo_root,
                    result,
                } => {
                    if generation != self.generation {
                        continue;
                    }
                    if let Some(repo) = self.repos.iter_mut().find(|r| r.entry.root == repo_root) {
                        repo.apply_status(status_seq, result);
                    }
                }
                WorkerEvent::LogLoaded {
                    generation,
                    log_seq,
                    repo_root,
                    result,
                } => {
                    if generation != self.generation {
                        continue;
                    }
                    if let Some(repo) = self.repos.iter_mut().find(|r| r.entry.root == repo_root) {
                        if log_seq != repo.graph.log_seq {
                            continue;
                        }
                        repo.graph.loading = false;
                        match result {
                            Ok(commits) => {
                                repo.graph.has_more = commits.len() >= repo.graph.limit;
                                repo.graph.commits = commits;
                                repo.graph.error = None;
                                prune_commit_files_cache(repo);
                            }
                            Err(err) => {
                                repo.graph.error = Some(err);
                            }
                        }
                        if repo.graph.pending_log_refresh {
                            repo.graph.pending_log_refresh = false;
                            follow_up_logs.push(repo_root);
                        }
                    }
                }
                WorkerEvent::CommitFilesLoaded {
                    generation,
                    repo_root,
                    hash,
                    result,
                } => {
                    if generation != self.generation {
                        continue;
                    }
                    if let Some(repo) = self.repos.iter_mut().find(|r| r.entry.root == repo_root) {
                        let state = match result {
                            Ok(files) => CommitFilesState::Loaded(files),
                            Err(err) => CommitFilesState::Error(err),
                        };
                        repo.graph.commit_files.insert(hash, state);
                    }
                }
                WorkerEvent::DiffLoaded {
                    generation,
                    tab_id,
                    load_id,
                    result,
                } => {
                    if generation != self.generation {
                        continue;
                    }
                    if let Some(tab) = self
                        .tabs
                        .iter_mut()
                        .find(|t| t.id == tab_id && t.load_id == Some(load_id))
                    {
                        tab.load_id = None;
                        tab.loading = false;
                        if !matches!(&result, Ok(payload) if payload.editor_seed.is_some()) {
                            tab.goto_line = None;
                        }
                        match result {
                            Ok(payload) => {
                                tab.title = payload.doc.title.clone();
                                tab.subtitle = payload.doc.subtitle.clone();
                                tab.error = None;
                                tab.current_hunk = 0;
                                tab.left_highlighted = payload.left_highlighted;
                                tab.right_highlighted = payload.right_highlighted;

                                if let Some(seed) = payload.editor_seed {
                                    match tab.editor.as_mut() {
                                        Some(editor) => editor.reload(seed),
                                        None => tab.editor = Some(EditorBuffer::load(seed)),
                                    }
                                } else if !tab.is_dirty() {
                                    tab.editor = None;
                                    if tab.mode == TabMode::Edit {
                                        tab.mode = TabMode::Diff;
                                    }
                                }

                                tab.image =
                                    payload.image.map(|preview| ImageTabState::from(*preview));
                                tab.preview_text = payload.preview_text;
                                if tab.mode == TabMode::Preview && tab.markdown_source().is_none() {
                                    tab.mode = TabMode::Diff;
                                }
                                tab.doc = Some(payload.doc);
                                if tab.search_open && !tab.search_query.is_empty() {
                                    diff_view::recompute_search_matches(tab);
                                }
                            }
                            Err(err) => {
                                tab.error = Some(err);
                            }
                        }
                    }
                }
                WorkerEvent::BranchesLoaded {
                    generation,
                    repo_root,
                    result,
                } => {
                    if generation != self.generation {
                        continue;
                    }
                    if let Some(repo) = self.repos.iter_mut().find(|r| r.entry.root == repo_root) {
                        repo.branches_loading = false;
                        match result {
                            Ok(list) => repo.branches = list,
                            Err(err) => {
                                let repo_name = repo.entry.name.clone();
                                self.push_toast(
                                    format!("Failed to list branches in {repo_name}"),
                                    Some(err),
                                    true,
                                );
                            }
                        }
                    }
                }
                WorkerEvent::ActionFinished {
                    generation,
                    status_seq,
                    repo_root,
                    label,
                    result,
                    status_after,
                    refresh_log,
                    changed_checkout,
                } => {
                    if generation != self.generation {
                        continue;
                    }
                    let mut outdated = false;
                    if let Some(repo) = self.repos.iter_mut().find(|r| r.entry.root == repo_root) {
                        if changed_checkout {
                            repo.action_busy = false;
                        }
                        // A refresh asked for meanwhile may have read the repo before
                        // the action ended, and its answer would hide this one.
                        outdated = status_seq != repo.status_seq;
                        if let Some(status) = status_after {
                            repo.apply_status(status_seq, status);
                        }
                        if label == "Commit" && result.is_ok() {
                            repo.commit_message.clear();
                            repo.amend = false;
                        }
                    }

                    match result {
                        Ok(out) => {
                            let msg = if out.trim().is_empty() {
                                format!("{label}: done")
                            } else {
                                let first_line = out.lines().next().unwrap_or("done");
                                format!("{label}: {first_line}")
                            };
                            self.push_toast(msg, None, false);
                        }
                        Err(err) => {
                            let first_line = err.lines().next().unwrap_or(&err);
                            self.push_toast(
                                format!("{label} failed: {first_line}"),
                                Some(err),
                                true,
                            );
                        }
                    }

                    if outdated {
                        self.refresh_repo_status(&repo_root);
                    }
                    self.refresh_open_working_tabs(Some(&repo_root));
                    if refresh_log {
                        self.request_log(&repo_root, false);
                    }
                }
                WorkerEvent::FetchAllFinished {
                    generation,
                    results,
                } => {
                    if generation != self.generation {
                        continue;
                    }
                    self.finish_fetch_all(results);
                }
                WorkerEvent::FolderPicked(Some(path)) => {
                    self.request_open_workspace(path);
                }
                WorkerEvent::FolderPicked(None) => {}
                WorkerEvent::ImagesPicked { address, paths } => {
                    self.paste_into_agent(&address, &paths);
                }
                WorkerEvent::FilesListed { seq, files, errors } => {
                    self.files_listed(seq, files, errors);
                }
                WorkerEvent::SearchFound { seq, root, result } => {
                    if let Some(search) = self.search_tab().and_then(|t| t.search.as_mut()) {
                        search.add(seq, root, result);
                    }
                }
                WorkerEvent::SearchDone { seq } => {
                    if let Some(search) = self.search_tab().and_then(|t| t.search.as_mut()) {
                        search.finish(seq);
                    }
                }
                WorkerEvent::OpenFileFinished(Ok(())) => {}
                WorkerEvent::OpenFileFinished(Err(err)) => {
                    self.push_toast("Could not open file".to_owned(), Some(err), true);
                }
                WorkerEvent::RepoFsChanged(repo_root) => {
                    let is_enabled = self
                        .repos
                        .iter()
                        .any(|r| r.entry.root == repo_root && r.entry.enabled);
                    if is_enabled {
                        self.refresh_repo_status(&repo_root);
                        if self.active_repo_root.as_deref() == Some(repo_root.as_path()) {
                            self.request_log(&repo_root, false);
                        }
                        self.refresh_open_working_tabs(Some(&repo_root));
                        self.refresh_file_tree(&TreeRoot::Repo(repo_root));
                        self.refresh_workspace_tree();
                    }
                }
                WorkerEvent::DirListed {
                    generation,
                    tree,
                    dir,
                    result,
                } => {
                    if generation != self.generation {
                        continue;
                    }
                    if let Some(state) = self.tree_state_mut(&tree) {
                        match result {
                            Ok(entries) => {
                                state.dirs.insert(dir, DirListing::Loaded(entries));
                            }
                            // A subdirectory that stopped being listable (deleted,
                            // renamed) collapses instead of leaving a stuck error row.
                            Err(_) if !dir.is_empty() => {
                                state.expanded.remove(&dir);
                                state.dirs.remove(&dir);
                            }
                            Err(err) => {
                                state.dirs.insert(dir, DirListing::Error(err));
                            }
                        }
                    }
                }
            }
        }

        for repo_root in follow_up_logs {
            self.request_log(&repo_root, false);
        }

        if need_watcher_sync {
            self.sync_watcher(ctx);
        }
    }

    fn finish_fetch_all(&mut self, results: Vec<(PathBuf, Result<String, String>)>) {
        self.fetching_all = false;
        let total = results.len();
        let mut failures = Vec::new();
        for (repo_root, result) in results {
            self.refresh_repo_status(&repo_root);
            if let Err(err) = result {
                failures.push(format!("{}\n{err}", repo_root.display()));
            }
        }
        if let Some(active) = self.active_repo_root.clone() {
            self.request_log(&active, false);
        }
        if failures.is_empty() {
            self.push_toast(format!("Fetched {total} repositories"), None, false);
        } else {
            self.push_toast(
                format!("Fetch failed in {} of {total} repositories", failures.len()),
                Some(failures.join("\n\n")),
                true,
            );
        }
    }
}
