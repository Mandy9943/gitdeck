//! Which tab each side shows and which side has the focus. The tabs of both sides live
//! in one list; the order within a side is their order in that list.

use crate::ui::{OpenTab, Side, TabScope};

pub struct Panes {
    left: Option<u64>,
    right: Option<u64>,
    focused: Side,
    maximized: bool,
    /// The window has no room for both sides, so only the focused one is drawn.
    pub cramped: bool,
}

impl Default for Panes {
    fn default() -> Self {
        Self {
            left: None,
            right: None,
            focused: Side::Left,
            maximized: false,
            cramped: false,
        }
    }
}

impl Panes {
    pub fn focused(&self) -> Side {
        self.focused
    }

    pub fn active(&self, side: Side) -> Option<u64> {
        match side {
            Side::Left => self.left,
            Side::Right => self.right,
        }
    }

    fn set_active(&mut self, side: Side, id: Option<u64>) {
        match side {
            Side::Left => self.left = id,
            Side::Right => self.right = id,
        }
    }

    pub fn focused_tab(&self) -> Option<u64> {
        self.active(self.focused)
    }

    /// The tabs on screen, the focused one first.
    pub fn visible(&self) -> Vec<u64> {
        let other = self
            .active(self.focused.other())
            .filter(|_| !self.maximized && !self.cramped);
        self.focused_tab().into_iter().chain(other).collect()
    }

    /// Brings a tab to the front because the user asked for it.
    pub fn show(&mut self, tabs: &mut [OpenTab], id: u64) {
        let Some(side) = tabs.iter().find(|t| t.id == id).map(|t| t.side) else {
            return;
        };
        for tab in tabs {
            tab.just_shown = tab.id == id;
        }
        self.set_active(side, Some(id));
        self.focus(side);
    }

    pub fn focus(&mut self, side: Side) {
        if side != self.focused && self.active(side).is_some() {
            self.focused = side;
            self.maximized = false;
        }
    }

    pub fn remove(&mut self, tabs: &mut Vec<OpenTab>, id: u64) {
        self.take(tabs, id);
    }

    fn take(&mut self, tabs: &mut Vec<OpenTab>, id: u64) -> Option<OpenTab> {
        let idx = tabs.iter().position(|t| t.id == id)?;
        let tab = tabs.remove(idx);
        if self.active(tab.side) == Some(id) {
            let (before, after) = tabs.split_at(idx);
            let neighbor = after
                .iter()
                .find(|t| t.side == tab.side)
                .or_else(|| before.iter().rev().find(|t| t.side == tab.side))
                .map(|t| t.id);
            self.set_active(tab.side, neighbor);
            if neighbor.is_none() {
                self.maximized = false;
                self.focus(tab.side.other());
            }
        }
        Some(tab)
    }

    /// Opens a tab after its parent's and the siblings next to it, in the background.
    pub fn insert_child(
        &mut self,
        tabs: &mut Vec<OpenTab>,
        mut tab: OpenTab,
        parent: u64,
        is_sibling: impl Fn(&OpenTab) -> bool,
    ) {
        let Some(parent_idx) = tabs.iter().position(|t| t.id == parent) else {
            return;
        };
        let side = tabs[parent_idx].side;
        let after = tabs
            .iter()
            .enumerate()
            .skip(parent_idx + 1)
            .filter(|(_, t)| t.side == side)
            .take_while(|(_, t)| is_sibling(t))
            .last()
            .map_or(parent_idx, |(idx, _)| idx);
        tab.side = side;
        tabs.insert(after + 1, tab);
    }

    /// Goes to the next or previous tab of the focused side, around its ends.
    pub fn step(&mut self, tabs: &mut [OpenTab], forward: bool) {
        let ids: Vec<u64> = tabs
            .iter()
            .filter(|t| t.side == self.focused)
            .map(|t| t.id)
            .collect();
        let Some(at) = ids.iter().position(|id| Some(*id) == self.focused_tab()) else {
            return;
        };
        let step = if forward { 1 } else { ids.len() - 1 };
        self.show(tabs, ids[(at + step) % ids.len()]);
    }

    pub fn move_to_other(&mut self, tabs: &mut Vec<OpenTab>, id: u64) {
        if let Some(mut tab) = self.take(tabs, id) {
            tab.side = tab.side.other();
            tab.passing = false;
            tabs.push(tab);
            self.show(tabs, id);
        }
    }

    /// Where a result opens: across from the list when both sides are on screen.
    pub fn result_side(&self, search_side: Side, beside: bool) -> Side {
        if !beside && self.visible().len() == 2 {
            search_side.other()
        } else {
            search_side
        }
    }

