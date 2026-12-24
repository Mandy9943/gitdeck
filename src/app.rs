mod agents;
mod commands;
mod dictation;
pub mod panes;
mod tabs;
mod worker_events;

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use eframe::CreationContext;
use egui::{Align, Color32, Frame, Key, Layout, Margin, Modifiers, RichText, Stroke};

use gitdeck::herdr::model::{AgentState, ChildTabs, Terminal, agents_by_repo};

use std::sync::mpsc;
use std::thread;

use gitdeck::dictation::model::{
    DownloadProgress, PARAKEET_V3, download, installed_dir, models_root,
};
use gitdeck::dictation::protocol::ChildEvent;
use gitdeck::dictation::replace::{apply_replacements, effective_replacements};

use crate::config::AppConfig;
use crate::dictation_service::{DictationService, ServiceEvent};
use crate::dictation_ui::{
    DictationBadge, DictationPhase, DictationSession, can_start, phrase_to_paste, route_text,
    should_stop,
};
use crate::docker_service::{DockerEvent, DockerHandle};
use crate::git::worktree::{self, TreeRoot};
use crate::git::{ChangeKind, DiffSource, RepoEntry, RepoId, resolve_repo_path};
use crate::herdr_service::{ConnState, HerdrEvent, HerdrHandle, HerdrRequest};
use crate::herdr_watch::AgentWatch;
use crate::theme;
use crate::ui::agent_term;
use crate::ui::agent_view::{self, AgentTabState};
use crate::ui::containers::DockerView;
use crate::ui::diff_view;
use crate::ui::graph;
use crate::ui::image_view::ImageTabState;
use crate::ui::modals;
use crate::ui::panes as panes_view;
use crate::ui::sidebar;
use crate::ui::term_text::paths_text;
use crate::ui::toolbar;
use crate::ui::{
    CommitFilesState, DirListing, EditorBuffer, FileTreeState, ModalState, OpenTab, RepoUiState,
    Side, TabMode, TabScope, Toast, UiCommand,
};
use crate::worker::{RepoWatcher, WorkerEvent, WorkerHandle, WorkerRequest, WorkspaceWatcher};

use panes::Panes;

const MAX_CACHED_COMMIT_FILES: usize = 64;

pub struct GitDeckApp {
    config: AppConfig,
    workspace: Option<PathBuf>,
    workspace_input: String,
    branch_filter: String,
    repos: Vec<RepoUiState>,
    /// Every file of the opened folder, repositories or not.
    workspace_files: FileTreeState,
    active_repo_root: Option<PathBuf>,
    only_changed_repos: bool,
    graph_section_open: bool,
    discovering: bool,
    generation: u64,
    next_tab_id: u64,
    next_load_id: u64,
    tabs: Vec<OpenTab>,
    panes: Panes,
    modal: Option<ModalState>,
    toast: Option<Toast>,
    worker: WorkerHandle,
    watcher: RepoWatcher,
    workspace_watcher: WorkspaceWatcher,
    was_focused: bool,
    /// The user already decided about unsaved edits; let the window close.
    quitting: bool,
    fetching_all: bool,
    last_focus_refresh: Instant,
    layout_dirty: bool,
    herdr: HerdrHandle,
    docker: DockerHandle,
    docker_view: DockerView,
    herdr_conn: ConnState,
    herdr_terminals: Vec<Terminal>,
    herdr_agents: HashMap<PathBuf, Vec<Terminal>>,
    agent_watch: AgentWatch,
    child_tabs: ChildTabs,
    dictation: Option<DictationService>,
    dictation_session: Option<DictationSession>,
    dictation_download: Option<mpsc::Receiver<DownloadProgress>>,
}

