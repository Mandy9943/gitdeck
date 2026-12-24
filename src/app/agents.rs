use super::*;

impl GitDeckApp {
    /// An agent tab whose terminal left the list keeps its last screen, marked finished;
    /// a reconnect lists it again.
    pub(super) fn note_agent_changes(&mut self, next: &[Terminal]) {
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

    pub(super) fn agent_tab_index(&self, address: &str) -> Option<usize> {
        self.tabs
            .iter()
            .position(|t| t.agent.as_ref().is_some_and(|a| a.address == address))
    }

    pub(super) fn open_agent_tab(&mut self, address: String) {
        if let Some(idx) = self.agent_tab_index(&address) {
            self.show_tab(self.tabs[idx].id);
            return;
        }
        let tab = self.new_agent_tab(address);
        let id = tab.id;
        self.tabs.push(tab);
        self.refresh_agent_tabs();
        self.show_tab(id);
    }

    /// Opens an agent that `parent` started right after the parent's tab (and its other
    /// children's), leaving the tab the user is looking at in front.
    pub(super) fn open_child_agent_tab(&mut self, address: String, parent: &str) {
        if self.agent_tab_index(&address).is_some() {
            return;
        }
        let Some(parent_idx) = self.agent_tab_index(parent) else {
            return;
        };
        let siblings: HashSet<String> = self
            .herdr_terminals
            .iter()
            .filter(|t| t.parent.as_deref() == Some(parent))
            .map(|t| t.address.clone())
            .collect();
        let parent_id = self.tabs[parent_idx].id;
        let tab = self.new_agent_tab(address);
        self.panes
            .insert_child(&mut self.tabs, tab, parent_id, |t| {
                t.agent
                    .as_ref()
                    .is_some_and(|a| siblings.contains(&a.address))
            });
        self.refresh_agent_tabs();
    }

    pub(super) fn new_agent_tab(&mut self, address: String) -> OpenTab {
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
        tab.side = Side::Right;
        tab.title = title;
        tab.subtitle = "Herdr agent".to_owned();
        tab.loading = false;
        tab.stale = false;
        tab.agent = Some(AgentTabState::new(address));
        tab
    }

    pub(super) fn paste_into_agent(&mut self, address: &str, paths: &[PathBuf]) {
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

    /// Agents and terminals on screen, the focused one first.
    pub(super) fn visible_agents(&self) -> Vec<String> {
        self.panes
            .visible()
            .into_iter()
            .filter_map(|id| self.tabs.iter().find(|t| t.id == id))
            .filter_map(|t| t.agent.as_ref())
            .map(|a| a.address.clone())
            .collect()
    }

    pub(super) fn show_next_agent(&mut self) {
        let list =
            sidebar::terminal_list(&self.repos, self.workspace.as_deref(), &self.herdr_agents);
        let order: Vec<(&str, AgentState)> = list
            .agents
            .iter()
            .map(|(t, _)| (t.address.as_str(), t.agent_state()))
            .collect();
        let next = next_agent(&order, self.active_agent_address()).map(str::to_owned);
        match next {
            Some(address) => self.open_agent_tab(address),
            None => self.push_toast("No other agent needs you".to_owned(), None, false),
        }
    }

    /// Keeps up with the agents, also while the window is hidden.
    pub(super) fn track_agents(&mut self, ctx: &egui::Context) {
        let in_front = ctx.input(|i| window_in_front(i.viewport()));
        self.drain_herdr_events(ctx);
        self.poll_agent_activity(ctx, in_front);
        self.update_notices(ctx, in_front);
        if in_front {
            self.mark_visible_agents_seen();
        }
    }

    fn update_notices(&mut self, ctx: &egui::Context, in_front: bool) {
        let mut closed = false;
        while let Some(event) = self.notices.try_recv() {
            match event {
                NoticeEvent::Closed => closed = true,
                NoticeEvent::Failed(e) => {
                    self.push_toast("Desktop notices do not work".to_owned(), Some(e), true);
                }
            }
        }
        let list =
            sidebar::terminal_list(&self.repos, self.workspace.as_deref(), &self.herdr_agents);
        let action = self
            .notice_board
            .step(&list.agents, in_front, closed, Instant::now());
        if self.notice_board.is_settling() {
            ctx.request_repaint_after(notices::CLICK_WINDOW);
        }
        match action {
            Some(NoticeAction::Show(notice)) if self.config.agent_notifications => {
                self.notices.show(notice);
            }
            Some(NoticeAction::Withdraw) => self.notices.withdraw(),
            Some(NoticeAction::Open(address)) => self.open_agent_tab(address),
            Some(NoticeAction::Show(_)) | None => {}
        }
    }

    /// An agent on screen in the focused window counts as seen.
    fn mark_visible_agents_seen(&mut self) {
        for address in self.visible_agents() {
            let Some(terminal) = self.herdr_terminals.iter().find(|t| t.address == address) else {
                continue;
            };
            let Some(agent) = self
                .tabs
                .iter_mut()
                .filter_map(|t| t.agent.as_mut())
                .find(|a| a.address == address)
            else {
                continue;
            };
            if let Some(turn) = agent_view::seen_to_write(terminal, agent.seen_written) {
                agent.seen_written = Some(turn);
                self.herdr.request(HerdrRequest::MarkSeen { address, turn });
            }
        }
    }

    fn poll_agent_activity(&mut self, ctx: &egui::Context, in_front: bool) {
        let on_view = if in_front {
            self.visible_agents()
        } else {
            Vec::new()
        };
        if self.agent_watch.poll(&on_view, ctx) {
            self.agent_watch.apply(&mut self.herdr_terminals);
            self.regroup_agents();
        }
    }

    pub(super) fn regroup_agents(&mut self) {
        // The workspace folder is a root too, so an orchestrator agent started in the
        // parent folder (not a repo) still has a place; repos nested in it win.
        let mut roots: Vec<PathBuf> = self.repos.iter().map(|r| r.entry.root.clone()).collect();
        if let Some(ws) = &self.workspace
            && !roots.contains(ws)
        {
            roots.push(ws.clone());
        }
        self.herdr_agents = agents_by_repo(&self.herdr_terminals, &roots);
        self.refresh_agent_tabs();
    }

    /// Tells the open tabs where their terminals work. One that left the list keeps
    /// what it had.
    fn refresh_agent_tabs(&mut self) {
        let list =
            sidebar::terminal_list(&self.repos, self.workspace.as_deref(), &self.herdr_agents);
        let mut places: HashMap<&str, String> = list
            .agents
            .into_iter()
            .chain(list.terminals)
            .map(|(t, place)| (t.address.as_str(), place))
            .collect();
        for agent in self.tabs.iter_mut().filter_map(|t| t.agent.as_mut()) {
            let is_agent = |t: &Terminal| t.address == agent.address;
            let Some(terminal) = self.herdr_terminals.iter().find(|t| is_agent(t)) else {
                continue;
            };
            let repo = self
                .herdr_agents
                .iter()
                .find(|(_, list)| list.iter().any(is_agent))
                .map(|(root, _)| root);
            let mut roots = vec![PathBuf::from(terminal.work_dir())];
            for root in repo.into_iter().chain(self.workspace.as_ref()) {
                if !roots.contains(root) {
                    roots.push(root.clone());
                }
            }
            if let Some(place) = places.remove(agent.address.as_str()) {
                agent.place = place;
            }
            agent.link_roots = roots;
        }
    }

    pub(super) fn drain_docker_events(&mut self) {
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
    pub(super) fn open_docker_terminal(&mut self, argv: Vec<String>) {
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

    pub(super) fn herdr_status_text(&self) -> (String, Color32) {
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
                let color = if needs_you > 0 {
                    theme::STATUS_ERROR
                } else {
                    theme::STATUS_SUCCESS
                };
                (text, color)
            }
            ConnState::Connecting => ("Herdr ○ connecting".to_owned(), theme::TEXT_MUTED),
            ConnState::Disconnected => ("Herdr ○ offline".to_owned(), theme::TEXT_MUTED),
            ConnState::Incompatible => (
                "Herdr ● incompatible version".to_owned(),
                theme::STATUS_MODIFIED,
            ),
            ConnState::Denied => ("Herdr ● access denied".to_owned(), theme::STATUS_MODIFIED),
        }
    }
}

/// A window can keep the focus while minimized or covered, where nobody sees it.
fn window_in_front(viewport: &egui::ViewportInfo) -> bool {
    viewport.focused == Some(true) && viewport.visible() != Some(false)
}

/// The agent after `current` that needs the user or, when there is none, that finished
/// without being seen.
fn next_agent<'a>(order: &[(&'a str, AgentState)], current: Option<&str>) -> Option<&'a str> {
    let start = order
        .iter()
        .position(|(address, _)| Some(*address) == current)
        .map_or(0, |at| at + 1);
    let others = || {
        order[start..]
            .iter()
            .chain(&order[..start])
            .filter(|(address, _)| Some(*address) != current)
    };
    [AgentState::NeedsYou, AgentState::Done]
        .into_iter()
        .find_map(|wanted| others().find(|(_, state)| *state == wanted))
        .map(|(address, _)| *address)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hidden_window_is_not_in_front() {
        let focused = egui::ViewportInfo {
            focused: Some(true),
            ..Default::default()
        };
        let minimized = egui::ViewportInfo {
            minimized: Some(true),
            ..focused.clone()
        };
        let occluded = egui::ViewportInfo {
            occluded: Some(true),
            ..focused.clone()
        };
        assert!(window_in_front(&focused));
        assert!(!window_in_front(&minimized));
        assert!(!window_in_front(&occluded));
        assert!(!window_in_front(&egui::ViewportInfo {
            focused: Some(false),
            ..Default::default()
        }));
    }

    #[test]
    fn next_agent_goes_round_those_that_need_you_then_the_unseen_ones() {
        use AgentState::{Done, NeedsYou, Working};
        let order = [
            ("a", NeedsYou),
            ("b", NeedsYou),
            ("w", Working),
            ("d", Done),
        ];
        assert_eq!(next_agent(&order, None), Some("a"));
        assert_eq!(next_agent(&order, Some("a")), Some("b"));
        assert_eq!(next_agent(&order, Some("b")), Some("a"));
        assert_eq!(next_agent(&order, Some("w")), Some("a"));
        assert_eq!(
            next_agent(&order[1..], Some("b")),
            Some("d"),
            "already on the only one that needs you"
        );
        assert_eq!(next_agent(&order[2..3], None), None);
    }
}
