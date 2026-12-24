//! Rules for where dictated text goes and when dictation stops.

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DictationPhase {
    Loading,
    Listening,
    /// Stopped; the last phrase is still being transcribed.
    Flushing,
}

#[derive(Debug, Clone)]
pub struct DictationSession {
    /// The agent tab the dictation belongs to, whatever tab is in front later.
    pub target: String,
    pub phase: DictationPhase,
    pub pasted_any: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DictationBadge {
    Loading,
    Listening,
    Flushing,
}

impl DictationBadge {
    pub fn of(phase: &DictationPhase) -> Self {
        match phase {
            DictationPhase::Loading => Self::Loading,
            DictationPhase::Listening => Self::Listening,
            DictationPhase::Flushing => Self::Flushing,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Loading => "loading voice model…",
            Self::Listening => "● listening",
            Self::Flushing => "transcribing…",
        }
    }
}

/// Never ends in a newline: the agent only gets what Cesar chooses to send.
pub fn phrase_to_paste(text: &str, pasted_any: bool) -> String {
    let text = text.trim();
    if pasted_any {
        format!(" {text}")
    } else {
        text.to_owned()
    }
}

/// Dictation belongs to one tab, and stops once that tab is off the screen.
pub fn should_stop(target: &str, visible_agents: &[String]) -> bool {
    !visible_agents.iter().any(|a| a == target)
}

/// Phrases still on their way belong to the old tab, so a new dictation waits for them.
pub fn can_start(current: Option<&DictationSession>) -> bool {
    current.is_none()
}

pub fn route_text(session: &DictationSession) -> &str {
    &session.target
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phrases_are_joined_with_one_space_and_no_newline() {
        assert_eq!(phrase_to_paste(" hola ", false), "hola");
        assert_eq!(phrase_to_paste("mundo", true), " mundo");
    }

    #[test]
    fn dictation_lasts_while_its_agent_is_on_screen() {
        let on = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(!should_stop("w1:t2", &on(&["w1:t3", "w1:t2"])));
        assert!(should_stop("w1:t2", &on(&["w1:t3"])));
        assert!(should_stop("w1:t2", &[]));
    }

    #[test]
    fn a_new_dictation_waits_for_the_last_phrase_of_the_previous_one() {
        let flushing = DictationSession {
            target: "A".into(),
            phase: DictationPhase::Flushing,
            pasted_any: true,
        };
        assert!(can_start(None));
        assert!(!can_start(Some(&flushing)));
    }

    #[test]
    fn late_phrase_goes_to_original_tab() {
        let session = DictationSession {
            target: "A".into(),
            phase: DictationPhase::Flushing,
            pasted_any: true,
        };
        assert_eq!(route_text(&session), "A");
    }
}
