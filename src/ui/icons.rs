use std::path::Path;

use egui::{
    Align2, Color32, CornerRadius, CursorIcon, FontId, Rect, Response, Sense, Stroke, Ui, Vec2,
    pos2, vec2,
};

use crate::theme;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Glyph {
    Plus,
    Minus,
    Discard,
    Refresh,
    Edit,
    Close,
    ChevronRight,
    ChevronDown,
    Folder,
    Terminal,
    Branch,
    Sidebar,
    Bell,
}

pub fn paint_file_icon(ui: &mut Ui, path: &str) {
    let (rect, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
    paint_file_icon_in(ui.painter(), rect, path);
}

pub fn paint_file_icon_in(painter: &egui::Painter, rect: Rect, path: &str) {
    let p = Path::new(path);
    let file_name = p
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let ext = p
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    // Test files (*.spec.*, *.test.*) -> teal beaker glyph (matches VS Code Material/Seti look)
    if file_name.contains(".spec.") || file_name.contains(".test.") {
        paint_beaker_icon(painter, rect, Color32::from_rgb(0x4E, 0xC9, 0xB0));
        return;
    }

    if file_name == "dockerfile"
        || file_name.starts_with("dockerfile.")
        || file_name == "containerfile"
    {
        paint_container_icon(painter, rect, Color32::from_rgb(0x24, 0x96, 0xED));
        return;
    }

    if file_name.starts_with(".env") {
        paint_badge(
            painter,
            rect,
            Color32::from_rgb(0xE6, 0xB4, 0x22),
            "ENV",
            Color32::from_rgb(0x1E, 0x1E, 0x1E),
        );
        return;
    }

    if file_name == ".gitignore" || file_name == ".gitattributes" || file_name == ".gitmodules" {
        paint_git_diamond(painter, rect, Color32::from_rgb(0xF0, 0x50, 0x33));
        return;
    }

    if file_name.ends_with(".lock")
        || file_name == "pnpm-lock.yaml"
        || file_name == "package-lock.json"
    {
        paint_lock_icon(painter, rect, Color32::from_rgb(0xC5, 0x9B, 0x6D));
        return;
    }

    match ext.as_str() {
        "ts" | "mts" | "cts" => {
            paint_badge(
                painter,
                rect,
                Color32::from_rgb(0x31, 0x78, 0xC6),
                "TS",
                Color32::WHITE,
            );
        }
        "tsx" => {
            paint_react_icon(painter, rect, Color32::from_rgb(0x4E, 0xC9, 0xE6));
        }
        "jsx" => {
            paint_react_icon(painter, rect, Color32::from_rgb(0xF1, 0xE0, 0x5A));
        }
        "js" | "mjs" | "cjs" => {
            paint_badge(
                painter,
                rect,
                Color32::from_rgb(0xF0, 0xDB, 0x4F),
                "JS",
                Color32::from_rgb(0x1E, 0x1E, 0x1E),
            );
        }
        "rs" => {
            paint_badge(
                painter,
                rect,
                Color32::from_rgb(0xCE, 0x6E, 0x45),
                "RS",
                Color32::WHITE,
            );
        }
        "py" => {
            paint_badge(
                painter,
                rect,
                Color32::from_rgb(0x37, 0x76, 0xAB),
                "PY",
                Color32::from_rgb(0xFF, 0xD4, 0x3B),
            );
        }
        "go" => {
            paint_badge(
                painter,
                rect,
                Color32::from_rgb(0x00, 0xAD, 0xD8),
                "GO",
                Color32::WHITE,
            );
        }
        "json" | "jsonc" => {
            paint_braces_icon(painter, rect, Color32::from_rgb(0xCB, 0xCB, 0x41));
        }
        "yaml" | "yml" => {
            paint_badge(
                painter,
                rect,
                Color32::from_rgb(0xA0, 0x74, 0xC4),
                "YM",
                Color32::WHITE,
            );
        }
        "toml" => {
            paint_badge(
                painter,
                rect,
                Color32::from_rgb(0x9C, 0x42, 0x21),
                "TM",
                Color32::WHITE,
            );
        }
        "md" | "mdx" => {
            paint_badge(
                painter,
                rect,
                Color32::from_rgb(0x42, 0xA5, 0xF5),
                "MD",
                Color32::WHITE,
            );
        }
        "sql" => {
            paint_db_icon(painter, rect, Color32::from_rgb(0xE3, 0x8C, 0x2D));
        }
        "html" | "htm" => {
            paint_badge(
                painter,
                rect,
                Color32::from_rgb(0xE3, 0x4C, 0x26),
                "<>",
                Color32::WHITE,
            );
        }
        "css" => {
            paint_badge(
                painter,
                rect,
                Color32::from_rgb(0x26, 0x4D, 0xE4),
                "#",
                Color32::WHITE,
            );
        }
        "scss" | "sass" => {
            paint_badge(
                painter,
                rect,
                Color32::from_rgb(0xCD, 0x67, 0x99),
                "SC",
                Color32::WHITE,
            );
        }
        "sh" | "bash" | "zsh" => {
            paint_badge(
                painter,
                rect,
                Color32::from_rgb(0x4E, 0x9A, 0x06),
                ">_",
                Color32::WHITE,
            );
        }
        "png" | "jpg" | "jpeg" | "gif" | "svg" | "webp" | "ico" => {
            paint_image_icon(painter, rect, Color32::from_rgb(0xB2, 0x6B, 0xE6));
        }
        _ => {
            paint_doc_icon(painter, rect, Color32::from_rgb(0x8E, 0x9A, 0xA4));
        }
    }
}

fn paint_badge(painter: &egui::Painter, rect: Rect, bg: Color32, label: &str, fg: Color32) {
    let box_rect = rect.shrink(1.5);
    painter.rect_filled(box_rect, CornerRadius::same(2), bg);
    let size = if label.len() >= 3 { 7.0 } else { 8.5 };
    painter.text(
        box_rect.center(),
        Align2::CENTER_CENTER,
        label,
        FontId::monospace(size),
        fg,
    );
}

fn paint_braces_icon(painter: &egui::Painter, rect: Rect, color: Color32) {
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        "{}",
        FontId::monospace(11.0),
        color,
    );
}

