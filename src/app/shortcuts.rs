use egui::{Event, Key, Modifiers};

use super::*;

const CTRL_SHIFT: Modifiers = Modifiers {
    shift: true,
    ..Modifiers::COMMAND
};

/// Shortcuts that also work while a terminal has the keyboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GlobalShortcut {
    NextTab,
    PreviousTab,
    FocusSide(Side),
    MoveTab,
    NextAgent,
    /// Opens the dialog for a new agent in the active repository, else the workspace.
    NewAgent,
    /// Opens the agent at this place (from 0) of the sidebar's agent list.
    JumpToAgent(usize),
    ToggleSidebar,
    ToggleMaximized,
    NewTerminal,
    Dictate,
    OpenFile,
    SearchWorkspace,
}

const AGENT_DIGITS: [Key; 9] = [
    Key::Num1,
    Key::Num2,
    Key::Num3,
    Key::Num4,
    Key::Num5,
    Key::Num6,
    Key::Num7,
    Key::Num8,
    Key::Num9,
];

impl GlobalShortcut {
    fn for_key(key: Key, modifiers: Modifiers) -> Option<Self> {
        if modifiers.matches_exact(Modifiers::ALT) {
            return AGENT_DIGITS
                .iter()
                .position(|k| *k == key)
                .map(Self::JumpToAgent);
        }
        if modifiers.matches_exact(Modifiers::COMMAND) {
            return match key {
                Key::Tab => Some(Self::NextTab),
                Key::P => Some(Self::OpenFile),
                Key::Num1 => Some(Self::FocusSide(Side::Left)),
                Key::Num2 => Some(Self::FocusSide(Side::Right)),
                _ => None,
            };
        }
        if !modifiers.matches_exact(CTRL_SHIFT) {
            return None;
        }
        match key {
            Key::Tab => Some(Self::PreviousTab),
            Key::M => Some(Self::MoveTab),
            Key::A => Some(Self::NextAgent),
            Key::N => Some(Self::NewAgent),
            Key::B => Some(Self::ToggleSidebar),
            Key::Enter => Some(Self::ToggleMaximized),
            // Rather than Ctrl+`: the backtick is a dead key on Spanish layouts.
            Key::T => Some(Self::NewTerminal),
            Key::F => Some(Self::SearchWorkspace),
            Key::Space => Some(Self::Dictate),
            _ => None,
        }
    }

    /// Holding the keys must not open many terminals or move a tab back and forth.
    fn repeats(self) -> bool {
        matches!(self, Self::NextTab | Self::PreviousTab)
    }
}

/// Removes the global shortcuts from the input, so no terminal or editor gets them too.
pub fn take_global_shortcuts(ctx: &egui::Context) -> Vec<GlobalShortcut> {
    let mut taken = Vec::new();
    ctx.input_mut(|i| {
        i.events.retain(|event| {
            let Event::Key {
                key,
                pressed: true,
                repeat,
                modifiers,
                ..
            } = event
            else {
                return true;
            };
            let Some(shortcut) = GlobalShortcut::for_key(*key, *modifiers) else {
                return true;
            };
            if !repeat || shortcut.repeats() {
                taken.push(shortcut);
            }
            false
        });
        // Alt+digit also arrives as the digit typed as text: that must not reach the
        // terminal or editor either.
        for shortcut in &taken {
            if let GlobalShortcut::JumpToAgent(index) = shortcut {
                let digit = (index + 1).to_string();
                i.events
                    .retain(|event| !matches!(event, Event::Text(text) if *text == digit));
            }
        }
    });
    taken
}

/// The shortcuts that a focused terminal keeps for its program.
struct AppKeys {
    history: bool,
    refresh: bool,
    close_tab: bool,
    close_side: bool,
    save: bool,
    find: bool,
    next_change: bool,
    previous_change: bool,
}

