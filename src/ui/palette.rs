//! The box of Ctrl+P: any file by name, and a line of it.

use std::cmp::Reverse;
use std::sync::Arc;
use std::thread;

use egui::{
    Align, Align2, Context, CornerRadius, Frame, Id, Key, Label, Margin, Modal, Modifiers,
    RichText, ScrollArea, TextEdit, Ui, vec2,
};

use crate::git::files::FoundFile;
use crate::theme;
use crate::ui::{UiCommand, clickable_row};

const MAX_RESULTS: usize = 50;

#[derive(Debug, Clone, Default)]
pub struct PaletteState {
    query: String,
    /// None until the first list arrives.
    files: Option<Arc<Vec<FoundFile>>>,
    /// The ones with a tab, shown while nothing is typed.
    open: Vec<FoundFile>,
    results: Vec<FoundFile>,
    selected: usize,
    scroll_to_selected: bool,
}

impl PaletteState {
    pub fn new(query: &str, files: Option<Arc<Vec<FoundFile>>>, open: Vec<FoundFile>) -> Self {
        let mut state = Self {
            query: query.to_owned(),
            files,
            open,
            ..Self::default()
        };
        state.search();
        state
    }

    pub fn set_files(&mut self, files: Arc<Vec<FoundFile>>) {
        self.files = Some(files);
        let selected = self.results.get(self.selected).cloned();
        self.search();
        // The new list may add files above the chosen one.
        let same = self
            .results
            .iter()
            .position(|f| Some(f) == selected.as_ref());
        self.selected = same.unwrap_or(0);
    }

    fn search(&mut self) {
        self.selected = 0;
        let (name, line) = split_line(&self.query);
        self.results = if !name.trim().is_empty() {
            let files = self.files.as_deref().map_or(&[][..], Vec::as_slice);
            best_matches(name, files, MAX_RESULTS)
                .into_iter()
                .map(|i| files[i].clone())
                .collect()
        } else if line.is_none() && self.query != ":" {
            self.open.clone()
        } else {
            Vec::new()
        };
    }

    fn step(&mut self, forward: bool) {
        let total = self.results.len();
        if total > 0 {
            let step = if forward { 1 } else { total - 1 };
            self.selected = (self.selected + step) % total;
            self.scroll_to_selected = true;
        }
    }

    /// What choosing the result at `idx` does; a line without a name needs no result.
    fn choose(&self, idx: usize, other_side: bool) -> Option<UiCommand> {
        let (name, line) = split_line(&self.query);
        if let (true, Some(line)) = (name.trim().is_empty(), line) {
            return Some(UiCommand::GoToLine(line));
        }
        Some(UiCommand::OpenFound {
            file: self.results.get(idx)?.clone(),
            line,
            other_side,
        })
    }

    fn hint(&self) -> Option<String> {
        if !self.results.is_empty() {
            return None;
        }
        let (name, line) = split_line(&self.query);
        Some(match line {
            _ if !name.trim().is_empty() && self.files.is_none() => "Listing files…".to_owned(),
            _ if !name.trim().is_empty() => "No files match".to_owned(),
            Some(line) => format!("Go to line {line} of the open file"),
            None if self.query == ":" => "Type a line number".to_owned(),
            None => "Type part of a file name; add :120 to go to a line".to_owned(),
        })
    }
}

/// True once it has to close.
pub fn show_palette(
    ctx: &Context,
    state: &mut PaletteState,
    commands: &mut Vec<UiCommand>,
) -> bool {
    // Taken before the field sees them: it would move its cursor or let go of the keyboard.
    let (up, down, enter) = ctx.input_mut(|i| {
        let up = i.consume_key(Modifiers::NONE, Key::ArrowUp);
        let down = i.consume_key(Modifiers::NONE, Key::ArrowDown);
        let enter = if i.consume_key(Modifiers::COMMAND, Key::Enter) {
            Some(true)
        } else {
            i.consume_key(Modifiers::NONE, Key::Enter).then_some(false)
        };
        (up, down, enter)
    });

    let mut chosen = None;
    let id = Id::unique("palette");
    let area = Modal::default_area(id).anchor(Align2::CENTER_TOP, vec2(0.0, 80.0));
    let resp = Modal::new(id).area(area).show(ctx, |ui| {
        ui.set_width((ctx.content_rect().width() - 60.0).min(620.0));
        let field = ui.add(
            TextEdit::singleline(&mut state.query)
                .id(id.with("query"))
                .desired_width(f32::INFINITY)
                .hint_text("File name"),
        );
        field.request_focus();
        if field.changed() {
            state.search();
        }
        if up || down {
            state.step(down);
        }
        ui.add_space(6.0);
        if let Some(hint) = state.hint() {
            ui.label(RichText::new(hint).small().color(theme::TEXT_MUTED));
        }
        chosen = show_results(ui, state);
    });

    let other_side = enter.unwrap_or_else(|| ctx.input(|i| i.modifiers.command));
    let choice = chosen.or(enter.map(|_| state.selected));
    let command = choice.and_then(|idx| state.choose(idx, other_side));
    let close = command.is_some()
        || resp.backdrop_response.clicked()
        || ctx.input(|i| i.key_pressed(Key::Escape));
    commands.extend(command);
    close
}

