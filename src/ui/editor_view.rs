use std::ops::Range;

use egui::text::{CCursor, CCursorRange};
use egui::text_edit::TextEditState;
use egui::{
    CornerRadius, Event, FontId, Frame, Id, Key, Label, Margin, Rangef, Rect, RichText, ScrollArea,
    Shape, Stroke, TextBuffer, TextEdit, Ui, pos2, vec2,
};

use crate::theme;
use crate::ui::change_marks::{ChangeMark, MarkKind, next_change};
use crate::ui::search_highlight;
use crate::ui::text_edits::{self, Edit, Indent};
use crate::ui::{EditorBuffer, OpenTab, TabMode, UiCommand};

pub fn editor_id(tab_id: u64) -> Id {
    Id::unique(("editor", tab_id))
}

/// Where a line (from 1) starts, as the character index and the row from 0. Past the
/// end, the last line.
fn line_start(text: &str, line: usize) -> (usize, usize) {
    let mut start = (0, 0);
    let mut chars = 0;
    for (row, content) in text.split('\n').take(line).enumerate() {
        start = (chars, row);
        chars += content.chars().count() + 1;
    }
    start
}

/// A file never written on has no cursor, and egui would type at its end.
pub fn start_at_the_top(ctx: &egui::Context, tab_id: u64) {
    let id = editor_id(tab_id);
    let cursor = TextEditState::load(ctx, id).and_then(|state| state.cursor.char_range());
    if cursor.is_none() {
        put_cursor(ctx, id, 0);
    }
}

fn put_cursor(ctx: &egui::Context, id: Id, char_index: usize) {
    let mut state = TextEditState::load(ctx, id).unwrap_or_default();
    let cursor = CCursor::new(char_index);
    state.cursor.set_char_range(Some(CCursorRange::one(cursor)));
    state.store(ctx, id);
}

fn selection(state: &TextEditState) -> Option<Range<usize>> {
    let range = state.cursor.char_range()?.as_sorted_char_range();
    Some(usize::from(range.start)..usize::from(range.end))
}

/// What is selected in the editor on screen.
pub fn selected_text(ctx: &egui::Context, tab: &OpenTab) -> Option<String> {
    let editor = tab.editor.as_ref().filter(|_| tab.mode == TabMode::Edit)?;
    let selected = selection(&TextEditState::load(ctx, editor_id(tab.id))?)?;
    let text = editor.text.chars();
    Some(text.skip(selected.start).take(selected.len()).collect())
}

/// Changes the text as one step to undo, apart from what was typed right before.
pub fn apply_edit(ctx: &egui::Context, id: Id, text: &mut String, edit: Edit) {
    let mut state = TextEditState::load(ctx, id).unwrap_or_default();
    let mut undoer = state.undoer();
    let cursor = state.cursor.char_range().unwrap_or_default();
    undoer.add_undo(&(cursor, text.clone()));
    *text = edit.text;
    let selected = CCursorRange::two(
        CCursor::new(edit.selection.start),
        CCursor::new(edit.selection.end),
    );
    undoer.add_undo(&(selected, text.clone()));
    state.set_undoer(undoer);
    state.cursor.set_char_range(Some(selected));
    state.store(ctx, id);
}

/// The keys egui does not handle the way a code editor should.
enum EditorKey {
    Indent,
    Unindent,
    NewLine,
    Comment,
    Close(char),
}

impl EditorKey {
    fn of(event: &Event) -> Option<Self> {
        match event {
            Event::Text(text) => match text.as_str() {
                "}" => Some(Self::Close('}')),
                ")" => Some(Self::Close(')')),
                "]" => Some(Self::Close(']')),
                _ => None,
            },
            Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } => match key {
                Key::Tab if modifiers.is_none() => Some(Self::Indent),
                Key::Tab if modifiers.shift_only() => Some(Self::Unindent),
                Key::Enter if modifiers.is_none() => Some(Self::NewLine),
                Key::Slash if modifiers.command_only() => Some(Self::Comment),
                _ => None,
            },
            _ => None,
        }
    }

    fn edit(&self, text: &str, selection: Range<usize>, path: &str) -> Option<Edit> {
        let unit = || Indent::of(path, text);
        match self {
            Self::Indent => Some(text_edits::indent(text, selection, unit())),
            Self::Unindent => Some(text_edits::unindent(text, selection, unit())),
            Self::NewLine => Some(text_edits::new_line(text, selection, unit(), path)),
            Self::Comment => text_edits::toggle_comment(text, selection, path),
            Self::Close(bracket) => text_edits::close_block(text, selection, unit(), *bracket),
        }
    }
}

