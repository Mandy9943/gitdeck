use egui::load::SizedTexture;
use egui::{ColorImage, Frame, Image, Margin, RichText, TextureHandle, TextureOptions, Ui};
use gitdeck::media::{DecodedImage, ImagePreview, ImageSide};

use crate::theme;
use crate::ui::diff_view::format_bytes;

enum SideView {
    Absent,
    /// Decoded on the worker; uploaded to the GPU on first paint.
    Pending(DecodedImage),
    Ready {
        texture: TextureHandle,
        original_size: [u32; 2],
        byte_len: usize,
    },
    Failed(String),
}

impl From<ImageSide> for SideView {
    fn from(side: ImageSide) -> Self {
        match side {
            ImageSide::Absent => Self::Absent,
            ImageSide::Decoded(img) => Self::Pending(img),
            ImageSide::Failed(err) => Self::Failed(err),
        }
    }
}

pub struct ImageTabState {
    before: SideView,
    after: SideView,
}

impl From<ImagePreview> for ImageTabState {
    fn from(preview: ImagePreview) -> Self {
        Self {
            before: preview.before.into(),
            after: preview.after.into(),
        }
    }
}

pub fn show_image_view(ui: &mut Ui, tab_id: u64, state: &mut ImageTabState) {
    let has_before = !matches!(state.before, SideView::Absent);
    let has_after = !matches!(state.after, SideView::Absent);

    match (has_before, has_after) {
        (true, true) => {
            ui.columns(2, |cols| {
                show_side(&mut cols[0], tab_id, "Before", &mut state.before);
                show_side(&mut cols[1], tab_id, "After", &mut state.after);
            });
        }
        (true, false) => show_side(ui, tab_id, "Deleted", &mut state.before),
        (false, true) => show_side(ui, tab_id, "Added", &mut state.after),
        (false, false) => {
            ui.centered_and_justified(|ui| {
                ui.label(RichText::new("Image is empty.").color(theme::TEXT_MUTED));
            });
        }
    }
}

fn show_side(ui: &mut Ui, tab_id: u64, heading: &str, side: &mut SideView) {
    upload_if_pending(ui.ctx(), tab_id, heading, side);

    Frame::NONE.inner_margin(Margin::same(10)).show(ui, |ui| {
        ui.vertical(|ui| {
            let details = match side {
                SideView::Ready {
                    original_size: [w, h],
                    byte_len,
                    ..
                } => format!("{w} × {h} px · {}", format_bytes(*byte_len as u64)),
                _ => String::new(),
            };
            ui.horizontal(|ui| {
                ui.label(RichText::new(heading).strong().color(theme::TEXT_BRIGHT));
                ui.label(RichText::new(details).small().color(theme::TEXT_MUTED));
            });
            ui.add_space(6.0);

            match side {
                SideView::Ready { texture, .. } => {
                    let tex_size = texture.resolution_vec2();
                    let avail = ui.available_size();
                    // Fit inside the panel, never upscale beyond 1:1.
                    let scale = (avail.x / tex_size.x).min(avail.y / tex_size.y).min(1.0);
                    let size = tex_size * scale.max(0.0);
                    ui.vertical_centered(|ui| {
                        Frame::NONE.fill(theme::BG_HEADER).show(ui, |ui| {
                            ui.add(Image::from_texture(SizedTexture::new(texture.id(), size)));
                        });
                    });
                }
                SideView::Failed(err) => {
                    ui.label(RichText::new(err.as_str()).color(theme::STATUS_ERROR));
                }
                SideView::Absent | SideView::Pending(_) => {}
            }
        });
    });
}

fn upload_if_pending(ctx: &egui::Context, tab_id: u64, heading: &str, side: &mut SideView) {
    match std::mem::replace(side, SideView::Absent) {
        SideView::Pending(img) => {
            let color_image =
                ColorImage::from_rgba_unmultiplied([img.width, img.height], &img.rgba);
            let texture = ctx.load_texture(
                format!("image-preview-{tab_id}-{heading}"),
                color_image,
                TextureOptions::LINEAR,
            );
            *side = SideView::Ready {
                texture,
                original_size: [img.original_width, img.original_height],
                byte_len: img.byte_len,
            };
        }
        other => *side = other,
    }
}
