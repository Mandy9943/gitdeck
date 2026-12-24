use super::*;

impl GitDeckApp {
    pub(super) fn refresh_open_working_tabs(&mut self, only_repo: Option<&Path>) {
        for tab in &mut self.tabs {
            if let Some(filter) = only_repo
                && tab.repo_root != filter
            {
                continue;
            }
            if matches!(
                tab.source,
                DiffSource::Unstaged { .. }
                    | DiffSource::Staged { .. }
                    | DiffSource::Untracked { .. }
                    | DiffSource::WorkingFile { .. }
                    | DiffSource::LooseFile { .. }
            ) && !tab.is_dirty()
            {
                self.worker.send(WorkerRequest::LoadDiff {
                    generation: self.generation,
                    tab_id: tab.id,
                    repo_root: tab.repo_root.clone(),
                    source: tab.source.clone(),
                    force_large: false,
                });
            }
        }
    }

    /// Closes the tabs in `scope` that have no unsaved edits right away, then asks
    /// about the ones that do.
    pub(super) fn close_tabs(&mut self, scope: TabScope) {
        let mut clean: Vec<u64> = Vec::new();
        let mut dirty: Vec<u64> = Vec::new();
        for (idx, tab) in self.tabs.iter().enumerate() {
            let in_scope = match scope {
                TabScope::All => true,
                TabScope::Others(keep) => idx != keep,
                TabScope::ToTheRight(from) => idx > from,
                TabScope::Saved => !tab.is_dirty(),
            };
            if !in_scope {
                continue;
            }
            if tab.is_dirty() {
                dirty.push(tab.id);
            } else {
                clean.push(tab.id);
            }
        }

        let kept_id = match scope {
            TabScope::Others(keep) => self.tabs.get(keep).map(|t| t.id),
            _ => None,
        };
        self.force_close_tab_ids(&clean);
        if let Some(id) = kept_id {
            self.active_tab = self.tabs.iter().position(|t| t.id == id);
        }

        if !dirty.is_empty() {
            self.modal = Some(ModalState::ConfirmCloseTabs { tab_ids: dirty });
        }
    }

    pub(super) fn force_close_tab_ids(&mut self, ids: &[u64]) {
        let mut idx = self.tabs.len();
        while idx > 0 {
            idx -= 1;
            if ids.contains(&self.tabs[idx].id) {
                self.force_close_tab(idx);
            }
        }
    }

    pub(super) fn force_close_tab(&mut self, idx: usize) {
        if idx < self.tabs.len() {
            self.tabs.remove(idx);
            if self.tabs.is_empty() {
                self.active_tab = None;
            } else if let Some(cur) = self.active_tab {
                if cur >= self.tabs.len() {
                    self.active_tab = Some(self.tabs.len() - 1);
                } else if cur > idx {
                    self.active_tab = Some(cur - 1);
                }
            }
        }
    }

    pub(super) fn open_or_focus_tab(
        &mut self,
        repo_root: PathBuf,
        repo_name: String,
        source: DiffSource,
        force_large: bool,
        start_in_edit: bool,
    ) {
        let existing = self
            .tabs
            .iter()
            .position(|t| t.repo_root == repo_root && same_tab_target(&t.source, &source));

        if !force_large && let Some(idx) = existing {
            self.active_tab = Some(idx);
            let tab = &mut self.tabs[idx];
            if start_in_edit && tab.editor.is_some() {
                tab.mode = TabMode::Edit;
            }
            // A tab opened from the file tree takes the git source once the file is
            // opened from the changes list, so it gains the stage/discard actions.
            let adopt_source =
                tab.source != source && !matches!(source, DiffSource::WorkingFile { .. });
            if adopt_source {
                tab.source = source;
            }
            if adopt_source || (tab.error.is_some() && !tab.loading) {
                tab.loading = true;
                tab.error = None;
                self.worker.send(WorkerRequest::LoadDiff {
                    generation: self.generation,
                    tab_id: tab.id,
                    repo_root,
                    source: tab.source.clone(),
                    force_large: false,
                });
            }
            return;
        }

        if let Some(idx) = existing {
            let tab = &mut self.tabs[idx];
            tab.loading = true;
            self.active_tab = Some(idx);
            self.worker.send(WorkerRequest::LoadDiff {
                generation: self.generation,
                tab_id: tab.id,
                repo_root,
                source: tab.source.clone(),
                force_large: true,
            });
            return;
        }

        let tab_id = self.next_tab_id;
        self.next_tab_id += 1;
        let tab = OpenTab::new_loading(
            tab_id,
            repo_root.clone(),
            repo_name,
            source.clone(),
            start_in_edit,
        );
        self.tabs.push(tab);
        self.active_tab = Some(self.tabs.len() - 1);

        self.worker.send(WorkerRequest::LoadDiff {
            generation: self.generation,
            tab_id,
            repo_root,
            source,
            force_large,
        });
    }

    pub(super) fn save_tab(&mut self, idx: usize) -> bool {
        let Some(tab) = self.tabs.get_mut(idx) else {
            return false;
        };
        let Some(editor) = tab.editor.as_mut() else {
            return false;
        };
        let title = tab.title.clone();
        let full_path = match resolve_repo_path(&tab.repo_root, tab.source.file_path(), false) {
            Ok(p) => p,
            Err(err) => {
                self.push_toast(format!("Refused save for {title}"), Some(err), true);
                return false;
            }
        };

        match fs::write(&full_path, &editor.text) {
            Ok(()) => {
                editor.saved_text = editor.text.clone();
                editor.dirty = false;
                let repo_root = tab.repo_root.clone();
                let source = tab.source.clone();
                let tab_id = tab.id;
                let gen_id = self.generation;
                self.push_toast(format!("Saved {title}"), None, false);
                self.refresh_repo_status(&repo_root);
                self.worker.send(WorkerRequest::LoadDiff {
                    generation: gen_id,
                    tab_id,
                    repo_root,
                    source,
                    force_large: false,
                });
                true
            }
            Err(err) => {
                self.push_toast(
                    format!("Failed to save {title}"),
                    Some(err.to_string()),
                    true,
                );
                false
            }
        }
    }
}
