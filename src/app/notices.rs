//! Decides when the agents deserve a desktop notice. The notice itself is shown by
//! `notice_service`.
//!
//! There is a single notice for every agent: GNOME closes all the notices of an app when
//! one is clicked, so with several nobody could tell which one it was. It also does not
//! report the click itself, only that the notice closed and the window took the focus.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use gitdeck::herdr::model::{AgentState, Terminal};

/// A notice that closes this close to the window taking the focus was clicked.
pub const CLICK_WINDOW: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub title: String,
    pub body: String,
}

#[derive(Debug, PartialEq, Eq)]
pub enum NoticeAction {
    Show(Notice),
    Withdraw,
    /// The notice was clicked and this is the agent to show.
    Open(String),
}

struct Waiting {
    address: String,
    name: String,
    needs_you: bool,
    detail: Option<String>,
}

#[derive(Default)]
pub struct NoticeBoard {
    /// When GitDeck started: an agent created later is news from its first state.
    since_ms: u64,
    last: HashMap<String, AgentState>,
    /// Every agent whose state was known at some point; unlike `last`, it outlives a
    /// reconnection.
    met: HashSet<String>,
    /// The agents that turned to you since the window lost the focus.
    waiting: Vec<Waiting>,
    shown: bool,
    closed_at: Option<Instant>,
    front_since: Option<Instant>,
}

impl NoticeBoard {
    pub fn new(since_ms: u64) -> Self {
        Self {
            since_ms,
            ..Self::default()
        }
    }

    /// `agents` come in the order of the panel, where those that need you go first.
    /// `closed` says that the notice went away without GitDeck asking for it.
    pub fn step(
        &mut self,
        agents: &[(&Terminal, String)],
        in_front: bool,
        closed: bool,
        now: Instant,
    ) -> Option<NoticeAction> {
        if closed && self.shown {
            self.shown = false;
            self.closed_at = Some(now);
        }
        let turned = self.turned_to_you(agents);
        if in_front {
            return self.back_in_front(agents, now);
        }
        self.front_since = None;
        self.waiting = agents
            .iter()
            .filter(|(t, _)| {
                turned.contains(&t.address)
                    || (deserves_notice(t) && self.waiting.iter().any(|w| w.address == t.address))
            })
            .map(|(t, place)| Waiting {
                address: t.address.clone(),
                name: format!("{place} · {}", t.display_name()),
                needs_you: t.agent_state() == AgentState::NeedsYou,
                detail: t.waiting_detail(),
            })
            .collect();
        if !turned.is_empty() {
            self.shown = true;
            self.closed_at = None;
            return Some(NoticeAction::Show(self.notice()));
        }
        (self.waiting.is_empty() && std::mem::take(&mut self.shown))
            .then_some(NoticeAction::Withdraw)
    }

    /// Whether it still has to find out if the notice was clicked.
    pub fn is_settling(&self) -> bool {
        self.shown && self.front_since.is_some()
    }

    /// The agents that just turned to you. One whose state was not known yet was already
    /// like that, unless it is new.
    fn turned_to_you(&mut self, agents: &[(&Terminal, String)]) -> Vec<String> {
        let states = agents
            .iter()
            .map(|(t, _)| (t.address.clone(), t.agent_state()))
            .collect();
        let before = std::mem::replace(&mut self.last, states);
        let turned = agents
            .iter()
            .filter(|(t, _)| {
                let known = before
                    .get(&t.address)
                    .filter(|s| **s != AgentState::NoStatus);
                let changed = match known {
                    Some(state) => *state != t.agent_state(),
                    None => t.created_ms >= self.since_ms && !self.met.contains(&t.address),
                };
                deserves_notice(t) && changed
            })
            .map(|(t, _)| t.address.clone())
            .collect();
        let known = agents
            .iter()
            .filter(|(t, _)| t.agent_state() != AgentState::NoStatus);
        self.met.extend(known.map(|(t, _)| t.address.clone()));
        turned
    }

