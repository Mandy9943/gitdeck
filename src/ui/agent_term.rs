//! The agent tab as a terminal: an `AttachSession` drawn cell by cell, with keys
//! encoded the way xterm sends them.

use std::num::NonZeroU16;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use egui::{
    Align2, Color32, Context, CursorIcon, Event, EventFilter, FontId, Id, Key, Modifiers,
    MouseWheelUnit, OpenUrl, PointerButton, Pos2, Rect, Response, Sense, Stroke, StrokeKind,
    TouchPhase, Ui, pos2, vec2,
};
use gitdeck::herdr::attach::{AttachSession, AttachState};
use gitdeck::herdr::endpoint;

use crate::theme;
use crate::ui::term_text::{Cell, Selection, path_candidates_at, paths_text, url_at};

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
/// How long "Copied" stays in the corner after a copy.
const COPIED_NOTE: Duration = Duration::from_millis(1500);
const SELECTION_BG: Color32 = Color32::from_rgb(0x2E, 0x5A, 0x3C);

pub struct TermState {
    session: Option<AttachSession>,
    size: (u16, u16),
    retry_at: Option<Instant>,
    /// Lines scrolled back from the live screen; typing returns to 0.
    scroll: usize,
    scroll_rest: f32,
    wheel_speed: WheelSpeed,
    /// When the wheel last moved a full-screen program, whose position is unknown here.
    program_scrolled_at: Option<Instant>,
    /// On the visible screen; scrolling or typing clears it.
    selection: Option<Selection>,
    copied_at: Option<Instant>,
    /// A file path clicked in the output, waiting for the app to open it.
    clicked_path: Option<(PathBuf, Option<usize>)>,
}

impl TermState {
    pub fn new() -> Self {
        Self {
            session: None,
            size: (0, 0),
            retry_at: None,
            scroll: 0,
            scroll_rest: 0.0,
            wheel_speed: WheelSpeed::default(),
            program_scrolled_at: None,
            selection: None,
            copied_at: None,
            clicked_path: None,
        }
    }

    /// The file or folder just clicked in the output, and the line it was named with.
    pub fn take_clicked_path(&mut self) -> Option<(PathBuf, Option<usize>)> {
        self.clicked_path.take()
    }

    /// Connected to the agent's terminal, so pasted text reaches it.
    pub fn is_live(&self) -> bool {
        self.session.is_some()
    }

    /// Sends `text` as if the user pasted it.
    pub fn paste(&mut self, text: &str) {
        let Some(session) = &self.session else {
            return;
        };
        let bracketed = session.view().parser.screen().bracketed_paste();
        session.input(&paste_bytes(text, bracketed));
        self.scroll = 0;
        self.selection = None;
    }
}

/// Whether a terminal held focus last frame. Reading clears it: only a terminal
/// drawn again this frame sets it back, so leaving the agent tab frees the shortcuts.
pub fn take_terminal_focus(ctx: &Context) -> bool {
    ctx.data_mut(|d| d.remove_temp::<bool>(Id::unique(FOCUS_FLAG)))
        .unwrap_or(false)
}

pub fn terminal_id(address: &str) -> Id {
    Id::unique(("agent_terminal", address))
}

