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
    ToggleSidebar,
    ToggleMaximized,
    NewTerminal,
    Dictate,
    OpenFile,
    SearchWorkspace,
}

impl GlobalShortcut {
    fn for_key(key: Key, modifiers: Modifiers) -> Option<Self> {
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
    });
    taken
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
            GlobalShortcut::ToggleSidebar => commands.push(UiCommand::ToggleSidebar),
            GlobalShortcut::ToggleMaximized => self.panes.toggle_maximized(),
            GlobalShortcut::NewTerminal => {
                let folder = self.active_repo_root.clone();
                if let Some(folder) = folder.or_else(|| self.workspace.clone()) {
                    commands.push(UiCommand::NewTerminal(folder));
                }
            }
            GlobalShortcut::SearchWorkspace => self.open_search(ctx),
            GlobalShortcut::OpenFile => self.open_palette(""),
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

        let ctrl_h = ctx
            .input(|i| i.modifiers.matches_logically(Modifiers::COMMAND) && i.key_pressed(Key::H));
        if ctrl_h {
            commands.push(UiCommand::ToggleHistory);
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

        // Terminals keep it: agents use it.
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::G)) {
            self.open_palette(":");
        }
        // Shift first: a plain F4 also matches with Shift held.
        if ctx.input_mut(|i| i.consume_key(Modifiers::SHIFT, Key::F4)) {
            self.open_next_result(false);
        } else if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::F4)) {
            self.open_next_result(true);
        }
        if ctrl_r {
            commands.push(UiCommand::RefreshAll);
        }
        if ctrl_w && let Some(idx) = self.focused_idx() {
            commands.push(UiCommand::CloseTab(idx));
        }
        if ctrl_shift_w && !self.tabs.is_empty() {
            commands.push(UiCommand::CloseTabs(self.panes.focused(), TabScope::All));
        }
        if ctrl_s
            && let Some(idx) = self.focused_idx()
            && self.tabs.get(idx).is_some_and(|t| t.is_dirty())
        {
            commands.push(UiCommand::SaveTab(idx));
        }
        if ctrl_f
            && let Some(idx) = self.focused_idx()
            && let Some(tab) = self.tabs.get_mut(idx)
        {
            diff_view::toggle_search(ctx, tab);
        }
        if (alt_down || alt_up)
            && let Some(idx) = self.focused_idx()
            && let Some(tab) = self.tabs.get_mut(idx)
        {
            match tab.mode {
                TabMode::Edit => editor_view::step_change(ctx, tab, alt_down),
                TabMode::Diff => tab.step_hunk(alt_down),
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
    fn a_file_can_be_opened_from_a_terminal() {
        let ctx = egui::Context::default();
        let go_to_line = press(Key::G, Modifiers::COMMAND);
        let pressed = [press(Key::P, Modifiers::COMMAND), go_to_line.clone()];
        let (taken, left) = take_from(&ctx, &pressed);
        assert_eq!(taken, vec![GlobalShortcut::OpenFile]);
        assert_eq!(left, vec![go_to_line], "agents use Ctrl+G");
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
