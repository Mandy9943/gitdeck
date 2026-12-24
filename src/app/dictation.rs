use super::*;

impl GitDeckApp {
    pub(super) fn active_agent_address(&self) -> Option<&str> {
        self.focused_idx()
            .and_then(|i| self.tabs.get(i))
            .and_then(|t| t.agent.as_ref())
            .map(|a| a.address.as_str())
    }

    pub(super) fn agent_tab_mut(&mut self, address: &str) -> Option<&mut AgentTabState> {
        self.tabs
            .iter_mut()
            .filter_map(|t| t.agent.as_mut())
            .find(|a| a.address == address)
    }

    pub(super) fn toggle_dictation(&mut self, address: String, ctx: &egui::Context) {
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

    pub(super) fn start_dictation(
        &mut self,
        address: String,
        model_dir: PathBuf,
        ctx: &egui::Context,
    ) {
        self.config.reload_replacements();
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
    pub(super) fn stop_dictation(&mut self) {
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

    pub(super) fn paste_dictated(&mut self, text: &str) {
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

    pub(super) fn tick_dictation(&mut self, ctx: &egui::Context) {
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

    pub(super) fn download_dictation_model(&mut self, address: String, ctx: &egui::Context) {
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

    pub(super) fn poll_dictation_download(&mut self, ctx: &egui::Context) {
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
}
