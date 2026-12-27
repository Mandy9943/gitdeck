use super::*;

/// Where a file opens when it has no tab yet.
#[derive(Debug, Clone, Copy)]
pub(super) enum NewTab {
    Default,
    On(Side),
    /// In place of the last result.
    Passing(Side),
}

impl GitDeckApp {
    /// Marks the tabs that show files on disk; each reloads once it is on screen.
    pub(super) fn refresh_open_working_tabs(&mut self, only_repo: Option<&Path>) {
        for tab in &mut self.tabs {
            let in_scope = only_repo.is_none_or(|repo| tab.repo_root == repo);
            if in_scope && !matches!(tab.source, DiffSource::CommitFile { .. }) {
                tab.stale = true;
            }
        }
    }

    /// Loads the tabs on screen that show something outdated, one load each at a time.
    pub(super) fn load_visible_tabs(&mut self) {
        for id in self.panes.visible() {
            let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) else {
                continue;
            };
            if !tab.wants_load() {
                continue;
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
    }

    /// Closes the tabs of `side` in `scope` that have no unsaved edits right away, then asks
    /// about the ones that do.
    pub(super) fn close_tabs(&mut self, side: Side, scope: TabScope) {
        let kept_id = match scope {
            TabScope::Others(keep) => self.tabs.get(keep).map(|t| t.id),
            _ => None,
        };
        let (dirty, clean): (Vec<u64>, Vec<u64>) = Panes::in_scope(&self.tabs, side, scope)
            .into_iter()
            .partition(|id| self.tabs.iter().any(|t| t.id == *id && t.is_dirty()));
        self.force_close_tab_ids(&clean);
        if let Some(id) = kept_id {
            self.show_tab(id);
        }

        if !dirty.is_empty() {
            self.modal = Some(ModalState::ConfirmCloseTabs { tab_ids: dirty });
        }
    }

    pub(super) fn force_close_tab_ids(&mut self, ids: &[u64]) {
        for id in ids {
            self.panes.remove(&mut self.tabs, *id);
        }
        if self.search_tab().is_none() {
            self.stop_search();
        }
    }

    pub(super) fn focused_idx(&self) -> Option<usize> {
        let id = self.panes.focused_tab()?;
        self.tabs.iter().position(|t| t.id == id)
    }

    pub(super) fn show_tab(&mut self, id: u64) {
        self.panes.show(&mut self.tabs, id);
    }

    /// `place` is for a new tab; one already open stays where it is.
    pub(super) fn open_or_focus_tab(
        &mut self,
        repo_root: PathBuf,
        repo_name: String,
        source: DiffSource,
        force_large: bool,
        start_in_edit: bool,
        place: NewTab,
    ) {
        let existing = self
            .tabs
            .iter()
            .position(|t| t.repo_root == repo_root && same_tab_target(&t.source, &source));

        if !force_large && let Some(idx) = existing {
            self.show_tab(self.tabs[idx].id);
            let tab = &mut self.tabs[idx];
            tab.passing &= matches!(place, NewTab::Passing(_));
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
            let id = tab.id;
            self.show_tab(id);
            return;
        }

        let tab_id = self.next_tab_id;
        self.next_tab_id += 1;
        let mut tab = OpenTab::new_loading(tab_id, repo_root, repo_name, source, start_in_edit);
        tab.force_large = force_large;
        match place {
            NewTab::Passing(side) => {
                tab.side = side;
                self.panes.show_passing(&mut self.tabs, tab);
                return;
            }
            NewTab::On(side) => tab.side = side,
            NewTab::Default => {}
        }
        self.tabs.push(tab);
        self.show_tab(tab_id);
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
            .and_then(|path| changed_on_disk(&path, &editor.on_disk(&editor.saved_text)));
        let (tab_id, title) = (tab.id, tab.title.clone());
        match changed {
            Ok(false) => self.write_tab(idx),
            Ok(true) => {
                self.show_tab(tab_id);
                self.modal = Some(ModalState::ConfirmOverwrite { tab_id, title });
                false
            }
            Err(err) => {
                self.show_tab(tab_id);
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
        let (tab_id, title) = (tab.id, tab.title.clone());
        let written =
            resolve_repo_path(&tab.repo_root, tab.source.file_path(), false).and_then(|path| {
                let text = editor.on_disk(&editor.text);
                fs::write(path, text.as_bytes()).map_err(|e| e.to_string())
            });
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
                self.show_tab(tab_id);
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