/// The result that was clicked.
fn show_results(ui: &mut Ui, state: &mut PaletteState) -> Option<usize> {
    let mut clicked = None;
    let scroll = std::mem::take(&mut state.scroll_to_selected);
    ScrollArea::vertical().max_height(380.0).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        for (idx, file) in state.results.iter().enumerate() {
            let selected = idx == state.selected;
            let fill = if selected {
                theme::BG_SELECTION
            } else {
                egui::Color32::TRANSPARENT
            };
            let row = Frame::NONE
                .fill(fill)
                .corner_radius(CornerRadius::same(3))
                .inner_margin(Margin::symmetric(6, 3))
                .show(ui, |ui| {
                    clickable_row(ui, |ui| {
                        ui.set_width(ui.available_width());
                        let (folder, name) = file.path.rsplit_once('/').unwrap_or(("", &file.path));
                        ui.label(RichText::new(name).color(theme::TEXT_BRIGHT));
                        let place = match folder {
                            "" => root_name(file).into_owned(),
                            folder => format!("{} · {folder}", root_name(file)),
                        };
                        let place = RichText::new(place).small().color(theme::TEXT_MUTED);
                        ui.add(Label::new(place).truncate());
                    })
                });
            if row.inner.clicked() {
                clicked = Some(idx);
            }
            if selected && scroll {
                row.response.scroll_to_me(None::<Align>);
            }
        }
    });
    clicked
}

fn root_name(file: &FoundFile) -> std::borrow::Cow<'_, str> {
    file.root.file_name().unwrap_or_default().to_string_lossy()
}

/// `page:120` is a name and a line.
fn split_line(query: &str) -> (&str, Option<usize>) {
    match query.rsplit_once(':') {
        Some((name, "")) => (name, None),
        Some((name, line)) => match line.parse() {
            Ok(line) => (name, Some(line)),
            Err(_) => (query, None),
        },
        None => (query, None),
    }
}

/// How well `path` matches: every word of `query` has to be in it, letters may be
/// skipped, and the name weighs more than the folders.
fn score(query: &str, path: &str) -> Option<i32> {
    let path: Vec<char> = path.chars().collect();
    let name_start = path.iter().rposition(|&c| c == '/').map_or(0, |i| i + 1);
    query
        .split_whitespace()
        .map(|word| {
            let word: Vec<char> = word.chars().map(lower).collect();
            let anywhere = best_points(&word, &path, 1)?;
            let in_name = best_points(&word, &path[name_start..], 2);
            Some(anywhere.max(in_name.unwrap_or(0)))
        })
        .sum()
}

