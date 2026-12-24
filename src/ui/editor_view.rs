use egui::{
    CornerRadius, FontId, Frame, Id, Label, Margin, RichText, ScrollArea, TextBuffer, TextEdit, Ui,
};

use crate::theme;
use crate::ui::search_highlight;
use crate::ui::{OpenTab, UiCommand};

pub fn editor_id(tab_id: u64) -> Id {
    Id::unique(("editor", tab_id))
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