/// The terminal fills the rest of `ui`. It attaches once it knows its size in cells.
/// `link_roots` are the folders where the relative paths in its output are looked up.
pub fn show_terminal(
    ui: &mut Ui,
    term: &mut TermState,
    address: &str,
    link_roots: &[PathBuf],
    font_size: f32,
) {
    let font = FontId::monospace(font_size);
    let (cell_w, cell_h) = ui
        .ctx()
        .fonts_mut(|f| (f.glyph_width(&font, 'M'), f.row_height(&font)));
    let id = terminal_id(address);
    let rect = ui.available_rect_before_wrap();
    let response = ui.interact(rect, id, Sense::click_and_drag());
    ui.advance_cursor_after_rect(rect);

    let cols = ((rect.width() - 2.0 * PAD) / cell_w).floor().max(2.0) as u16;
    let rows = ((rect.height() - 2.0 * PAD) / cell_h).floor().max(1.0) as u16;
    keep_attached(ui.ctx(), term, address, (cols, rows));

    if term.scroll > 0
        && let Some(session) = &term.session
    {
        // Output arriving meanwhile moves the offset, so the text being read stays put.
        term.scroll = session.view().parser.screen().scrollback();
    }
    if response.clicked() || response.drag_started() {
        response.request_focus();
    }
    let focused = response.has_focus();
    if focused {
        ui.ctx()
            .data_mut(|d| d.insert_temp(Id::unique(FOCUS_FLAG), true));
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
    let wheel_px = if response.hovered() {
        ui.input(|i| wheel_delta(i, LINES_PER_NOTCH * cell_h))
    } else {
        0.0
    };
    accept_dropped_files(ui, &response, term);

    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, theme::BG_EDITOR);
    let Some(session) = &term.session else {
        return;
    };
    let mut view = session.view();
    let origin = rect.min + vec2(PAD, PAD);
    let grid = Grid {
        origin,
        cell: vec2(cell_w, cell_h),
        size: view.parser.screen().size(),
    };
    if wheel_px != 0.0 {
        let pointer = ui.input(|i| i.pointer.hover_pos());
        let at = pointer.map_or((0, 0), |p| grid.clamped(p));
        let screen = view.parser.screen();
        let steps = if wheel_goes_to_program(screen) {
            let lines = wheel_steps(&mut term.scroll_rest, wheel_px, cell_h);
            session.input(&wheel_bytes(screen, lines, at));
            term.program_scrolled_at = Some(Instant::now());
            lines
        } else {
            let boost = term.wheel_speed.boost(wheel_px / cell_h, Instant::now());
            let lines = wheel_steps(&mut term.scroll_rest, wheel_px * boost, cell_h);
            term.scroll = term.scroll.saturating_add_signed(lines as isize);
            lines
        };
        if steps != 0 {
            term.selection = None;
        }
    }
    view.parser.screen_mut().set_scrollback(term.scroll);
    term.scroll = view.parser.screen().scrollback();
    let screen = view.parser.screen();
    if select(ui, &response, &grid, screen, &mut term.selection) {
        term.copied_at = Some(Instant::now());
    }
    if let Some(path) = follow_links(ui, &response, &grid, screen, link_roots) {
        term.clicked_path = Some(path);
    }
    paint_screen(
        &painter,
        screen,
        origin,
        (cell_w, cell_h),
        &font,
        term.selection,
    );
    if let Some(jump) = show_jump_buttons(ui, rect, term, screen) {
        term.selection = None;
        if wheel_goes_to_program(screen) {
            session.input(jump.program_bytes());
            term.program_scrolled_at = Some(Instant::now());
        } else {
            view.parser.screen_mut().set_scrollback(jump.scroll());
            term.scroll = view.parser.screen().scrollback();
            ui.ctx().request_repaint();
        }
    }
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
    let copied = term.copied_at.filter(|at| at.elapsed() < COPIED_NOTE);
    if let Some(at) = copied {
        ui.ctx()
            .request_repaint_after(COPIED_NOTE.saturating_sub(at.elapsed()));
    }
    let note = state_note(&view.state).or_else(|| copied.map(|_| "Copied".to_owned()));
    if let Some(note) = note {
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
                term.selection = None;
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

/// Ctrl+C copies while there is a selection (and only then); Ctrl+Shift+C always does.
fn forward_input(ui: &Ui, term: &mut TermState) {
    let Some(session) = &term.session else {
        return;
    };
    let (app_cursor, bracketed) = {
        let view = session.view();
        let screen = view.parser.screen();
        (screen.application_cursor(), screen.bracketed_paste())
    };
    let has_selection = term.selection.is_some();
    let (page, own_history) = {
        let view = session.view();
        let screen = view.parser.screen();
        (
            usize::from(screen.size().0.get()),
            !wheel_goes_to_program(screen),
        )
    };
    let mut scroll = None;
    let mut bytes = Vec::new();
    let mut copy = false;
    ui.input(|i| {
        for event in &i.events {
            match event {
                Event::Text(text) => bytes.extend_from_slice(text.as_bytes()),
                Event::Paste(text) => bytes.extend(paste_bytes(text, bracketed)),
                Event::Copy if has_selection => copy = true,
                Event::Copy => bytes.push(0x03),
                Event::Cut => bytes.push(0x18),
                Event::Key {
                    key: Key::C,
                    pressed: true,
                    modifiers,
                    ..
                } if modifiers.ctrl && modifiers.shift => copy = true,
                Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } => {
                    let from = scroll.unwrap_or(term.scroll);
                    let moved = scroll_for_key(*key, *modifiers, from, page);
                    if own_history && moved.is_some() {
                        scroll = moved;
                    } else if let Some(b) = key_bytes(*key, *modifiers, app_cursor) {
                        bytes.extend(b);
                    }
                }
                _ => {}
            }
        }
    });
    if copy && let Some(sel) = term.selection {
        let text = selection_text(session.view().parser.screen(), sel);
        ui.ctx().copy_text(text);
        term.copied_at = Some(Instant::now());
        term.selection = None;
    }
    if let Some(scroll) = scroll {
        term.scroll = scroll;
        term.selection = None;
    }
    if !bytes.is_empty() {
        term.scroll = 0;
        term.selection = None;
        session.input(&bytes);
    }
}

/// Where the screen's cells sit in the window.
struct Grid {
    origin: Pos2,
    cell: egui::Vec2,
    size: (NonZeroU16, NonZeroU16),
}

impl Grid {
    fn cell(&self, pos: Pos2) -> Option<Cell> {
        let rel = pos - self.origin;
        let (row, col) = ((rel.y / self.cell.y).floor(), (rel.x / self.cell.x).floor());
        let (rows, cols) = (f32::from(self.size.0.get()), f32::from(self.size.1.get()));
        ((0.0..rows).contains(&row) && (0.0..cols).contains(&col))
            .then_some((row as u16, col as u16))
    }

    /// The nearest cell, so a drag past the edge selects up to it.
    fn clamped(&self, pos: Pos2) -> Cell {
        let max = self.origin
            + vec2(
                f32::from(self.size.1.get()) * self.cell.x - 1.0,
                f32::from(self.size.0.get()) * self.cell.y - 1.0,
            );
        let pos = pos.clamp(self.origin, max);
        self.cell(pos).unwrap_or((0, 0))
    }
}

/// Drag to select; the text is copied on release. Returns true when it was.
fn select(
    ui: &Ui,
    response: &Response,
    grid: &Grid,
    screen: &vt100::Screen,
    selection: &mut Option<Selection>,
) -> bool {
    if response.drag_started_by(PointerButton::Primary)
        && let Some(origin) = ui.input(|i| i.pointer.press_origin())
    {
        let cell = grid.clamped(origin);
        *selection = Some(Selection {
            anchor: cell,
            head: cell,
        });
    }
    if response.dragged_by(PointerButton::Primary)
        && let Some(sel) = selection.as_mut()
        && let Some(pos) = response.interact_pointer_pos()
    {
        sel.head = grid.clamped(pos);
    }
    if response.clicked_by(PointerButton::Primary) {
        *selection = None;
    }
    if !response.drag_stopped_by(PointerButton::Primary) {
        return false;
    }
    match *selection {
        Some(sel) if !sel.is_empty() => {
            ui.ctx().copy_text(selection_text(screen, sel));
            true
        }
        _ => {
            *selection = None;
            false
        }
    }
}

/// Web links open in the browser. A file path that exists on disk is returned when
/// clicked, for the app to open.
fn follow_links(
    ui: &Ui,
    response: &Response,
    grid: &Grid,
    screen: &vt100::Screen,
    link_roots: &[PathBuf],
) -> Option<(PathBuf, Option<usize>)> {
    let (row, col) = response.hover_pos().and_then(|pos| grid.cell(pos))?;
    let (line, offset) = logical_line(screen, row);
    let col = offset + usize::from(col);
    let clicked = response.clicked_by(PointerButton::Primary);
    if let Some(url) = url_at(&line, col) {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        if clicked {
            ui.ctx().open_url(OpenUrl::new_tab(url));
        }
        return None;
    }
    let link = path_candidates_at(&line, col)
        .into_iter()
        .find_map(|link| Some((resolve_link(&link.text, link_roots)?, link.line)))?;
    ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    clicked.then_some(link)
}

/// The file or folder a path in the output names: the first that exists.
fn resolve_link(text: &str, roots: &[PathBuf]) -> Option<PathBuf> {
    let path = expand_home(text)?;
    if path.is_absolute() {
        return path.exists().then_some(path);
    }
    roots
        .iter()
        .map(|root| root.join(&path))
        .find(|path| path.exists())
}

/// `~/a` as a path under the home folder; other paths as they are.
fn expand_home(text: &str) -> Option<PathBuf> {
    match text.strip_prefix("~/") {
        Some(rest) => dirs::home_dir().map(|home| home.join(rest)),
        None => Some(Path::new(text).to_path_buf()),
    }
}

fn selection_text(screen: &vt100::Screen, sel: Selection) -> String {
    let ((start_row, start_col), (end_row, end_col)) = sel.ordered();
    let text = screen.contents_between(start_row, start_col, end_row, end_col + 1);
    let lines: Vec<&str> = text.lines().map(str::trim_end).collect();
    lines.join("\n")
}

/// The row joined with the rows it wraps into (and from), one char per column, plus
/// where `row` starts in it: a link the terminal wrapped is still one link.
fn logical_line(screen: &vt100::Screen, row: u16) -> (Vec<char>, usize) {
    let (rows, cols) = screen.size();
    let (rows, cols) = (rows.get(), cols.get());
    let mut first = row;
    while first > 0 && screen.row_wrapped(first - 1) {
        first -= 1;
    }
    let mut last = row;
    while last + 1 < rows && screen.row_wrapped(last) {
        last += 1;
    }
    let mut line = Vec::with_capacity(usize::from(last - first + 1) * usize::from(cols));
    for r in first..=last {
        for c in 0..cols {
            let ch = screen
                .cell(r, c)
                .filter(|cell| !cell.is_wide_continuation())
                .and_then(|cell| cell.contents().chars().next())
                .unwrap_or(' ');
            line.push(ch);
        }
    }
    (line, usize::from(row - first) * usize::from(cols))
}

/// Files dropped on the terminal reach the agent as pasted paths. Only X11 delivers
/// drops today: winit has no drag and drop on Wayland.
fn accept_dropped_files(ui: &Ui, response: &Response, term: &mut TermState) {
    let paths: Vec<PathBuf> = ui.input(|i| {
        i.raw
            .dropped_files
            .iter()
            .map(|f| f.path().to_path_buf())
            .collect()
    });
    if !paths.is_empty() && response.contains_pointer() {
        term.paste(&paths_text(&paths));
        response.request_focus();
    }
}

/// The two ends of the conversation.
#[derive(Clone, Copy)]
enum Jump {
    Start,
    Latest,
}

impl Jump {
    fn scroll(self) -> usize {
        match self {
            Self::Start => usize::MAX,
            Self::Latest => 0,
        }
    }

    /// Ctrl+Home and Ctrl+End, which Claude Code's fullscreen mode takes as these jumps.
    fn program_bytes(self) -> &'static [u8] {
        match self {
            Self::Start => b"\x1b[1;5H",
            Self::Latest => b"\x1b[1;5F",
        }
    }
}