    /// Shows a new tab in place of the last result, unless that one is being edited.
    pub fn show_passing(&mut self, tabs: &mut Vec<OpenTab>, mut tab: OpenTab) {
        for open in tabs.iter_mut() {
            open.passing &= !open.is_dirty();
        }
        tab.passing = true;
        let id = tab.id;
        let last = tabs.iter().position(|t| t.passing);
        match last {
            Some(idx) if tabs[idx].side == tab.side => tabs[idx] = tab,
            _ => {
                tabs.push(tab);
                if let Some(idx) = last {
                    let old = tabs[idx].id;
                    self.remove(tabs, old);
                }
            }
        }
        self.show(tabs, id);
    }

    pub fn toggle_maximized(&mut self) {
        if !self.cramped && self.left.is_some() && self.right.is_some() {
            self.maximized = !self.maximized;
        }
    }

    /// The tabs of a side that a bulk close acts on.
    pub fn in_scope(tabs: &[OpenTab], side: Side, scope: TabScope) -> Vec<u64> {
        tabs.iter()
            .enumerate()
            .filter(|(_, tab)| tab.side == side)
            .filter(|(idx, tab)| match scope {
                TabScope::All => true,
                TabScope::Others(keep) => *idx != keep,
                TabScope::ToTheRight(from) => *idx > from,
                TabScope::Saved => !tab.is_dirty(),
            })
            .map(|(_, tab)| tab.id)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::DiffSource;
    use crate::ui::EditorBuffer;
    use Side::{Left as L, Right as R};

    fn tabs(spec: &[(u64, Side)]) -> Vec<OpenTab> {
        spec.iter()
            .map(|&(id, side)| {
                let source = DiffSource::WorkingFile {
                    path: format!("{id}.txt"),
                };
                let mut tab = OpenTab::new_loading(id, "/w".into(), "w".into(), source, false);
                tab.side = side;
                tab
            })
            .collect()
    }

    fn ids(tabs: &[OpenTab], side: Side) -> Vec<u64> {
        tabs.iter()
            .filter(|t| t.side == side)
            .map(|t| t.id)
            .collect()
    }

    #[test]
    fn closing_picks_the_next_tab_of_the_same_side_then_the_previous() {
        let mut t = tabs(&[(1, L), (9, R), (2, L), (3, L)]);
        let mut p = Panes::default();
        p.show(&mut t, 2);
        p.remove(&mut t, 2);
        assert_eq!(p.active(L), Some(3));
        p.remove(&mut t, 3);
        assert_eq!(p.active(L), Some(1));
    }

    #[test]
    fn emptying_a_side_gives_the_focus_to_the_other_and_restores_it() {
        let mut t = tabs(&[(1, L), (9, R)]);
        let mut p = Panes::default();
        p.show(&mut t, 1);
        p.show(&mut t, 9);
        p.toggle_maximized();
        p.remove(&mut t, 9);
        assert_eq!((p.focused(), p.active(R)), (L, None));
        assert_eq!(p.visible(), vec![1]);
    }

    #[test]
    fn a_narrow_window_does_not_maximize_for_later() {
        let mut t = tabs(&[(1, L), (9, R)]);
        let mut p = Panes::default();
        p.show(&mut t, 1);
        p.show(&mut t, 9);
        p.cramped = true;
        p.toggle_maximized();
        p.cramped = false;
        assert_eq!(p.visible(), vec![9, 1]);
    }

    #[test]
    fn closing_does_not_hand_the_keyboard_to_the_neighbor() {
        let mut t = tabs(&[(1, L), (2, L)]);
        let mut p = Panes::default();
        p.show(&mut t, 2);
        p.remove(&mut t, 2);
        assert_eq!(p.focused_tab(), Some(1));
        assert!(!t[0].just_shown);
    }

    #[test]
    fn a_child_agent_opens_without_changing_what_is_in_front() {
        let mut t = tabs(&[(1, L), (9, R)]);
        let mut p = Panes::default();
        p.show(&mut t, 9);
        p.show(&mut t, 1);
        p.toggle_maximized();
        let child = tabs(&[(10, L)]).remove(0);
        p.insert_child(&mut t, child, 9, |_| false);
        assert_eq!(ids(&t, R), vec![9, 10], "on its parent's side");
        assert_eq!((p.focused(), p.active(R)), (L, Some(9)));
        assert_eq!(p.visible(), vec![1], "still maximized");
    }

    #[test]
    fn sides_keep_their_own_order() {
        let mut t = tabs(&[(9, R), (1, L), (10, R), (2, L), (11, R)]);
        let mut p = Panes::default();
        p.show(&mut t, 1);
        p.show(&mut t, 11);
        p.step(&mut t, true);
        assert_eq!(p.focused_tab(), Some(9), "wraps within the side");
        p.step(&mut t, false);
        assert_eq!(p.focused_tab(), Some(11));
        let child = tabs(&[(12, L)]).remove(0);
        p.insert_child(&mut t, child, 9, |tab| tab.id == 10);
        assert_eq!(ids(&t, R), vec![9, 10, 12, 11], "after its sibling");
        let idx = t.iter().position(|tab| tab.id == 10).unwrap();
        let in_scope = |side, scope| Panes::in_scope(&t, side, scope);
        assert_eq!(in_scope(R, TabScope::ToTheRight(idx)), vec![12, 11]);
        assert_eq!(in_scope(R, TabScope::Others(idx)), vec![9, 12, 11]);
        assert_eq!(in_scope(L, TabScope::All), vec![1, 2]);
    }

    #[test]
    fn moving_keeps_the_tab_and_its_edits_and_takes_the_focus() {
        let mut t = tabs(&[(1, L), (2, L), (9, R)]);
        let mut editor = EditorBuffer::from_text("a".into());
        editor.text = "b".into();
        editor.dirty = true;
        t[0].editor = Some(editor);
        let mut p = Panes::default();
        p.show(&mut t, 9);
        p.show(&mut t, 1);
        p.move_to_other(&mut t, 1);
        assert_eq!(ids(&t, R), vec![9, 1]);
        assert_eq!(
            (p.focused(), p.active(R), p.active(L)),
            (R, Some(1), Some(2))
        );
        assert!(t.iter().find(|tab| tab.id == 1).unwrap().is_dirty());
    }

    #[test]
    fn a_result_opens_across_from_the_list() {
        let mut t = tabs(&[(1, L), (9, R)]);
        let mut p = Panes::default();
        p.show(&mut t, 1);
        assert_eq!(p.result_side(L, false), L, "there is only one side");
        p.show(&mut t, 9);
        assert_eq!(p.result_side(L, false), R);
        assert_eq!(p.result_side(R, false), L);
        assert_eq!(p.result_side(L, true), L);
        p.toggle_maximized();
        assert_eq!(p.result_side(L, false), L);
        p.toggle_maximized();
        p.cramped = true;
        assert_eq!(p.result_side(L, false), L);
    }

    #[test]
    fn the_next_result_takes_the_passing_tab() {
        let mut t = tabs(&[(1, R), (2, R), (3, L)]);
        let mut p = Panes::default();
        let result = |id, side| tabs(&[(id, side)]).remove(0);
        p.show_passing(&mut t, result(4, R));
        t.push(result(5, R));
        p.show_passing(&mut t, result(6, R));
        assert_eq!(ids(&t, R), [1, 2, 6, 5], "in the same place");
        assert_eq!((p.focused(), p.active(R)), (R, Some(6)));
        p.show_passing(&mut t, result(7, L));
        assert_eq!((ids(&t, L), ids(&t, R)), (vec![3, 7], vec![1, 2, 5]));

        p.move_to_other(&mut t, 7);
        p.show_passing(&mut t, result(8, R));
        assert_eq!(ids(&t, R), [1, 2, 5, 7, 8], "moving it keeps it");
    }

    #[test]
    fn an_edited_passing_tab_stays() {
        let mut t = Vec::new();
        let mut p = Panes::default();
        p.show_passing(&mut t, tabs(&[(1, L)]).remove(0));
        let mut editor = EditorBuffer::from_text("a".into());
        editor.text = "b".into();
        editor.edited();
        t[0].editor = Some(editor);
        p.show_passing(&mut t, tabs(&[(2, L)]).remove(0));
        assert_eq!(ids(&t, L), [1, 2]);
        // Saved since then, it is still a tab of its own.
        t[0].editor = None;
        p.show_passing(&mut t, tabs(&[(3, L)]).remove(0));
        assert_eq!(ids(&t, L), [1, 3]);
    }

    #[test]
    fn only_tabs_on_screen_count_as_visible() {
        let mut t = tabs(&[(1, L), (9, R)]);
        let mut p = Panes::default();
        p.show(&mut t, 9);
        p.show(&mut t, 1);
        assert_eq!(p.visible(), vec![1, 9], "the focused one first");
        p.cramped = true;
        assert_eq!(p.visible(), vec![1]);
    }
}
