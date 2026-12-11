//! The agent tab as a terminal: an `AttachSession` drawn cell by cell, with keys
//! encoded the way xterm sends them.

use std::time::{Duration, Instant};

use egui::{
    Align2, Color32, Context, Event, EventFilter, FontId, Id, Key, Modifiers, Pos2, Rect, Sense,
    Stroke, StrokeKind, Ui, pos2, vec2,
};
use gitdeck::herdr::attach::{AttachSession, AttachState};
use gitdeck::herdr::endpoint;

use crate::theme;

/// xterm's modifier parameter: 1 + shift + 2·alt + 4·ctrl.
fn modifier_param(mods: Modifiers) -> u8 {
    1 + u8::from(mods.shift) + 2 * u8::from(mods.alt) + 4 * u8::from(mods.ctrl)
}

/// Bytes for a key press, or None when the key arrives as text (letters, digits,
/// symbols) or means nothing to a terminal.
pub fn key_bytes(key: Key, mods: Modifiers, app_cursor: bool) -> Option<Vec<u8>> {
    let cursor = |letter: u8| {
        let m = modifier_param(mods);
        if m > 1 {
            format!("\x1b[1;{m}{}", letter as char).into_bytes()
        } else if app_cursor {
            vec![0x1b, b'O', letter]
        } else {
            vec![0x1b, b'[', letter]
        }
    };
    let tilde = |n: u8| {
        let m = modifier_param(mods);
        if m > 1 {
            format!("\x1b[{n};{m}~").into_bytes()
        } else {
            format!("\x1b[{n}~").into_bytes()
        }
    };
    let bytes = match key {
        // Claude Code and most line editors take ESC+CR as "new line, don't submit".
        Key::Enter if mods.shift || mods.alt => b"\x1b\r".to_vec(),
        Key::Enter => b"\r".to_vec(),
        Key::Backspace if mods.ctrl => vec![0x17],
        Key::Backspace if mods.alt => b"\x1b\x7f".to_vec(),
        Key::Backspace => vec![0x7f],
        Key::Tab if mods.shift => b"\x1b[Z".to_vec(),
        Key::Tab => b"\t".to_vec(),
        Key::Escape => vec![0x1b],
        Key::ArrowUp => cursor(b'A'),
        Key::ArrowDown => cursor(b'B'),
        Key::ArrowRight => cursor(b'C'),
        Key::ArrowLeft => cursor(b'D'),
        Key::Home => cursor(b'H'),
        Key::End => cursor(b'F'),
        Key::Insert => tilde(2),
        Key::Delete => tilde(3),
        Key::PageUp => tilde(5),
        Key::PageDown => tilde(6),
        _ if mods.ctrl && !mods.alt => return ctrl_code(key).map(|c| vec![c]),
        _ => return None,
    };
    Some(bytes)
}

fn ctrl_code(key: Key) -> Option<u8> {
    let name = key.name();
    let mut chars = name.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) if c.is_ascii_alphabetic() => Some(c.to_ascii_uppercase() as u8 & 0x1f),
        _ => match key {
            Key::Space => Some(0x00),
            Key::OpenBracket => Some(0x1b),
            Key::Backslash => Some(0x1c),
            Key::CloseBracket => Some(0x1d),
            _ => None,
        },
    }
}

/// Pasted text: newlines become CR like typed Enter, wrapped in bracketed-paste
/// markers when the program turned that mode on (so it is not run line by line).
pub fn paste_bytes(text: &str, bracketed: bool) -> Vec<u8> {
    let body = text.replace("\r\n", "\r").replace('\n', "\r");
    if bracketed {
        format!("\x1b[200~{body}\x1b[201~").into_bytes()
    } else {
        body.into_bytes()
    }
}

/// Cell padding inside the terminal area, in points.
const PAD: f32 = 6.0;
/// Reattach delay after the connection to hc drops.
const RETRY: Duration = Duration::from_secs(2);
/// Remembered across frames so app shortcuts (ctrl+w, ctrl+r…) leave the terminal's keys alone.
const FOCUS_FLAG: &str = "agent_terminal_focused";

pub struct TermState {
    session: Option<AttachSession>,
    size: (u16, u16),
    retry_at: Option<Instant>,
    /// Lines scrolled back from the live screen; typing returns to 0.
    scroll: usize,
    scroll_rest: f32,
}