/// How long the jump buttons stay after the wheel moves a full-screen program.
const JUMP_BUTTONS: Duration = Duration::from_secs(4);

/// Shown while reading back, over the top right corner of the terminal.
fn show_jump_buttons(
    ui: &mut Ui,
    rect: Rect,
    term: &TermState,
    screen: &vt100::Screen,
) -> Option<Jump> {
    let to_program = wheel_goes_to_program(screen);
    let keys = if to_program { "Ctrl" } else { "Shift" };
    if to_program {
        let left = JUMP_BUTTONS.checked_sub(term.program_scrolled_at?.elapsed())?;
        ui.ctx().request_repaint_after(left);
    } else if term.scroll == 0 {
        return None;
    }
    let area = Rect::from_min_max(
        pos2(rect.left(), rect.top() + PAD),
        pos2(rect.right() - 2.0 * PAD, rect.bottom()),
    );
    let layout = egui::Layout::right_to_left(egui::Align::Min);
    let mut jump = None;
    ui.scope_builder(egui::UiBuilder::new().max_rect(area).layout(layout), |ui| {
        let latest = ui
            .button("↓ Latest")
            .on_hover_text(format!("Back to the latest output ({keys}+End)"));
        if latest.clicked() {
            jump = Some(Jump::Latest);
        }
        let start = ui
            .button("↑ Start")
            .on_hover_text(format!("Go to the start of the history ({keys}+Home)"));
        if start.clicked() {
            jump = Some(Jump::Start);
        }
    });
    jump
}