    /// `waiting` stays as it was before the focus came back, because an agent on screen
    /// counts as seen right away.
    fn back_in_front(
        &mut self,
        agents: &[(&Terminal, String)],
        now: Instant,
    ) -> Option<NoticeAction> {
        let since = *self.front_since.get_or_insert(now);
        let clicked = self
            .closed_at
            .is_some_and(|closed| closed.max(since) - closed.min(since) <= CLICK_WINDOW);
        if self.shown && now - since <= CLICK_WINDOW {
            return None;
        }
        let waiting = std::mem::take(&mut self.waiting);
        self.closed_at = None;
        if std::mem::take(&mut self.shown) {
            return Some(NoticeAction::Withdraw);
        }
        let mut alive = waiting
            .into_iter()
            .filter(|w| agents.iter().any(|(t, _)| t.address == w.address));
        alive
            .next()
            .filter(|_| clicked)
            .map(|w| NoticeAction::Open(w.address))
    }

    fn notice(&self) -> Notice {
        if let [only] = self.waiting.as_slice() {
            let body = match (only.needs_you, &only.detail) {
                (true, Some(detail)) => format!("Needs you · {detail}"),
                (true, None) => "Needs you".to_owned(),
                (false, _) => "Finished".to_owned(),
            };
            return Notice {
                title: only.name.clone(),
                body,
            };
        }
        let asking = self.waiting.iter().filter(|w| w.needs_you).count();
        let finished = self.waiting.len() - asking;
        let asking = match asking {
            0 => None,
            1 => Some("1 agent needs you".to_owned()),
            n => Some(format!("{n} agents need you")),
        };
        let finished = match (finished, &asking) {
            (0, _) => None,
            (n, None) => Some(format!("{n} agents finished")),
            (n, Some(_)) => Some(format!("{n} finished")),
        };
        let counts: Vec<String> = asking.into_iter().chain(finished).collect();
        let names: Vec<&str> = self.waiting.iter().map(|w| w.name.as_str()).collect();
        Notice {
            title: counts.join(" · "),
            body: names.join(", "),
        }
    }
}

