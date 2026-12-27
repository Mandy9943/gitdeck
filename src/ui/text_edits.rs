//! What the editor's own keys do to the text. Positions are characters, like egui's, and
//! lines end in `\n`.

use std::ops::Range;
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edit {
    pub text: String,
    pub selection: Range<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Indent {
    Tabs,
    Spaces(usize),
}

impl Indent {
    /// The one the file already uses, or the usual one for its language.
    pub fn of(path: &str, text: &str) -> Self {
        let mut tabs = 0;
        let mut steps = [0usize; 9];
        let mut previous = 0;
        for line in text.lines() {
            let content = line.trim_start();
            // The ` * ` of a block comment is not a level.
            if content.is_empty() || content.starts_with('*') {
                continue;
            }
            if line.starts_with('\t') {
                tabs += 1;
                continue;
            }
            let spaces = line.len() - line.trim_start_matches(' ').len();
            if let Some(count) = spaces.checked_sub(previous).and_then(|s| steps.get_mut(s)) {
                *count += 1;
            }
            previous = spaces;
        }
        let used = (2..steps.len()).rev().max_by_key(|&step| steps[step]);
        let spaces = used.map_or(0, |step| steps[step]);
        if tabs > spaces {
            return Self::Tabs;
        }
        match used {
            Some(step) if spaces > 0 => Self::Spaces(step),
            _ => match language(path).as_str() {
                "go" | "makefile" | "mk" => Self::Tabs,
                "rs" | "py" => Self::Spaces(4),
                _ => Self::Spaces(2),
            },
        }
    }

    fn level(self) -> String {
        match self {
            Self::Tabs => "\t".to_owned(),
            Self::Spaces(n) => " ".repeat(n),
        }
    }

    /// How much of the end of `leading` goes away with one level less.
    fn last_level(self, leading: &str) -> usize {
        if leading.ends_with('\t') {
            return 1;
        }
        let spaces = leading.len() - leading.trim_end_matches(' ').len();
        let width = match self {
            Self::Tabs => 4,
            Self::Spaces(n) => n,
        };
        match spaces % width {
            0 => spaces.min(width),
            rest => rest,
        }
    }
}

/// The extension in lowercase, or the name of a file that has none. `.env.local` and
/// `Dockerfile.dev` go by their name too, but `env.ts` does not.
fn language(path: &str) -> String {
    let path = Path::new(path);
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let hidden = name.starts_with('.');
    let name = name.trim_start_matches('.').to_ascii_lowercase();
    let (first, last) = (name.split('.').next(), name.rsplit('.').next());
    match first {
        Some("env") if hidden => "env".to_owned(),
        Some(first @ ("dockerfile" | "makefile")) => first.to_owned(),
        _ => last.unwrap_or("").to_owned(),
    }
}

/// What goes before a commented line, and after it in the languages that need it.
fn comment_marks(path: &str) -> Option<(&'static str, &'static str)> {
    Some(match language(path).as_str() {
        "rs" | "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" | "mts" | "cts" | "java" | "kt"
        | "go" | "c" | "h" | "cc" | "cpp" | "hpp" | "cs" | "swift" | "dart" | "scala" | "php"
        | "scss" | "less" | "proto" | "gradle" | "groovy" | "jsonc" | "zig" | "prisma" => {
            ("//", "")
        }
        "py" | "sh" | "bash" | "zsh" | "fish" | "rb" | "yml" | "yaml" | "toml" | "conf" | "env"
        | "dockerfile" | "makefile" | "mk" | "pl" | "r" | "tf" | "ex" | "exs" | "nix"
        | "graphql" | "gitignore" | "dockerignore" | "gitattributes" | "editorconfig"
        | "properties" | "desktop" | "service" => ("#", ""),
        "sql" | "lua" | "hs" | "elm" => ("--", ""),
        "css" => ("/*", "*/"),
        "html" | "xml" | "svg" | "vue" | "svelte" | "astro" | "md" => ("<!--", "-->"),
        _ => return None,
    })
}

/// A replacement in the text; `at` and `remove` are bytes.
struct Change {
    at: usize,
    remove: usize,
    insert: String,
}

fn byte_at(text: &str, character: usize) -> usize {
    text.char_indices()
        .nth(character)
        .map_or(text.len(), |(byte, _)| byte)
}

fn byte_range(text: &str, characters: &Range<usize>) -> Range<usize> {
    let start = byte_at(text, characters.start);
    start..start + byte_at(&text[start..], characters.end - characters.start)
}

/// `selection` is in bytes of `text`.
fn edit(text: String, selection: Range<usize>) -> Edit {
    let start = text[..selection.start].chars().count();
    let end = start + text[selection].chars().count();
    Edit {
        text,
        selection: start..end,
    }
}

/// Applies `changes`, which come in order, and carries the selection along.
fn apply(text: &str, selection: Range<usize>, changes: &[Change]) -> Edit {
    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    for change in changes {
        out.push_str(&text[copied..change.at]);
        out.push_str(&change.insert);
        copied = change.at + change.remove;
    }
    out.push_str(&text[copied..]);

    let moved = |position: usize, before_inserted: bool| {
        let mut shift = 0isize;
        for change in changes {
            if change.at > position || (change.at == position && before_inserted) {
                break;
            }
            let removed = change.remove.min(position - change.at);
            shift += change.insert.len() as isize - removed as isize;
        }
        position.saturating_add_signed(shift)
    };
    // The start of a selection stays before what is inserted there, so it keeps
    // covering whole lines.
    let start = moved(selection.start, !selection.is_empty());
    let end = moved(selection.end, false);
    edit(out, start..end)
}

fn line_start(text: &str, position: usize) -> usize {
    text[..position].rfind('\n').map_or(0, |i| i + 1)
}

/// Where each line that the selection touches starts, with its text. A selection that
/// ends right at the start of a line does not touch it.
fn touched_lines<'a>(text: &'a str, selection: &Range<usize>) -> Vec<(usize, &'a str)> {
    let first = line_start(text, selection.start);
    let mut last = selection.end;
    if last > selection.start && text[..last].ends_with('\n') {
        last -= 1;
    }
    let end = text[last..].find('\n').map_or(text.len(), |i| last + i);
    let mut at = first;
    text[first..end]
        .split('\n')
        .map(|line| {
            let start = at;
            at += line.len() + 1;
            (start, line)
        })
        .collect()
}

