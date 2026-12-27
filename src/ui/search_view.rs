//! The tab that searches text in every file of the workspace.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use egui::text::{LayoutJob, TextFormat, TextWrapping};
use egui::{
    Context, CursorIcon, EventFilter, FontId, Frame, Id, Key, Margin, Modifiers, Rect, RichText,
    ScrollArea, Sense, TextEdit, TextStyle, Ui, pos2, vec2,
};

use crate::git::files::FoundFile;
use crate::git::grep::{MAX_HITS, MAX_HITS_PER_FILE, SearchHit, SearchQuery};
use crate::theme;
use crate::ui::{UiCommand, icons};

/// Shorter texts are in almost every line: those are searched only with Enter.
const MIN_TYPED: usize = 3;
const TYPING_PAUSE: Duration = Duration::from_millis(300);
const MAX_ERRORS: usize = 3;
/// Real searches are numbered from 1.
const NO_SEARCH: u64 = 0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundHit {
    pub file: FoundFile,
    /// From 1.
    pub line: usize,
}

struct FileHits {
    file: FoundFile,
    hits: Vec<SearchHit>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Row {
    File(usize),
    /// A file and one of its hits.
    Hit(usize, usize),
}

#[derive(Default)]
pub struct SearchTabState {
    pub query: SearchQuery,
    seq: u64,
    files: Vec<FileHits>,
    total: usize,
    truncated: bool,
    running: bool,
    /// The results on screen are of the search before; they stay until this one answers.
    outdated: bool,
    errors: Vec<(PathBuf, String)>,
    /// What the list shows, in order.
    rows: Vec<Row>,
    /// The row of the last hit opened or walked to.
    selected: Option<usize>,
    /// Text typed and not searched yet.
    typed_at: Option<Instant>,
    scroll_to_selected: bool,
    /// Where the list is scrolled to, and its height.
    view: (f32, f32),
}

impl SearchTabState {
    /// Starts search number `seq`, with the query it has now.
    pub fn start(&mut self, seq: u64) {
        self.seq = seq;
        self.running = true;
        self.outdated = true;
        self.typed_at = None;
    }

    /// What search `seq` found in one place.
    pub fn add(&mut self, seq: u64, root: PathBuf, result: Result<Vec<SearchHit>, String>) {
        if seq != self.seq {
            return;
        }
        self.forget_outdated();
        let mut hits = match result {
            Ok(hits) => hits,
            Err(err) => {
                self.errors.push((root, err));
                return;
            }
        };
        let chosen = self.selected_hit();
        let room = MAX_HITS - self.total;
        if hits.len() > room {
            hits.truncate(room);
            self.truncated = true;
        }
        // Git answers file by file.
        for of_file in hits.chunk_by(|a, b| a.path == b.path) {
            let shown = of_file.len().min(MAX_HITS_PER_FILE);
            self.truncated |= shown < of_file.len();
            self.total += shown;
            self.files.push(FileHits {
                file: FoundFile {
                    root: root.clone(),
                    path: of_file[0].path.clone(),
                },
                hits: of_file[..shown].to_vec(),
            });
        }
        self.files
            .sort_by(|a, b| (&a.file.root, &a.file.path).cmp(&(&b.file.root, &b.file.path)));
        self.rows.clear();
        for (i, file) in self.files.iter().enumerate() {
            self.rows.push(Row::File(i));
            self.rows
                .extend((0..file.hits.len()).map(|hit| Row::Hit(i, hit)));
        }
        self.selected = chosen.and_then(|chosen| {
            (0..self.rows.len()).find(|&row| self.hit_at(row).as_ref() == Some(&chosen))
        });
    }

    pub fn finish(&mut self, seq: u64) {
        if seq == self.seq {
            self.forget_outdated();
            self.running = false;
        }
    }

    fn forget_outdated(&mut self) {
        if self.outdated {
            self.clear();
        }
    }

    fn clear(&mut self) {
        self.outdated = false;
        self.files.clear();
        self.rows.clear();
        self.errors.clear();
        self.total = 0;
        self.truncated = false;
        self.selected = None;
    }

    fn hit_at(&self, row: usize) -> Option<FoundHit> {
        let Row::Hit(file, hit) = *self.rows.get(row)? else {
            return None;
        };
        let FileHits { file, hits } = &self.files[file];
        Some(FoundHit {
            file: file.clone(),
            line: hits[hit].line,
        })
    }

