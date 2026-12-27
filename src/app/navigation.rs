//! Getting to a file: by name, from the trees or from a path an agent printed.

use super::*;

impl GitDeckApp {
    /// Opens the box of Ctrl+P. The list is asked for again each time; until it arrives
    /// the last one is used.
    pub(super) fn open_palette(&mut self, ctx: &egui::Context, query: &str) {
        let Some(workspace) = self.workspace.clone() else {
            return;
        };
        self.file_list_seq += 1;
        self.worker.send(WorkerRequest::ListFiles {
            seq: self.file_list_seq,
            repos: self.enabled_repos(),
            workspace,
        });
        let focused = self.panes.focused_tab();
        let mut open: Vec<&OpenTab> = self.tabs.iter().filter(|t| t.is_file_tab()).collect();
        // The one already in view is the last one to look for.
        open.sort_by_key(|t| Some(t.id) == focused);
        let open = open.into_iter().filter_map(|t| {
            Some(FoundFile {
                root: t.repo_root.clone(),
                path: t.source.working_path()?.to_owned(),
            })
        });
        self.keyboard_before = ctx.memory(|m| m.focused());
        self.modal = Some(ModalState::Palette(PaletteState::new(
            query,
            self.found_files.clone(),
            open.collect(),
        )));
    }

    pub(super) fn files_listed(
        &mut self,
        seq: u64,
        files: Vec<FoundFile>,
        errors: Vec<(PathBuf, String)>,
    ) {
        if seq != self.file_list_seq {
            return;
        }
        let files = Arc::new(files);
        if let Some(ModalState::Palette(palette)) = &mut self.modal {
            palette.set_files(Arc::clone(&files));
        }
        self.found_files = Some(files);
        if !errors.is_empty() {
            let details: Vec<String> = errors
                .iter()
                .map(|(repo, err)| format!("{}: {err}", repo.display()))
                .collect();
            self.push_toast(
                format!("Could not list the files of {} repos", errors.len()),
                Some(details.join("\n")),
                true,
            );
        }
    }

    /// Gives the keyboard back to the tab that had it.
    pub(super) fn return_keyboard(&mut self) {
        if let Some(idx) = self.focused_idx() {
            self.tabs[idx].just_shown = true;
        }
    }

    pub(super) fn go_to_line(&mut self, line: usize) {
        if let Some(idx) = self.focused_idx() {
            self.tabs[idx].go_to_line(line);
        }
    }

    /// Where a file chosen by name opens: the focused side, but not on top of an agent.
    pub(super) fn side_for_file(&self, other: bool) -> Side {
        let on_agent = self
            .focused_idx()
            .is_some_and(|idx| self.tabs[idx].agent.is_some());
        let side = if on_agent {
            Side::Left
        } else {
            self.panes.focused()
        };
        if other { side.other() } else { side }
    }

    /// Text and images open here; the rest, with the default application.
    pub(super) fn open_found(&mut self, file: FoundFile, line: Option<usize>, place: NewTab) {
        let full = file.full_path();
        let has_tab = self.tabs.iter().any(|t| {
            t.repo_root == file.root && t.source.working_path() == Some(file.path.as_str())
        });
        if !has_tab && !opens_here(&full) {
            self.worker.send(WorkerRequest::OpenPath(full));
            return;
        }
        let start_in_edit = line.is_some() || !gitdeck::media::is_markdown_path(&file.path);
        self.show_file(file, start_in_edit, place);
        if let Some(line) = line {
            self.go_to_line(line);
        }
    }

    fn enabled_repos(&self) -> Vec<PathBuf> {
        let enabled = self.repos.iter().filter(|r| r.entry.enabled);
        enabled.map(|r| r.entry.root.clone()).collect()
    }

    pub(super) fn search_tab(&mut self) -> Option<&mut OpenTab> {
        self.tabs.iter_mut().find(|t| t.search.is_some())
    }

    /// Opens the search tab, or goes back to it, with the text selected in the editor.
    pub(super) fn open_search(&mut self, ctx: &egui::Context) {
        let Some(workspace) = self.workspace.clone() else {
            return;
        };
        let selected = self
            .focused_idx()
            .and_then(|idx| editor_view::selected_text(ctx, &self.tabs[idx]))
            .filter(|text| !text.trim().is_empty() && !text.contains('\n'));
        let id = match self.search_tab() {
            Some(tab) => tab.id,
            None => {
                let id = self.next_tab_id;
                self.next_tab_id += 1;
                self.tabs.push(new_search_tab(id, workspace));
                id
            }
        };
        self.show_tab(id);
        if let Some(text) = selected {
            if let Some(search) = self.search_tab().and_then(|t| t.search.as_mut()) {
                search.query.text = text;
            }
            self.run_search();
        }
    }

    pub(super) fn run_search(&mut self) {
        let Some(workspace) = self.workspace.clone() else {
            return;
        };
        self.search_seq += 1;
        let (seq, repos) = (self.search_seq, self.enabled_repos());
        let Some(search) = self.search_tab().and_then(|t| t.search.as_mut()) else {
            return;
        };
        search.start(seq);
        let query = search.query.clone();
        self.worker.search(seq, repos, workspace, query);
    }

