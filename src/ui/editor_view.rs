use egui::text::{CCursor, CCursorRange};
use egui::text_edit::TextEditState;
use egui::{
    CornerRadius, FontId, Frame, Id, Label, Margin, RichText, ScrollArea, TextBuffer, TextEdit, Ui,
};

use crate::theme;
use crate::ui::search_highlight;
use crate::ui::{OpenTab, UiCommand};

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

fn put_cursor(ctx: &egui::Context, id: Id, char_index: usize) {
    let mut state = TextEditState::load(ctx, id).unwrap_or_default();
    let cursor = CCursor::new(char_index);
    state.cursor.set_char_range(Some(CCursorRange::one(cursor)));
    state.store(ctx, id);
    ctx.memory_mut(|m| m.request_focus(id));
}

pub fn show_editor_view(
    ui: &mut Ui,
    tab_idx: usize,
    tab: &mut OpenTab,
    font_size: f32,
    commands: &mut Vec<UiCommand>,
) {
    let file_path = tab.source.file_path().to_owned();
    let needle = search_highlight::search_needle(tab.search_open, &tab.search_query);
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

    let goto = tab.goto_line.take();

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
            if let Some(offset) = jump {
                let y = search_highlight::line_fraction(&editor.text, offset) * *content_h;
                *target_y = Some(y);
                scroll = scroll.vertical_scroll_offset((y - ui.available_height() * 0.35).max(0.0));
            }
            if let Some(line) = goto {
                let (char_index, row) = line_start(&editor.text, line);
                put_cursor(ui.ctx(), editor_id(tab.id), char_index);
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
                                ui.add(
                                    Label::new(
                                        RichText::new(&editor.gutter)
                                            .font(FontId::monospace(font_size))
                                            .color(theme::TEXT_MUTED),
                                    )
                                    .selectable(false),
                                );
                            });

                        let avail_w = ui.available_width().max(200.0);
                        let cache = &mut editor.cache;
                        let text_buf = &mut editor.text;
                        let mut layouter =
                            |ui: &egui::Ui, buf: &dyn TextBuffer, _wrap_width: f32| {
                                cache.layout_cached(ui, &file_path, buf.as_str(), font_size)
                            };

                        let slot = search_highlight::begin(ui);
                        let resp = ui.add_sized(
                            [avail_w, ui.available_height().max(360.0)],
                            TextEdit::multiline(text_buf)
                                .font(FontId::monospace(font_size))
                                .id(editor_id(tab.id))
                                .code_editor()
                                .cursor_at_end(false)
                                .desired_width(f32::INFINITY)
                                .margin(Margin::symmetric(6, 2))
                                .frame(Frame::NONE)
                                .layouter(&mut layouter),
                        );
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
                    editor.dirty = editor.text != editor.saved_text;
                    editor.rebuild_gutter();
                }
            });
            *content_h = output.content_size.y;
        });
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use egui::{Context, RawInput};

    use super::*;
    use crate::git::DiffSource;
    use crate::ui::{EditorBuffer, TabMode};

    fn file_tab() -> OpenTab {
        let source = DiffSource::WorkingFile {
            path: "a.rs".to_owned(),
        };
        OpenTab::new_loading(1, PathBuf::from("/w"), "w".to_owned(), source, true)
    }

    fn draw(ctx: &Context, tab: &mut OpenTab) {
        let mut output = ctx.run_ui(RawInput::default(), |ui| {
            show_editor_view(ui, 0, tab, 13.0, &mut Vec::new());
        });
        output.textures_delta.clear();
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

        tab.loading = false;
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