    fn selected_hit(&self) -> Option<FoundHit> {
        self.hit_at(self.selected?)
    }

    /// Goes to the next or the previous hit; None at the ends.
    pub fn step(&mut self, forward: bool) -> Option<FoundHit> {
        let is_hit = |&row: &usize| matches!(self.rows[row], Row::Hit(..));
        let total = self.rows.len();
        let next = match (self.selected, forward) {
            (Some(at), true) => (at + 1..total).find(is_hit),
            (Some(at), false) => (0..at).rfind(is_hit),
            (None, true) => (0..total).find(is_hit),
            (None, false) => (0..total).rfind(is_hit),
        }?;
        self.selected = Some(next);
        self.scroll_to_selected = true;
        self.hit_at(next)
    }

    /// True once the typing stops, for a text long enough to be worth it.
    fn wants_search(&mut self, ctx: &Context) -> bool {
        let Some(typed_at) = self.typed_at else {
            return false;
        };
        let left = TYPING_PAUSE.saturating_sub(typed_at.elapsed());
        if !left.is_zero() {
            ctx.request_repaint_after(left);
            return false;
        }
        self.typed_at = None;
        self.query.text.chars().count() >= MIN_TYPED
    }

    fn status(&self) -> String {
        let found = match self.total {
            0 if self.running => return "Searching…".to_owned(),
            0 if self.outdated || self.seq == NO_SEARCH => return String::new(),
            0 if !self.errors.is_empty() => return String::new(),
            0 => "No results".to_owned(),
            total if self.truncated => format!("The first {total} lines, in"),
            total => format!("{total} in"),
        };
        let more = if self.running { "…" } else { "" };
        match self.files.len() {
            0 => found,
            1 => format!("{found} 1 file{more}"),
            files => format!("{found} {files} files{more}"),
        }
    }

    /// One line per kind of failure: a bad expression fails the same way everywhere.
    fn error_lines(&self) -> Vec<String> {
        let mut lines: Vec<String> = Vec::new();
        for (i, (root, err)) in self.errors.iter().enumerate() {
            if self.errors[..i].iter().any(|(_, seen)| seen == err) {
                continue;
            }
            let same = self.errors.iter().filter(|(_, other)| other == err).count();
            let place = match same {
                1 => format!("{}: ", root.display()),
                _ => String::new(),
            };
            lines.push(format!("{place}{err}"));
        }
        lines
    }
}

pub fn field_id(tab_id: u64) -> Id {
    Id::unique(("search_field", tab_id))
}

pub fn show_search_tab(
    ui: &mut Ui,
    tab_id: u64,
    state: &mut SearchTabState,
    font_size: f32,
    commands: &mut Vec<UiCommand>,
) {
    let ctx = ui.ctx().clone();
    let (field, list) = (field_id(tab_id), Id::unique(("search_list", tab_id)));
    let mut search_now = false;
    Frame::NONE
        .fill(theme::BG_HEADER)
        .inner_margin(Margin::symmetric(10, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            if ctx.memory(|m| m.has_focus(field)) {
                // Taken before the field sees them: it would let go of the keyboard.
                search_now = ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
                let to_list = ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowDown));
                if to_list && !state.rows.is_empty() {
                    ctx.memory_mut(|m| m.request_focus(list));
                    if state.selected.is_none() {
                        state.step(true);
                    }
                }
            }
            ui.horizontal(|ui| {
                let toggles = 110.0;
                let typed = ui.add(
                    TextEdit::singleline(&mut state.query.text)
                        .id(field)
                        .desired_width((ui.available_width() - toggles).max(120.0))
                        .hint_text("Text to find in every file"),
                );
                if typed.changed() {
                    state.typed_at = Some(Instant::now());
                }
                let query = &mut state.query;
                for (on, label, about) in [
                    (&mut query.match_case, "Aa", "Match case"),
                    (&mut query.whole_word, "ab", "Whole word"),
                    (&mut query.regex, ".*", "Regular expression"),
                ] {
                    let label = RichText::new(label).small().monospace();
                    if ui.toggle_value(on, label).on_hover_text(about).changed() {
                        search_now = true;
                    }
                }
            });
            ui.label(
                RichText::new(state.status())
                    .small()
                    .color(theme::TEXT_MUTED),
            );
            for line in state.error_lines().iter().take(MAX_ERRORS) {
                ui.label(RichText::new(line).small().color(theme::STATUS_ERROR));
            }
        });
    search_now |= state.wants_search(&ctx);
    if state.query.text.is_empty() {
        state.start(NO_SEARCH);
        state.finish(NO_SEARCH);
    } else if search_now {
        commands.push(UiCommand::RunSearch);
    }
    show_results(ui, list, field, state, font_size, commands);
}