fn take_app_keys(ctx: &egui::Context) -> AppKeys {
    ctx.input_mut(|i| {
        // Taken out: the editor deletes a letter with Ctrl+H and a word with Ctrl+W.
        let mut pressed = |modifiers, key| i.consume_key(modifiers, key);
        AppKeys {
            // Shift first: Ctrl+W also matches with Shift held.
            close_side: pressed(Modifiers::COMMAND | Modifiers::SHIFT, Key::W),
            close_tab: pressed(Modifiers::COMMAND, Key::W),
            history: pressed(Modifiers::COMMAND, Key::H),
            refresh: pressed(Modifiers::COMMAND, Key::R),
            save: pressed(Modifiers::COMMAND, Key::S),
            find: pressed(Modifiers::COMMAND, Key::F),
            next_change: pressed(Modifiers::ALT, Key::ArrowDown),
            previous_change: pressed(Modifiers::ALT, Key::ArrowUp),
        }
    })
}

impl GitDeckApp {
    fn run_global_shortcut(
        &mut self,
        ctx: &egui::Context,
        shortcut: GlobalShortcut,
        commands: &mut Vec<UiCommand>,
    ) {
        match shortcut {
            GlobalShortcut::NextTab => self.panes.step(&mut self.tabs, true),
            GlobalShortcut::PreviousTab => self.panes.step(&mut self.tabs, false),
            GlobalShortcut::FocusSide(side) => {
                if let Some(id) = self.panes.active(side) {
                    self.show_tab(id);
                }
            }
            GlobalShortcut::MoveTab => {
                if let Some(id) = self.panes.focused_tab() {
                    self.panes.move_to_other(&mut self.tabs, id);
                }
            }
            GlobalShortcut::NextAgent => self.show_next_agent(),
            GlobalShortcut::NewAgent => {
                let folder = self.active_repo_root.clone();
                if let Some(folder) = folder.or_else(|| self.workspace.clone()) {
                    commands.push(UiCommand::OpenNewAgentModal(folder));
                }
            }
            GlobalShortcut::JumpToAgent(index) => {
                let list = sidebar::terminal_list(
                    &self.repos,
                    self.workspace.as_deref(),
                    &self.herdr_agents,
                );
                if let Some((agent, _)) = list.agents.get(index) {
                    let address = agent.address.clone();
                    self.open_agent_tab(address);
                }
            }
            GlobalShortcut::ToggleSidebar => commands.push(UiCommand::ToggleSidebar),
            GlobalShortcut::ToggleMaximized => self.panes.toggle_maximized(),
            GlobalShortcut::NewTerminal => {
                let folder = self.active_repo_root.clone();
                if let Some(folder) = folder.or_else(|| self.workspace.clone()) {
                    commands.push(UiCommand::NewTerminal(folder));
                }
            }
            GlobalShortcut::SearchWorkspace => self.open_search(ctx),
            GlobalShortcut::OpenFile => self.open_palette(ctx, ""),
            GlobalShortcut::Dictate => {
                let live = |address: &String| {
                    self.agent_tab_index(address)
                        .and_then(|idx| self.tabs[idx].agent.as_ref())
                        .is_some_and(|a| !a.finished)
                };
                if let Some(address) = self.visible_agents().into_iter().find(live) {
                    commands.push(UiCommand::ToggleDictation(address));
                }
            }
        }
    }