impl GitDeckApp {
    pub fn new(cc: &CreationContext<'_>, cli_workspace: Option<PathBuf>) -> Self {
        theme::apply_theme(&cc.egui_ctx);
        // Lets the Markdown preview show images referenced by local paths.
        egui_extras::install_image_loaders(&cc.egui_ctx);

        let config = AppConfig::load();
        let worker = WorkerHandle::new(cc.egui_ctx.clone());
        let herdr = HerdrHandle::start(cc.egui_ctx.clone());
        let docker = DockerHandle::start(cc.egui_ctx.clone());
        docker.set_shown(config.containers_view);
        let initial_ws = cli_workspace
            .filter(|p| p.exists())
            .or_else(|| config.last_workspace.clone().filter(|p| p.exists()));

        let mut app = Self {
            workspace_input: initial_ws
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_default(),
            workspace: None,
            branch_filter: String::new(),
            repos: Vec::new(),
            workspace_files: FileTreeState::default(),
            active_repo_root: None,
            only_changed_repos: false,
            graph_section_open: true,
            discovering: false,
            generation: 0,
            next_tab_id: 1,
            next_load_id: 0,
            tabs: Vec::new(),
            panes: Panes::default(),
            modal: None,
            toast: None,
            worker,
            watcher: RepoWatcher::empty(),
            workspace_watcher: WorkspaceWatcher::empty(),
            was_focused: true,
            quitting: false,
            fetching_all: false,
            last_focus_refresh: Instant::now(),
            layout_dirty: false,
            herdr,
            docker,
            docker_view: DockerView::default(),
            herdr_conn: ConnState::Connecting,
            herdr_terminals: Vec::new(),
            herdr_agents: HashMap::new(),
            agent_watch: AgentWatch::default(),
            child_tabs: ChildTabs::new(
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_millis() as u64),
            ),
            config,
            dictation: None,
            dictation_session: None,
            dictation_download: None,
        };

        if let Some(ws) = initial_ws {
            app.force_open_workspace(ws);
        }