fn show_results(
    ui: &mut Ui,
    list: Id,
    field: Id,
    state: &mut SearchTabState,
    font_size: f32,
    commands: &mut Vec<UiCommand>,
) {
    let area = ui.available_rect_before_wrap();
    ui.interact(area, list, Sense::focusable_noninteractive());
    let focused = ui.memory(|m| m.has_focus(list));
    if focused {
        // Or egui moves the keyboard to another widget with the arrows.
        let arrows = EventFilter {
            vertical_arrows: true,
            ..Default::default()
        };
        ui.memory_mut(|m| m.set_focus_lock_filter(list, arrows));
        take_list_keys(ui, field, state, commands);
    }

    let font = FontId::monospace(font_size);
    let row_height = ui.fonts_mut(|f| f.row_height(&font)) + 4.0;
    ui.spacing_mut().item_spacing.y = 0.0;
    let mut scroll = ScrollArea::vertical()
        .id_salt("search_results")
        .auto_shrink([false, false]);
    if std::mem::take(&mut state.scroll_to_selected)
        && let Some(selected) = state.selected
    {
        let (top, height) = state.view;
        let y = selected as f32 * row_height;
        if y < top {
            // The first hit of a file brings its title along.
            let title = matches!(state.rows[selected - 1], Row::File(_));
            scroll = scroll.vertical_scroll_offset(if title { y - row_height } else { y });
        } else if y + row_height > top + height {
            scroll = scroll.vertical_scroll_offset(y + row_height - height);
        }
    }
    let mut clicked = None;
    let output = scroll.show_rows(ui, row_height, state.rows.len(), |ui, shown| {
        for row in shown {
            let size = vec2(ui.available_width(), row_height);
            let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
            match state.rows[row] {
                Row::File(file) => paint_file(ui, rect, &state.files[file]),
                Row::Hit(file, hit) => {
                    if state.selected == Some(row) {
                        let fill = if focused {
                            theme::BG_SELECTION
                        } else {
                            theme::BG_RAISED
                        };
                        ui.painter().rect_filled(rect, 0.0, fill);
                    } else if resp.hovered() {
                        ui.painter().rect_filled(rect, 0.0, theme::BG_HOVER);
                    }
                    paint_hit(ui, rect, &state.files[file].hits[hit], &font);
                    if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                        clicked = Some(row);
                    }
                }
            }
        }
    });
    state.view = (output.state.clamped_offset().y, output.inner_rect.height());
    if let Some(row) = clicked {
        state.selected = Some(row);
        let beside = ui.input(|i| i.modifiers.command);
        open_selected(state, beside, commands);
    }
}

fn take_list_keys(ui: &Ui, field: Id, state: &mut SearchTabState, commands: &mut Vec<UiCommand>) {
    let pressed = |modifiers, key| ui.input_mut(|i| i.consume_key(modifiers, key));
    if pressed(Modifiers::NONE, Key::ArrowDown) {
        state.step(true);
    }
    if pressed(Modifiers::NONE, Key::ArrowUp) && state.step(false).is_none() {
        ui.memory_mut(|m| m.request_focus(field));
    }
    if pressed(Modifiers::COMMAND, Key::Enter) {
        open_selected(state, true, commands);
    } else if pressed(Modifiers::NONE, Key::Enter) {
        open_selected(state, false, commands);
    }
}

fn open_selected(state: &SearchTabState, beside: bool, commands: &mut Vec<UiCommand>) {
    if let Some(hit) = state.selected_hit() {
        commands.push(UiCommand::OpenHit { hit, beside });
    }
}