/// Handles the editor's own keys before the text field sees them. True if they changed
/// the text.
fn take_editor_keys(ctx: &egui::Context, id: Id, editor: &mut EditorBuffer, path: &str) -> bool {
    let queued = std::mem::take(&mut editor.queued_keys);
    if !ctx.memory(|m| m.has_focus(id)) {
        return false;
    }
    let mut events = queued;
    events.extend(ctx.input_mut(|i| std::mem::take(&mut i.events)));

    let mut changed = false;
    let mut left = Vec::with_capacity(events.len());
    // Something the text field has to handle first.
    let mut waiting = false;
    let mut events = events.into_iter();
    while let Some(event) = events.next() {
        let own = EditorKey::of(&event);
        if own.is_some() && waiting {
            editor.queued_keys.push(event);
            let (keys, rest) = events.partition(is_typing);
            editor.queued_keys.extend::<Vec<_>>(keys);
            left.extend::<Vec<_>>(rest);
            ctx.request_repaint();
            break;
        }
        let selection = TextEditState::load(ctx, id).and_then(|state| selection(&state));
        let edit = own
            .as_ref()
            .zip(selection)
            .and_then(|(key, selection)| key.edit(&editor.text, selection, path));
        match (edit, own) {
            (Some(edit), _) => {
                apply_edit(ctx, id, &mut editor.text, edit);
                changed = true;
            }
            // Without comments in the language, the key does nothing.
            (None, Some(EditorKey::Comment)) => {}
            _ => {
                waiting |= is_typing(&event);
                left.push(event);
            }
        }
    }
    ctx.input_mut(|i| i.events = left);
    if changed {
        editor.edited();
    }
    changed
}

fn is_typing(event: &Event) -> bool {
    matches!(
        event,
        Event::Text(_)
            | Event::Key { pressed: true, .. }
            | Event::Paste(_)
            | Event::Copy
            | Event::Cut
            | Event::Ime(_)
    )
}

/// Alt+Down and Alt+Up.
pub fn step_change(ctx: &egui::Context, tab: &mut OpenTab, forward: bool) {
    let Some(editor) = &tab.editor else {
        return;
    };
    let cursor = TextEditState::load(ctx, editor_id(tab.id))
        .and_then(|state| state.cursor.char_range())
        .map_or(0, |range| usize::from(range.primary.index));
    let before = editor.text.chars().take(cursor);
    let line = before.filter(|&c| c == '\n').count();
    if let Some(line) = next_change(&editor.marks, line, editor.line_count - 1, forward) {
        tab.go_to_line(line + 1);
    }
}

/// `numbers` is where the line numbers were drawn, one row per line.
fn paint_marks(ui: &Ui, numbers: Rect, line_count: usize, marks: &[ChangeMark]) {
    let row_height = numbers.height() / line_count as f32;
    let y = |line: usize| numbers.top() + line as f32 * row_height;
    let visible = ui.clip_rect().y_range().expand(row_height);
    let left = numbers.right() + 4.0;
    let shown = marks
        .iter()
        .filter(|m| Rangef::new(y(m.lines.start), y(m.lines.end)).intersects(visible));
    for mark in shown {
        let color = match mark.kind {
            MarkKind::Added => theme::STATUS_ADDED,
            MarkKind::Modified => theme::MARK_MODIFIED,
            MarkKind::Removed => {
                let cut = pos2(left, y(mark.lines.start));
                let corners = vec![
                    cut - vec2(0.0, 4.0),
                    cut + vec2(5.0, 0.0),
                    cut + vec2(0.0, 4.0),
                ];
                let shape = Shape::convex_polygon(corners, theme::STATUS_ERROR, Stroke::NONE);
                ui.painter().add(shape);
                continue;
            }
        };
        let rows = y(mark.lines.start)..=y(mark.lines.end);
        let strip = Rect::from_x_y_ranges(left..=left + 3.0, rows);
        ui.painter().rect_filled(strip, CornerRadius::ZERO, color);
    }
}