fn leading(line: &str) -> &str {
    &line[..line.len() - line.trim_start_matches([' ', '\t']).len()]
}

pub fn indent(text: &str, selection: Range<usize>, unit: Indent) -> Edit {
    let selected = byte_range(text, &selection);
    if selected.is_empty() {
        let column = text[line_start(text, selected.start)..selected.start]
            .chars()
            .count();
        let insert = match unit {
            Indent::Tabs => unit.level(),
            Indent::Spaces(n) => " ".repeat(n - column % n),
        };
        let change = Change {
            at: selected.start,
            remove: 0,
            insert,
        };
        return apply(text, selected, &[change]);
    }
    let changes: Vec<Change> = touched_lines(text, &selected)
        .into_iter()
        .filter(|(_, line)| !line.trim().is_empty())
        .map(|(at, _)| Change {
            at,
            remove: 0,
            insert: unit.level(),
        })
        .collect();
    apply(text, selected, &changes)
}

pub fn unindent(text: &str, selection: Range<usize>, unit: Indent) -> Edit {
    let selected = byte_range(text, &selection);
    let changes: Vec<Change> = touched_lines(text, &selected)
        .into_iter()
        .map(|(at, line)| {
            let leading = leading(line);
            let remove = unit.last_level(leading);
            Change {
                at: at + leading.len() - remove,
                remove,
                insert: String::new(),
            }
        })
        .collect();
    apply(text, selected, &changes)
}

/// Puts `with` in place of every match, which start at bytes and come in order. Matches
/// are not searched again, so `with` may contain what was searched.
pub fn replace_matches(text: &str, matches: &[usize], needle_len: usize, with: &str) -> Edit {
    let changes: Vec<Change> = matches
        .iter()
        .map(|&at| Change {
            at,
            remove: needle_len,
            insert: with.to_owned(),
        })
        .collect();
    let end = matches.last().map_or(0, |at| at + needle_len);
    apply(text, end..end, &changes)
}

