//! Getting to a file: by name, from the trees or from a path an agent printed.

use super::*;

impl GitDeckApp {
    /// Opens the box of Ctrl+P. The list is asked for again each time; until it arrives
    /// the last one is used.
    pub(super) fn open_palette(&mut self, query: &str) {
        let Some(workspace) = self.workspace.clone() else {
            return;
        };
        self.file_list_seq += 1;
        self.worker.send(WorkerRequest::ListFiles {
            seq: self.file_list_seq,
            repos: self
                .repos
                .iter()
                .filter(|r| r.entry.enabled)
                .map(|r| r.entry.root.clone())
                .collect(),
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
            .is_some_and(|idx| !self.tabs[idx].is_file_tab());
        let side = if on_agent {
            Side::Left
        } else {
            self.panes.focused()
        };
        if other { side.other() } else { side }
    }

    /// Text and images open here; the rest, with the default application.
    pub(super) fn open_found(&mut self, file: FoundFile, line: Option<usize>, side: Option<Side>) {
        let full = file.full_path();
        let has_tab = self.tabs.iter().any(|t| {
            t.repo_root == file.root && t.source.working_path() == Some(file.path.as_str())
        });
        if !has_tab && !opens_here(&full) {
            self.worker.send(WorkerRequest::OpenPath(full));
            return;
        }
        let start_in_edit = line.is_some() || !gitdeck::media::is_markdown_path(&file.path);
        self.show_file(file, start_in_edit, side);
        if let Some(line) = line {
            self.go_to_line(line);
        }
    }

    /// Opens a file picked in the workspace tree.
    pub(super) fn open_workspace_file(&mut self, path: String, start_in_edit: bool) {
        if let Some(file) = self.workspace_file(path) {
            self.show_file(file, start_in_edit, None);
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
            Some(file) => self.open_found(file, line, None),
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
    fn show_file(&mut self, file: FoundFile, start_in_edit: bool, side: Option<Side>) {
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
        self.open_or_focus_tab(root, name, source, false, start_in_edit, side);
    }
}

fn opens_here(path: &Path) -> bool {
    path.is_file()
        && (gitdeck::media::is_image_path(&path.to_string_lossy()) || !diff::is_binary_file(path))
}
