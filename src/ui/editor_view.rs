use egui::{CornerRadius, FontId, Frame, Label, Margin, RichText, ScrollArea, TextBuffer, TextEdit, Ui};

use crate::theme;
use crate::ui::{OpenTab, UiCommand};

pub fn show_editor_view(
    ui: &mut Ui,
    tab_idx: usize,
    tab: &mut OpenTab,
    font_size: f32,
    commands: &mut Vec<UiCommand>,
) {
    let file_path = tab.source.file_path().to_owned();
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
                        RichText::new(if editor.dirty { "Save (Ctrl+S)" } else { "Saved" })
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
            ScrollArea::both()
                .id_salt(("editor_scroll", tab.id))
                .auto_shrink([false, false])
                .show(ui, |ui| {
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

                            let avail_w = ui.available_width().max(300.0);
                            let cache = &mut editor.cache;
                            let text_buf = &mut editor.text;
                            let mut layouter =
                                |ui: &egui::Ui, buf: &dyn TextBuffer, _wrap_width: f32| {
                                    cache.layout_cached(ui, &file_path, buf.as_str(), font_size)
                                };

                            let resp = ui.add_sized(
                                [avail_w, ui.available_height().max(360.0)],
                                TextEdit::multiline(text_buf)
                                    .font(FontId::monospace(font_size))
                                    .code_editor()
                                    .desired_width(f32::INFINITY)
                                    .margin(Margin::symmetric(6, 2))
                                    .frame(Frame::NONE)
                                    .layouter(&mut layouter),
                            );
                            resp.changed()
                        })
                        .inner;

                    if text_changed {
                        editor.dirty = editor.text != editor.saved_text;
                        editor.rebuild_gutter();
                    }
                });
        });
}