fn paint_beaker_icon(painter: &egui::Painter, rect: Rect, color: Color32) {
    let c = rect.center();
    let s = Stroke::new(1.3, color);
    painter.line_segment(
        [
            pos2(c.x - 2.5, rect.top() + 2.5),
            pos2(c.x + 2.5, rect.top() + 2.5),
        ],
        s,
    );
    painter.line_segment(
        [
            pos2(c.x - 1.5, rect.top() + 2.5),
            pos2(c.x - 1.5, c.y - 1.0),
        ],
        s,
    );
    painter.line_segment(
        [
            pos2(c.x + 1.5, rect.top() + 2.5),
            pos2(c.x + 1.5, c.y - 1.0),
        ],
        s,
    );
    painter.line_segment(
        [
            pos2(c.x - 1.5, c.y - 1.0),
            pos2(c.x - 4.5, rect.bottom() - 2.5),
        ],
        s,
    );
    painter.line_segment(
        [
            pos2(c.x + 1.5, c.y - 1.0),
            pos2(c.x + 4.5, rect.bottom() - 2.5),
        ],
        s,
    );
    painter.line_segment(
        [
            pos2(c.x - 4.5, rect.bottom() - 2.5),
            pos2(c.x + 4.5, rect.bottom() - 2.5),
        ],
        s,
    );
}

fn paint_react_icon(painter: &egui::Painter, rect: Rect, color: Color32) {
    let c = rect.center();
    painter.circle_filled(c, 1.8, color);
    let s = Stroke::new(1.1, color);
    painter.circle_stroke(c, 5.2, s);
}

fn paint_db_icon(painter: &egui::Painter, rect: Rect, color: Color32) {
    let r = rect.shrink2(vec2(3.0, 2.5));
    let s = Stroke::new(1.25, color);
    painter.rect_stroke(r, CornerRadius::same(3), s, egui::StrokeKind::Middle);
    painter.line_segment(
        [
            pos2(r.left(), r.top() + 3.5),
            pos2(r.right(), r.top() + 3.5),
        ],
        s,
    );
    painter.line_segment(
        [
            pos2(r.left(), r.center().y + 1.0),
            pos2(r.right(), r.center().y + 1.0),
        ],
        s,
    );
}

fn paint_container_icon(painter: &egui::Painter, rect: Rect, color: Color32) {
    let base = rect.shrink(2.5);
    painter.rect_stroke(
        base,
        CornerRadius::same(1),
        Stroke::new(1.2, color),
        egui::StrokeKind::Middle,
    );
    let inner = Rect::from_min_size(pos2(base.left() + 2.0, base.top() + 2.0), vec2(3.0, 3.0));
    painter.rect_filled(inner, 0.0, color);
    let inner2 = inner.translate(vec2(4.5, 0.0));
    painter.rect_filled(inner2, 0.0, color);
}

fn paint_git_diamond(painter: &egui::Painter, rect: Rect, color: Color32) {
    let c = rect.center();
    let r = 5.0;
    let pts = vec![
        pos2(c.x, c.y - r),
        pos2(c.x + r, c.y),
        pos2(c.x, c.y + r),
        pos2(c.x - r, c.y),
    ];
    painter.add(egui::Shape::convex_polygon(pts, color, Stroke::NONE));
    painter.circle_filled(c, 1.5, theme::BG_SIDEBAR);
}