fn paint_file(ui: &Ui, rect: Rect, file: &FileHits) {
    let icon = Rect::from_min_size(
        pos2(rect.left() + 8.0, rect.center().y - 8.0),
        vec2(16.0, 16.0),
    );
    icons::paint_file_icon_in(ui.painter(), icon, &file.file.path);
    let (folder, name) = file
        .file
        .path
        .rsplit_once('/')
        .unwrap_or(("", &file.file.path));
    let mut job = LayoutJob::default();
    let font = TextStyle::Body.resolve(ui.style());
    job.append(name, 0.0, TextFormat::simple(font, theme::TEXT_BRIGHT));
    let root = file.file.root.file_name().unwrap_or_default();
    let place = match folder {
        "" => root.to_string_lossy().into_owned(),
        folder => format!("{} · {folder}", root.to_string_lossy()),
    };
    let small = TextStyle::Small.resolve(ui.style());
    job.append(&place, 8.0, TextFormat::simple(small, theme::TEXT_MUTED));
    paint_line(ui, rect, 30.0, job);
}

fn paint_hit(ui: &Ui, rect: Rect, hit: &SearchHit, font: &FontId) {
    let mut job = LayoutJob::default();
    let muted = TextFormat::simple(font.clone(), theme::TEXT_MUTED);
    job.append(&format!("{:>5}  ", hit.line), 0.0, muted);
    let plain = TextFormat::simple(font.clone(), theme::TEXT_PRIMARY);
    let matched = TextFormat {
        background: theme::SEARCH_HIT,
        color: theme::TEXT_BRIGHT,
        ..plain.clone()
    };
    let mut at = 0;
    for range in &hit.matches {
        job.append(&hit.text[at..range.start], 0.0, plain.clone());
        job.append(&hit.text[range.clone()], 0.0, matched.clone());
        at = range.end;
    }
    job.append(&hit.text[at..], 0.0, plain);
    paint_line(ui, rect, 10.0, job);
}

fn paint_line(ui: &Ui, rect: Rect, indent: f32, mut job: LayoutJob) {
    job.wrap = TextWrapping::truncate_at_width(rect.width() - indent);
    let galley = ui.fonts_mut(|f| f.layout_job(job));
    let at = pos2(
        rect.left() + indent,
        rect.center().y - galley.size().y / 2.0,
    );
    ui.painter().galley(at, galley, theme::TEXT_PRIMARY);
}

#[cfg(test)]
mod tests {
    use egui::Event;

    use super::*;

    fn hits(path: &str, lines: std::ops::Range<usize>) -> Vec<SearchHit> {
        let hit = |line| SearchHit {
            path: path.to_owned(),
            line,
            text: "x".to_owned(),
            matches: Vec::new(),
        };
        lines.map(hit).collect()
    }

    /// A hundred hits in each.
    fn many_files(count: usize) -> Vec<SearchHit> {
        let of_file = |i| hits(&format!("{i}.ts"), 0..100);
        (0..count).flat_map(of_file).collect()
    }

    /// `repo/path:line` of every hit in the list.
    fn listed(state: &SearchTabState) -> Vec<String> {
        let rows = state.rows.iter();
        rows.filter_map(|row| match *row {
            Row::File(_) => None,
            Row::Hit(file, hit) => {
                let FileHits { file, hits } = &state.files[file];
                Some(format!("{}:{}", file.full_path().display(), hits[hit].line))
            }
        })
        .collect()
    }

    #[test]
    fn results_are_grouped_and_capped() {
        let mut state = SearchTabState::default();
        state.start(1);
        state.add(1, "/w/b".into(), Ok(hits("z.ts", 1..2)));
        state.add(1, "/w/bad".into(), Err("broken".to_owned()));
        let two_files = [hits("a.ts", 3..5), hits("b.ts", 1..2)].concat();
        state.add(1, "/w/a".into(), Ok(two_files));
        let expected = ["/w/a/a.ts:3", "/w/a/a.ts:4", "/w/a/b.ts:1", "/w/b/z.ts:1"];
        assert_eq!(listed(&state), expected);
        assert_eq!(state.rows.len(), 4 + 3, "and a title per file");
        assert_eq!(state.errors.len(), 1);

        state.start(2);
        state.add(1, "/w/c".into(), Ok(hits("old.ts", 1..9)));
        assert_eq!(listed(&state), expected, "they stay until the new ones");
        state.add(2, "/w/c".into(), Ok(many_files(15)));
        state.finish(1);
        assert!(state.running);
        state.add(2, "/w/d".into(), Ok(many_files(10)));
        state.finish(2);
        assert_eq!((state.total, state.truncated), (MAX_HITS, true));
        assert_eq!(listed(&state).len(), MAX_HITS);
        assert!(state.errors.is_empty() && !state.running);

        state.start(4);
        state.add(4, "/w/c".into(), Ok(hits("many.ts", 0..201)));
        assert_eq!((state.total, state.truncated), (200, true));

        state.start(3);
        state.finish(3);
        assert_eq!((listed(&state).len(), state.truncated), (0, false));
    }