fn opens_block(before: &str, path: &str) -> Option<char> {
    let last = before.trim_end().chars().last()?;
    match last {
        '{' | '(' | '[' => Some(last),
        ':' if language(path) == "py" => Some(last),
        _ => None,
    }
}

/// A line break that keeps the indentation, and opens a block after its bracket.
pub fn new_line(text: &str, selection: Range<usize>, unit: Indent, path: &str) -> Edit {
    let selected = byte_range(text, &selection);
    let before = &text[line_start(text, selected.start)..selected.start];
    let outer = leading(before);
    let mut insert = format!("\n{outer}");
    let mut remove = selected.len();
    let mut after = String::new();
    if let Some(opening) = opens_block(before, path) {
        insert.push_str(&unit.level());
        let rest = text[selected.end..].trim_start_matches(' ');
        let closes = matches!(
            (opening, rest.chars().next()),
            ('{', Some('}')) | ('(', Some(')')) | ('[', Some(']'))
        );
        if closes {
            remove += text[selected.end..].len() - rest.len();
            after = format!("\n{outer}");
        }
    }
    let cursor = selected.start + insert.len();
    let mut out = text.to_owned();
    out.replace_range(selected.start..selected.start + remove, &(insert + &after));
    edit(out, cursor..cursor)
}

/// Typing a closing bracket on a line that is still blank takes it back one level. None
/// when it is just another character, or when the line was already taken back.
pub fn close_block(
    text: &str,
    selection: Range<usize>,
    unit: Indent,
    bracket: char,
) -> Option<Edit> {
    let selected = byte_range(text, &selection);
    let line = line_start(text, selected.start);
    let before = &text[line..selected.start];
    if !matches!(bracket, '}' | ')' | ']')
        || !selected.is_empty()
        || before.is_empty()
        || leading(before) != before
    {
        return None;
    }
    let previous = text[..line].lines().rev().find(|l| !l.trim().is_empty());
    let expected = previous.map_or(0, |previous| {
        let opened = previous.trim_end().ends_with(['{', '(', '[']);
        leading(previous).len() + if opened { unit.level().len() } else { 0 }
    });
    if before.len() < expected {
        return None;
    }
    let remove = unit.last_level(before);
    let change = Change {
        at: selected.start - remove,
        remove,
        insert: bracket.to_string(),
    };
    Some(apply(text, selected, &[change]))
}