/// Shift with the paging keys moves through the history, as in other terminals.
fn scroll_for_key(key: Key, mods: Modifiers, scroll: usize, page: usize) -> Option<usize> {
    if !mods.matches_exact(Modifiers::SHIFT) {
        return None;
    }
    match key {
        Key::PageUp => Some(scroll.saturating_add(page)),
        Key::PageDown => Some(scroll.saturating_sub(page)),
        Key::Home => Some(Jump::Start.scroll()),
        Key::End => Some(Jump::Latest.scroll()),
        _ => None,
    }
}

/// How fast the wheel is spinning, so a long history does not take hundreds of notches.
#[derive(Default)]
struct WheelSpeed {
    /// Lines scrolled lately; older ones fade out.
    recent: f32,
    at: Option<Instant>,
}

impl WheelSpeed {
    const FADE_SECS: f32 = 0.3;
    /// What a few unhurried notches add up to; past it each line counts for more.
    const UNHURRIED_LINES: f32 = 6.0;
    const MAX_BOOST: f32 = 10.0;

    fn boost(&mut self, lines: f32, now: Instant) -> f32 {
        let idle = self.at.map_or(f32::INFINITY, |at| {
            now.saturating_duration_since(at).as_secs_f32()
        });
        self.at = Some(now);
        self.recent = self.recent * (-idle / Self::FADE_SECS).exp() + lines.abs();
        (self.recent / Self::UNHURRIED_LINES).clamp(1.0, Self::MAX_BOOST)
    }
}

