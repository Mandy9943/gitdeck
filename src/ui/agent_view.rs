use std::time::{Duration, Instant};

use egui::Id;
use egui::text::{CCursor, CCursorRange, LayoutJob, TextFormat};
use egui::{
    Align, Color32, FontId, Frame, Key, Label, Layout, Margin, Modifiers, RichText, ScrollArea,
    TextEdit, Ui,
};
use gitdeck::herdr::model::{AgentState, Terminal};

use crate::theme;
use crate::ui::UiCommand;
use crate::ui::agent_highlight::{Tone, highlight};

const WORKING_REFRESH: Duration = Duration::from_secs(2);

/// Menus and dialogs (trust prompts, pickers) need keys, not pasted text.
const KEY_BUTTONS: [(&str, &str); 7] = [
    ("↑", "up"),
    ("↓", "down"),
    ("←", "left"),
    ("→", "right"),
    ("Enter", "enter"),
    ("Esc", "esc"),
    ("Tab", "tab"),
];

pub struct AgentTabState {
    pub address: String,
    pub screen: String,
    pub complete: bool,
    pub why: Option<String>,
    pub draft: String,
    pub suggestion: Option<String>,
    pub sending: bool,
    pub last_read: Option<Instant>,
    pub seen_written: Option<u64>,
    pub finished: bool,
}

impl AgentTabState {
    pub fn new(address: String) -> Self {
        Self {
            address,
            screen: String::new(),
            complete: true,
            why: None,
            draft: String::new(),
            suggestion: None,
            sending: false,
            last_read: None,
            seen_written: None,
            finished: false,
        }
    }
}

/// Screens are only re-read while someone can see them, and on a timer only while the
/// agent works or never reports status (then nothing tells us when it answers);
/// status/turn/title events reset `last_read` to force a read.
pub fn polls_screen(state: AgentState) -> bool {
    matches!(state, AgentState::Working | AgentState::NoStatus)
}

pub fn needs_screen_refresh(
    visible: bool,
    state: AgentState,
    since_last: Option<Duration>,
) -> bool {
    match since_last {
        _ if !visible => false,
        None => true,
        Some(elapsed) => polls_screen(state) && elapsed >= WORKING_REFRESH,
    }
}

/// The `herdr.seen` turn to write per herdr-app/docs/labels.md: only to raise it (or
/// when missing), once per turn.
pub fn seen_to_write(t: &Terminal, already_written: Option<u64>) -> Option<u64> {
    let raise = t.seen_turn().is_none_or(|seen| t.turn > seen);
    (raise && already_written != Some(t.turn)).then_some(t.turn)
}

