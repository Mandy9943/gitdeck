//! State for agents that never report OSC 7501 (Claude Code): read from what their
//! screen shows. A background observer attach keeps that screen current.

use std::collections::{HashMap, HashSet};

use super::model::AgentState;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScreenActivity {
    Working,
    /// A menu or confirmation waits for an answer.
    Asking,
    Quiet,
}

/// Rows from the bottom where agents draw their status line and menus; the
/// conversation above may quote the same words.
const STATUS_ROWS: usize = 8;

/// Claude Code and Codex print "esc to interrupt" only while a turn runs; their
/// confirmations are numbered menus starting at "1. Yes". A blank screen tells nothing:
/// the observer has not received it yet, or the agent is about to redraw it.
pub fn screen_activity(screen: &str) -> Option<ScreenActivity> {
    let mut bottom: Vec<&str> = screen
        .lines()
        .rev()
        .filter(|l| !l.trim().is_empty())
        .take(STATUS_ROWS)
        .collect();
    if bottom.is_empty() {
        return None;
    }
    bottom.reverse();
    let text = bottom.join("\n").to_lowercase();
    Some(if text.contains("esc to interrupt") {
        ScreenActivity::Working
    } else if text.contains("1. yes") {
        ScreenActivity::Asking
    } else {
        ScreenActivity::Quiet
    })
}

#[derive(Default)]
pub struct ActivityTracker {
    last: HashMap<String, ScreenActivity>,
    /// Finished a turn since someone last looked at it.
    done: HashSet<String>,
    /// Read quiet once after working: a redraw looks the same, so wait for a second read.
    settling: HashSet<String>,
}

impl ActivityTracker {
    /// True when the agent's state changed.
    pub fn update(&mut self, address: &str, activity: ScreenActivity) -> bool {
        let was_working = self.last.get(address) == Some(&ScreenActivity::Working);
        if was_working
            && activity == ScreenActivity::Quiet
            && self.settling.insert(address.to_owned())
        {
            return false;
        }
        self.settling.remove(address);
        let previous = self.last.insert(address.to_owned(), activity);
        if previous == Some(ScreenActivity::Working) && activity == ScreenActivity::Quiet {
            self.done.insert(address.to_owned());
        }
        if activity != ScreenActivity::Quiet {
            self.done.remove(address);
        }
        previous != Some(activity)
    }

    pub fn mark_seen(&mut self, address: &str) -> bool {
        self.done.remove(address)
    }

    pub fn state(&self, address: &str) -> Option<AgentState> {
        let state = match self.last.get(address)? {
            ScreenActivity::Working => AgentState::Working,
            ScreenActivity::Asking => AgentState::NeedsYou,
            ScreenActivity::Quiet if self.done.contains(address) => AgentState::Done,
            ScreenActivity::Quiet => AgentState::Idle,
        };
        Some(state)
    }

    pub fn forget_except(&mut self, live: &[&str]) {
        self.last.retain(|a, _| live.contains(&a.as_str()));
        self.done.retain(|a| live.contains(&a.as_str()));
        self.settling.retain(|a| live.contains(&a.as_str()));
    }

    /// Its observer went away: nothing is known until a new one reads the screen.
    pub fn forget(&mut self, address: &str) {
        self.last.remove(address);
        self.done.remove(address);
        self.settling.remove(address);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::herdr::model::AgentState;

    #[test]
    fn reads_the_agent_from_its_screen() {
        let working = "● Bash(cargo test)\n· Puzzling… (8s · ↓ 413 tokens)\n  auto mode on · esc to interrupt\n";
        assert_eq!(screen_activity(working), Some(ScreenActivity::Working));
        let codex = "• Working (12s • Esc to interrupt)\n";
        assert_eq!(screen_activity(codex), Some(ScreenActivity::Working));
        let asking = "Do you want to proceed?\n❯ 1. Yes\n  2. No\n";
        assert_eq!(screen_activity(asking), Some(ScreenActivity::Asking));
        let trust = "❯ 1. Yes, I trust this folder\n  2. No, exit\n";
        assert_eq!(screen_activity(trust), Some(ScreenActivity::Asking));
        let idle = "* Brewed for 12s · done 7:53 PM\n❯ \n  auto mode on (shift+tab to cycle)\n";
        assert_eq!(screen_activity(idle), Some(ScreenActivity::Quiet));
        let quoted =
            "the footer says esc to interrupt\n1. Yes, rename it\na\nb\nc\nd\ne\nf\ng\n❯ \n";
        assert_eq!(
            screen_activity(quoted),
            Some(ScreenActivity::Quiet),
            "only the bottom rows count"
        );
        assert_eq!(screen_activity("\n  \n"), None, "not drawn yet");
    }

    #[test]
    fn work_that_stops_is_done_until_seen() {
        let mut t = ActivityTracker::default();
        t.update("t1", ScreenActivity::Quiet);
        assert_eq!(
            t.state("t1"),
            Some(AgentState::Idle),
            "never worked: idle, not done"
        );
        t.update("t1", ScreenActivity::Working);
        assert_eq!(t.state("t1"), Some(AgentState::Working));
        t.update("t1", ScreenActivity::Quiet);
        assert_eq!(
            t.state("t1"),
            Some(AgentState::Working),
            "one quiet read may be a redraw"
        );
        t.update("t1", ScreenActivity::Quiet);
        assert_eq!(t.state("t1"), Some(AgentState::Done));
        t.mark_seen("t1");
        assert_eq!(t.state("t1"), Some(AgentState::Idle));
        t.update("t1", ScreenActivity::Asking);
        assert_eq!(t.state("t1"), Some(AgentState::NeedsYou));
        assert_eq!(t.state("t9"), None);
    }

    #[test]
    fn update_reports_changes_only() {
        let mut t = ActivityTracker::default();
        assert!(t.update("t1", ScreenActivity::Working));
        assert!(!t.update("t1", ScreenActivity::Working));
        assert!(!t.update("t1", ScreenActivity::Quiet));
        assert!(t.update("t1", ScreenActivity::Quiet));
        t.forget("t1");
        assert_eq!(t.state("t1"), None);
    }
}
