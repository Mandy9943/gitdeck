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
use crate::herdr_watch::AgentWatch;
use crate::ui::containers::DockerView;
use crate::herdr_service::{ConnState, HerdrEvent, HerdrHandle, HerdrRequest};
use crate::git::worktree::{self, TreeRoot};
use crate::git::{ChangeKind, DiffSource, RepoEntry, RepoId, resolve_repo_path};
use crate::theme;
use crate::ui::diff_view;
use crate::ui::image_view::ImageTabState;
use crate::ui::agent_term;
use crate::ui::term_text::paths_text;
use crate::ui::agent_view::{self, AgentTabState};
use crate::ui::graph;
use crate::ui::modals;
use crate::ui::sidebar;
use crate::ui::toolbar;
use crate::ui::{
    CommitFilesState, DirListing, EditorBuffer, FileTreeState, ModalState, OpenTab, RepoUiState,
    TabMode, TabScope, Toast, UiCommand,
};
use crate::worker::{RepoWatcher, WorkerEvent, WorkerHandle, WorkerRequest, WorkspaceWatcher};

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
    tabs: Vec<OpenTab>,
    active_tab: Option<usize>,
    h_scroll: f32,
    modal: Option<ModalState>,
    toast: Option<Toast>,
    worker: WorkerHandle,
    watcher: RepoWatcher,
    workspace_watcher: WorkspaceWatcher,
    was_focused: bool,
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
            tabs: Vec::new(),
            active_tab: None,
            h_scroll: 0.0,
            modal: None,
            toast: None,
            worker,
            watcher: RepoWatcher::empty(),
            workspace_watcher: WorkspaceWatcher::empty(),
            was_focused: true,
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
        let dirty_count = self.tabs.iter().filter(|t| t.is_dirty()).count();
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
        self.active_tab = None;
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

    /// An agent tab whose terminal left the list keeps its last screen, marked finished;
    /// a reconnect lists it again.
    fn note_agent_changes(&mut self, next: &[Terminal]) {
        for tab in &mut self.tabs {
            let Some(agent) = tab.agent.as_mut() else {
                continue;
            };
            match next.iter().find(|t| t.address == agent.address) {
                Some(t) => {
                    agent.finished = false;
                    t.tab_title().clone_into(&mut tab.title);
                }
                None => agent.finished = true,
            }
        }
    }

    fn agent_tab_index(&self, address: &str) -> Option<usize> {
        self.tabs
            .iter()
            .position(|t| t.agent.as_ref().is_some_and(|a| a.address == address))
    }

    fn open_agent_tab(&mut self, address: String) {
        if let Some(idx) = self.agent_tab_index(&address) {
            self.active_tab = Some(idx);
            return;
        }
        let tab = self.new_agent_tab(address);
        self.tabs.push(tab);
        self.active_tab = Some(self.tabs.len() - 1);
    }

    /// Opens an agent that `parent` started right after the parent's tab (and its other
    /// children's), leaving the tab the user is looking at in front.
    fn open_child_agent_tab(&mut self, address: String, parent: &str) {
        if self.agent_tab_index(&address).is_some() {
            return;
        }
        let Some(parent_idx) = self.agent_tab_index(parent) else {
            return;
        };
        let parent_of = |addr: &str| {
            self.herdr_terminals
                .iter()
                .find(|t| t.address == addr)
                .and_then(|t| t.parent.as_deref())
        };
        let at = self
            .tabs
            .iter()
            .enumerate()
            .skip(parent_idx + 1)
            .take_while(|(_, t)| {
                t.agent
                    .as_ref()
                    .is_some_and(|a| parent_of(&a.address) == Some(parent))
            })
            .last()
            .map_or(parent_idx, |(i, _)| i)
            + 1;
        let tab = self.new_agent_tab(address);
        self.tabs.insert(at, tab);
        if let Some(active) = self.active_tab.as_mut()
            && *active >= at
        {
            *active += 1;
        }
    }

    fn new_agent_tab(&mut self, address: String) -> OpenTab {
        let terminal = self.herdr_terminals.iter().find(|t| t.address == address);
        let title = terminal.map_or(address.clone(), |t| t.tab_title().to_owned());
        let (repo_root, repo_name) = self
            .herdr_agents
            .iter()
            .find(|(_, list)| list.iter().any(|t| t.address == address))
            .and_then(|(root, _)| self.repos.iter().find(|r| &r.entry.root == root))
            .map(|r| (r.entry.root.clone(), r.entry.name.clone()))
            .unwrap_or_default();

        let tab_id = self.next_tab_id;
        self.next_tab_id += 1;
        // Agent tabs reuse OpenTab; a CommitFile source keeps them out of working-tree reloads.
        let source = DiffSource::CommitFile {
            hash: "herdr-agent".to_owned(),
            parent_hash: None,
            path: address.clone(),
            orig_path: None,
        };
        let mut tab = OpenTab::new_loading(tab_id, repo_root, repo_name, source, false);
        tab.title = title;
        tab.subtitle = "Herdr agent".to_owned();
        tab.loading = false;
        tab.agent = Some(AgentTabState::new(address));
        tab
    }

    fn paste_into_agent(&mut self, address: &str, paths: &[PathBuf]) {
        if paths.is_empty() {
            return;
        }
        let agent = self
            .tabs
            .iter_mut()
            .filter_map(|t| t.agent.as_mut())
            .find(|a| a.address == address);
        if let Some(agent) = agent {
            agent.term.paste(&paths_text(paths));
        }
    }

    fn tick_agent_tab(&mut self, ctx: &egui::Context) {
        let focused = ctx.input(|i| i.focused);
        let Some(tab) = self.active_tab.and_then(|i| self.tabs.get_mut(i)) else {
            return;
        };
        let Some(agent) = tab.agent.as_mut() else {
            return;
        };
        let Some(terminal) = self.herdr_terminals.iter().find(|t| t.address == agent.address)
        else {
            return;
        };
        if focused && let Some(turn) = agent_view::seen_to_write(terminal, agent.seen_written) {
            agent.seen_written = Some(turn);
            self.herdr.request(HerdrRequest::MarkSeen {
                address: agent.address.clone(),
                turn,
            });
        }
    }

    fn poll_agent_activity(&mut self, ctx: &egui::Context, window_focused: bool) {
        let on_view = self
            .active_tab
            .and_then(|i| self.tabs.get(i))
            .and_then(|t| t.agent.as_ref())
            .filter(|_| window_focused)
            .map(|a| a.address.clone());
        if self.agent_watch.poll(on_view.as_deref(), ctx) {
            self.agent_watch.apply(&mut self.herdr_terminals);
            self.regroup_agents();
        }
    }

    fn regroup_agents(&mut self) {
        // The workspace folder is a root too, so an orchestrator agent started in the
        // parent folder (not a repo) still has a place; repos nested in it win.
        let mut roots: Vec<PathBuf> = self.repos.iter().map(|r| r.entry.root.clone()).collect();
        if let Some(ws) = &self.workspace
            && !roots.contains(ws)
        {
            roots.push(ws.clone());
        }
        self.herdr_agents = agents_by_repo(&self.herdr_terminals, &roots);
    }

    fn drain_docker_events(&mut self) {
        while let Some(event) = self.docker.try_recv() {
            match event {
                DockerEvent::Snapshot(Ok(snapshot)) => {
                    self.docker_view.groups = snapshot.groups;
                    self.docker_view.images = snapshot.images;
                    self.docker_view.error = None;
                    self.docker_view.loaded = true;
                }
                DockerEvent::Snapshot(Err(error)) => {
                    self.docker_view.error = Some(error);
                    self.docker_view.loaded = true;
                }
                DockerEvent::Done(label) => self.push_toast(label, None, false),
                DockerEvent::Error(text) => self.push_toast(text, None, true),
            }
        }
    }

    /// Logs and shells of containers run in an hc terminal tab, like any console.
    fn open_docker_terminal(&mut self, argv: Vec<String>) {
        let folder = dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"));
        self.herdr.request(HerdrRequest::OpenShell { folder, argv });
    }

    fn drain_herdr_events(&mut self, ctx: &egui::Context) {
        while let Some(event) = self.herdr.try_recv() {
            match event {
                HerdrEvent::Conn(state) => self.herdr_conn = state,
                HerdrEvent::Launched { address } => self.open_agent_tab(address),
                HerdrEvent::Terminals(mut terminals) => {
                    self.note_agent_changes(&terminals);
                    self.agent_watch.sync(&terminals, ctx);
                    self.agent_watch.apply(&mut terminals);
                    self.herdr_terminals = terminals;
                    self.regroup_agents();
                    let with_tab: HashSet<String> = self
                        .tabs
                        .iter()
                        .filter_map(|t| t.agent.as_ref().map(|a| a.address.clone()))
                        .collect();
                    let children = self
                        .child_tabs
                        .to_open(&self.herdr_terminals, |a| with_tab.contains(a));
                    for (child, parent) in children {
                        self.open_child_agent_tab(child, &parent);
                    }
                }
                HerdrEvent::Done { label } => self.push_toast(label, None, false),
                HerdrEvent::Error { text } => self.push_toast(text, None, true),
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

    fn active_agent_address(&self) -> Option<&str> {
        self.active_tab
            .and_then(|i| self.tabs.get(i))
            .and_then(|t| t.agent.as_ref())
            .map(|a| a.address.as_str())
    }

    fn agent_tab_mut(&mut self, address: &str) -> Option<&mut AgentTabState> {
        self.tabs
            .iter_mut()
            .filter_map(|t| t.agent.as_mut())
            .find(|a| a.address == address)
    }

    fn toggle_dictation(&mut self, address: String, ctx: &egui::Context) {
        if let Some(session) = &self.dictation_session {
            let busy_elsewhere =
                session.phase == DictationPhase::Flushing && session.target != address;
            self.stop_dictation();
            if busy_elsewhere {
                self.push_toast(
                    "Still transcribing the last dictation; try again in a moment".to_owned(),
                    None,
                    false,
                );
            }
        }
        if !can_start(self.dictation_session.as_ref()) {
            return;
        }
        if !self
            .agent_tab_mut(&address)
            .is_some_and(|a| a.term.is_live())
        {
            self.push_toast("This agent is not connected yet".to_owned(), None, true);
            return;
        }
        let Some(root) = models_root() else {
            self.push_toast(
                "No data folder to keep the voice model in".to_owned(),
                None,
                true,
            );
            return;
        };
        match installed_dir(&PARAKEET_V3, &root) {
            Some(model_dir) => self.start_dictation(address, model_dir, ctx),
            None => {
                self.modal = Some(ModalState::DictationModel {
                    address,
                    progress: None,
                });
            }
        }
    }

    fn start_dictation(&mut self, address: String, model_dir: PathBuf, ctx: &egui::Context) {
        let service = self.dictation.get_or_insert_with(|| {
            let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("gitdeck"));
            let mut service = DictationService::new(exe, model_dir);
            service.set_repaint(ctx.clone());
            service
        });
        match service.start() {
            Ok(()) => {
                self.dictation_session = Some(DictationSession {
                    target: address,
                    phase: DictationPhase::Loading,
                    pasted_any: false,
                });
            }
            Err(e) => self.push_toast(e, None, true),
        }
    }

    /// The phrase being spoken still arrives, in the same tab.
    fn stop_dictation(&mut self) {
        let Some(session) = self.dictation_session.as_mut() else {
            return;
        };
        if session.phase != DictationPhase::Flushing {
            session.phase = DictationPhase::Flushing;
            if let Some(service) = self.dictation.as_mut() {
                service.stop();
            }
        }
    }

    fn paste_dictated(&mut self, text: &str) {
        let Some(session) = &self.dictation_session else {
            return;
        };
        let target = route_text(session).to_owned();
        let replacements = effective_replacements(&self.config.dictation_replacements);
        let piece = phrase_to_paste(&apply_replacements(text, &replacements), session.pasted_any);
        let Some(agent) = self.agent_tab_mut(&target) else {
            self.push_toast(
                "The dictated tab was closed; a phrase was dropped".to_owned(),
                Some(text.to_owned()),
                true,
            );
            return;
        };
        agent.term.paste(&piece);
        if let Some(session) = self.dictation_session.as_mut() {
            session.pasted_any = true;
        }
    }

    fn tick_dictation(&mut self, ctx: &egui::Context) {
        self.poll_dictation_download(ctx);
        let events = self
            .dictation
            .as_mut()
            .map(DictationService::poll)
            .unwrap_or_default();
        for event in events {
            match event {
                ServiceEvent::Child(ChildEvent::Ready) => {}
                ServiceEvent::Child(ChildEvent::Listening) => {
                    if let Some(s) = self.dictation_session.as_mut()
                        && s.phase == DictationPhase::Loading
                    {
                        s.phase = DictationPhase::Listening;
                    }
                }
                ServiceEvent::Child(ChildEvent::Text(text)) => self.paste_dictated(&text),
                ServiceEvent::Child(ChildEvent::Idle) => {
                    if self
                        .dictation_session
                        .as_ref()
                        .is_some_and(|s| s.phase == DictationPhase::Flushing)
                    {
                        self.dictation_session = None;
                    }
                }
                ServiceEvent::Child(ChildEvent::Error(msg)) => {
                    self.dictation_session = None;
                    self.push_toast(format!("Dictation: {msg}"), None, true);
                }
                ServiceEvent::Exited => {
                    if self.dictation_session.take().is_some() {
                        self.push_toast("Dictation stopped unexpectedly".to_owned(), None, true);
                    }
                }
            }
        }

        if let Some(session) = &self.dictation_session
            && session.phase != DictationPhase::Flushing
        {
            let target = session.target.clone();
            let live = self
                .agent_tab_mut(&target)
                .is_some_and(|a| a.term.is_live());
            if !live {
                self.push_toast("The dictated agent disconnected".to_owned(), None, true);
                self.stop_dictation();
            } else if should_stop(&target, self.active_agent_address()) {
                self.stop_dictation();
            }
        }

        let badge = self
            .dictation_session
            .as_ref()
            .map(|s| (s.target.clone(), DictationBadge::of(&s.phase)));
        for agent in self.tabs.iter_mut().filter_map(|t| t.agent.as_mut()) {
            agent.dictation = badge
                .as_ref()
                .filter(|(target, _)| *target == agent.address)
                .map(|(_, b)| *b);
        }
    }

    fn download_dictation_model(&mut self, address: String, ctx: &egui::Context) {
        let Some(root) = models_root() else {
            return;
        };
        let (tx, rx) = mpsc::channel();
        let repaint = ctx.clone();
        thread::spawn(move || {
            let _ = download(&PARAKEET_V3, &root, &|progress| {
                let _ = tx.send(progress);
                repaint.request_repaint();
            });
        });
        self.dictation_download = Some(rx);
        self.modal = Some(ModalState::DictationModel {
            address,
            progress: Some(DownloadProgress::Bytes {
                done: 0,
                total: PARAKEET_V3.archive_bytes,
            }),
        });
    }

    fn poll_dictation_download(&mut self, ctx: &egui::Context) {
        let Some(rx) = &self.dictation_download else {
            return;
        };
        let updates: Vec<DownloadProgress> = rx.try_iter().collect();
        for update in updates {
            match update {
                DownloadProgress::Done(dir) => {
                    self.dictation_download = None;
                    if let Some(ModalState::DictationModel { address, .. }) = self.modal.take() {
                        self.start_dictation(address, dir, ctx);
                    }
                }
                other => {
                    if matches!(other, DownloadProgress::Failed(_)) {
                        self.dictation_download = None;
                    }
                    if let Some(ModalState::DictationModel { progress, .. }) = self.modal.as_mut() {
                        *progress = Some(other);
                    }
                }
            }
        }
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

    fn refresh_open_working_tabs(&mut self, only_repo: Option<&Path>) {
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

    fn drain_worker_events(&mut self, ctx: &egui::Context) {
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
                        if status_seq < repo.status_seq {
                            continue;
                        }
                        repo.entry.loading = false;
                        match result {
                            Ok(st) => {
                                repo.entry.status = st;
                                repo.entry.error = None;
                            }
                            Err(err) => {
                                repo.entry.error = Some(err);
                            }
                        }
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
                    result,
                } => {
                    if generation != self.generation {
                        continue;
                    }
                    if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) {
                        tab.loading = false;
                        match result {
                            Ok(payload) => {
                                tab.title = payload.doc.title.clone();
                                tab.subtitle = payload.doc.subtitle.clone();
                                tab.error = None;
                                tab.current_hunk = 0;
                                tab.left_highlighted = payload.left_highlighted;
                                tab.right_highlighted = payload.right_highlighted;

                                if let Some(seed) = payload.editor_seed {
                                    let should_init_editor =
                                        tab.editor.as_ref().is_none_or(|e| !e.dirty);
                                    if should_init_editor {
                                        tab.editor = Some(EditorBuffer::from_text(seed));
                                    }
                                } else if !tab.is_dirty() {
                                    tab.editor = None;
                                    if tab.mode == TabMode::Edit {
                                        tab.mode = TabMode::Diff;
                                    }
                                }

                                tab.image = payload.image.map(|preview| ImageTabState::from(*preview));
                                tab.preview_text = payload.preview_text;
                                if tab.mode == TabMode::Preview && tab.markdown_source().is_none() {
                                    tab.mode = TabMode::Diff;
                                }
                                tab.doc = Some(payload.doc);
                                if tab.search_open && !tab.search_query.is_empty() {
                                    diff_view::recompute_search_matches(
                                        tab,
                                        self.config.split_diff,
                                    );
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
                } => {
                    if generation != self.generation {
                        continue;
                    }
                    if let Some(repo) = self.repos.iter_mut().find(|r| r.entry.root == repo_root) {
                        if status_seq >= repo.status_seq {
                            repo.action_busy = false;
                            if let Some(st_res) = status_after {
                                match st_res {
                                    Ok(st) => {
                                        repo.entry.status = st;
                                        repo.entry.error = None;
                                    }
                                    Err(e) => repo.entry.error = Some(e),
                                }
                            }
                        }
                        if label == "Commit" && result.is_ok() {
                            repo.commit_message.clear();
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

                    self.refresh_open_working_tabs(Some(&repo_root));
                    if refresh_log {
                        self.request_log(&repo_root, false);
                    }
                }
                WorkerEvent::FolderPicked(Some(path)) => {
                    self.request_open_workspace(path);
                }
                WorkerEvent::FolderPicked(None) => {}
                WorkerEvent::ImagesPicked { address, paths } => {
                    self.paste_into_agent(&address, &paths);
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

    fn process_commands(&mut self, commands: Vec<UiCommand>, ctx: &egui::Context) {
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
                    self.config.set_agent_prompts(&project, &global, &project_text);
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
                    self.config.containers_view = show;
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
                        let name = terminal.map_or(address.clone(), |t| t.display_name().to_owned());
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
                    let dirty_indices: Vec<usize> = self
                        .tabs
                        .iter()
                        .enumerate()
                        .filter_map(|(i, t)| t.is_dirty().then_some(i))
                        .collect();
                    let mut all_ok = true;
                    for i in dirty_indices {
                        if !self.save_tab(i) {
                            all_ok = false;
                            break;
                        }
                    }
                    if all_ok {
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
                    );
                }
                UiCommand::RunAction { repo_root, action } => {
                    if let Some(repo) = self.repos.iter_mut().find(|r| r.entry.root == repo_root) {
                        repo.action_busy = true;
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
                UiCommand::SelectTab(idx) => {
                    if idx < self.tabs.len() {
                        self.active_tab = Some(idx);
                    }
                }
                UiCommand::CloseTab(idx) => {
                    if let Some(tab) = self.tabs.get(idx) {
                        if tab.is_dirty() {
                            self.modal = Some(ModalState::ConfirmCloseTab {
                                tab_idx: idx,
                                title: tab.title.clone(),
                            });
                        } else {
                            self.force_close_tab(idx);
                        }
                    }
                }
                UiCommand::CloseTabs(scope) => {
                    self.close_tabs(scope);
                }
                UiCommand::ForceCloseTab(idx) => {
                    self.force_close_tab(idx);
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
                UiCommand::SaveAndCloseTab(idx) => {
                    if self.save_tab(idx) {
                        self.force_close_tab(idx);
                    }
                }
                UiCommand::RevertTab(idx) => {
                    if let Some(tab) = self.tabs.get_mut(idx)
                        && let Some(editor) = tab.editor.as_mut()
                    {
                        editor.text = editor.saved_text.clone();
                        editor.dirty = false;
                        editor.cache.cached_galley = None;
                        editor.rebuild_gutter();
                    }
                }
                UiCommand::SetSplitDiff(split) => {
                    self.config.split_diff = split;
                    self.config.save();
                    if let Some(idx) = self.active_tab
                        && let Some(tab) = self.tabs.get_mut(idx)
                    {
                        tab.current_hunk = 0;
                        if tab.search_open {
                            diff_view::recompute_search_matches(tab, split);
                        }
                    }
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
                UiCommand::OpenPath(path) => {
                    self.worker.send(WorkerRequest::OpenPath(path));
                }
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

    /// Closes the tabs in `scope` that have no unsaved edits right away, then asks
    /// about the ones that do.
    fn close_tabs(&mut self, scope: TabScope) {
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

    fn force_close_tab_ids(&mut self, ids: &[u64]) {
        let mut idx = self.tabs.len();
        while idx > 0 {
            idx -= 1;
            if ids.contains(&self.tabs[idx].id) {
                self.force_close_tab(idx);
            }
        }
    }

    fn force_close_tab(&mut self, idx: usize) {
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

    fn open_or_focus_tab(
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

    fn save_tab(&mut self, idx: usize) -> bool {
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

    /// Ctrl+Shift+A asks for a new agent in the active repository, else the workspace.
    /// Alt+1…9 opens the agent at that place in the sidebar's agent list.
    fn handle_agent_shortcuts(&mut self, ctx: &egui::Context, commands: &mut Vec<UiCommand>) {
        let Some(shortcut) = ctx.input_mut(agent_term::take_agent_shortcut) else {
            return;
        };
        match shortcut {
            agent_term::AgentShortcut::NewAgent => {
                let folder = self.active_repo_root.clone().or_else(|| self.workspace.clone());
                if let Some(folder) = folder {
                    commands.push(UiCommand::OpenNewAgentModal(folder));
                }
            }
            agent_term::AgentShortcut::Jump(index) => {
                let agents = sidebar::agents_overview(
                    &self.repos,
                    self.workspace.as_deref(),
                    &self.herdr_agents,
                );
                if let Some((agent, _)) = agents.get(index) {
                    commands.push(UiCommand::OpenAgent {
                        address: agent.address.clone(),
                    });
                }
            }
        }
    }

    fn handle_shortcuts(&mut self, ctx: &egui::Context, commands: &mut Vec<UiCommand>) {
        // A focused agent terminal gets ctrl+w, ctrl+r and the rest as keys of its own.
        let terminal_focused = agent_term::take_terminal_focus(ctx);
        if self.modal.is_some() {
            return;
        }
        // These work inside an agent terminal too, so they are taken before it reads the keys.
        self.handle_agent_shortcuts(ctx, commands);
        if terminal_focused {
            return;
        }

        let ctrl_h = ctx.input(|i| {
            i.modifiers.matches_logically(Modifiers::COMMAND) && i.key_pressed(Key::H)
        });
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
            && let Some(folder) = self.active_repo_root.clone().or_else(|| self.workspace.clone())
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
        if ctrl_w
            && let Some(idx) = self.active_tab
        {
            commands.push(UiCommand::CloseTab(idx));
        }
        if ctrl_shift_w && !self.tabs.is_empty() {
            commands.push(UiCommand::CloseTabs(TabScope::All));
        }
        if ctrl_s
            && let Some(idx) = self.active_tab
            && self.tabs.get(idx).is_some_and(|t| t.is_dirty())
        {
            commands.push(UiCommand::SaveTab(idx));
        }
        if ctrl_f
            && let Some(idx) = self.active_tab
            && let Some(tab) = self.tabs.get_mut(idx)
        {
            tab.search_open = !tab.search_open;
        }
        if (alt_down || alt_up)
            && let Some(idx) = self.active_tab
            && let Some(tab) = self.tabs.get_mut(idx)
        {
            tab.step_hunk(self.config.split_diff, alt_down);
        }
    }

    fn herdr_status_text(&self) -> (String, Color32) {
        match &self.herdr_conn {
            ConnState::Connected { .. } => {
                let agents: Vec<AgentState> = self
                    .herdr_terminals
                    .iter()
                    .filter(|t| t.is_agent())
                    .map(Terminal::agent_state)
                    .collect();
                let count = |state: AgentState| agents.iter().filter(|s| **s == state).count();
                let needs_you = count(AgentState::NeedsYou);
                let mut text = format!("Herdr ● {} agents", agents.len());
                for (n, label) in [
                    (needs_you, "need you"),
                    (count(AgentState::Working), "working"),
                    (count(AgentState::Done), "done"),
                ] {
                    if n > 0 {
                        text.push_str(&format!(" · {n} {label}"));
                    }
                }
                let color = if needs_you > 0 { theme::STATUS_ERROR } else { theme::STATUS_SUCCESS };
                (text, color)
            }
            ConnState::Connecting => ("Herdr ○ connecting".to_owned(), theme::TEXT_MUTED),
            ConnState::Disconnected => ("Herdr ○ offline".to_owned(), theme::TEXT_MUTED),
            ConnState::Incompatible => ("Herdr ● incompatible version".to_owned(), theme::STATUS_MODIFIED),
            ConnState::Denied => ("Herdr ● access denied".to_owned(), theme::STATUS_MODIFIED),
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

                    let active_tab = self.active_tab.and_then(|idx| self.tabs.get(idx));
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
    let valid: HashSet<&str> = repo
        .graph
        .commits
        .iter()
        .map(|c| c.hash.as_str())
        .collect();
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
        self.tick_agent_tab(&ctx);
        self.tick_dictation(&ctx);

        let mut commands = Vec::new();
        self.handle_shortcuts(&ctx, &mut commands);

        let prev_sidebar_w = self.config.sidebar_width;
        let prev_history_h = self.config.history_height;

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

        diff_view::show_central_area(
            ui,
            &mut self.tabs,
            self.active_tab,
            &self.repos,
            self.config.split_diff,
            self.config.font_size,
            &mut self.h_scroll,
            &self.herdr_terminals,
            &mut commands,
        );

        modals::show_modals(&ctx, &mut self.modal, &mut commands);

        if (self.config.sidebar_width - prev_sidebar_w).abs() > 1.0
            || (self.config.history_height - prev_history_h).abs() > 1.0
        {
            self.layout_dirty = true;
        }
        if self.layout_dirty && !ctx.input(|i| i.pointer.any_down()) {
            self.layout_dirty = false;
            self.config.save();
        }

        self.process_commands(commands, &ctx);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        // Closing its stdin makes the dictation child exit and free the model.
        self.dictation = None;
        self.config.save();
    }
}