/// Comments the lines that the selection touches, or uncomments them when all of them
/// already are. None when the language is unknown or has no comments.
pub fn toggle_comment(text: &str, selection: Range<usize>, path: &str) -> Option<Edit> {
    let (open, close) = comment_marks(path)?;
    let selected = byte_range(text, &selection);
    let lines: Vec<(usize, &str)> = touched_lines(text, &selected)
        .into_iter()
        .filter(|(_, line)| !line.trim().is_empty())
        .collect();
    let commented = |line: &str| {
        let content = line[leading(line).len()..].trim_end();
        content.starts_with(open) && content[open.len()..].ends_with(close)
    };
    let column = lines.iter().map(|(_, line)| leading(line).len()).min()?;
    let uncomment = lines.iter().all(|(_, line)| commented(line));

    let mut changes = Vec::new();
    for (at, line) in lines {
        let end = at + line.trim_end().len();
        if uncomment {
            let start = at + leading(line).len();
            let inside = &text[start + open.len()..end - close.len()];
            let space = usize::from(inside.starts_with(' '));
            changes.push(Change {
                at: start,
                remove: open.len() + space,
                insert: String::new(),
            });
            if !close.is_empty() {
                let space = usize::from(inside.len() > space && inside.ends_with(' '));
                changes.push(Change {
                    at: end - close.len() - space,
                    remove: close.len() + space,
                    insert: String::new(),
                });
            }
        } else {
            changes.push(Change {
                at: at + column,
                remove: 0,
                insert: format!("{open} "),
            });
            if !close.is_empty() {
                changes.push(Change {
                    at: end,
                    remove: 0,
                    insert: format!(" {close}"),
                });
            }
        }
    }
    Some(apply(text, selected, &changes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use Indent::{Spaces, Tabs};

    /// `text` with its selection between `[` and `]`, or its cursor at `|`.
    fn marked(edit: &Edit) -> String {
        let mut chars: Vec<char> = edit.text.chars().collect();
        if edit.selection.is_empty() {
            chars.insert(edit.selection.start, '|');
        } else {
            chars.insert(edit.selection.end, '»');
            chars.insert(edit.selection.start, '«');
        }
        chars.into_iter().collect()
    }

    /// The opposite of `marked`.
    fn at(marked: &str) -> (String, Range<usize>) {
        let position = |mark| marked.chars().position(|c| c == mark);
        let selection = match (position('«'), position('»'), position('|')) {
            (Some(start), Some(end), _) => start..end - 1,
            (_, _, Some(cursor)) => cursor..cursor,
            _ => panic!("no cursor in {marked:?}"),
        };
        (marked.replace(['«', '»', '|'], ""), selection)
    }

    fn check(from: &str, to: &str, run: impl Fn(&str, Range<usize>) -> Edit) {
        let (text, selection) = at(from);
        assert_eq!(marked(&run(&text, selection)), to, "from {from:?}");
    }

    #[test]
    fn tab_moves_the_selected_lines_and_deletes_nothing() {
        let tab = |text: &str, sel| indent(text, sel, Spaces(2));
        let back = |text: &str, sel| unindent(text, sel, Spaces(2));
        check("«a\nb»b\nc", "«  a\n  b»b\nc", tab);
        check("«  a\n  b»b\nc", "«a\nb»b\nc", back);
        check("one «two» x", "  one «two» x", tab);
        check("«a\n»b", "«  a\n»b", tab);
        check("«a\n\nb»", "«  a\n\n  b»", tab);
        check("«a»", "«\ta»", |text, sel| indent(text, sel, Tabs));
        check("«\ta»", "«a»", |text, sel| unindent(text, sel, Tabs));
    }

    #[test]
    fn tab_without_a_selection_goes_to_the_next_stop() {
        check("ab|c", "ab  |c", |text, sel| indent(text, sel, Spaces(4)));
        check("ab|c", "ab\t|c", |text, sel| indent(text, sel, Tabs));
        let back = |text: &str, sel| unindent(text, sel, Spaces(4));
        check("      a|", "    a|", back);
        check("  a|", "a|", back);
        check("a|", "a|", back);
        check(" |   a", "|a", back);
    }

    #[test]
    fn the_indent_is_the_one_the_file_uses() {
        assert_eq!(Indent::of("a.ts", "a {\n\tb\n}\n"), Tabs);
        assert_eq!(Indent::of("a.rs", "a {\n  b {\n    c\n  }\n}\n"), Spaces(2));
        assert_eq!(Indent::of("a.ts", "a {\n    b {\n        c\n"), Spaces(4));
        let commented = "/**\n * a\n * b\n * c\n */\nx {\n    y\n}\n";
        assert_eq!(Indent::of("a.ts", commented), Spaces(4));
        assert_eq!(Indent::of("a.go", "x"), Tabs);
        assert_eq!(Indent::of("sub/Makefile", ""), Tabs);
        assert_eq!(Indent::of("a.rs", ""), Spaces(4));
        assert_eq!(Indent::of("a.py", "x = 1\n"), Spaces(4));
        assert_eq!(Indent::of("a.ts", ""), Spaces(2));
    }

    #[test]
    fn enter_keeps_the_indent_and_opens_a_block() {
        let ts = |text: &str, sel| new_line(text, sel, Spaces(2), "a.ts");
        check("  foo|", "  foo\n  |", ts);
        check("  if x {|", "  if x {\n    |", ts);
        check("  f({|})", "  f({\n    |\n  })", ts);
        check("  [| ]", "  [\n    |\n  ]", ts);
        check("  a: {| b", "  a: {\n    | b", ts);
        check("  | foo", "  \n  | foo", ts);
        check("a «b» c", "a \n| c", ts);
        check("case 1:|", "case 1:\n|", ts);
        check("if x:|", "if x:\n    |", |text, sel| {
            new_line(text, sel, Spaces(4), "a.py")
        });
    }

    #[test]
    fn closing_a_block_goes_back_one_level() {
        let close = |from: &str| {
            let (text, selection) = at(from);
            close_block(&text, selection, Spaces(2), '}').map(|e| marked(&e))
        };
        assert_eq!(close("    |").as_deref(), Some("  }|"));
        assert_eq!(close("a {\n  b\n  |").as_deref(), Some("a {\n  b\n}|"));
        assert_eq!(close("  a {\n    |").as_deref(), Some("  a {\n  }|"));
        assert_eq!(close("  a|"), None, "there is something before it");
        assert_eq!(close("|"), None);
        let taken_back = "  a {\n    b\n  |";
        assert_eq!(close(taken_back), None, "it is where it belongs");
    }

    #[test]
    fn comments_are_toggled_on_every_selected_line() {
        let toggle = |path: &str, from: &str| {
            let (text, selection) = at(from);
            toggle_comment(&text, selection, path).map(|e| marked(&e))
        };
        let both_ways = |path: &str, plain: &str, commented: &str| {
            assert_eq!(toggle(path, plain).as_deref(), Some(commented));
            assert_eq!(toggle(path, commented).as_deref(), Some(plain));
        };
        both_ways("a.ts", "  a|", "  // a|");
        both_ways(
            "a.ts",
            "«  a {\n\n    b\n  }»",
            "«  // a {\n\n  //   b\n  // }»",
        );
        both_ways("a.py", "a|", "# a|");
        both_ways(".env.local", "A=1|", "# A=1|");
        both_ways("Dockerfile", "RUN a|", "# RUN a|");
        both_ways("Dockerfile.dev", "RUN a|", "# RUN a|");
        both_ways("src/env.ts", "a|", "// a|");
        both_ways("a.sql", "a|", "-- a|");
        both_ways("a.css", "  a|: b;", "  /* a|: b; */");
        both_ways("a.html", "<p>|</p>", "<!-- <p>|</p> -->");
        assert_eq!(toggle("a.ts", "//a|").as_deref(), Some("a|"));
        assert_eq!(
            toggle("a.ts", "«// a\nb»").as_deref(),
            Some("«// // a\n// b»"),
            "a mix is commented whole"
        );
        assert_eq!(toggle("a.json", "a|"), None);
        assert_eq!(toggle("a.ts", "  |"), None);
        both_ways("a.ts", "\u{3000}// a|", "// \u{3000}// a|");
    }

    #[test]
    fn replacing_changes_only_the_matches() {
        let replace = |text: &str, matches: &[usize], needle: &str, with: &str| {
            marked(&replace_matches(text, matches, needle.len(), with))
        };
        let text = "Uno uno ñ uno";
        assert_eq!(replace(text, &[0, 4, 11], "uno", "dos"), "dos dos ñ dos|");
        assert_eq!(replace(text, &[4], "uno", "ñandú"), "Uno ñandú| ñ uno");
        assert_eq!(replace("a a", &[0, 2], "a", "aa"), "aa aa|");
        assert_eq!(replace("a, b", &[1], ", ", ""), "a|b");
    }

    #[test]
    fn edits_count_characters() {
        let tab = |text: &str, sel| indent(text, sel, Spaces(2));
        check("ñ🙂\n«é\nü»x", "ñ🙂\n«  é\n  ü»x", tab);
        check("ñ|a", "ñ |a", tab);
        let enter = |text: &str, sel| new_line(text, sel, Spaces(2), "a.ts");
        check("ñ🙂 {|}", "ñ🙂 {\n  |\n}", enter);
        let (text, selection) = at("ñ\n  é🙂|");
        let commented = toggle_comment(&text, selection, "a.ts").unwrap();
        assert_eq!(marked(&commented), "ñ\n  // é🙂|");
    }
}