        app
    }

    fn request_open_workspace(&mut self, root: PathBuf) {
        let dirty_count = self.dirty_count();
        if dirty_count > 0 {
            self.modal = Some(ModalState::ConfirmCloseWorkspace {
                target: root,
                dirty_count,
            });
        } else {
            self.force_open_workspace(root);
        }
    }

    fn force_open_workspace(&mut self, root: PathBuf) {
        let canonical = fs::canonicalize(&root).unwrap_or(root);
        if !canonical.is_dir() {
            self.push_toast(
                format!("Directory not found: {}", canonical.display()),
                None,
                true,
            );
            return;
        }

        self.modal = None;
        self.fetching_all = false;
        self.generation = self.generation.wrapping_add(1);
        self.workspace = Some(canonical.clone());
        self.workspace_input = canonical.display().to_string();
        self.repos.clear();
        // The explorer stays open across folders, but forgets the old folder's listings.
        self.workspace_files = FileTreeState {
            visible: self.workspace_files.visible,
            ..FileTreeState::default()
        };
        self.active_repo_root = None;
        self.tabs.clear();
        self.panes = Panes::default();
        self.discovering = true;
        self.watcher = RepoWatcher::empty();
        self.workspace_watcher = WorkspaceWatcher::empty();

        self.config.record_workspace(&canonical);
        self.config.save();

        self.worker.send(WorkerRequest::DiscoverRepos {
            generation: self.generation,
            root: canonical,
        });
    }

    fn new_repo_state(&self, workspace: &Path, path: PathBuf) -> RepoUiState {
        let rel = path
            .strip_prefix(workspace)
            .ok()
            .map(|p| p.to_string_lossy().into_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| ".".to_owned());
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("repo")
            .to_owned();
        let enabled = self.config.is_repo_enabled(workspace, &rel);
        RepoUiState::new(RepoEntry {
            id: RepoId(0),
            name,
            root: path,
            rel_path: rel,
            enabled,
            status: Default::default(),
            loading: enabled,
            error: None,
        })
    }

    /// Rebuilds the repo list from a discovery result. Repos that are still there keep
    /// their loaded state, so a live rediscovery does not reset the sidebar.
    fn apply_discovered_repos(&mut self, workspace: &Path, paths: Vec<PathBuf>) {
        let mut previous = std::mem::take(&mut self.repos);
        let mut added: Vec<PathBuf> = Vec::new();

        for (idx, path) in paths.into_iter().enumerate() {
            let kept = previous
                .iter()
                .position(|r| r.entry.root == path)
                .map(|pos| previous.swap_remove(pos));
            let mut repo = match kept {
                Some(repo) => repo,
                None => {
                    let repo = self.new_repo_state(workspace, path);
                    if repo.entry.enabled {
                        added.push(repo.entry.root.clone());
                    }
                    repo
                }
            };
            repo.entry.id = RepoId(idx);
            self.repos.push(repo);
        }

        for repo_root in added {
            self.refresh_repo_status(&repo_root);
        }
        self.regroup_agents();

        // Whatever is left in `previous` is gone from disk. Its tabs can no longer load;
        // only the ones with unsaved edits stay, so that work is not thrown away.
        let orphaned: Vec<u64> = self
            .tabs
            .iter()
            .filter(|tab| !tab.is_dirty() && previous.iter().any(|r| r.entry.root == tab.repo_root))
            .map(|tab| tab.id)
            .collect();
        self.force_close_tab_ids(&orphaned);

        let active_still_listed = self
            .active_repo_root
            .as_ref()
            .is_some_and(|active| self.repos.iter().any(|r| &r.entry.root == active));
        if !active_still_listed {
            self.active_repo_root = self
                .repos
                .iter()
                .find(|r| r.entry.enabled)
                .or_else(|| self.repos.first())
                .map(|r| r.entry.root.clone());
            if let Some(active) = self.active_repo_root.clone() {
                self.request_log(&active, false);
            }
        }
    }

    fn sync_watcher(&mut self, ctx: &egui::Context) {
        let enabled_roots: Vec<PathBuf> = self
            .repos
            .iter()
            .filter(|r| r.entry.enabled)
            .map(|r| r.entry.root.clone())
            .collect();
        self.watcher
            .set_repos(enabled_roots, self.worker.event_sender(), ctx.clone());
    }

    fn push_toast(&mut self, text: String, details: Option<String>, is_error: bool) {
        let duration = if is_error {
            Duration::from_secs(10)
        } else {
            Duration::from_secs(4)
        };
        self.toast = Some(Toast {
            text,
            details,
            is_error,
            expires_at: Instant::now() + duration,
        });
    }

    fn refresh_repo_status(&mut self, repo_root: &Path) {
        if let Some(repo) = self.repos.iter_mut().find(|r| r.entry.root == repo_root) {
            repo.entry.loading = true;
            repo.status_seq = repo.status_seq.wrapping_add(1);
            self.worker.send(WorkerRequest::RefreshRepo {
                generation: self.generation,
                status_seq: repo.status_seq,
                repo_root: repo.entry.root.clone(),
            });
        }
    }

    fn refresh_all_enabled(&mut self) {
        let roots: Vec<PathBuf> = self
            .repos
            .iter()
            .filter(|r| r.entry.enabled)
            .map(|r| r.entry.root.clone())
            .collect();
        for root in roots {
            self.refresh_repo_status(&root);
        }
        if let Some(active) = self.active_repo_root.clone() {
            self.request_log(&active, false);
        }
        self.refresh_open_working_tabs(None);
        self.refresh_workspace_tree();
    }

    fn request_log(&mut self, repo_root: &Path, append: bool) {
        let Some(repo) = self.repos.iter_mut().find(|r| r.entry.root == repo_root) else {
            return;
        };
        if append {
            repo.graph.limit = repo.graph.limit.saturating_add(200);
        }
        if repo.graph.loading {
            repo.graph.pending_log_refresh = true;
            return;
        }
        repo.graph.log_seq = repo.graph.log_seq.wrapping_add(1);
        repo.graph.loading = true;
        repo.graph.pending_log_refresh = false;
        repo.graph.error = None;
        self.worker.send(WorkerRequest::LoadLog {
            generation: self.generation,
            log_seq: repo.graph.log_seq,
            repo_root: repo_root.to_path_buf(),
            limit: repo.graph.limit,
            all_branches: repo.graph.all_branches,
        });
    }

    fn tree_state_mut(&mut self, tree: &TreeRoot) -> Option<&mut FileTreeState> {
        match tree {
            TreeRoot::Workspace(root) => {
                (self.workspace.as_ref() == Some(root)).then_some(&mut self.workspace_files)
            }
            TreeRoot::Repo(root) => self
                .repos
                .iter_mut()
                .find(|r| &r.entry.root == root)
                .map(|r| &mut r.files),
        }
    }

    /// Reloads the root and every expanded directory of a visible file tree, and
    /// drops the listings of collapsed ones.
    fn refresh_file_tree(&mut self, tree: &TreeRoot) {
        let generation = self.generation;
        let Some(state) = self.tree_state_mut(tree) else {
            return;
        };
        if !state.visible {
            return;
        }
        state
            .dirs
            .retain(|dir, _| dir.is_empty() || state.expanded.contains(dir));
        let wanted: Vec<String> = std::iter::once(String::new())
            .chain(state.expanded.iter().cloned())
            .collect();
        for dir in &wanted {
            // A listing already on screen stays until its replacement arrives.
            state.dirs.entry(dir.clone()).or_insert(DirListing::Loading);
        }
        for dir in wanted {
            self.worker.send(WorkerRequest::ListDir {
                generation,
                tree: tree.clone(),
                dir,
            });
        }
    }

    fn refresh_workspace_tree(&mut self) {
        if let Some(ws) = self.workspace.clone() {
            self.refresh_file_tree(&TreeRoot::Workspace(ws));
        }
    }

    /// Opens a file picked in the workspace tree: through its repository when it lives
    /// in one (so diff, stage and discard work), as a plain file otherwise.
    fn open_workspace_file(&mut self, path: String, start_in_edit: bool) {
        let Some(workspace) = self.workspace.clone() else {
            return;
        };
        let owner = worktree::owning_repo(
            &workspace,
            &path,
            self.repos.iter().map(|r| r.entry.root.as_path()),
        )
        .map(|(root, rel)| (root.to_path_buf(), rel));
        let (root, name, source) = match owner {
            Some((repo_root, rel)) => {
                let name = self
                    .repos
                    .iter()
                    .find(|r| r.entry.root == repo_root)
                    .map(|r| r.entry.name.clone())
                    .unwrap_or_default();
                (repo_root, name, DiffSource::WorkingFile { path: rel })
            }
            None => {
                let name = workspace
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("workspace")
                    .to_owned();
                (workspace, name, DiffSource::LooseFile { path })
            }
        };
        self.open_or_focus_tab(root, name, source, false, start_in_edit);
    }

    fn create_file(&mut self, tree: TreeRoot, path: String) {
        if self.tree_state_mut(&tree).is_none() {
            return;
        }
        match worktree::create_file(tree.path(), &path) {
            Ok(()) => {
                self.refresh_file_tree(&tree);
                match tree {
                    TreeRoot::Repo(repo_root) => {
                        let repo_name = self
                            .repos
                            .iter()
                            .find(|r| r.entry.root == repo_root)
                            .map(|r| r.entry.name.clone())
                            .unwrap_or_default();
                        self.refresh_repo_status(&repo_root);
                        self.open_or_focus_tab(
                            repo_root,
                            repo_name,
                            DiffSource::WorkingFile { path },
                            false,
                            true,
                        );
                    }
                    TreeRoot::Workspace(workspace) => {
                        let full = workspace.join(&path);
                        if let Some(repo) =
                            self.repos.iter().find(|r| full.starts_with(&r.entry.root))
                        {
                            let repo_root = repo.entry.root.clone();
                            self.refresh_repo_status(&repo_root);
                        }
                        // A brand-new file is opened to be written, Markdown or not.
                        self.open_workspace_file(path, true);
                    }
                }
            }
            Err(err) => {
                self.push_toast(format!("Could not create {path}"), Some(err), true);
            }
        }
    }

    fn handle_shortcuts(&mut self, ctx: &egui::Context, commands: &mut Vec<UiCommand>) {
        // A focused agent terminal gets ctrl+w, ctrl+r and the rest as keys of its own.
        let terminal_focused = agent_term::take_terminal_focus(ctx);
        if self.modal.is_some() || terminal_focused {
            return;
        }

        let ctrl_h = ctx
            .input(|i| i.modifiers.matches_logically(Modifiers::COMMAND) && i.key_pressed(Key::H));
        if ctrl_h {
            commands.push(UiCommand::ToggleHistory);
        }
        // Ctrl+Shift+T rather than Ctrl+`: the backtick is a dead key on Spanish layouts.
        // key_pressed counts auto-repeat; holding the keys must open one shell, not many.
        let new_terminal = ctx.input(|i| {
            i.events.iter().any(|e| {
                matches!(e, egui::Event::Key { key: Key::T, pressed: true, repeat: false, modifiers, .. }
                    if modifiers.matches_exact(Modifiers::COMMAND | Modifiers::SHIFT))
            })
        });
        let dictate = ctx.input(|i| {
            i.events.iter().any(|e| {
                matches!(e, egui::Event::Key { key, pressed: true, repeat: false, modifiers, .. }
                    if agent_term::is_dictation_toggle(*key, *modifiers))
            })
        });
        if dictate && let Some(address) = self.active_agent_address() {
            commands.push(UiCommand::ToggleDictation(address.to_owned()));
        }
        if new_terminal
            && let Some(folder) = self
                .active_repo_root
                .clone()
                .or_else(|| self.workspace.clone())
        {
            commands.push(UiCommand::NewTerminal(folder));
        }
        let (ctrl_r, ctrl_w, ctrl_shift_w, ctrl_s, ctrl_f, alt_down, alt_up) = ctx.input(|i| {
            // matches_logically ignores an extra Shift, so Ctrl+W must rule it out itself.
            let ctrl_any_w =
                i.modifiers.matches_logically(Modifiers::COMMAND) && i.key_pressed(Key::W);
            (
                i.modifiers.matches_logically(Modifiers::COMMAND) && i.key_pressed(Key::R),
                ctrl_any_w && !i.modifiers.shift,
                ctrl_any_w && i.modifiers.shift,
                i.modifiers.matches_logically(Modifiers::COMMAND) && i.key_pressed(Key::S),
                i.modifiers.matches_logically(Modifiers::COMMAND) && i.key_pressed(Key::F),
                i.modifiers.matches_logically(Modifiers::ALT) && i.key_pressed(Key::ArrowDown),
                i.modifiers.matches_logically(Modifiers::ALT) && i.key_pressed(Key::ArrowUp),
            )
        });

        if ctrl_r {
            commands.push(UiCommand::RefreshAll);
        }
        if ctrl_w && let Some(idx) = self.focused_idx() {
            commands.push(UiCommand::CloseTab(idx));
        }
        if ctrl_shift_w && !self.tabs.is_empty() {
            commands.push(UiCommand::CloseTabs(self.panes.focused(), TabScope::All));
        }
        if ctrl_s
            && let Some(idx) = self.focused_idx()
            && self.tabs.get(idx).is_some_and(|t| t.is_dirty())
        {
            commands.push(UiCommand::SaveTab(idx));
        }
        if ctrl_f
            && let Some(idx) = self.focused_idx()
            && let Some(tab) = self.tabs.get_mut(idx)
        {
            tab.search_open = !tab.search_open;
        }
        if (alt_down || alt_up)
            && let Some(idx) = self.focused_idx()
            && let Some(tab) = self.tabs.get_mut(idx)
        {
            tab.step_hunk(alt_down);
        }
    }

    fn show_status_bar(&mut self, ui: &mut egui::Ui, commands: &mut Vec<UiCommand>) {
        if let Some(toast) = &self.toast {
            let now = Instant::now();
            if now > toast.expires_at {
                self.toast = None;
            } else {
                ui.ctx().request_repaint_after(toast.expires_at - now);
            }
        }

        let frame = Frame::NONE
            .fill(theme::BG_HEADER)
            .stroke(Stroke::new(1.0, theme::BORDER));

        let segment = |ui: &mut egui::Ui, text: RichText, fill: Color32| {
            Frame::NONE
                .fill(fill)
                .inner_margin(Margin::symmetric(10, 3))
                .show(ui, |ui| ui.label(text.small()));
        };

        egui::Panel::bottom("status_bar")
            .exact_size(24.0)
            .frame(frame)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;

                    let active_tab = self.focused_idx().and_then(|idx| self.tabs.get(idx));
                    let mode = match active_tab.map(|tab| tab.mode) {
                        Some(TabMode::Edit) => "EDIT",
                        Some(TabMode::Diff) => "DIFF",
                        Some(TabMode::Preview) => "PREVIEW",
                        None => "READY",
                    };
                    segment(
                        ui,
                        RichText::new(mode).strong().color(theme::ON_ACCENT),
                        theme::ACCENT,
                    );

                    let active_repo = self
                        .active_repo_root
                        .as_deref()
                        .and_then(|root| self.repos.iter().find(|r| r.entry.root == root));
                    if let Some(repo) = active_repo {
                        let status = &repo.entry.status;
                        segment(
                            ui,
                            RichText::new(&repo.entry.name).color(theme::TEXT_BRIGHT),
                            theme::BG_RAISED,
                        );
                        segment(
                            ui,
                            RichText::new(format!(
                                "{} ↑{} ↓{}",
                                status.branch, status.ahead, status.behind
                            ))
                            .color(theme::TEXT_PRIMARY),
                            Color32::TRANSPARENT,
                        );
                    }
                    if let Some(session) = &self.dictation_session {
                        segment(
                            ui,
                            RichText::new(DictationBadge::of(&session.phase).label())
                                .color(theme::ACCENT),
                            Color32::TRANSPARENT,
                        );
                    }
                    let (herdr_text, herdr_color) = self.herdr_status_text();
                    segment(
                        ui,
                        RichText::new(herdr_text).color(herdr_color),
                        Color32::TRANSPARENT,
                    );
                    let history_label = if self.config.history_visible {
                        "History ▾"
                    } else {
                        "History ▸"
                    };
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new(history_label).small().color(theme::TEXT_PRIMARY),
                            )
                            .frame(false),
                        )
                        .on_hover_text("Show or hide the History panel (ctrl+h)")
                        .clicked()
                    {
                        commands.push(UiCommand::ToggleHistory);
                    }
                    if self.docker_view.loaded && self.docker_view.error.is_none() {
                        ui.add_space(8.0);
                        let running = self.docker_view.running();
                        let color = if running > 0 {
                            theme::STATUS_SUCCESS
                        } else {
                            theme::TEXT_MUTED
                        };
                        let text = format!("Docker ● {running}/{}", self.docker_view.total());
                        if ui
                            .add(egui::Button::new(RichText::new(text).small().color(color)).frame(false))
                            .on_hover_text("Running containers; click to show or hide them")
                            .clicked()
                        {
                            let show = !self.config.containers_view;
                            commands.push(UiCommand::ShowContainers(show));
                        }
                    }
                    if let Some(tab) = active_tab {
                        segment(
                            ui,
                            RichText::new(tab.source.file_path()).color(theme::TEXT_MUTED),
                            Color32::TRANSPARENT,
                        );
                    }

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(
                            RichText::new(concat!(
                                "v",
                                env!("GITDECK_VERSION"),
                                " · ",
                                env!("GITDECK_BUILD_COMMIT")
                            ))
                            .small()
                            .color(theme::TEXT_MUTED),
                        )
                        .on_hover_text(concat!("Built from commit ", env!("GITDECK_BUILD_COMMIT"), " (", env!("GITDECK_BUILD_DATE"), ")"));
                        ui.separator();
                        if let Some(toast) = &self.toast {
                            if let Some(details) = &toast.details
                                && ui
                                    .button(RichText::new("Details").small())
                                    .clicked()
                            {
                                commands.push(UiCommand::ShowErrorDetails {
                                    title: toast.text.clone(),
                                    details: details.clone(),
                                });
                            }
                            ui.label(
                                RichText::new(&toast.text)
                                    .small()
                                    .color(if toast.is_error {
                                        theme::STATUS_ERROR
                                    } else {
                                        theme::STATUS_SUCCESS
                                    }),
                            );
                        } else {
                            ui.add_space(10.0);
                            ui.label(
                                RichText::new(
                                    "ctrl+r refresh · ctrl+f find · ctrl+h history · alt+↓/↑ hunk · ctrl+w close",
                                )
                                .small()
                                .color(theme::TEXT_MUTED),
                            );
                        }
                    });
                });
            });
    }
}