pub fn show_agent_tab(
    ui: &mut Ui,
    agent: &mut AgentTabState,
    terminal: Option<&Terminal>,
    font_size: f32,
    commands: &mut Vec<UiCommand>,
) {
    let address = agent.address.clone();
    Frame::NONE
        .fill(theme::BG_HEADER)
        .inner_margin(Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            show_agent_header(ui, agent, terminal, commands);
        });

    let can_type = !agent.finished && terminal.is_some();
    Frame::NONE
        .inner_margin(Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
                ui.horizontal(|ui| {
                    let send_label = if agent.sending { "Sending…" } else { "Send" };
                    let ready = can_type && !agent.sending && !agent.draft.trim().is_empty();
                    let shortcut = ui.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::Enter));
                    if ui
                        .add_enabled(ready, egui::Button::new(send_label))
                        .clicked()
                        || (ready && shortcut)
                    {
                        agent.sending = true;
                        commands.push(UiCommand::AgentSend {
                            address: address.clone(),
                            text: agent.draft.trim().to_owned(),
                            force: false,
                        });
                    }
                    ui.label(RichText::new("ctrl+enter").small().color(theme::TEXT_MUTED));
                    ui.add_space(12.0);
                    ui.label(RichText::new("keys").small().color(theme::TEXT_MUTED));
                    for (label, key) in KEY_BUTTONS {
                        if ui.add_enabled(can_type, egui::Button::new(label)).clicked() {
                            commands.push(UiCommand::AgentKeys {
                                address: address.clone(),
                                keys: vec![key.to_owned()],
                            });
                        }
                    }
                });
                let draft_id = ui.make_persistent_id(("agent_draft", address.as_str()));
                accept_suggestion_on_tab(ui, draft_id, agent);
                let hint = match &agent.suggestion {
                    Some(s) => format!("{s}   ⇥ tab"),
                    None => "Message the agent…".to_owned(),
                };
                ui.add_enabled(
                    can_type,
                    TextEdit::multiline(&mut agent.draft)
                        .id(draft_id)
                        .desired_rows(3)
                        .desired_width(f32::INFINITY)
                        .hint_text(hint),
                );
                if !agent.complete
                    && let Some(why) = &agent.why
                {
                    ui.label(
                        RichText::new(format!("Partial screen ({why})"))
                            .small()
                            .color(theme::TEXT_MUTED),
                    );
                }
                ui.with_layout(Layout::top_down(Align::Min), |ui| {
                    ScrollArea::both()
                        .id_salt(("agent_screen", address.as_str()))
                        .auto_shrink([false, false])
                        .stick_to_bottom(true)
                        .show(ui, |ui| {
                            ui.add(Label::new(screen_job(&agent.screen, font_size)).extend());
                        });
                });
            });
        });
}

/// Like Claude Code's own box: Tab on an empty draft takes the suggested message.
fn accept_suggestion_on_tab(ui: &mut Ui, draft_id: Id, agent: &mut AgentTabState) {
    let Some(suggestion) = agent.suggestion.clone() else {
        return;
    };
    let focused = ui.memory(|m| m.has_focus(draft_id));
    if !focused
        || !agent.draft.is_empty()
        || !ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Tab))
    {
        return;
    }
    agent.draft = suggestion;
    if let Some(mut state) = TextEdit::load_state(ui.ctx(), draft_id) {
        let end = CCursor::new(agent.draft.chars().count());
        state.cursor.set_char_range(Some(CCursorRange::one(end)));
        state.store(ui.ctx(), draft_id);
    }
}

fn tone_format(tone: Tone, font: FontId) -> TextFormat {
    let color = match tone {
        Tone::Plain => theme::TEXT_PRIMARY,
        Tone::Prompt | Tone::ToolName | Tone::Heading => theme::TEXT_BRIGHT,
        Tone::Bullet | Tone::Success => theme::STATUS_ADDED,
        Tone::Muted => theme::TEXT_MUTED,
        Tone::Error => theme::STATUS_ERROR,
        Tone::Warning => theme::STATUS_MODIFIED,
        Tone::Code | Tone::Path => theme::STATUS_UNTRACKED,
    };
    let background = if tone == Tone::Prompt {
        theme::BG_RAISED
    } else {
        Color32::TRANSPARENT
    };
    TextFormat {
        font_id: font,
        color,
        background,
        ..Default::default()
    }
}

fn screen_job(screen: &str, font_size: f32) -> LayoutJob {
    let font = FontId::monospace(font_size);
    let mut job = LayoutJob::default();
    for (range, tone) in highlight(screen) {
        job.append(&screen[range], 0.0, tone_format(tone, font.clone()));
    }
    job
}