    pub(super) fn stop_search(&mut self) {
        self.search_seq += 1;
        self.worker.stop_search(self.search_seq);
    }

    pub(super) fn open_hit(&mut self, hit: FoundHit, beside: bool) {
        let Some(list_side) = self.search_tab().map(|t| t.side) else {
            return;
        };
        let side = self.panes.result_side(list_side, beside);
        self.open_found(hit.file, Some(hit.line), NewTab::Passing(side));
    }

    /// F4 and Shift+F4: the results are walked without going back to the list.
    pub(super) fn open_next_result(&mut self, forward: bool) {
        let search = self.search_tab().and_then(|t| t.search.as_mut());
        if let Some(hit) = search.and_then(|search| search.step(forward)) {
            self.open_hit(hit, false);
        }
    }

    /// Opens a file picked in the workspace tree.
    pub(super) fn open_workspace_file(&mut self, path: String, start_in_edit: bool) {
        if let Some(file) = self.workspace_file(path) {
            self.show_file(file, start_in_edit, NewTab::Default);
        }
    }

    pub(super) fn open_clicked_path(&mut self, path: PathBuf, line: Option<usize>) {
        let inside = self
            .workspace
            .as_deref()
            .filter(|_| opens_here(&path))
            .and_then(|ws| worktree::workspace_relative(ws, &path))
            .and_then(|inside| self.workspace_file(inside));
        match inside {
            Some(file) => self.open_found(file, line, NewTab::Default),
            None => self.worker.send(WorkerRequest::OpenPath(path)),
        }
    }

    /// A path of the workspace, seen from its repository when it lives in one.
    fn workspace_file(&self, path: String) -> Option<FoundFile> {
        let workspace = self.workspace.as_deref()?;
        let roots = self.repos.iter().map(|r| r.entry.root.as_path());
        Some(match worktree::owning_repo(workspace, &path, roots) {
            Some((root, path)) => FoundFile {
                root: root.to_path_buf(),
                path,
            },
            None => FoundFile {
                root: workspace.to_path_buf(),
                path,
            },
        })
    }

    /// Through its repository when it has one (so diff, stage and discard work), as a
    /// plain file otherwise.
    fn show_file(&mut self, file: FoundFile, start_in_edit: bool, place: NewTab) {
        let FoundFile { root, path } = file;
        let repo = self.repos.iter().find(|r| r.entry.root == root);
        let (name, source) = match repo {
            Some(repo) => (repo.entry.name.clone(), DiffSource::WorkingFile { path }),
            None => {
                let name = root.file_name().and_then(|n| n.to_str());
                let name = name.unwrap_or("workspace").to_owned();
                (name, DiffSource::LooseFile { path })
            }
        };
        self.open_or_focus_tab(root, name, source, false, start_in_edit, place);
    }
}

/// The keyboard goes back to `widget`. A dialog keeps it until the frame after it closes.
pub(super) fn give_back(ctx: &egui::Context, widget: &mut Option<egui::Id>) {
    if ctx.memory(|m| m.top_modal_layer().is_some()) {
        ctx.request_repaint();
    } else if let Some(id) = widget.take() {
        ctx.memory_mut(|m| m.request_focus(id));
    }
}

fn new_search_tab(id: u64, workspace: PathBuf) -> OpenTab {
    // Like an agent's: a source that is never loaded nor taken for a file on disk.
    let source = DiffSource::CommitFile {
        hash: "workspace-search".to_owned(),
        parent_hash: None,
        path: "search".to_owned(),
        orig_path: None,
    };
    let mut tab = OpenTab::new_loading(id, workspace, String::new(), source, false);
    tab.title = "Search".to_owned();
    tab.loading = false;
    tab.stale = false;
    tab.search = Some(SearchTabState::default());
    tab
}

fn opens_here(path: &Path) -> bool {
    path.is_file()
        && (gitdeck::media::is_image_path(&path.to_string_lossy()) || !diff::is_binary_file(path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dialog_that_is_cancelled_gives_the_keyboard_back() {
        let ctx = egui::Context::default();
        let field = egui::Id::unique("commit message");
        let mut text = String::new();
        let mut before = None;
        let mut frame = |events: Vec<egui::Event>, dialog: bool| {
            let input = egui::RawInput {
                events,
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                if !dialog {
                    give_back(ui.ctx(), &mut before);
                }
                ui.add(egui::TextEdit::singleline(&mut text).id(field));
                if dialog {
                    egui::Modal::new(egui::Id::unique("box")).show(ui.ctx(), |ui| {
                        ui.text_edit_singleline(&mut String::new()).request_focus();
                    });
                    before = Some(field);
                }
            });
            output.textures_delta.clear();
            text.clone()
        };
        frame(Vec::new(), false);
        frame(Vec::new(), true);
        frame(Vec::new(), true);
        frame(Vec::new(), false);
        frame(Vec::new(), false);
        assert_eq!(frame(vec![egui::Event::Text("a".into())], false), "a");
        frame(vec![egui::Event::Text("b".into())], false);
        assert_eq!(before, None, "only once");
    }
}
