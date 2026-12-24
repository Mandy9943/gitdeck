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

/// A file path in the output, with the line its position names, if any.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathLink {
    pub text: String,
    pub line: Option<usize>,
}

/// File paths that could be the one under `col` in `line`, longest first. Unescaped
/// spaces make the end ambiguous, so the caller keeps the first one that exists on disk.
pub fn path_candidates_at(line: &[char], col: usize) -> Vec<PathLink> {
    let mut found = Vec::new();
    for start in 0..=col.min(line.len().saturating_sub(1)) {
        if start > 0 && !opens_path(line[start - 1]) {
            continue;
        }
        let absolute =
            line[start] == '/' || (line[start] == '~' && line.get(start + 1) == Some(&'/'));
        // Any word could start a relative path, so its spaces have to be escaped.
        let max_spaces = if absolute { MAX_PATH_SPACES } else { 0 };
        for (link, end_col) in path_ends(line, start, max_spaces) {
            // `src` or `test` in a sentence are words, even if such a folder exists.
            let is_path = absolute || link.text.contains(['/', '.']);
            if is_path && col < end_col {
                found.push(link);
            }
        }
    }
    found.sort_by_key(|link| std::cmp::Reverse(link.text.chars().count()));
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
fn path_ends(line: &[char], start: usize, max_spaces: usize) -> Vec<(PathLink, usize)> {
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
                if spaces < max_spaces
                    && !matches!(text.as_str(), "/" | "~/")
                    && line.get(i + 1).is_some_and(|&c| in_path(c))
                    && split_position(url_end_trim(&text)).0 == text =>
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
/// after a path. Its position stays part of the link.
fn push_end(ends: &mut Vec<(PathLink, usize)>, text: &str, end: usize) {
    let trimmed = url_end_trim(text);
    let (path, line) = split_position(trimmed);
    if path.len() > 1 && path != "~/" {
        let dropped = text[trimmed.len()..].chars().count();
        let link = PathLink {
            text: path.to_owned(),
            line,
        };
        ends.push((link, end - dropped));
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

/// Takes `:12`, `:12:5`, `:12-20`, `#L12` or `#L12-L20` off the end of a path, and
/// returns the first line it names.
fn split_position(text: &str) -> (&str, Option<usize>) {
    if let Some((path, lines)) = text.rsplit_once("#L")
        && let Some(line) = first_line(&lines.replace('L', ""))
    {
        return (path, Some(line));
    }
    let mut path = text;
    let mut line = None;
    for _ in 0..2 {
        let Some((head, tail)) = path.rsplit_once(':') else {
            break;
        };
        let Some(number) = first_line(tail) else {
            break;
        };
        path = head;
        line = Some(number);
    }
    (path, line)
}

/// `12` or `12-20`.
fn first_line(text: &str) -> Option<usize> {
    let (first, last) = text.split_once('-').unwrap_or((text, text));
    last.parse::<usize>().ok()?;
    first.parse().ok()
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
            .into_iter()
            .map(|link| link.text)
            .collect()
    }

    /// The longest candidate under `col`, as `path` or `path@line`.
    fn link(line: &str, col: usize) -> String {
        let links = path_candidates_at(&line.chars().collect::<Vec<_>>(), col);
        links.first().map_or(String::new(), |link| match link.line {
            Some(n) => format!("{}@{n}", link.text),
            None => link.text.clone(),
        })
    }

    #[test]
    fn relative_paths_and_their_line_are_found() {
        assert_eq!(link("src/a.rs", 2), "src/a.rs");
        assert_eq!(link("in ./a.rs now", 4), "./a.rs");
        assert_eq!(link("../b/c.rs:12", 0), "../b/c.rs@12");
        assert_eq!(link("src/a.rs:12:5", 2), "src/a.rs@12");
        assert_eq!(link("src/a.rs:12-20", 2), "src/a.rs@12");
        assert_eq!(link("src/a.rs#L12", 2), "src/a.rs@12");
        assert_eq!(link("src/a.rs#L12-L20", 2), "src/a.rs@12");
        assert_eq!(link("see src/a.rs:12.", 6), "src/a.rs@12");
        assert_eq!(link("/w/a.rs:7", 2), "/w/a.rs@7");
        assert_eq!(link("main.rs", 2), "main.rs");
        assert_eq!(link("src/a.rs:12", 10), "src/a.rs@12", "on the number too");
        let wrapped: Vec<char> = "(src/a.rs:12)".chars().collect();
        assert!(path_candidates_at(&wrapped, 3).contains(&PathLink {
            text: "src/a.rs".to_owned(),
            line: Some(12),
        }));
        assert_eq!(
            paths("Update(src/a.rs)", 9),
            ["Update(src/a.rs)", "src/a.rs"],
            "folders such as app/(group) are real"
        );
        assert_eq!(link("run test and src now", 5), "");
        assert_eq!(link("src/a.rs and more.rs", 2), "src/a.rs", "no spaces");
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
        assert_eq!(paths("Read(/a/b.rs)", 7), ["Read(/a/b.rs)", "/a/b.rs"]);
        assert_eq!(paths("/a/my\\ shot.png ", 3), ["/a/my shot.png"]);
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