/// As in most terminals, whatever the font size.
const LINES_PER_NOTCH: f32 = 3.0;

/// What the wheel moved this frame, in points, up positive; a notch is `notch_px`. Not egui's smoothed delta:
/// that spreads a notch over several frames, and a terminal moving whole lines turns
/// it into a slow crawl that also keeps the speed-up from kicking in. Ctrl+wheel zooms.
fn wheel_delta(input: &egui::InputState, notch_px: f32) -> f32 {
    input
        .events
        .iter()
        .filter_map(|event| match event {
            Event::MouseWheel {
                unit,
                delta,
                phase: TouchPhase::Move,
                modifiers,
                ..
            } if !modifiers.command => Some(match unit {
                MouseWheelUnit::Point => delta.y,
                MouseWheelUnit::Line => delta.y * notch_px,
                MouseWheelUnit::Page => delta.y * input.viewport_rect().height(),
            }),
            _ => None,
        })
        .sum()
}

/// Whole steps of `step_px` in `delta_px` (up is positive), carrying the remainder.
fn wheel_steps(rest: &mut f32, delta_px: f32, step_px: f32) -> i32 {
    *rest += delta_px / step_px;
    let steps = rest.trunc();
    *rest -= steps;
    steps as i32
}

/// A full-screen program (Claude Code's fullscreen mode, less, vim) has no history
/// here to scroll: the wheel is its to handle, as mouse events or arrow keys.
fn wheel_goes_to_program(screen: &vt100::Screen) -> bool {
    screen.alternate_screen() || screen.mouse_protocol_mode() != vt100::MouseProtocolMode::None
}

