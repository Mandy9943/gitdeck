use super::*;

impl GitDeckApp {
    /// Marks the tabs that show files on disk; each reloads when it is in front.
    pub(super) fn refresh_open_working_tabs(&mut self, only_repo: Option<&Path>) {
        for tab in &mut self.tabs {
            let in_scope = only_repo.is_none_or(|repo| tab.repo_root == repo);
            if in_scope && !matches!(tab.source, DiffSource::CommitFile { .. }) {
                tab.stale = true;
            }
        }
    }

    /// Loads the tab in front if what it shows is outdated, one load at a time.
    pub(super) fn load_active_tab(&mut self) {
        let Some(tab) = self.active_tab.and_then(|i| self.tabs.get_mut(i)) else {
            return;
        };
        if !tab.wants_load() {
            return;
        }
        self.next_load_id += 1;
        tab.stale = false;
        tab.load_id = Some(self.next_load_id);
        self.worker.send(WorkerRequest::LoadDiff {
            generation: self.generation,
            tab_id: tab.id,
            load_id: self.next_load_id,
            repo_root: tab.repo_root.clone(),
            source: tab.source.clone(),
            force_large: tab.force_large,
        });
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
                tab.reload();
            }
            return;
        }

        if let Some(idx) = existing {
            let tab = &mut self.tabs[idx];
            tab.loading = true;
            tab.force_large = true;
            tab.reload();
            self.active_tab = Some(idx);
            return;
        }

        let tab_id = self.next_tab_id;
        self.next_tab_id += 1;
        let mut tab = OpenTab::new_loading(tab_id, repo_root, repo_name, source, start_in_edit);
        tab.force_large = force_large;
        self.tabs.push(tab);
        self.active_tab = Some(self.tabs.len() - 1);
    }

    /// Saves the tab's edits, unless the file changed on disk since they were started
    /// (an agent wrote to it): then it asks what to keep. True once saved.
    pub(super) fn save_tab(&mut self, idx: usize) -> bool {
        let Some((tab, editor)) = self
            .tabs
            .get(idx)
            .and_then(|t| Some((t, t.editor.as_ref()?)))
        else {
            return false;
        };
        let changed = resolve_repo_path(&tab.repo_root, tab.source.file_path(), false)
            .and_then(|path| changed_on_disk(&path, &editor.saved_text));
        let (tab_id, title) = (tab.id, tab.title.clone());
        match changed {
            Ok(false) => self.write_tab(idx),
            Ok(true) => {
                self.active_tab = Some(idx);
                self.modal = Some(ModalState::ConfirmOverwrite { tab_id, title });
                false
            }
            Err(err) => {
                self.push_toast(format!("Refused save for {title}"), Some(err), true);
                false
            }
        }
    }

    fn write_tab(&mut self, idx: usize) -> bool {
        let Some(tab) = self.tabs.get_mut(idx) else {
            return false;
        };
        let Some(editor) = tab.editor.as_mut() else {
            return false;
        };
        let title = tab.title.clone();
        let written = resolve_repo_path(&tab.repo_root, tab.source.file_path(), false)
            .and_then(|path| fs::write(path, &editor.text).map_err(|e| e.to_string()));
        match written {
            Ok(()) => {
                editor.saved_text = editor.text.clone();
                editor.dirty = false;
                tab.reload();
                let repo_root = tab.repo_root.clone();
                self.push_toast(format!("Saved {title}"), None, false);
                self.refresh_repo_status(&repo_root);
                true
            }
            Err(err) => {
                self.push_toast(format!("Failed to save {title}"), Some(err), true);
                false
            }
        }
    }

    pub(super) fn overwrite_file(&mut self, tab_id: u64) {
        if let Some(idx) = self.tabs.iter().position(|t| t.id == tab_id) {
            self.write_tab(idx);
        }
    }

    pub(super) fn reload_from_disk(&mut self, tab_id: u64) {
        if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) {
            if let Some(editor) = tab.editor.as_mut() {
                editor.revert();
            }
            tab.reload();
        }
    }

    /// Stops at the first tab that could not be saved, which has already said why.
    pub(super) fn save_all_tabs(&mut self) -> bool {
        (0..self.tabs.len()).all(|idx| !self.tabs[idx].is_dirty() || self.save_tab(idx))
    }

    pub(super) fn dirty_count(&self) -> usize {
        self.tabs.iter().filter(|t| t.is_dirty()).count()
    }

    /// Keeps the window open while there are unsaved edits, and asks about them.
    pub(super) fn guard_window_close(&mut self, ctx: &egui::Context) {
        if self.quitting || !ctx.input(|i| i.viewport().close_requested()) {
            return;
        }
        let dirty_count = self.dirty_count();
        if dirty_count > 0 {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            // Closed from the task bar while minimized, the question would go unseen.
            if ctx.input(|i| i.viewport().minimized == Some(true)) {
                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            self.modal = Some(ModalState::ConfirmQuit { dirty_count });
        }
    }

    pub(super) fn quit(&mut self, ctx: &egui::Context) {
        self.quitting = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }
}

/// Whether the file no longer holds the text its edit buffer was loaded with. A missing
/// file loads as empty, so it only counts when there was something in it.
fn changed_on_disk(path: &Path, loaded: &str) -> Result<bool, String> {
    match fs::read(path) {
        Ok(bytes) => Ok(bytes != loaded.as_bytes()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(!loaded.is_empty()),
        Err(e) => Err(e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_a_file_changed_or_deleted_under_the_edit_buffer() {
        let path = std::env::temp_dir().join(format!("gitdeck_save_{}.txt", std::process::id()));
        fs::write(&path, "loaded").unwrap();
        assert_eq!(changed_on_disk(&path, "loaded"), Ok(false));
        fs::write(&path, "an agent wrote this").unwrap();
        assert_eq!(changed_on_disk(&path, "loaded"), Ok(true));
        fs::remove_file(&path).unwrap();
        assert_eq!(changed_on_disk(&path, "loaded"), Ok(true));
        assert_eq!(changed_on_disk(&path, ""), Ok(false));
    }
}
