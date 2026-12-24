use std::path::PathBuf;

use egui::{Align, Frame, Label, Layout, Margin, RichText, Ui};
use gitdeck::herdr::model::Terminal;

use crate::dictation_ui::DictationBadge;
use crate::theme;
use crate::ui::UiCommand;
use crate::ui::agent_term::{TermState, show_terminal};

pub struct AgentTabState {
    pub address: String,
    pub term: TermState,
    pub seen_written: Option<u64>,
    pub finished: bool,
    /// The repository or folder it works in, as the sidebar names it.
    pub place: String,
    /// Where the relative paths it prints are looked up, in order.
    pub link_roots: Vec<PathBuf>,
    /// Set by the app while this tab is being dictated into.
    pub dictation: Option<DictationBadge>,
}

impl AgentTabState {
    pub fn new(address: String) -> Self {
        Self {
            address,
            term: TermState::new(),
            seen_written: None,
            finished: false,
            place: String::new(),
            link_roots: Vec::new(),
            dictation: None,
        }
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
    Frame::NONE
        .fill(theme::BG_HEADER)
        .inner_margin(Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            show_agent_header(ui, agent, terminal, commands);
        });
    show_terminal(
        ui,
        &mut agent.term,
        &agent.address,
        &agent.link_roots,
        font_size,
    );
    if let Some((path, line)) = agent.term.take_clicked_path() {
        commands.push(UiCommand::OpenPath { path, line });
    }
}

/// Rename, kill and the like: a row of buttons, or a menu when there is no room.
fn show_secondary_actions(
    ui: &mut Ui,
    agent: &AgentTabState,
    is_shell: bool,
    commands: &mut Vec<UiCommand>,
) {
    let live = !agent.finished;
    let address = || agent.address.clone();
    let rename = ui
        .add_enabled(live, egui::Button::new("Rename"))
        .on_hover_text("Name this tab; the agent can too, with hc label");
    if rename.clicked() {
        commands.push(UiCommand::RenameTerminal(address()));
    }
    let kill = ui
        .add_enabled(live, egui::Button::new("Kill"))
        .on_hover_text("End it and remove its terminal from Herdr");
    if kill.clicked() {
        commands.push(UiCommand::ConfirmKill(address()));
    }
    let attach = ui
        .add_enabled(live, egui::Button::new("Attach images"))
        .on_hover_text("Choose images; their paths are pasted for the agent");
    if attach.clicked() {
        commands.push(UiCommand::AttachImages(address()));
    }
    if !is_shell && ui.button("Open in Herdr").clicked() {
        commands.push(UiCommand::AgentFocusInHerdr(address()));
    }
}

fn show_agent_actions(
    ui: &mut Ui,
    agent: &AgentTabState,
    is_shell: bool,
    commands: &mut Vec<UiCommand>,
) {
    const ALL_BUTTONS_WIDTH: f32 = 640.0;
    if ui.available_width() < ALL_BUTTONS_WIDTH {
        ui.menu_button("⋯", |ui| {
            show_secondary_actions(ui, agent, is_shell, commands);
        });
    } else {
        show_secondary_actions(ui, agent, is_shell, commands);
    }
    let dictate_label = if agent.dictation.is_some() {
        "■ Stop"
    } else {
        "🎤 Dictate"
    };
    let dictate = ui
        .add_enabled(!agent.finished, egui::Button::new(dictate_label))
        .on_hover_text("Speak and the text is typed here, without sending it (Ctrl+Shift+Space)");
    if dictate.clicked() {
        commands.push(UiCommand::ToggleDictation(agent.address.clone()));
    }
    if let Some(badge) = agent.dictation {
        ui.label(RichText::new(badge.label()).small().color(theme::ACCENT));
    }
    if ui
        .add_enabled(!agent.finished, egui::Button::new("Interrupt"))
        .clicked()
    {
        commands.push(UiCommand::AgentInterrupt(agent.address.clone()));
    }
}

fn show_agent_header(
    ui: &mut Ui,
    agent: &AgentTabState,
    terminal: Option<&Terminal>,
    commands: &mut Vec<UiCommand>,
) {
    let is_shell = terminal.is_some_and(Terminal::is_gitdeck_shell);
    let (name, state) = match terminal {
        Some(t) => (t.display_name(), Some(t.agent_state())),
        None => (agent.address.as_str(), None),
    };
    let state_label = match (agent.finished, state) {
        (true, _) => Some(("finished", theme::TEXT_MUTED)),
        (false, Some(state)) => Some((
            theme::agent_state_label(state),
            theme::agent_state_color(state),
        )),
        (false, None) => None,
    };
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            show_agent_actions(ui, agent, is_shell, commands);
            if let Some((text, color)) = state_label {
                ui.label(RichText::new(text).small().color(color));
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                let name = RichText::new(name).strong().size(14.0);
                ui.add(Label::new(name.color(theme::TEXT_BRIGHT)).truncate());
            });
        });
    });
    let Some(t) = terminal else {
        return;
    };
    let mut facts = vec![t.work_dir().to_owned()];
    if let Some(fg) = &t.foreground {
        facts.push(fg.name.clone());
    }
    if !t.is_gitdeck_shell() {
        facts.push(format!("turn {}", t.turn));
    }
    facts.push(t.address.clone());
    let facts = RichText::new(facts.join(" · ")).small();
    ui.add(Label::new(facts.color(theme::TEXT_MUTED)).truncate());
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
            let status = RichText::new(parts.join(" · ")).small();
            let color = theme::agent_state_color(t.agent_state());
            ui.add(Label::new(status.color(color)).truncate());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gitdeck::herdr::model::Terminal;
    use serde_json::json;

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
