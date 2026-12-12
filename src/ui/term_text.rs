//! Text taken out of, or put into, the agent terminal: mouse selections, links in
//! the output, and file paths handed to the agent.

use std::path::PathBuf;

/// A cell on the visible screen, as (row, col).
pub type Cell = (u16, u16);

/// Cells between where the drag started and where the pointer is, both included.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Selection {
    pub anchor: Cell,
    pub head: Cell,
}

impl Selection {
    pub fn ordered(self) -> (Cell, Cell) {
        if self.anchor <= self.head {
            (self.anchor, self.head)
        } else {
            (self.head, self.anchor)
        }
    }

    pub fn contains(self, cell: Cell) -> bool {
        let (start, end) = self.ordered();
        start <= cell && cell <= end
    }

    pub fn is_empty(self) -> bool {
        self.anchor == self.head
    }
}

/// The link under `col` in `line`, where each char of `line` is one terminal column.
pub fn url_at(line: &[char], col: usize) -> Option<String> {
    let text: String = line.iter().collect();
    let mut from = 0;
    while let Some(found) = find_scheme(&text[from..]) {
        let start = from + found;
        let end = url_end(&text, start);
        let (start_col, end_col) = (text[..start].chars().count(), text[..end].chars().count());
        if (start_col..end_col).contains(&col) {
            return Some(text[start..end].to_owned());
        }
        from = end.max(start + 1);
    }
    None
}

fn find_scheme(text: &str) -> Option<usize> {
    // Only web links: a file:// link in agent output could launch a local script.
    ["https://", "http://"]
        .iter()
        .filter_map(|scheme| text.find(scheme))
        .min()
}

/// URLs stop at whitespace or anything outside printable ASCII (box drawing around
/// them, for one), and drop the punctuation a sentence puts after them.
fn url_end(text: &str, start: usize) -> usize {
    let rest = &text[start..];
    let len = rest
        .find(|c: char| !c.is_ascii_graphic() || matches!(c, '<' | '>' | '"' | '`'))
        .unwrap_or(rest.len());
    let mut url = &rest[..len];
    loop {
        let trimmed = url.trim_end_matches(['.', ',', ';', ':', '!', '?', '\'']);
        let trimmed = trim_unbalanced(trimmed, '(', ')');
        let trimmed = trim_unbalanced(trimmed, '[', ']');
        if trimmed.len() == url.len() {
            break;
        }
        url = trimmed;
    }
    start + url.len()
}

fn trim_unbalanced(url: &str, open: char, close: char) -> &str {
    if url.ends_with(close) && url.matches(close).count() > url.matches(open).count() {
        &url[..url.len() - close.len_utf8()]
    } else {
        url
    }
}

/// Paths as a terminal pastes dropped files: backslash-escaped, space separated.
/// Claude Code attaches every image path it finds in a paste like this.
pub fn paths_text(paths: &[PathBuf]) -> String {
    let mut text = String::new();
    for path in paths {
        for c in path.to_string_lossy().chars().filter(|c| !c.is_control()) {
            if c.is_whitespace() || "\\'\"()[]{}<>&;|$`!*?#~".contains(c) {
                text.push('\\');
            }
            text.push(c);
        }
        text.push(' ');
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(line: &str, col: usize) -> Option<String> {
        url_at(&line.chars().collect::<Vec<_>>(), col)
    }

    #[test]
    fn url_under_the_column_without_trailing_punctuation() {
        let line = "see https://example.com/a?b=1. ok";
        assert_eq!(at(line, 4).as_deref(), Some("https://example.com/a?b=1"));
        assert_eq!(at(line, 28).as_deref(), Some("https://example.com/a?b=1"));
        assert_eq!(at(line, 29), None, "the period is not part of it");
        assert_eq!(at(line, 2), None);
    }

    #[test]
    fn url_keeps_balanced_parens_and_stops_at_box_drawing() {
        assert_eq!(
            at("(https://en.wikipedia.org/wiki/Rust_(lang))", 3).as_deref(),
            Some("https://en.wikipedia.org/wiki/Rust_(lang)")
        );
        assert_eq!(
            at("│ http://localhost:3000│", 5).as_deref(),
            Some("http://localhost:3000")
        );
    }

    #[test]
    fn second_url_on_the_line() {
        let line = "http://a.io and http://b.io";
        assert_eq!(at(line, 20).as_deref(), Some("http://b.io"));
    }

    #[test]
    fn paths_are_escaped_like_a_dropped_file() {
        let paths = [
            PathBuf::from("/home/u/Captura de pantalla (1).png"),
            PathBuf::from("/tmp/a.png"),
        ];
        assert_eq!(
            paths_text(&paths),
            "/home/u/Captura\\ de\\ pantalla\\ \\(1\\).png /tmp/a.png "
        );
    }
}