fn paint_lock_icon(painter: &egui::Painter, rect: Rect, color: Color32) {
    let c = rect.center();
    let body = Rect::from_center_size(pos2(c.x, c.y + 2.0), vec2(8.0, 6.0));
    painter.rect_filled(body, CornerRadius::same(1), color);
    painter.circle_stroke(pos2(c.x, c.y - 2.0), 2.5, Stroke::new(1.3, color));
}

fn paint_image_icon(painter: &egui::Painter, rect: Rect, color: Color32) {
    let r = rect.shrink(2.5);
    painter.rect_stroke(
        r,
        CornerRadius::same(2),
        Stroke::new(1.2, color),
        egui::StrokeKind::Middle,
    );
    painter.circle_filled(pos2(r.left() + 3.2, r.top() + 3.2), 1.3, color);
    let s = Stroke::new(1.2, color);
    painter.line_segment(
        [
            pos2(r.left() + 1.5, r.bottom() - 2.0),
            pos2(r.center().x, r.center().y + 1.0),
        ],
        s,
    );
    painter.line_segment(
        [
            pos2(r.center().x, r.center().y + 1.0),
            pos2(r.right() - 1.5, r.bottom() - 2.0),
        ],
        s,
    );
}

fn paint_doc_icon(painter: &egui::Painter, rect: Rect, color: Color32) {
    let r = rect.shrink2(vec2(3.5, 2.0));
    let s = Stroke::new(1.2, color);
    painter.rect_stroke(r, CornerRadius::same(1), s, egui::StrokeKind::Middle);
    painter.line_segment(
        [
            pos2(r.left() + 2.0, r.top() + 3.5),
            pos2(r.right() - 2.0, r.top() + 3.5),
        ],
        s,
    );
    painter.line_segment(
        [
            pos2(r.left() + 2.0, r.top() + 6.5),
            pos2(r.right() - 2.5, r.top() + 6.5),
        ],
        s,
    );
}

pub fn glyph_button(
    ui: &mut Ui,
    glyph: Glyph,
    size: Vec2,
    color: Color32,
    tooltip: &str,
) -> Response {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    if ui.is_rect_visible(rect) {
        if response.hovered() {
            ui.painter()
                .rect_filled(rect, CornerRadius::same(3), theme::BG_HOVER);
        }
        let fg = if response.hovered() {
            theme::TEXT_BRIGHT
        } else {
            color
        };
        paint_glyph(ui.painter(), rect.shrink(3.0), glyph, fg);
    }
    response
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(tooltip)
}

