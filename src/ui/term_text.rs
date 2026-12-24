//! Text taken out of, or put into, the agent terminal: mouse selections, links in
//! the output (web links and file paths), and file paths handed to the agent.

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

/// How many spaces a path under the pointer may span: agents print paths such as
/// `Captura de pantalla.png` without escaping them.
const MAX_PATH_SPACES: usize = 8;

/// Absolute (or `~/`) file paths that could be the one under `col` in `line`, longest
/// first. Unescaped spaces make the end ambiguous, so the caller keeps the first one
/// that exists on disk.
pub fn path_candidates_at(line: &[char], col: usize) -> Vec<String> {
    let mut found = Vec::new();
    for start in 0..=col.min(line.len().saturating_sub(1)) {
        let starts_path =
            line[start] == '/' || (line[start] == '~' && line.get(start + 1) == Some(&'/'));
        let after_break = start == 0 || opens_path(line[start - 1]);
        if !(starts_path && after_break) {
            continue;
        }
        for (text, end_col) in path_ends(line, start) {
            if col < end_col {
                found.push(text);
            }
        }
    }
    found.sort_by_key(|text| std::cmp::Reverse(text.chars().count()));
    found.dedup();
    found
}

/// What may come right before a path: a word break, or the punctuation agents wrap
/// paths in (`Read(/a)`, `"/a"`, `@/a`, `file=/a`).
fn opens_path(c: char) -> bool {
    c.is_whitespace() || "([{\"'`<=:@,".contains(c)
}

/// Box drawing and quotes end a path, as do control characters and whitespace.
fn in_path(c: char) -> bool {
    !c.is_whitespace()
        && !c.is_control()
        && !matches!(c, '"' | '\'' | '`' | '<' | '>' | '|')
        && !('\u{2500}'..='\u{259F}').contains(&c)
}

/// Each place the path starting at `start` could end, as the unescaped text and the
/// column after its last char. A backslash escapes the next char, as in a paste.
fn path_ends(line: &[char], start: usize) -> Vec<(String, usize)> {
    let mut ends = Vec::new();
    let mut text = String::new();
    let mut spaces = 0;
    let mut i = start;
    loop {
        match line.get(i) {
            Some('\\') if line.get(i + 1).is_some_and(|c| !c.is_control()) => {
                text.push(line[i + 1]);
                i += 2;
            }
            Some(&c) if in_path(c) => {
                text.push(c);
                i += 1;
            }
            // A space after `shot.png.` or `a.rs:12` ends a sentence, not a name.
            Some(' ')
                if spaces < MAX_PATH_SPACES
                    && !matches!(text.as_str(), "/" | "~/")
                    && line.get(i + 1).is_some_and(|&c| in_path(c))
                    && trim_line_suffix(url_end_trim(&text)) == text =>
            {
                push_end(&mut ends, &text, i);
                text.push(' ');
                spaces += 1;
                i += 1;
            }
            _ => {
                push_end(&mut ends, &text, i);
                return ends;
            }
        }
    }
}

/// Records `text`, ending at column `end`, without the punctuation a sentence puts
/// after a path or a `:line:col` suffix.
fn push_end(ends: &mut Vec<(String, usize)>, text: &str, end: usize) {
    let trimmed = trim_line_suffix(url_end_trim(text));
    if trimmed.len() > 1 && trimmed != "~/" {
        let dropped = text[trimmed.len()..].chars().count();
        ends.push((trimmed.to_owned(), end - dropped));
    }
}

fn url_end_trim(text: &str) -> &str {
    let mut path = text;
    loop {
        let trimmed = path.trim_end_matches(['.', ',', ';', ':', '!', '?']);
        let trimmed = trim_unbalanced(trimmed, '(', ')');
        let trimmed = trim_unbalanced(trimmed, '[', ']');
        if trimmed.len() == path.len() {
            return path;
        }
        path = trimmed;
    }
}

/// `src/a.rs:12` and `src/a.rs:12:5` name `src/a.rs`.
fn trim_line_suffix(path: &str) -> &str {
    let mut out = path;
    for _ in 0..2 {
        match out.rsplit_once(':') {
            Some((head, num)) if !num.is_empty() && num.bytes().all(|b| b.is_ascii_digit()) => {
                out = head;
            }
            _ => break,
        }
    }
    out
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

    fn paths(line: &str, col: usize) -> Vec<String> {
        path_candidates_at(&line.chars().collect::<Vec<_>>(), col)
    }

    #[test]
    fn path_under_the_column_without_trailing_punctuation_or_line_number() {
        let line = "saved to /tmp/shot.png. See ~/src/a.rs:12:5 too";
        assert_eq!(paths(line, 10), ["/tmp/shot.png"]);
        assert_eq!(
            paths(line, 22),
            Vec::<String>::new(),
            "the period is not part of it"
        );
        assert_eq!(paths(line, 30), ["~/src/a.rs"]);
        assert_eq!(paths(line, 3), Vec::<String>::new());
    }

    #[test]
    fn path_with_spaces_offers_every_end_longest_first() {
        let line = "│ /home/u/Captura de pantalla.png │";
        assert_eq!(
            paths(line, 4),
            [
                "/home/u/Captura de pantalla.png",
                "/home/u/Captura de",
                "/home/u/Captura",
            ]
        );
        assert_eq!(
            paths(line, 19),
            ["/home/u/Captura de pantalla.png", "/home/u/Captura de"],
            "past the first space only the longer ends cover the column"
        );
    }

    #[test]
    fn path_inside_a_tool_call_and_an_escaped_paste() {
        assert_eq!(paths("Read(/a/b.rs)", 7), ["/a/b.rs"]);
        assert_eq!(paths("/a/my\\ shot.png ", 3), ["/a/my shot.png"]);
        assert_eq!(paths("not/a/path", 4), Vec::<String>::new());
        assert_eq!(paths("a / b", 2), Vec::<String>::new());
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