/// An agent that another one started reports to it when it finishes, not to you.
fn deserves_notice(terminal: &Terminal) -> bool {
    match terminal.agent_state() {
        AgentState::NeedsYou => true,
        AgentState::Done => terminal.parent.is_none(),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use AgentState::{Done, Idle, NeedsYou, NoStatus, Working};

    fn agent(address: &str, state: AgentState) -> Terminal {
        let terminal: Terminal = serde_json::from_value(serde_json::json!({
            "address": address, "name": address, "cwd": "/w", "state": "live",
        }))
        .unwrap();
        Terminal {
            inferred: Some(state),
            ..terminal
        }
    }

    fn child(address: &str, state: AgentState) -> Terminal {
        Terminal {
            parent: Some("front".to_owned()),
            ..agent(address, state)
        }
    }

    /// Steps a board through time. The window is in front only when told so.
    struct Desk {
        board: NoticeBoard,
        start: Instant,
        ms: u64,
    }

    impl Desk {
        fn new() -> Self {
            Self {
                board: NoticeBoard::new(1000),
                start: Instant::now(),
                ms: 0,
            }
        }

        fn step(
            &mut self,
            after_ms: u64,
            agents: &[Terminal],
            in_front: bool,
            closed: bool,
        ) -> Option<NoticeAction> {
            self.ms += after_ms;
            let list: Vec<(&Terminal, String)> =
                agents.iter().map(|t| (t, "repo".to_owned())).collect();
            let now = self.start + Duration::from_millis(self.ms);
            self.board.step(&list, in_front, closed, now)
        }

        /// The window is behind and the agents get to these states.
        fn away(&mut self, agents: &[Terminal]) -> Option<NoticeAction> {
            self.step(100, agents, false, false)
        }
    }

    fn show(title: &str, body: &str) -> Option<NoticeAction> {
        Some(NoticeAction::Show(Notice {
            title: title.to_owned(),
            body: body.to_owned(),
        }))
    }

    fn open(address: &str) -> Option<NoticeAction> {
        Some(NoticeAction::Open(address.to_owned()))
    }

    #[test]
    fn what_was_already_waiting_does_not_notify() {
        let mut desk = Desk::new();
        assert_eq!(
            desk.away(&[agent("api", NeedsYou), agent("web", NoStatus)]),
            None
        );
        assert_eq!(
            desk.away(&[agent("api", NeedsYou), agent("web", NeedsYou)]),
            None
        );
        desk.away(&[agent("web", Working)]);
        assert_eq!(
            desk.away(&[agent("web", NeedsYou)]),
            show("repo · web", "Needs you")
        );
        assert_eq!(desk.away(&[]), Some(NoticeAction::Withdraw));
        assert_eq!(desk.away(&[agent("web", NeedsYou)]), None);
    }

    #[test]
    fn an_agent_started_meanwhile_that_asks_right_away_notifies() {
        let new = |state| Terminal {
            created_ms: 2000,
            ..agent("web", state)
        };
        let mut desk = Desk::new();
        assert_eq!(desk.away(&[new(NoStatus)]), None);
        assert_eq!(desk.away(&[new(NeedsYou)]), show("repo · web", "Needs you"));
        assert_eq!(desk.away(&[]), Some(NoticeAction::Withdraw));
        assert_eq!(desk.away(&[new(NeedsYou)]), None, "only a reconnection");
    }

    #[test]
    fn only_an_unattended_window_notifies() {
        let mut desk = Desk::new();
        desk.step(0, &[agent("api", Working)], true, false);
        assert_eq!(desk.step(100, &[agent("api", Done)], true, false), None);
        assert_eq!(desk.away(&[agent("api", Done)]), None);
    }

    #[test]
    fn a_child_agent_notifies_only_when_it_needs_you() {
        let mut desk = Desk::new();
        desk.away(&[child("sub", Working)]);
        assert_eq!(desk.away(&[child("sub", Done)]), None);
        assert_eq!(
            desk.away(&[child("sub", NeedsYou)]),
            show("repo · sub", "Needs you")
        );
        assert_eq!(
            desk.away(&[child("sub", Done)]),
            Some(NoticeAction::Withdraw)
        );
    }

    #[test]
    fn one_notice_names_everyone_still_waiting() {
        let mut desk = Desk::new();
        desk.away(&[agent("api", Working), agent("front", Working)]);
        assert_eq!(
            desk.away(&[agent("api", Done), agent("front", Working)]),
            show("repo · api", "Finished")
        );
        assert_eq!(
            desk.away(&[agent("front", NeedsYou), agent("api", Done)]),
            show("1 agent needs you · 1 finished", "repo · front, repo · api")
        );
        assert_eq!(
            desk.away(&[agent("front", NeedsYou), agent("api", Working)]),
            None,
            "one less is no news"
        );
        assert_eq!(
            desk.away(&[agent("front", Working), agent("api", Working)]),
            Some(NoticeAction::Withdraw)
        );
    }

    #[test]
    fn the_notice_says_what_the_agent_asks() {
        let asking: Terminal = serde_json::from_value(serde_json::json!({
            "address": "api", "name": "api", "cwd": "/w", "state": "live", "reported": true,
            "status": {"state": "blocked", "kind": "permission", "msg": "run it?"},
        }))
        .unwrap();
        let mut desk = Desk::new();
        desk.away(&[agent("api", Working)]);
        assert_eq!(
            desk.away(&[asking]),
            show("repo · api", "Needs you · permission: run it?")
        );
    }

    #[test]
    fn a_click_opens_the_agent_in_either_order() {
        let working = [agent("api", Working), agent("front", Working)];
        let waiting = [agent("front", NeedsYou), agent("api", Done)];

        let mut desk = Desk::new();
        desk.away(&working);
        desk.away(&waiting);
        assert_eq!(desk.step(100, &waiting, false, true), None);
        assert_eq!(desk.step(300, &waiting, true, false), open("front"));

        let mut desk = Desk::new();
        desk.away(&working);
        desk.away(&waiting[1..]);
        let seen = [agent("api", Idle)];
        assert_eq!(desk.step(100, &seen, true, false), None);
        assert_eq!(desk.step(300, &seen, true, true), open("api"));
        assert_eq!(desk.step(2000, &seen, true, false), None);
    }

    #[test]
    fn coming_back_without_a_click_changes_nothing() {
        let waiting = [agent("api", Done)];
        let mut desk = Desk::new();
        desk.away(&[agent("api", Working)]);
        desk.away(&waiting);
        assert_eq!(desk.step(100, &waiting, true, false), None);
        assert_eq!(desk.step(900, &waiting, true, false), None);
        assert_eq!(
            desk.step(200, &waiting, true, false),
            Some(NoticeAction::Withdraw)
        );
        assert_eq!(desk.step(100, &waiting, true, false), None);

        let mut desk = Desk::new();
        desk.away(&[agent("api", Working)]);
        desk.away(&waiting);
        assert_eq!(desk.step(100, &waiting, false, true), None);
        assert_eq!(desk.step(5000, &waiting, true, false), None);
        assert_eq!(desk.step(2000, &waiting, true, false), None);
    }
}