/// The changes list and the file tree address the same file on disk through
/// different sources; both must land on one tab so there is a single edit buffer.
fn same_tab_target(open: &DiffSource, requested: &DiffSource) -> bool {
    if open == requested {
        return true;
    }
    match (open.working_path(), requested.working_path()) {
        (Some(a), Some(b)) => a == b,
        _ => false,
    }
}

fn prune_commit_files_cache(repo: &mut RepoUiState) {
    if repo.graph.commit_files.is_empty() {
        return;
    }
    let valid: HashSet<&str> = repo.graph.commits.iter().map(|c| c.hash.as_str()).collect();
    repo.graph
        .commit_files
        .retain(|hash, _| valid.contains(hash.as_str()));
    if repo.graph.commit_files.len() > MAX_CACHED_COMMIT_FILES {
        let keep_hash = repo.graph.expanded_commit.clone();
        repo.graph
            .commit_files
            .retain(|hash, _| keep_hash.as_deref() == Some(hash.as_str()));
    }
}

impl eframe::App for GitDeckApp {
    /// Also runs while the window is minimized, unlike `ui`.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.guard_window_close(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();

        // Refresh on window regain focus
        let focused = ctx.input(|i| i.focused);
        if !self.was_focused
            && focused
            && self.last_focus_refresh.elapsed() > Duration::from_millis(1500)
        {
            self.last_focus_refresh = Instant::now();
            self.refresh_all_enabled();
        }
        self.was_focused = focused;