/// Scrolls a program `lines` (up is positive) at `cell` (row, col), in the form it asked
/// for: mouse reports when it tracks the mouse, otherwise arrow keys like xterm's
/// alternate scroll. Claude Code moves one line per report, so each line sends one.
fn wheel_bytes(screen: &vt100::Screen, lines: i32, (row, col): Cell) -> Vec<u8> {
    let up = lines > 0;
    let mut out = Vec::new();
    if screen.mouse_protocol_mode() == vt100::MouseProtocolMode::None {
        let key = if up { Key::ArrowUp } else { Key::ArrowDown };
        let arrow =
            key_bytes(key, Modifiers::NONE, screen.application_cursor()).unwrap_or_default();
        for _ in 0..lines.unsigned_abs() {
            out.extend(&arrow);
        }
        return out;
    }
    let button: u32 = if up { 64 } else { 65 };
    let (x, y) = (u32::from(col) + 1, u32::from(row) + 1);
    let report = match screen.mouse_protocol_encoding() {
        vt100::MouseProtocolEncoding::Sgr => format!("\x1b[<{button};{x};{y}M").into_bytes(),
        vt100::MouseProtocolEncoding::Utf8 => {
            let ch = |n: u32| char::from_u32(32 + n).unwrap_or(' ');
            format!("\x1b[M{}{}{}", ch(button), ch(x), ch(y)).into_bytes()
        }
        vt100::MouseProtocolEncoding::Default => {
            let byte = |n: u32| (32 + n.min(223)) as u8;
            vec![0x1b, b'[', b'M', byte(button), byte(x), byte(y)]
        }
    };
    for _ in 0..lines.unsigned_abs() {
        out.extend(&report);
    }
    out
}