    #[test]
    fn the_search_tab_is_used_from_the_keyboard() {
        let ctx = Context::default();
        let mut state = SearchTabState::default();
        let press = |state: &mut SearchTabState, events: Vec<Event>| {
            let mut commands = Vec::new();
            let input = egui::RawInput {
                events,
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                show_search_tab(ui, 1, state, 13.0, &mut commands);
            });
            output.textures_delta.clear();
            let said = commands.iter().map(|command| match command {
                UiCommand::RunSearch => "search".to_owned(),
                UiCommand::OpenHit { hit, beside } => format!("{} {beside}", hit.line),
                other => format!("{other:?}"),
            });
            said.collect::<Vec<_>>().join(", ")
        };
        let key = |key, modifiers| {
            vec![Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers,
            }]
        };
        let plain = |k| key(k, Modifiers::NONE);

        press(&mut state, Vec::new());
        ctx.memory_mut(|m| m.request_focus(field_id(1)));
        assert_eq!(press(&mut state, vec![Event::Text("ab".into())]), "");
        std::thread::sleep(TYPING_PAUSE);
        assert_eq!(
            press(&mut state, Vec::new()),
            "",
            "too short to search alone"
        );
        assert_eq!(press(&mut state, plain(Key::Enter)), "search");
        assert_eq!(press(&mut state, vec![Event::Text("c".into())]), "");
        std::thread::sleep(TYPING_PAUSE);
        assert_eq!(press(&mut state, Vec::new()), "search");

        state.start(1);
        state.add(1, "/w".into(), Ok(hits("a.ts", 1..500)));
        press(&mut state, plain(Key::ArrowDown));
        press(&mut state, plain(Key::ArrowDown));
        assert_eq!(press(&mut state, plain(Key::Enter)), "2 false");
        assert_eq!(
            press(&mut state, key(Key::Enter, Modifiers::COMMAND)),
            "2 true"
        );
        press(&mut state, plain(Key::ArrowUp));
        press(&mut state, plain(Key::ArrowUp));
        press(&mut state, vec![Event::Text("d".into())]);
        assert_eq!(state.query.text, "abcd", "above the first is the field");

        state.start(2);
        state.query.text.clear();
        press(&mut state, Vec::new());
        state.add(2, "/w".into(), Ok(hits("a.ts", 1..5)));
        assert_eq!((state.total, state.status().as_str()), (0, ""));
    }

    #[test]
    fn results_are_walked_in_order() {
        let mut state = SearchTabState::default();
        state.start(1);
        state.add(1, "/w/b".into(), Ok(hits("z.ts", 1..3)));
        let step = |state: &mut SearchTabState, forward| {
            let hit = state.step(forward)?;
            Some(format!("{}:{}", hit.file.full_path().display(), hit.line))
        };
        assert_eq!(step(&mut state, true).as_deref(), Some("/w/b/z.ts:1"));
        // Results that arrive before it do not move the chosen one.
        state.add(1, "/w/a".into(), Ok(hits("y.ts", 7..8)));
        assert_eq!(step(&mut state, true).as_deref(), Some("/w/b/z.ts:2"));
        assert_eq!(step(&mut state, true), None);
        assert_eq!(step(&mut state, false).as_deref(), Some("/w/b/z.ts:1"));
        assert_eq!(step(&mut state, false).as_deref(), Some("/w/a/y.ts:7"));
        assert_eq!(step(&mut state, false), None);
        assert_eq!(step(&mut state, true).as_deref(), Some("/w/b/z.ts:1"));
    }
}