        self.drain_worker_events(&ctx);
        self.drain_herdr_events(&ctx);
        self.drain_docker_events();
        self.poll_agent_activity(&ctx, focused);
        self.mark_visible_agents_seen(&ctx);
        self.tick_dictation(&ctx);
        if let Some(notice) = self.config.notice.take() {
            self.push_toast(notice.clone(), Some(notice), true);
        }

        let mut commands = Vec::new();
        self.handle_shortcuts(&ctx, &mut commands);

        let prev_sidebar_w = self.config.sidebar_width;
        let prev_history_h = self.config.history_height;
        let prev_pane_split = self.config.pane_split;

        toolbar::show_toolbar(
            ui,
            self.workspace.as_deref(),
            &mut self.workspace_input,
            &self.config.recent_workspaces,
            &self.repos,
            self.active_repo_root.as_deref(),
            &mut self.branch_filter,
            self.config.font_size,
            self.discovering,
            self.fetching_all,
            &mut commands,
        );

        self.show_status_bar(ui, &mut commands);

        sidebar::show_sidebar(
            ui,
            self.workspace.as_deref(),
            &self.workspace_files,
            &mut self.repos,
            self.active_repo_root.as_deref(),
            &mut self.only_changed_repos,
            &mut self.config.sidebar_width,
            &self.herdr_agents,
            self.config.containers_view.then_some(&self.docker_view),
            &mut commands,
        );

        if self.config.history_visible {
            graph::show_history_dock(
                ui,
                &mut self.repos,
                self.active_repo_root.as_deref(),
                &mut self.graph_section_open,
                &mut self.config.history_height,
                &mut commands,
            );
        }

        panes_view::show_central_area(
            ui,
            &mut self.tabs,
            &mut self.panes,
            &mut self.config.pane_split,
            &self.repos,
            self.config.split_diff,
            self.config.font_size,
            &self.herdr_terminals,
            &mut commands,
        );

        modals::show_modals(&ctx, &mut self.modal, &mut commands);

        if (self.config.sidebar_width - prev_sidebar_w).abs() > 1.0
            || (self.config.history_height - prev_history_h).abs() > 1.0
            || self.config.pane_split != prev_pane_split
        {
            self.layout_dirty = true;
        }
        if self.layout_dirty && !ctx.input(|i| i.pointer.any_down()) {
            self.layout_dirty = false;
            self.config.save();
        }

        self.process_commands(commands, &ctx);
        self.load_visible_tabs();
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        // Closing its stdin makes the dictation child exit and free the model.
        self.dictation = None;
        self.config.save();
    }
}