pub fn show_editor_view(
    ui: &mut Ui,
    tab_idx: usize,
    tab: &mut OpenTab,
    font_size: f32,
    commands: &mut Vec<UiCommand>,
) {
    let file_path = tab.source.file_path().to_owned();
    let needle = tab.visible_needle();
    let fresh_jump = tab.scroll_to_row.take();
    let jump = fresh_jump.or(tab.search_jump_retry.take());
    let retry = &mut tab.search_jump_retry;
    let target_y = &mut tab.search_target_y;
    let content_h = &mut tab.search_content_h;
    let Some(editor) = tab.editor.as_mut() else {
        ui.centered_and_justified(|ui| {
            ui.label(
                RichText::new("No editable buffer available for this item.")
                    .color(theme::TEXT_MUTED),
            );
        });
        return;
    };

    // The line is one of the text being loaded, not of the one on screen.
    let reloading = !editor.dirty && (tab.stale || tab.load_id.is_some());
    let goto = tab.goto_line.take_if(|_| !reloading);
    let edited = take_editor_keys(ui.ctx(), editor_id(tab.id), editor, &file_path);

    if let Some(left) = editor.marks_due() {
        ui.ctx().request_repaint_after(left);
    }

    // Action bar inside editor mode
    Frame::NONE
        .fill(theme::BG_HEADER)
        .inner_margin(Margin::symmetric(10, 4))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                let save_btn = ui.add_enabled(
                    editor.dirty,
                    egui::Button::new(
                        RichText::new(if editor.dirty {
                            "Save (Ctrl+S)"
                        } else {
                            "Saved"
                        })
                        .color(if editor.dirty {
                            theme::ON_ACCENT
                        } else {
                            theme::TEXT_MUTED
                        }),
                    )
                    .fill(if editor.dirty {
                        theme::ACCENT
                    } else {
                        theme::BG_INPUT
                    }),
                );
                if save_btn.clicked() {
                    commands.push(UiCommand::SaveTab(tab_idx));
                }

                if ui
                    .add_enabled(editor.dirty, egui::Button::new("Revert"))
                    .on_hover_text("Discard unsaved edits in this buffer")
                    .clicked()
                {
                    commands.push(UiCommand::RevertTab(tab_idx));
                }

                ui.label(
                    RichText::new(format!("{} lines · UTF-8", editor.line_count))
                        .small()
                        .color(theme::TEXT_MUTED),
                );
            });
        });

    Frame::NONE
        .fill(theme::BG_EDITOR)
        .inner_margin(Margin::same(6))
        .show(ui, |ui| {
            let mut scroll = ScrollArea::both()
                .id_salt(("editor_scroll", tab.id))
                .auto_shrink([false, false]);
            // The find bar keeps the keyboard; once it closes, writing goes on from here.
            if let Some(found) = fresh_jump.and_then(|at| editor.text.get(..at + needle.len())) {
                put_cursor(ui.ctx(), editor_id(tab.id), found.chars().count());
            }
            if let Some(offset) = jump {
                let y = search_highlight::line_fraction(&editor.text, offset) * *content_h;
                *target_y = Some(y);
                scroll = scroll.vertical_scroll_offset((y - ui.available_height() * 0.35).max(0.0));
            }
            if let Some(line) = goto {
                let (char_index, row) = line_start(&editor.text, line);
                put_cursor(ui.ctx(), editor_id(tab.id), char_index);
                ui.memory_mut(|m| m.request_focus(editor_id(tab.id)));
                let font = FontId::monospace(font_size);
                let y = row as f32 * ui.fonts_mut(|f| f.row_height(&font));
                scroll = scroll.vertical_scroll_offset((y - ui.available_height() * 0.35).max(0.0));
            }
            let output = scroll.show(ui, |ui| {
                let origin = ui.max_rect().top();
                let text_changed = ui
                    .horizontal_top(|ui| {
                        Frame::NONE
                            .fill(theme::BG_DARKEST)
                            .corner_radius(CornerRadius::ZERO)
                            .inner_margin(Margin::symmetric(8, 2))
                            .show(ui, |ui| {
                                let numbers = ui.add(
                                    Label::new(
                                        RichText::new(&editor.gutter)
                                            .font(FontId::monospace(font_size))
                                            .color(theme::TEXT_MUTED),
                                    )
                                    .selectable(false),
                                );
                                paint_marks(ui, numbers.rect, editor.line_count, &editor.marks);
                            });

                        let avail_w = ui.available_width().max(200.0);
                        let cache = &mut editor.cache;
                        let text_buf = &mut editor.text;
                        let mut layouter =
                            |ui: &egui::Ui, buf: &dyn TextBuffer, _wrap_width: f32| {
                                cache.layout_cached(ui, &file_path, buf.as_str(), font_size)
                            };

                        let slot = search_highlight::begin(ui);
                        let size = [avail_w, ui.available_height().max(360.0)];
                        let resp = ui.add_sized(size, |ui: &mut Ui| {
                            let output = TextEdit::multiline(text_buf)
                                .font(FontId::monospace(font_size))
                                .id(editor_id(tab.id))
                                .code_editor()
                                .cursor_at_end(false)
                                .desired_width(f32::INFINITY)
                                .margin(Margin::symmetric(6, 2))
                                .frame(Frame::NONE)
                                .layouter(&mut layouter)
                                .show(ui);
                            if edited && let Some(cursor) = output.cursor_range {
                                let cursor = output.galley.pos_from_cursor(cursor.primary);
                                let at = output.galley_pos.to_vec2();
                                ui.scroll_to_rect(cursor.translate(at), None);
                            }
                            output.response.response
                        });
                        let found = search_highlight::follow_current(
                            ui,
                            slot,
                            &needle,
                            origin,
                            target_y,
                            jump.is_some(),
                        );
                        if !found {
                            *retry = fresh_jump;
                        }
                        resp.changed()
                    })
                    .inner;

                if text_changed {
                    editor.edited();
                }
            });
            *content_h = output.content_size.y;
        });
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use egui::{Context, Modifiers, RawInput};

    use super::*;
    use crate::git::DiffSource;
    use crate::ui::MARKS_DELAY;
    use crate::worker::EditorSeed;

    fn file_tab() -> OpenTab {
        let source = DiffSource::WorkingFile {
            path: "a.rs".to_owned(),
        };
        OpenTab::new_loading(1, PathBuf::from("/w"), "w".to_owned(), source, true)
    }

    fn draw(ctx: &Context, tab: &mut OpenTab) {
        draw_with(ctx, tab, Vec::new());
    }

    fn draw_with(ctx: &Context, tab: &mut OpenTab, events: Vec<Event>) {
        let input = RawInput {
            events,
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            show_editor_view(ui, 0, tab, 13.0, &mut Vec::new());
        });
        output.textures_delta.clear();
    }

    fn press(key: Key, modifiers: Modifiers) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    /// An editor on screen with the cursor at the start of `line`.
    fn editing(text: &str, line: usize) -> (Context, OpenTab) {
        let ctx = Context::default();
        let mut tab = file_tab();
        (tab.loading, tab.stale) = (false, false);
        tab.editor = Some(EditorBuffer::from_text(text.to_owned()));
        tab.go_to_line(line);
        draw(&ctx, &mut tab);
        draw(&ctx, &mut tab);
        (ctx, tab)
    }

    fn text(tab: &OpenTab) -> &str {
        &tab.editor.as_ref().unwrap().text
    }

    #[test]
    fn an_edit_is_undone_on_its_own() {
        let (ctx, mut tab) = editing("a\nb", 2);
        draw_with(&ctx, &mut tab, vec![Event::Text("x".to_owned())]);
        draw_with(&ctx, &mut tab, vec![press(Key::Slash, Modifiers::COMMAND)]);
        assert_eq!(text(&tab), "a\n// xb");
        assert!(tab.is_dirty());
        draw_with(&ctx, &mut tab, vec![Event::Text("y".to_owned())]);
        assert_eq!(text(&tab), "a\n// xyb", "the cursor moved along");
        let undo = || vec![press(Key::Z, Modifiers::COMMAND)];
        draw_with(&ctx, &mut tab, undo());
        assert_eq!(text(&tab), "a\n// xb");
        draw_with(&ctx, &mut tab, undo());
        assert_eq!(text(&tab), "a\nxb");
    }

    #[test]
    fn changes_are_marked_and_reached_from_the_keyboard() {
        let ctx = Context::default();
        let mut tab = file_tab();
        (tab.loading, tab.stale) = (false, false);
        tab.editor = Some(EditorBuffer::load(EditorSeed {
            text: "a\nb\nc\nd".to_owned(),
            base: Some("a\nc\nd".to_owned()),
            highlighter: Default::default(),
        }));
        tab.go_to_line(1);
        draw(&ctx, &mut tab);
        let marked = |tab: &OpenTab| -> Vec<(usize, usize)> {
            let marks = tab.editor.as_ref().unwrap().marks.iter();
            marks.map(|m| (m.lines.start, m.lines.end)).collect()
        };
        assert_eq!(marked(&tab), [(1, 2)]);

        step_change(&ctx, &mut tab, true);
        draw(&ctx, &mut tab);
        draw_with(&ctx, &mut tab, vec![Event::Text("x".to_owned())]);
        assert_eq!(text(&tab), "a\nxb\nc\nd");

        tab.editor.as_mut().unwrap().text.push('!');
        tab.editor.as_mut().unwrap().edited();
        std::thread::sleep(MARKS_DELAY);
        draw(&ctx, &mut tab);
        assert_eq!(marked(&tab), [(1, 2), (3, 4)]);
    }

    #[test]
    fn keys_typed_within_one_frame_keep_their_order() {
        let (ctx, mut tab) = editing("a\n", 2);
        let typed = |s: &str| Event::Text(s.to_owned());
        let enter = || press(Key::Enter, Modifiers::NONE);
        let events = vec![typed("if {"), enter(), typed("b"), enter(), typed("}")];
        draw_with(&ctx, &mut tab, events);
        for _ in 0..4 {
            draw(&ctx, &mut tab);
        }
        assert_eq!(text(&tab), "a\nif {\n    b\n}");
    }

    #[test]
    fn a_file_with_windows_line_ends_is_edited_where_the_cursor_is() {
        for (original, saved) in [("a\r\nb\r\nc", "a\r\nb\r\nxc"), ("a\r\nb\nc", "a\r\nb\nxc")] {
            let (ctx, mut tab) = editing(original, 3);
            draw_with(&ctx, &mut tab, vec![Event::Text("x".to_owned())]);
            let editor = tab.editor.as_ref().unwrap();
            assert_eq!(editor.on_disk(&editor.text), saved);
            assert_eq!(editor.on_disk(&editor.saved_text), original);
        }
    }

    #[test]
    fn line_start_counts_characters_and_stops_at_the_last_line() {
        let text = "añb\ncd\nef";
        assert_eq!(line_start(text, 2), (4, 1));
        assert_eq!(line_start(text, 99), (7, 2));
        assert_eq!(line_start(text, 0), (0, 0));
    }

    #[test]
    fn a_line_is_reached_once_the_file_loads() {
        let ctx = Context::default();
        let mut tab = file_tab();
        tab.go_to_line(3);
        draw(&ctx, &mut tab);
        assert_eq!(tab.goto_line, Some(3), "nothing to show yet");

        (tab.loading, tab.stale) = (false, false);
        tab.editor = Some(EditorBuffer::from_text("one\ntwo\nthree\n".to_owned()));
        draw(&ctx, &mut tab);
        assert_eq!(tab.goto_line, None);
        let state = TextEditState::load(&ctx, editor_id(1)).unwrap();
        let cursor = state.cursor.char_range().unwrap();
        assert!(cursor.is_empty());
        assert_eq!(usize::from(cursor.primary.index), 8);
        assert!(ctx.memory(|m| m.has_focus(editor_id(1))));
    }

    #[test]
    fn a_line_waits_for_the_text_being_reloaded() {
        let ctx = Context::default();
        let mut tab = file_tab();
        (tab.loading, tab.stale) = (false, false);
        tab.editor = Some(EditorBuffer::from_text("one\ntwo".to_owned()));
        for (stale, load_id) in [(true, None), (false, Some(1))] {
            (tab.stale, tab.load_id) = (stale, load_id);
            tab.go_to_line(2);
            draw(&ctx, &mut tab);
            assert_eq!(tab.goto_line, Some(2));
        }
        tab.editor.as_mut().unwrap().dirty = true;
        tab.reload();
        draw(&ctx, &mut tab);
        assert_eq!(tab.goto_line, None, "unsaved edits are not reloaded");
    }

    #[test]
    fn a_link_to_an_open_file_keeps_its_unsaved_edits() {
        let mut tab = file_tab();
        tab.loading = false;
        tab.stale = false;
        tab.mode = TabMode::Diff;
        let mut editor = EditorBuffer::from_text("saved".to_owned());
        editor.text = "edited".to_owned();
        editor.dirty = true;
        tab.editor = Some(editor);
        tab.go_to_line(1);
        assert_eq!(tab.mode, TabMode::Edit);
        assert_eq!(tab.editor.as_ref().unwrap().text, "edited");
        assert!(tab.is_dirty() && !tab.loading && !tab.stale);
    }
}