impl TermState {
    pub fn new() -> Self {
        Self {
            session: None,
            size: (0, 0),
            retry_at: None,
            scroll: 0,
            scroll_rest: 0.0,
        }
    }
}

/// Whether a terminal held focus last frame. Reading clears it: only a terminal
/// drawn again this frame sets it back, so leaving the agent tab frees the shortcuts.
pub fn take_terminal_focus(ctx: &Context) -> bool {
    ctx.data_mut(|d| d.remove_temp::<bool>(Id::unique(FOCUS_FLAG)))
        .unwrap_or(false)
}

/// The terminal fills the rest of `ui`. It attaches once it knows its size in cells.
pub fn show_terminal(ui: &mut Ui, term: &mut TermState, address: &str, font_size: f32) {
    let font = FontId::monospace(font_size);
    let (cell_w, cell_h) = ui
        .ctx()
        .fonts_mut(|f| (f.glyph_width(&font, 'M'), f.row_height(&font)));
    let id = Id::unique(("agent_terminal", address));
    let rect = ui.available_rect_before_wrap();
    let response = ui.interact(rect, id, Sense::click());
    ui.advance_cursor_after_rect(rect);

    let cols = ((rect.width() - 2.0 * PAD) / cell_w).floor().max(2.0) as u16;
    let rows = ((rect.height() - 2.0 * PAD) / cell_h).floor().max(1.0) as u16;
    keep_attached(ui.ctx(), term, address, (cols, rows));

    if response.clicked() {
        response.request_focus();
    }
    let focused = response.has_focus();
    ui.ctx()
        .data_mut(|d| d.insert_temp(Id::unique(FOCUS_FLAG), focused));
    if focused {
        ui.memory_mut(|m| {
            m.set_focus_lock_filter(
                id,
                EventFilter {
                    tab: true,
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    escape: true,
                },
            )
        });
        forward_input(ui, term);
    }
    if response.hovered() {
        scroll_history(ui, term, cell_h);
    }

    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, theme::BG_EDITOR);
    let Some(session) = &term.session else {
        return;
    };
    let mut view = session.view();
    view.parser.screen_mut().set_scrollback(term.scroll);
    term.scroll = view.parser.screen().scrollback();
    let origin = rect.min + vec2(PAD, PAD);
    paint_screen(
        &painter,
        view.parser.screen(),
        origin,
        (cell_w, cell_h),
        &font,
    );
    let show_cursor = term.scroll == 0 && !view.parser.screen().hide_cursor();
    if show_cursor && view.state == AttachState::Live {
        let (row, col) = view.parser.screen().cursor_position();
        let cursor = Rect::from_min_size(
            origin + vec2(f32::from(col) * cell_w, f32::from(row) * cell_h),
            vec2(cell_w, cell_h),
        );
        if focused {
            painter.rect_filled(cursor, 0.0, theme::TEXT_PRIMARY.gamma_multiply(0.6));
        } else {
            painter.rect_stroke(
                cursor,
                0.0,
                Stroke::new(1.0, theme::TEXT_MUTED),
                StrokeKind::Inside,
            );
        }
    }
    if let Some(note) = state_note(&view.state) {
        let pos = pos2(rect.right() - PAD, rect.bottom() - PAD);
        painter.text(
            pos,
            Align2::RIGHT_BOTTOM,
            note,
            FontId::proportional(11.0),
            theme::TEXT_MUTED,
        );
    }
}

fn state_note(state: &AttachState) -> Option<String> {
    match state {
        AttachState::Connecting => Some("Connecting…".to_owned()),
        AttachState::Live => None,
        AttachState::Ended(why) => Some(format!("Terminal ended: {why}")),
        AttachState::Lost(_) => Some("Connection to Herdr lost, reconnecting…".to_owned()),
    }
}

fn keep_attached(ctx: &Context, term: &mut TermState, address: &str, size: (u16, u16)) {
    let lost = term
        .session
        .as_ref()
        .is_some_and(|s| matches!(s.view().state, AttachState::Lost(_)));
    if lost {
        term.session = None;
        term.retry_at = Some(Instant::now() + RETRY);
    }
    match &term.session {
        Some(session) => {
            if term.size != size {
                session.resize(size.0, size.1);
                term.size = size;
            }
        }
        None => {
            if let Some(at) = term.retry_at
                && Instant::now() < at
            {
                ctx.request_repaint_after(at - Instant::now());
                return;
            }
            let Some(socket) = endpoint::default_socket() else {
                return;
            };
            let repaint = ctx.clone();
            term.session = Some(AttachSession::start(
                socket,
                address.to_owned(),
                size.0,
                size.1,
                move || repaint.request_repaint(),
            ));
            term.size = size;
            term.retry_at = None;
        }
    }
}

