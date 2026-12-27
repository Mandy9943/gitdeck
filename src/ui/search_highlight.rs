use egui::epaint::{Galley, Shape};
use egui::layers::ShapeIdx;
use egui::{CornerRadius, Pos2, Rect, Stroke, StrokeKind, Ui};

use crate::theme;

/// What the find bar looks for, spaces included.
#[derive(Default)]
pub struct Needle {
    text: String,
    match_case: bool,
}

impl Needle {
    pub fn new(typed: &str, match_case: bool) -> Self {
        let mut text = typed.to_owned();
        if !match_case {
            text.make_ascii_lowercase();
        }
        Self { text, match_case }
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// In bytes, the same as each of its matches.
    pub fn len(&self) -> usize {
        self.text.len()
    }

    /// Byte offsets of each match in `text`. For a Markdown preview this counts the
    /// source, so link targets and syntax can make the count exceed what is painted.
    pub fn find_in(&self, text: &str) -> Vec<usize> {
        if self.is_empty() {
            return Vec::new();
        }
        let matches = |text: &str| text.match_indices(&self.text).map(|(at, _)| at).collect();
        if self.match_case {
            matches(text)
        } else {
            matches(&text.to_ascii_lowercase())
        }
    }
}

/// Screen rects of each match of `needle` in a galley painted at `pos`.
/// Only rows inside `visible` are searched, so a whole-file galley stays cheap; a match
/// split across a wrapped row is not found.
pub fn galley_matches(galley: &Galley, pos: Pos2, needle: &Needle, visible: Rect) -> Vec<Rect> {
    let mut rects = Vec::new();
    let match_case = needle.match_case;
    let needle: Vec<char> = needle.text.chars().collect();
    if needle.is_empty() {
        return rects;
    }
    for placed in &galley.rows {
        let row_rect = placed.rect().translate(pos.to_vec2());
        if !row_rect.intersects(visible) || placed.glyphs.len() < needle.len() {
            continue;
        }
        let chars: Vec<char> = placed
            .glyphs
            .iter()
            .map(|g| {
                if match_case {
                    g.chr
                } else {
                    g.chr.to_ascii_lowercase()
                }
            })
            .collect();
        let mut start = 0;
        while start + needle.len() <= chars.len() {
            if chars[start..start + needle.len()] != needle[..] {
                start += 1;
                continue;
            }
            let first = &placed.glyphs[start];
            let last = &placed.glyphs[start + needle.len() - 1];
            let left = row_rect.left() + first.pos.x;
            let right = row_rect.left() + last.pos.x + last.advance_width;
            rects.push(Rect::from_x_y_ranges(left..=right, row_rect.y_range()));
            start += needle.len();
        }
    }
    rects
}

/// Paints match highlights; call before painting the text so they sit under the glyphs.
pub fn paint_hits(painter: &egui::Painter, rects: &[Rect], current: bool) {
    for rect in rects {
        painter.extend(hit_shapes(*rect, current));
    }
}

fn hit_shapes(hit: Rect, current: bool) -> Vec<Shape> {
    let rect = hit.expand2(egui::vec2(1.0, 0.0));
    if !current {
        return vec![Shape::rect_filled(
            rect,
            CornerRadius::same(2),
            theme::SEARCH_HIT,
        )];
    }
    vec![
        Shape::rect_filled(rect, CornerRadius::same(2), theme::SEARCH_HIT_CURRENT),
        Shape::rect_stroke(
            rect,
            CornerRadius::same(2),
            Stroke::new(1.0, theme::SEARCH_HIT_CURRENT_BORDER),
            StrokeKind::Outside,
        ),
    ]
}

/// Marks where content whose text is scanned afterwards starts, and reserves a slot
/// behind it so the highlights end up under the glyphs instead of tinting them.
pub fn begin(ui: &Ui) -> ShapeIdx {
    ui.painter().add(Shape::Noop)
}

/// Highlights every match in the text painted on this layer since `begin`. The hit
/// closest to `target_y` (screen space) is drawn as the current one; its rect is returned.
pub fn highlight_painted_text(
    ui: &Ui,
    slot: ShapeIdx,
    needle: &Needle,
    target_y: Option<f32>,
) -> Option<Rect> {
    if needle.is_empty() {
        return None;
    }
    let visible = ui.clip_rect();
    let layer = ui.layer_id();
    let mut hits = Vec::new();
    ui.ctx().graphics(|layers| {
        let Some(list) = layers.get(layer) else {
            return;
        };
        for clipped in list.all_entries().skip(slot.0 + 1) {
            let clip = clipped.clip_rect.intersect(visible);
            collect_shape_hits(&clipped.shape, needle, clip, &mut hits);
        }
    });

    let current = target_y.and_then(|y| {
        hits.iter()
            .copied()
            .min_by(|a, b| {
                (a.center().y - y)
                    .abs()
                    .total_cmp(&(b.center().y - y).abs())
            })
            .filter(|hit| (hit.center().y - y).abs() < visible.height())
    });

    let shapes = hits
        .iter()
        .flat_map(|hit| hit_shapes(*hit, Some(*hit) == current))
        .collect::<Vec<_>>();
    ui.painter().set(slot, Shape::Vec(shapes));
    current
}

fn collect_shape_hits(shape: &Shape, needle: &Needle, clip: Rect, hits: &mut Vec<Rect>) {
    match shape {
        Shape::Text(text) => {
            let rects = galley_matches(&text.galley, text.pos, needle, clip);
            hits.extend(rects.into_iter().filter(|r| clip.intersects(*r)));
        }
        Shape::Vec(shapes) => {
            for inner in shapes {
                collect_shape_hits(inner, needle, clip, hits);
            }
        }
        _ => {}
    }
}

/// Where a byte offset sits in `text`, as a 0..1 fraction of its lines.
pub fn line_fraction(text: &str, offset: usize) -> f32 {
    let total = text.lines().count().max(1);
    let line = text.as_bytes()[..offset.min(text.len())]
        .iter()
        .filter(|&&b| b == b'\n')
        .count();
    line as f32 / total as f32
}

/// Highlights the matches painted since `begin` and keeps the current one in view. On a
/// jump, `target_y` (content space) is only an estimate from the match's line, so it is
/// snapped to the nearest real hit and scrolled to the center.
/// Returns false when a jump found no hit near the estimate, so the caller can retry it.
pub fn follow_current(
    ui: &Ui,
    slot: ShapeIdx,
    needle: &Needle,
    origin_y: f32,
    target_y: &mut Option<f32>,
    jumped: bool,
) -> bool {
    let target = target_y.map(|y| y + origin_y);
    let current = highlight_painted_text(ui, slot, needle, target);
    match current {
        Some(hit) if jumped => {
            *target_y = Some(hit.center().y - origin_y);
            ui.scroll_to_rect(hit, Some(egui::Align::Center));
            true
        }
        Some(_) => true,
        None => !jumped,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Color32, FontId, pos2};

    #[test]
    fn text_matches_are_case_insensitive_byte_offsets() {
        let text = "ñ Graph and graph";
        let offsets = Needle::new("graph", false).find_in(text);
        assert_eq!(offsets, vec![3, 13]);
        assert_eq!(&text[offsets[0]..offsets[0] + 5], "Graph");
    }

    #[test]
    fn galley_matches_cover_the_matched_glyphs() {
        let ctx = egui::Context::default();
        let mut rects = Vec::new();
        let mut output = ctx.run_ui(Default::default(), |ui| {
            let galley = ui.fonts_mut(|f| {
                f.layout_no_wrap(
                    "ab\nxxFind".to_owned(),
                    FontId::monospace(10.0),
                    Color32::WHITE,
                )
            });
            let origin = pos2(100.0, 50.0);
            rects = galley_matches(
                &galley,
                origin,
                &Needle::new("find", false),
                Rect::EVERYTHING,
            );
            let glyphs = &galley.rows[1].glyphs;
            let expected_left = origin.x + galley.rows[1].pos.x + glyphs[2].pos.x;
            let last = &glyphs[5];
            let expected_right = origin.x + galley.rows[1].pos.x + last.pos.x + last.advance_width;
            assert_eq!(rects.len(), 1);
            assert_eq!(rects[0].left(), expected_left);
            assert_eq!(rects[0].right(), expected_right);
            assert_eq!(rects[0].top(), origin.y + galley.rows[1].pos.y);
        });
        output.textures_delta.clear();
        assert_eq!(rects.len(), 1);
    }
}