pub fn paint_glyph(painter: &egui::Painter, rect: Rect, glyph: Glyph, color: Color32) {
    let c = rect.center();
    let s = Stroke::new(1.4, color);
    match glyph {
        Glyph::Plus => {
            let half = (rect.width().min(rect.height()) * 0.36).max(3.0);
            painter.line_segment([pos2(c.x - half, c.y), pos2(c.x + half, c.y)], s);
            painter.line_segment([pos2(c.x, c.y - half), pos2(c.x, c.y + half)], s);
        }
        Glyph::Minus => {
            let half = (rect.width().min(rect.height()) * 0.36).max(3.0);
            painter.line_segment([pos2(c.x - half, c.y), pos2(c.x + half, c.y)], s);
        }
        Glyph::Discard => {
            let r = (rect.width().min(rect.height()) * 0.34).max(3.0);
            painter.line_segment(
                [pos2(c.x + r, c.y + r * 0.5), pos2(c.x + r, c.y - r * 0.4)],
                s,
            );
            painter.line_segment(
                [
                    pos2(c.x + r, c.y - r * 0.4),
                    pos2(c.x - r * 0.7, c.y - r * 0.4),
                ],
                s,
            );
            painter.line_segment(
                [
                    pos2(c.x - r * 0.7, c.y - r * 0.4),
                    pos2(c.x - r * 0.1, c.y - r),
                ],
                s,
            );
            painter.line_segment(
                [
                    pos2(c.x - r * 0.7, c.y - r * 0.4),
                    pos2(c.x - r * 0.1, c.y + r * 0.25),
                ],
                s,
            );
        }
        Glyph::Refresh => {
            let r = (rect.width().min(rect.height()) * 0.35).max(3.5);
            painter.circle_stroke(c, r, Stroke::new(1.3, color));
            painter.line_segment(
                [pos2(c.x + r * 0.6, c.y - r), pos2(c.x + r, c.y - r * 0.2)],
                s,
            );
        }
        Glyph::Edit => {
            let p1 = pos2(rect.left() + 1.5, rect.bottom() - 1.5);
            let p2 = pos2(rect.right() - 1.5, rect.top() + 1.5);
            painter.line_segment([p1, p2], s);
            painter.circle_filled(p1, 1.0, color);
        }
        Glyph::Close => {
            let half = (rect.width().min(rect.height()) * 0.32).max(2.5);
            painter.line_segment(
                [pos2(c.x - half, c.y - half), pos2(c.x + half, c.y + half)],
                s,
            );
            painter.line_segment(
                [pos2(c.x - half, c.y + half), pos2(c.x + half, c.y - half)],
                s,
            );
        }
        Glyph::ChevronRight => {
            painter.line_segment([pos2(c.x - 2.0, c.y - 3.5), pos2(c.x + 2.0, c.y)], s);
            painter.line_segment([pos2(c.x + 2.0, c.y), pos2(c.x - 2.0, c.y + 3.5)], s);
        }
        Glyph::ChevronDown => {
            painter.line_segment([pos2(c.x - 3.5, c.y - 2.0), pos2(c.x, c.y + 2.0)], s);
            painter.line_segment([pos2(c.x, c.y + 2.0), pos2(c.x + 3.5, c.y - 2.0)], s);
        }
        Glyph::Folder => {
            let w = (rect.width() * 0.5).max(4.5);
            let h = (rect.height() * 0.36).max(3.5);
            let tab = [
                pos2(c.x - w, c.y - h + 1.5),
                pos2(c.x - w, c.y - h),
                pos2(c.x - w * 0.2, c.y - h),
                pos2(c.x, c.y - h + 1.5),
            ];
            painter.line(tab.to_vec(), s);
            let body = Rect::from_min_max(pos2(c.x - w, c.y - h + 1.5), pos2(c.x + w, c.y + h));
            painter.rect_stroke(body, CornerRadius::same(1), s, egui::StrokeKind::Middle);
        }
        Glyph::Sidebar => {
            let half = vec2(rect.width() * 0.45, rect.height() * 0.36);
            let frame = Rect::from_center_size(c, half * 2.0);
            painter.rect_stroke(frame, CornerRadius::same(1), s, egui::StrokeKind::Middle);
            painter.vline(c.x - half.x * 0.35, frame.y_range(), s);
        }
        Glyph::Bell => {
            let r = (rect.width().min(rect.height()) * 0.32).max(3.0);
            let rim = c.y + r * 0.75;
            let bell = vec![
                pos2(c.x - r * 1.2, rim),
                pos2(c.x - r * 0.8, rim - r * 0.5),
                pos2(c.x - r * 0.7, c.y - r * 0.5),
                pos2(c.x, c.y - r * 1.2),
                pos2(c.x + r * 0.7, c.y - r * 0.5),
                pos2(c.x + r * 0.8, rim - r * 0.5),
                pos2(c.x + r * 1.2, rim),
            ];
            painter.add(egui::Shape::closed_line(bell, s));
            painter.circle_filled(pos2(c.x, rim + r * 0.4), 1.2, color);
        }
        Glyph::Terminal => {
            let h = (rect.height() * 0.3).max(3.0);
            let left = c.x - rect.width() * 0.42;
            let chevron = vec![
                pos2(left, c.y - h),
                pos2(left + h, c.y),
                pos2(left, c.y + h),
            ];
            painter.line(chevron, s);
            let bottom = c.y + h;
            painter.line_segment([pos2(c.x + 0.5, bottom), pos2(c.x + h * 1.8, bottom)], s);
        }
        Glyph::Branch => {
            // A trunk with a branch that forks off to the right, as in `git branch` icons.
            let h = (rect.height() * 0.42).max(3.5);
            let dot = (rect.width().min(rect.height()) * 0.13).max(1.4);
            let trunk_x = c.x - h * 0.55;
            let side = pos2(c.x + h * 0.6, c.y - h * 0.45);
            let top = pos2(trunk_x, c.y - h);
            let bottom = pos2(trunk_x, c.y + h);
            painter.line_segment(
                [pos2(trunk_x, top.y + dot), pos2(trunk_x, bottom.y - dot)],
                s,
            );
            let curve = vec![
                pos2(side.x, side.y + dot),
                pos2(side.x, c.y + h * 0.05),
                pos2(trunk_x + h * 0.3, c.y + h * 0.45),
                pos2(trunk_x, c.y + h * 0.6),
            ];
            painter.line(curve, s);
            for p in [top, bottom, side] {
                painter.circle_stroke(p, dot, Stroke::new(1.2, color));
            }
        }
    }
}

pub fn short_file_dir(path: &str) -> (&str, Option<&str>) {
    match path.rsplit_once('/') {
        Some((dir, file)) => (file, Some(dir)),
        None => (path, None),
    }
}