fn forward_input(ui: &Ui, term: &mut TermState) {
    let Some(session) = &term.session else {
        return;
    };
    let (app_cursor, bracketed) = {
        let view = session.view();
        let screen = view.parser.screen();
        (screen.application_cursor(), screen.bracketed_paste())
    };
    let mut bytes = Vec::new();
    ui.input(|i| {
        for event in &i.events {
            match event {
                Event::Text(text) => bytes.extend_from_slice(text.as_bytes()),
                Event::Paste(text) => bytes.extend(paste_bytes(text, bracketed)),
                Event::Copy => bytes.push(0x03),
                Event::Cut => bytes.push(0x18),
                Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } => {
                    if let Some(b) = key_bytes(*key, *modifiers, app_cursor) {
                        bytes.extend(b);
                    }
                }
                _ => {}
            }
        }
    });
    if !bytes.is_empty() {
        term.scroll = 0;
        session.input(&bytes);
    }
}

fn scroll_history(ui: &Ui, term: &mut TermState, cell_h: f32) {
    let delta = ui.input(|i| i.smooth_scroll_delta.y);
    if delta == 0.0 {
        return;
    }
    term.scroll_rest += delta / cell_h;
    let lines = term.scroll_rest.trunc();
    term.scroll_rest -= lines;
    term.scroll = if lines > 0.0 {
        term.scroll.saturating_add(lines as usize)
    } else {
        term.scroll.saturating_sub((-lines) as usize)
    };
}

/// One galley per run of plain ASCII cells sharing a color; anything else (box drawing,
/// symbols, wide characters) is placed on its own cell so fallback fonts cannot drift.
fn paint_screen(
    painter: &egui::Painter,
    screen: &vt100::Screen,
    origin: Pos2,
    (cell_w, cell_h): (f32, f32),
    font: &FontId,
) {
    let (rows, cols) = screen.size();
    let at = |row: u16, col: u16| origin + vec2(f32::from(col) * cell_w, f32::from(row) * cell_h);
    for row in 0..rows.get() {
        let mut run = String::new();
        let mut run_start = 0u16;
        let mut run_color = Color32::TRANSPARENT;
        let flush = |run: &mut String, start: u16, color: Color32| {
            if !run.trim_end().is_empty() {
                painter.text(
                    at(row, start),
                    Align2::LEFT_TOP,
                    run.as_str(),
                    font.clone(),
                    color,
                );
            }
            run.clear();
        };
        for col in 0..cols.get() {
            let Some(cell) = screen.cell(row, col) else {
                continue;
            };
            if cell.is_wide_continuation() {
                continue;
            }
            let (fg, bg) = cell_colors(cell);
            let width = if cell.is_wide() { 2.0 } else { 1.0 };
            if bg != theme::BG_EDITOR {
                let r = Rect::from_min_size(at(row, col), vec2(cell_w * width, cell_h));
                painter.rect_filled(r, 0.0, bg);
            }
            if cell.underline() {
                let y = at(row, col).y + cell_h - 1.0;
                let x = at(row, col).x;
                painter.hline(x..=x + cell_w * width, y, Stroke::new(1.0, fg));
            }
            let text = cell.contents();
            let ascii = text.len() == 1 && text.is_ascii();
            if ascii && (run.is_empty() || (fg == run_color && run_start + run.len() as u16 == col))
            {
                if run.is_empty() {
                    run_start = col;
                    run_color = fg;
                }
                run.push_str(text);
                continue;
            }
            flush(&mut run, run_start, run_color);
            if ascii {
                run_start = col;
                run_color = fg;
                run.push_str(text);
            } else if !text.is_empty() {
                painter.text(at(row, col), Align2::LEFT_TOP, text, font.clone(), fg);
            }
        }
        flush(&mut run, run_start, run_color);
    }
}