/// One galley per run of plain ASCII cells sharing a color; anything else (box drawing,
/// symbols, wide characters) is placed on its own cell so fallback fonts cannot drift.
fn paint_screen(
    painter: &egui::Painter,
    screen: &vt100::Screen,
    origin: Pos2,
    (cell_w, cell_h): (f32, f32),
    font: &FontId,
    selection: Option<Selection>,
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
            let (fg, mut bg) = cell_colors(cell);
            if selection.is_some_and(|sel| sel.contains((row, col))) {
                bg = SELECTION_BG;
            }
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

    fn screen_after(setup: &str) -> vt100::Parser {
        let size = |n| std::num::NonZeroU16::new(n).unwrap();
        let mut p = vt100::Parser::new(size(24), size(80), 100);
        p.process(setup.as_bytes());
        p
    }

    #[test]
    fn the_wheel_reaches_a_fullscreen_program_in_the_form_it_asked_for() {
        let plain = screen_after("");
        assert!(
            !wheel_goes_to_program(plain.screen()),
            "a plain screen scrolls its history"
        );

        let sgr = screen_after("\x1b[?1049h\x1b[?1003h\x1b[?1006h");
        assert!(wheel_goes_to_program(sgr.screen()));
        assert_eq!(
            wheel_bytes(sgr.screen(), 2, (4, 9)),
            b"\x1b[<64;10;5M\x1b[<64;10;5M"
        );
        assert_eq!(wheel_bytes(sgr.screen(), -1, (0, 0)), b"\x1b[<65;1;1M");

        let x10 = screen_after("\x1b[?1000h");
        assert_eq!(wheel_bytes(x10.screen(), 1, (0, 2)), b"\x1b[M`#!");

        let pager = screen_after("\x1b[?1049h\x1b[?1h");
        assert!(wheel_goes_to_program(pager.screen()));
        assert_eq!(wheel_bytes(pager.screen(), -1, (0, 0)), b"\x1bOB");
    }

    #[test]
    fn a_wheel_notch_scrolls_at_once() {
        let wheel = |unit, y, modifiers| Event::MouseWheel {
            unit,
            delta: vec2(0.0, y),
            phase: TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
            modifiers,
        };
        let mut input = egui::InputState::default();
        input.events = vec![
            wheel(MouseWheelUnit::Line, 1.0, Modifiers::NONE),
            wheel(MouseWheelUnit::Point, -10.0, Modifiers::NONE),
            wheel(MouseWheelUnit::Line, 5.0, Modifiers::COMMAND),
        ];
        assert_eq!(wheel_delta(&input, 40.0), 30.0, "all of it, and no zoom");
    }

    #[test]
    fn wheel_steps_carry_the_remainder() {
        let mut rest = 0.0;
        assert_eq!(wheel_steps(&mut rest, 30.0, 20.0), 1);
        assert_eq!(wheel_steps(&mut rest, 10.0, 20.0), 1);
        assert_eq!(wheel_steps(&mut rest, -45.0, 20.0), -2);
    }

    #[test]
    fn a_fast_spin_covers_more_than_the_same_notches_one_by_one() {
        let start = Instant::now();
        let travelled = |gap_ms: u64| -> f32 {
            let mut speed = WheelSpeed::default();
            (0..20)
                .map(|n| 2.5 * speed.boost(2.5, start + Duration::from_millis(n * gap_ms)))
                .sum()
        };
        assert_eq!(travelled(400), 50.0, "unhurried notches keep their size");
        assert!(travelled(40) > 100.0, "{}", travelled(40));
    }

    #[test]
    fn shift_paging_keys_move_through_the_history() {
        let to = |key, mods| scroll_for_key(key, mods, 50, 40);
        assert_eq!(to(Key::PageUp, Modifiers::SHIFT), Some(90));
        assert_eq!(to(Key::PageDown, Modifiers::SHIFT), Some(10));
        assert_eq!(to(Key::End, Modifiers::SHIFT), Some(0));
        assert_eq!(to(Key::PageUp, Modifiers::NONE), None, "the program's key");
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
    fn wrapped_link_is_found_from_either_row_and_reversed_drag_copies_in_order() {
        let size = |n| NonZeroU16::new(n).unwrap();
        let mut parser = vt100::Parser::new(size(3), size(10), 0);
        parser.process(b"go http://a.io/xyz\r\nsecond");
        let screen = parser.screen();
        let (line, offset) = logical_line(screen, 1);
        assert_eq!(offset, 10);
        let url = url_at(&line, offset + 2);
        assert_eq!(url.as_deref(), Some("http://a.io/xyz"));

        let drag_up = Selection {
            anchor: (2, 2),
            head: (0, 3),
        };
        assert_eq!(selection_text(screen, drag_up), "http://a.io/xyz\nsec");
    }

    #[test]
    fn a_relative_path_wrapped_in_two_rows_is_one_link() {
        let size = |n| NonZeroU16::new(n).unwrap();
        let mut parser = vt100::Parser::new(size(3), size(12), 0);
        parser.process(b"see src/app/agents.rs:12\r\n");
        for row in [0, 1] {
            let (line, offset) = logical_line(parser.screen(), row);
            let link = &path_candidates_at(&line, offset + 6)[0];
            assert_eq!(link.text, "src/app/agents.rs");
            assert_eq!(link.line, Some(12));
        }
    }

    #[test]
    fn relative_paths_are_looked_up_in_order() {
        let base = std::env::temp_dir().join(format!("gitdeck-links-{}", std::process::id()));
        let roots = ["repo/crate", "repo", ""].map(|dir| base.join(dir));
        std::fs::create_dir_all(&roots[0]).unwrap();
        for (root, names) in roots
            .iter()
            .zip([&["a"][..], &["a", "b"], &["a", "b", "c"]])
        {
            for name in names {
                std::fs::write(root.join(name).with_extension("rs"), "").unwrap();
            }
        }
        let found = |text: &str| resolve_link(text, &roots);
        assert_eq!(found("a.rs"), Some(roots[0].join("a.rs")));
        assert_eq!(found("b.rs"), Some(roots[1].join("b.rs")));
        assert_eq!(found("c.rs"), Some(roots[2].join("c.rs")));
        assert_eq!(found("d.rs"), None);
        assert_eq!(found("/a.rs"), None, "absolute ones are not relative");
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn paste_is_bracketed_when_the_program_asks() {
        assert_eq!(paste_bytes("a\nb", false), b"a\rb".to_vec());
        assert_eq!(paste_bytes("x", true), b"\x1b[200~x\x1b[201~".to_vec());
    }

    #[test]
    fn the_other_terminal_does_not_hide_which_one_has_the_keyboard() {
        let ctx = Context::default();
        let idle = || TermState {
            // Keeps the test from connecting to a running hc.
            retry_at: Some(Instant::now() + Duration::from_secs(3600)),
            ..TermState::new()
        };
        let (mut a, mut b) = (idle(), idle());
        let focused = terminal_id("a");
        for _ in 0..2 {
            ctx.memory_mut(|m| m.request_focus(focused));
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                ui.columns(2, |sides| {
                    show_terminal(&mut sides[0], &mut a, "a", &[], 13.0);
                    show_terminal(&mut sides[1], &mut b, "b", &[], 13.0);
                });
            });
            output.textures_delta.clear();
        }
        assert!(take_terminal_focus(&ctx));
        assert!(!take_terminal_focus(&ctx), "reading it clears it");
    }
}