    pub(super) fn handle_shortcuts(&mut self, ctx: &egui::Context, commands: &mut Vec<UiCommand>) {
        // Taken even when a dialog is open: left alone they would reach the terminal
        // behind it, where Ctrl+Shift+M is an Enter.
        let shortcuts = take_global_shortcuts(ctx);
        // A focused agent terminal gets ctrl+w, ctrl+r and the rest as keys of its own.
        let terminal_focused = agent_term::take_terminal_focus(ctx);
        if self.modal.is_some() {
            return;
        }
        for shortcut in shortcuts {
            self.run_global_shortcut(ctx, shortcut, commands);
        }
        if terminal_focused {
            return;
        }

        let keys = take_app_keys(ctx);
        // Terminals keep it: agents use it.
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::G)) {
            self.open_palette(ctx, ":");
        }
        // Shift first: a plain F4 also matches with Shift held.
        if ctx.input_mut(|i| i.consume_key(Modifiers::SHIFT, Key::F4)) {
            self.open_next_result(false);
        } else if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::F4)) {
            self.open_next_result(true);
        }
        if keys.history {
            commands.push(UiCommand::ToggleHistory);
        }
        if keys.refresh {
            commands.push(UiCommand::RefreshAll);
        }
        if keys.close_tab
            && let Some(idx) = self.focused_idx()
        {
            commands.push(UiCommand::CloseTab(idx));
        }
        if keys.close_side && !self.tabs.is_empty() {
            commands.push(UiCommand::CloseTabs(self.panes.focused(), TabScope::All));
        }
        if keys.save
            && let Some(idx) = self.focused_idx()
            && self.tabs.get(idx).is_some_and(|t| t.is_dirty())
        {
            commands.push(UiCommand::SaveTab(idx));
        }
        if keys.find
            && let Some(idx) = self.focused_idx()
            && let Some(tab) = self.tabs.get_mut(idx)
        {
            diff_view::toggle_search(ctx, tab);
        }
        if (keys.next_change || keys.previous_change)
            && let Some(idx) = self.focused_idx()
            && let Some(tab) = self.tabs.get_mut(idx)
        {
            match tab.mode {
                TabMode::Edit => editor_view::step_change(ctx, tab, keys.next_change),
                TabMode::Diff => tab.step_hunk(keys.next_change),
                TabMode::Preview => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(key: Key, modifiers: Modifiers) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    /// The shortcuts found in `events`, and the events left for the widgets.
    fn take_from(ctx: &egui::Context, events: &[Event]) -> (Vec<GlobalShortcut>, Vec<Event>) {
        let (mut taken, mut left) = (Vec::new(), Vec::new());
        let input = egui::RawInput {
            events: events.to_vec(),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            taken = take_global_shortcuts(ui.ctx());
            left = ui.input(|i| i.events.clone());
        });
        output.textures_delta.clear();
        (taken, left)
    }

    #[test]
    fn global_shortcuts_never_reach_the_terminal() {
        let ctx = egui::Context::default();
        let for_the_terminal = press(Key::W, Modifiers::COMMAND);
        let pressed = [press(Key::M, CTRL_SHIFT), for_the_terminal.clone()];
        let (taken, left) = take_from(&ctx, &pressed);
        assert_eq!(taken, vec![GlobalShortcut::MoveTab]);
        assert_eq!(left, vec![for_the_terminal]);
    }

    #[test]
    fn holding_the_keys_repeats_only_the_tab_change() {
        let ctx = egui::Context::default();
        let held = [
            press(Key::Tab, Modifiers::COMMAND),
            press(Key::M, CTRL_SHIFT),
        ];
        take_from(&ctx, &held);
        // egui counts a press as a repeat when the key was not released before it.
        let (taken, left) = take_from(&ctx, &held);
        assert_eq!(taken, vec![GlobalShortcut::NextTab]);
        assert!(left.is_empty(), "a repeat does not leak either");
    }

    #[test]
    fn agent_shortcuts_are_taken_from_a_terminal() {
        let ctx = egui::Context::default();
        let pressed = [
            press(Key::N, CTRL_SHIFT),
            press(Key::Num1, Modifiers::ALT),
            press(Key::Num9, Modifiers::ALT),
        ];
        let (taken, left) = take_from(&ctx, &pressed);
        assert_eq!(
            taken,
            vec![
                GlobalShortcut::NewAgent,
                GlobalShortcut::JumpToAgent(0),
                GlobalShortcut::JumpToAgent(8),
            ]
        );
        assert!(left.is_empty());
        let not_ours = [
            press(Key::Num0, Modifiers::ALT),
            press(Key::Num1, Modifiers::NONE),
            press(Key::Num1, Modifiers::ALT | Modifiers::SHIFT),
        ];
        let (taken, left) = take_from(&ctx, &not_ours);
        assert!(taken.is_empty());
        assert_eq!(left.len(), not_ours.len(), "they reach the terminal");
    }

    #[test]
    fn alt_digit_drops_the_typed_digit_too() {
        let ctx = egui::Context::default();
        let pressed = [
            press(Key::Num2, Modifiers::ALT),
            Event::Text("2".to_owned()),
            Event::Text("x".to_owned()),
        ];
        let (taken, left) = take_from(&ctx, &pressed);
        assert_eq!(taken, vec![GlobalShortcut::JumpToAgent(1)]);
        assert_eq!(left, vec![Event::Text("x".to_owned())]);
    }

    #[test]
    fn a_file_can_be_opened_from_a_terminal() {
        let ctx = egui::Context::default();
        let go_to_line = press(Key::G, Modifiers::COMMAND);
        let pressed = [press(Key::P, Modifiers::COMMAND), go_to_line.clone()];
        let (taken, left) = take_from(&ctx, &pressed);
        assert_eq!(taken, vec![GlobalShortcut::OpenFile]);
        assert_eq!(left, vec![go_to_line], "agents use Ctrl+G");
    }

    #[test]
    fn shortcuts_do_not_change_the_text_being_edited() {
        let ctx = egui::Context::default();
        let mut text = "one two\nthree".to_owned();
        let id = egui::Id::unique("editor");
        let mut frame = |events: Vec<Event>| {
            let mut keys = None;
            let input = egui::RawInput {
                events,
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                keys = Some(take_app_keys(ui.ctx()));
                ui.add(egui::TextEdit::multiline(&mut text).id(id));
            });
            output.textures_delta.clear();
            (keys.unwrap(), text.clone())
        };
        frame(Vec::new());
        ctx.memory_mut(|m| m.request_focus(id));
        frame(vec![press(Key::End, Modifiers::COMMAND)]);

        let ctrl = Modifiers::CTRL | Modifiers::COMMAND;
        let (keys, text) = frame(vec![press(Key::H, ctrl)]);
        assert_eq!((keys.history, text.as_str()), (true, "one two\nthree"));
        let (keys, text) = frame(vec![press(Key::W, ctrl)]);
        assert_eq!((keys.close_tab, keys.close_side), (true, false));
        assert_eq!(text, "one two\nthree");
        let (keys, text) = frame(vec![press(Key::W, ctrl | Modifiers::SHIFT)]);
        assert_eq!((keys.close_tab, keys.close_side), (false, true));
        assert_eq!(text, "one two\nthree");
        let (keys, _) = frame(vec![press(Key::ArrowUp, Modifiers::ALT)]);
        assert!(keys.previous_change);
        let (_, text) = frame(vec![Event::Text("!".into())]);
        assert_eq!(text, "one two\nthree!", "the cursor has not moved");
    }

    #[test]
    fn the_workspace_is_searched_from_a_terminal_too() {
        let ctx = egui::Context::default();
        let next_result = press(Key::F4, Modifiers::NONE);
        let pressed = [press(Key::F, CTRL_SHIFT), next_result.clone()];
        let (taken, left) = take_from(&ctx, &pressed);
        assert_eq!(taken, vec![GlobalShortcut::SearchWorkspace]);
        assert_eq!(left, vec![next_result], "programs have their own F4");
    }

    #[test]
    fn a_plain_ctrl_space_still_belongs_to_the_program() {
        let ctx = egui::Context::default();
        let ctrl_space = press(Key::Space, Modifiers::COMMAND);
        let (taken, left) = take_from(&ctx, std::slice::from_ref(&ctrl_space));
        assert!(taken.is_empty());
        assert_eq!(left, vec![ctrl_space]);
    }
}