fn lower(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

/// `weight` counts only for a word found whole: loose letters turn up in any long name.
fn best_points(word: &[char], text: &[char], weight: i32) -> Option<i32> {
    let first = word.first()?;
    (0..text.len())
        .filter(|&start| lower(text[start]) == *first)
        .filter_map(|start| points_from(word, text, start, weight))
        .max()
}

/// Letters in a row, and those that begin or end a word, are worth more. The further
/// apart they are, the less they are worth.
fn points_from(word: &[char], text: &[char], start: usize, weight: i32) -> Option<i32> {
    let mut points = 0;
    let mut at = start;
    for (i, &letter) in word.iter().enumerate() {
        let skipped = text[at..].iter().position(|&c| lower(c) == letter)?;
        at += skipped;
        let begins_word = at == 0
            || !text[at - 1].is_alphanumeric()
            || (text[at].is_uppercase() && text[at - 1].is_lowercase());
        points += 1;
        if i > 0 && skipped == 0 {
            points += 3;
        }
        if begins_word {
            points += 3;
        }
        at += 1;
    }
    if text.get(at).is_none_or(|c| !c.is_alphanumeric()) {
        points += 3;
    }
    let skipped = (at - start - word.len()) as i32;
    Some(if skipped == 0 {
        (points + 12) * weight
    } else {
        (points - skipped).max(1)
    })
}

/// The files that match best, as positions in `files`. The name of the repository counts
/// as one more folder.
fn best_matches(query: &str, files: &[FoundFile], limit: usize) -> Vec<usize> {
    let rank = |i: usize| {
        let file = &files[i];
        let path = format!("{}/{}", root_name(file), file.path);
        Some((Reverse(score(query, &path)?), file.path.len(), i))
    };
    // Tens of thousands of files on every key: one thread alone is felt while typing.
    let part = files.len().div_ceil(4).max(1);
    let mut found: Vec<(Reverse<i32>, usize, usize)> = thread::scope(|scope| {
        let parts: Vec<_> = (0..files.len())
            .step_by(part)
            .map(|from| from..(from + part).min(files.len()))
            .map(|part| scope.spawn(move || part.filter_map(rank).collect::<Vec<_>>()))
            .collect();
        parts
            .into_iter()
            .flat_map(|part| part.join().expect("matching panicked"))
            .collect()
    });
    found.sort_unstable();
    found.into_iter().take(limit).map(|(_, _, i)| i).collect()
}

#[cfg(test)]
mod tests {
    use egui::Event;

    use super::*;

    #[test]
    fn a_line_can_follow_the_name() {
        assert_eq!(split_line("page:120"), ("page", Some(120)));
        assert_eq!(split_line(":12"), ("", Some(12)));
        assert_eq!(split_line("page:"), ("page", None));
        assert_eq!(split_line("a:b"), ("a:b", None));
    }

    #[test]
    fn the_box_is_used_from_the_keyboard() {
        let file = |path: &str| FoundFile {
            root: "/w/shop".into(),
            path: path.to_owned(),
        };
        let files = Arc::new(vec![file("a/cart.ts"), file("b/cart.ts"), file("page.tsx")]);
        let run = |query: &str, frames: Vec<Vec<Event>>| {
            let ctx = Context::default();
            let mut state = PaletteState::new(query, None, vec![file("open.rs")]);
            state.set_files(Arc::clone(&files));
            let mut commands = Vec::new();
            for events in [vec![Vec::new()], frames].concat() {
                let input = egui::RawInput {
                    events,
                    ..Default::default()
                };
                let mut output = ctx.run_ui(input, |ui| {
                    show_palette(ui.ctx(), &mut state, &mut commands);
                });
                output.textures_delta.clear();
            }
            match commands.as_slice() {
                [
                    UiCommand::OpenFound {
                        file,
                        line,
                        other_side,
                    },
                ] => format!("{} {line:?} {other_side}", file.path),
                [UiCommand::GoToLine(line)] => format!("line {line}"),
                other => format!("{other:?}"),
            }
        };
        let press = |key, modifiers| Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        };
        let enter = || press(Key::Enter, Modifiers::NONE);
        let down = || press(Key::ArrowDown, Modifiers::NONE);
        let typed = |text: &str| Event::Text(text.to_owned());

        assert_eq!(run("", vec![vec![enter()]]), "open.rs None false");
        let in_one_frame = vec![vec![typed("page:7"), enter()]];
        assert_eq!(run("", in_one_frame), "page.tsx Some(7) false");
        let other_side = press(Key::Enter, Modifiers::COMMAND);
        let second = vec![vec![typed("cart")], vec![down()], vec![other_side]];
        assert_eq!(run("", second), "b/cart.ts None true");
        assert_eq!(run(":", vec![vec![typed("12"), enter()]]), "line 12");
        assert_eq!(run("", vec![vec![typed("zzz"), enter()]]), "[]");
    }

    #[test]
    fn the_best_file_goes_first() {
        let found = |query: &str, paths: &[&str]| -> Vec<String> {
            let file = |path: &&str| FoundFile {
                root: "/w/shop".into(),
                path: (*path).to_owned(),
            };
            let files: Vec<FoundFile> = paths.iter().map(file).collect();
            let best = best_matches(query, &files, 2).into_iter();
            best.map(|i| files[i].path.clone()).collect()
        };
        let paths = ["pages/util.ts", "app/page.tsx", "zeta.ts"];
        assert_eq!(found("page", &paths), ["app/page.tsx", "pages/util.ts"]);
        assert_eq!(found("PAGE.TSX", &paths), ["app/page.tsx"]);
        let same_name = ["a/b/index.ts", "a/index.ts", "index.ts"];
        assert_eq!(found("index", &same_name), ["index.ts", "a/index.ts"]);
        let scattered = ["src/chunkPager.ts", "checkout/page.tsx"];
        assert_eq!(found("chkpg", &scattered).len(), 2);
        assert_eq!(found("pager", &scattered), ["src/chunkPager.ts"]);
        let far_apart = ["ceibal/language/km_KH/km.jpg", "app/checkout/page.tsx"];
        assert_eq!(found("chkpg", &far_apart)[0], "app/checkout/page.tsx");
        assert_eq!(found("shop zeta", &paths), ["zeta.ts"], "the repo counts");
        assert!(found("zzz", &paths).is_empty());
        let loose_letters = ["src/checkout-payment-guards.suite.ts", "checkout/page.tsx"];
        assert_eq!(
            found("checkout page", &loose_letters)[0],
            "checkout/page.tsx"
        );

        let path = "checkout/page.tsx";
        assert!(score("checkout page", path).is_some());
        assert_eq!(score("checkout page", path), score("page checkout", path));
        assert_eq!(score("checkout zzz", path), None);
    }
}
