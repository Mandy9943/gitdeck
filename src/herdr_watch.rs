//! Background observers for agents that report no status (Claude Code), so the
//! sidebar can tell working, waiting and done apart without opening each one.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use egui::Context;
use gitdeck::herdr::activity::{ActivityTracker, screen_activity};
use gitdeck::herdr::attach::{AttachSession, AttachState};
use gitdeck::herdr::endpoint;
use gitdeck::herdr::model::Terminal;

/// How often observed screens are re-read; output also wakes the UI, at most this often.
const CHECK_EVERY: Duration = Duration::from_millis(500);
/// Wait before re-observing an agent whose observer lost hc or was refused.
const RETRY: Duration = Duration::from_secs(5);

#[derive(Default)]
pub struct AgentWatch {
    observers: HashMap<String, AttachSession>,
    /// Agents to observe: address and the terminal's size.
    wanted: Vec<(String, u16, u16)>,
    retry_at: HashMap<String, Instant>,
    tracker: ActivityTracker,
    checked: Option<Instant>,
}

fn needs_observer(t: &Terminal) -> bool {
    t.is_agent() && !t.reported && t.state == "live"
}

impl AgentWatch {
    /// Observe every unreported live agent, and only those.
    pub fn sync(&mut self, terminals: &[Terminal], ctx: &Context) {
        self.wanted = terminals
            .iter()
            .filter(|t| needs_observer(t))
            .map(|t| (t.address.clone(), t.cols.max(20), t.rows.max(5)))
            .collect();
        let live: Vec<&str> = self.wanted.iter().map(|w| w.0.as_str()).collect();
        self.observers
            .retain(|address, _| live.contains(&address.as_str()));
        self.retry_at
            .retain(|address, _| live.contains(&address.as_str()));
        self.tracker.forget_except(&live);
        self.start_missing(ctx);
    }

    fn start_missing(&mut self, ctx: &Context) {
        let Some(socket) = endpoint::default_socket() else {
            return;
        };
        let now = Instant::now();
        for (address, cols, rows) in &self.wanted {
            let waiting = self.retry_at.get(address).is_some_and(|at| now < *at);
            if self.observers.contains_key(address) || waiting {
                continue;
            }
            let repaint = ctx.clone();
            let session =
                AttachSession::observe(socket.clone(), address.clone(), *cols, *rows, move || {
                    repaint.request_repaint_after(CHECK_EVERY)
                });
            self.observers.insert(address.clone(), session);
        }
    }

    /// Observers that lost hc or were refused go, so their last reading does not
    /// linger as the agent's state; they come back after `RETRY`.
    fn drop_dead(&mut self) -> bool {
        let dead: Vec<String> = self
            .observers
            .iter()
            .filter(|(_, s)| matches!(s.view().state, AttachState::Lost(_) | AttachState::Ended(_)))
            .map(|(a, _)| a.clone())
            .collect();
        for address in &dead {
            self.observers.remove(address);
            self.tracker.forget(address);
            self.retry_at
                .insert(address.clone(), Instant::now() + RETRY);
        }
        !dead.is_empty()
    }

    /// Re-reads the observed screens; `on_view` are the agents on screen, which
    /// stop counting as done. True when any state changed.
    pub fn poll(&mut self, on_view: &[String], ctx: &Context) -> bool {
        if self.wanted.is_empty() {
            return false;
        }
        ctx.request_repaint_after(CHECK_EVERY * 2);
        if self.checked.is_some_and(|t| t.elapsed() < CHECK_EVERY) {
            return false;
        }
        self.checked = Some(Instant::now());
        let mut changed = self.drop_dead();
        self.start_missing(ctx);
        for (address, session) in &self.observers {
            let text = session.view().parser.screen().contents();
            if let Some(activity) = screen_activity(&text) {
                changed |= self.tracker.update(address, activity);
            }
        }
        for address in on_view {
            changed |= self.tracker.mark_seen(address);
        }
        changed
    }

    pub fn apply(&self, terminals: &mut [Terminal]) {
        for t in terminals {
            t.inferred = self.tracker.state(&t.address);
        }
    }
}