fn show_agent_header(
    ui: &mut Ui,
    agent: &AgentTabState,
    terminal: Option<&Terminal>,
    commands: &mut Vec<UiCommand>,
) {
    let address = agent.address.clone();
    ui.horizontal(|ui| {
        let (name, state) = match terminal {
            Some(t) => (t.display_name().to_owned(), Some(t.agent_state())),
            None => (address.clone(), None),
        };
        ui.label(
            RichText::new(name)
                .strong()
                .size(14.0)
                .color(theme::TEXT_BRIGHT),
        );
        match (agent.finished, state) {
            (true, _) => {
                ui.label(RichText::new("finished").small().color(theme::TEXT_MUTED));
            }
            (false, Some(state)) => {
                ui.label(
                    RichText::new(theme::agent_state_label(state))
                        .small()
                        .color(theme::agent_state_color(state)),
                );
            }
            (false, None) => {}
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui.button("Open in Herdr").clicked() {
                commands.push(UiCommand::AgentFocusInHerdr(address.clone()));
            }
            if ui
                .add_enabled(!agent.finished, egui::Button::new("Interrupt"))
                .clicked()
            {
                commands.push(UiCommand::AgentInterrupt(address.clone()));
            }
        });
    });
    let Some(t) = terminal else {
        return;
    };
    let mut facts = vec![t.work_dir().to_owned()];
    if let Some(fg) = &t.foreground {
        facts.push(fg.name.clone());
    }
    facts.push(format!("turn {}", t.turn));
    facts.push(t.address.clone());
    ui.label(
        RichText::new(facts.join(" · "))
            .small()
            .color(theme::TEXT_MUTED),
    );
    if let Some(status) = &t.status {
        let mut parts: Vec<String> = Vec::new();
        if let Some(kind) = status.kind.as_deref().filter(|k| !k.is_empty()) {
            parts.push(kind.to_owned());
        }
        if let Some(msg) = status.msg.as_deref().filter(|m| !m.is_empty()) {
            parts.push(msg.to_owned());
        }
        if let Some(progress) = status.progress {
            parts.push(format!("{progress}%"));
        }
        if !parts.is_empty() {
            ui.label(
                RichText::new(parts.join(" · "))
                    .small()
                    .color(theme::agent_state_color(t.agent_state())),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gitdeck::herdr::model::{AgentState, Terminal};
    use serde_json::json;
    use std::time::Duration;

    fn term(turn: u64, seen: Option<&str>) -> Terminal {
        let mut labels = json!({});
        if let Some(s) = seen {
            labels["herdr.seen"] = json!(s);
        }
        serde_json::from_value(json!({"address": "t1", "cwd": "/w", "state": "live",
            "turn": turn, "labels": labels}))
        .unwrap()
    }

    #[test]
    fn needs_screen_refresh_rules() {
        let s = Duration::from_secs;
        assert!(!needs_screen_refresh(false, AgentState::Working, None));
        assert!(needs_screen_refresh(true, AgentState::Idle, None));
        assert!(!needs_screen_refresh(true, AgentState::Working, Some(s(1))));
        assert!(needs_screen_refresh(true, AgentState::Working, Some(s(2))));
        assert!(!needs_screen_refresh(true, AgentState::Idle, Some(s(10))));
        assert!(!needs_screen_refresh(
            true,
            AgentState::NoStatus,
            Some(s(1))
        ));
        assert!(needs_screen_refresh(true, AgentState::NoStatus, Some(s(2))));
    }

    #[test]
    fn seen_to_write_rules() {
        assert_eq!(seen_to_write(&term(3, Some("2")), None), Some(3));
        assert_eq!(seen_to_write(&term(3, Some("3")), None), None);
        assert_eq!(seen_to_write(&term(0, None), None), Some(0));
        assert_eq!(seen_to_write(&term(3, Some("2")), Some(3)), None);
        assert_eq!(seen_to_write(&term(5, Some("7")), None), None);
    }

    #[test]
    fn agent_tab_is_not_a_file_tab() {
        let source = crate::git::DiffSource::WorkingFile {
            path: "a.rs".into(),
        };
        let mut tab = crate::ui::OpenTab::new_loading(1, "/w".into(), "w".into(), source, false);
        assert!(tab.is_file_tab());
        tab.agent = Some(AgentTabState::new("t1".into()));
        assert!(!tab.is_file_tab());
    }
}