fn cell_colors(cell: &vt100::Cell) -> (Color32, Color32) {
    let mut fg = match cell.fgcolor() {
        vt100::Color::Idx(i) if cell.bold() && i < 8 => palette(i + 8),
        c => color(c, theme::TEXT_PRIMARY),
    };
    let mut bg = color(cell.bgcolor(), theme::BG_EDITOR);
    if cell.inverse() {
        std::mem::swap(&mut fg, &mut bg);
    }
    if cell.dim() {
        fg = fg.gamma_multiply(0.6);
    }
    (fg, bg)
}

fn color(c: vt100::Color, default: Color32) -> Color32 {
    match c {
        vt100::Color::Default => default,
        vt100::Color::Idx(i) => palette(i),
        vt100::Color::Rgb(r, g, b) => Color32::from_rgb(r, g, b),
    }
}

/// xterm's 256 colors, with the first 16 tuned to GitDeck's dark theme.
fn palette(i: u8) -> Color32 {
    const BASE: [(u8, u8, u8); 16] = [
        (0x1A, 0x1F, 0x1D),
        (0xF0, 0x85, 0x7A),
        (0x7E, 0xE7, 0x87),
        (0xE2, 0xC0, 0x8D),
        (0x6F, 0xA8, 0xE8),
        (0xC6, 0x8C, 0xE8),
        (0x6F, 0xD3, 0xE8),
        (0xD3, 0xDB, 0xD6),
        (0x55, 0x60, 0x5A),
        (0xFF, 0x9E, 0x94),
        (0xA4, 0xF5, 0xAB),
        (0xF2, 0xD7, 0xAA),
        (0x93, 0xC1, 0xF5),
        (0xDA, 0xAE, 0xF5),
        (0x96, 0xE5, 0xF5),
        (0xF1, 0xF5, 0xF2),
    ];
    match i {
        0..16 => {
            let (r, g, b) = BASE[i as usize];
            Color32::from_rgb(r, g, b)
        }
        16..232 => {
            let level = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
            let n = i - 16;
            Color32::from_rgb(level(n / 36), level((n / 6) % 6), level(n % 6))
        }
        _ => {
            let v = 8 + (i - 232) * 10;
            Color32::from_rgb(v, v, v)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Key, Modifiers};

    fn k(key: Key, mods: Modifiers) -> Option<Vec<u8>> {
        key_bytes(key, mods, false)
    }

    #[test]
    fn editing_keys() {
        assert_eq!(k(Key::Enter, Modifiers::NONE), Some(b"\r".to_vec()));
        assert_eq!(k(Key::Enter, Modifiers::SHIFT), Some(b"\x1b\r".to_vec()));
        assert_eq!(k(Key::Backspace, Modifiers::NONE), Some(b"\x7f".to_vec()));
        assert_eq!(k(Key::Tab, Modifiers::NONE), Some(b"\t".to_vec()));
        assert_eq!(k(Key::Tab, Modifiers::SHIFT), Some(b"\x1b[Z".to_vec()));
        assert_eq!(k(Key::Escape, Modifiers::NONE), Some(b"\x1b".to_vec()));
        assert_eq!(k(Key::Delete, Modifiers::NONE), Some(b"\x1b[3~".to_vec()));
    }

    #[test]
    fn arrows_follow_cursor_mode_and_modifiers() {
        assert_eq!(k(Key::ArrowUp, Modifiers::NONE), Some(b"\x1b[A".to_vec()));
        assert_eq!(
            key_bytes(Key::ArrowUp, Modifiers::NONE, true),
            Some(b"\x1bOA".to_vec())
        );
        assert_eq!(
            k(Key::ArrowLeft, Modifiers::CTRL),
            Some(b"\x1b[1;5D".to_vec())
        );
        assert_eq!(k(Key::Home, Modifiers::NONE), Some(b"\x1b[H".to_vec()));
    }

    #[test]
    fn ctrl_letters_are_control_codes() {
        assert_eq!(k(Key::C, Modifiers::CTRL), Some(vec![0x03]));
        assert_eq!(k(Key::D, Modifiers::CTRL), Some(vec![0x04]));
        assert_eq!(
            k(Key::A, Modifiers::NONE),
            None,
            "plain letters arrive as text"
        );
    }

    #[test]
    fn paste_is_bracketed_when_the_program_asks() {
        assert_eq!(paste_bytes("a\nb", false), b"a\rb".to_vec());
        assert_eq!(paste_bytes("x", true), b"\x1b[200~x\x1b[201~".to_vec());
    }
}
