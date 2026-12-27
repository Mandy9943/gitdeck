//! Searches text in the files on disk with `git grep`, which skips ignored and binary ones.

use std::ops::Range;
use std::path::Path;

use super::runner::run_git_search;

/// Lines a search keeps in total; more than that is not read by anyone.
pub const MAX_HITS: usize = 2000;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SearchQuery {
    pub text: String,
    pub match_case: bool,
    pub whole_word: bool,
    pub regex: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchHit {
    pub path: String,
    /// From 1.
    pub line: usize,
    /// The line without its indentation, cut when it is very long.
    pub text: String,
    /// Bytes of `text`.
    pub matches: Vec<Range<usize>>,
}

/// Longest line shown, in characters. Generated files have lines of megabytes.
const MAX_LINE: usize = 250;
/// How much of a cut line is shown before its first match.
const BEFORE_MATCH: usize = 60;
/// One more is asked for, to tell when a file has more.
pub const MAX_HITS_PER_FILE: usize = 200;
/// How many files fit in the arguments of one call.
const FILES_PER_CALL: usize = 1000;

/// The colors are how git tells where the matches are; only those are left on.
const MATCH_START: &str = "\x1b[31m";
const MATCH_END: &str = "\x1b[m";
const COLORS: &[&str] = &[
    "color.grep.match=red",
    "color.grep.matchContext=red",
    "color.grep.matchSelected=red",
    "color.grep.context=normal",
    "color.grep.selected=normal",
    "color.grep.filename=normal",
    "color.grep.function=normal",
    "color.grep.lineNumber=normal",
    "color.grep.column=normal",
    "color.grep.separator=normal",
];

/// Searches the files of a repository, new ones included. Stops a little past `MAX_HITS`.
pub fn search_repo(repo: &Path, query: &SearchQuery) -> Result<Vec<SearchHit>, String> {
    search(repo, &["--untracked"], query, &[])
}

/// Searches `files`, relative to a `root` that is not a repository.
pub fn search_files(
    root: &Path,
    files: &[String],
    query: &SearchQuery,
) -> Result<Vec<SearchHit>, String> {
    let mut hits = Vec::new();
    for files in files.chunks(FILES_PER_CALL) {
        hits.extend(search(root, &["--no-index"], query, files)?);
    }
    Ok(hits)
}

fn search(
    root: &Path,
    scope: &[&str],
    query: &SearchQuery,
    files: &[String],
) -> Result<Vec<SearchHit>, String> {
    if query.text.is_empty() {
        return Ok(Vec::new());
    }
    let mut args = Vec::new();
    for color in COLORS {
        args.extend(["-c", color]);
    }
    // File names may have the characters of a pattern, like `[id].tsx`.
    args.extend(["--literal-pathspecs", "grep", "-nIz", "--color=always"]);
    let per_file = (MAX_HITS_PER_FILE + 1).to_string();
    args.extend(["--no-column", "--no-recurse-submodules", "-m", &per_file]);
    args.extend(scope);
    args.push(if query.regex { "-E" } else { "-F" });
    if !query.match_case {
        args.push("-i");
    }
    if query.whole_word {
        args.push("-w");
    }
    args.extend(["-e", &query.text, "--"]);
    args.extend(files.iter().map(String::as_str));

    let output = run_git_search(root, &args)?;
    Ok(output
        .split(|&b| b == b'\n')
        .filter_map(parse_hit)
        .take(MAX_HITS + 1)
        .collect())
}

/// `path\0line\0text`, with colors around each match.
fn parse_hit(line: &[u8]) -> Option<SearchHit> {
    let mut parts = line.splitn(3, |&b| b == 0);
    let path = std::str::from_utf8(parts.next()?).ok()?.to_owned();
    let number = std::str::from_utf8(parts.next()?).ok()?.parse().ok()?;
    let colored = String::from_utf8_lossy(parts.next()?);

    let mut text = String::new();
    let mut matches = Vec::new();
    let mut pieces = colored.split(MATCH_START);
    text.push_str(pieces.next()?);
    for piece in pieces {
        let (matched, after) = piece.split_once(MATCH_END).unwrap_or((piece, ""));
        matches.push(text.len()..text.len() + matched.len());
        text.push_str(matched);
        text.push_str(after);
    }
    let (text, matches) = shorten(text.trim_end_matches('\r'), &matches);
    Some(SearchHit {
        path,
        line: number,
        text,
        matches,
    })
}

/// Leaves out the indentation, and what does not fit around the first match.
fn shorten(text: &str, matches: &[Range<usize>]) -> (String, Vec<Range<usize>>) {
    let first = matches.first().map_or(text.len(), |m| m.start);
    let mut start = (text.len() - text.trim_start().len()).min(first);
    if text[start..].chars().nth(MAX_LINE).is_some() {
        let before = text[start..first].char_indices().rev();
        start += before.take(BEFORE_MATCH).last().map_or(0, |(i, _)| i);
    }
    let shown = &text[start..];
    let end = shown
        .char_indices()
        .nth(MAX_LINE)
        .map_or(shown.len(), |(i, _)| i);
    let matches = matches
        .iter()
        .map(|m| m.start.saturating_sub(start).min(end)..m.end.saturating_sub(start).min(end))
        .filter(|m| !m.is_empty())
        .collect();
    (shown[..end].to_owned(), matches)
}
