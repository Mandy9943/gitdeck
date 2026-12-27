use std::path::Path;
use std::sync::{Arc, OnceLock};

use egui::text::{LayoutJob, TextFormat};
use egui::{Color32, FontId};
use two_face::re_exports::syntect::highlighting::{
    HighlightIterator, HighlightState, Highlighter as SyntectHighlighter, Theme,
};
use two_face::re_exports::syntect::parsing::{ParseState, ScopeStack, SyntaxReference, SyntaxSet};
use two_face::theme::{EmbeddedThemeName, extra as extra_themes};

use crate::git::InlineSpan;

const DEFAULT_FG: Color32 = Color32::from_rgb(0xD4, 0xD4, 0xD4);
const MAX_HIGHLIGHT_LINE_BYTES: usize = 6144;

struct Highlighter {
    syntax_set: SyntaxSet,
    theme: Theme,
}

static HIGHLIGHTER: OnceLock<Highlighter> = OnceLock::new();

fn get_highlighter() -> &'static Highlighter {
    HIGHLIGHTER.get_or_init(|| {
        let syntax_set = two_face::syntax::extra_no_newlines();
        let themes = extra_themes();
        let theme = themes.get(EmbeddedThemeName::OneHalfDark).clone();
        Highlighter { syntax_set, theme }
    })
}

fn find_syntax<'a>(ss: &'a SyntaxSet, path: &str) -> &'a SyntaxReference {
    let p = Path::new(path);
    let file_name = p.file_name().and_then(|s| s.to_str()).unwrap_or("");

    if let Some(syn) = ss.find_syntax_by_token(file_name) {
        return syn;
    }

    if let Some(ext) = p.extension().and_then(|e| e.to_str()) {
        if let Some(syn) = ss.find_syntax_by_extension(ext) {
            return syn;
        }
        let mapped = match ext.to_ascii_lowercase().as_str() {
            "mts" | "cts" => Some("ts"),
            "mjs" | "cjs" => Some("js"),
            "mdx" => Some("md"),
            "env" | "gitignore" | "gitattributes" | "dockerignore" => Some("sh"),
            "prisma" => Some("graphql"),
            _ => None,
        };
        if let Some(m) = mapped
            && let Some(syn) = ss.find_syntax_by_extension(m)
        {
            return syn;
        }
    }

    if (file_name.eq_ignore_ascii_case("Dockerfile") || file_name.starts_with("Dockerfile."))
        && let Some(syn) = ss.find_syntax_by_name("Dockerfile")
    {
        return syn;
    }
    if file_name.starts_with(".env")
        && let Some(syn) = ss.find_syntax_by_extension("sh")
    {
        return syn;
    }

    ss.find_syntax_plain_text()
}

pub fn highlight_lines(path: &str, text: &str) -> Vec<Vec<(Color32, String)>> {
    EditorHighlighter::for_text(path, text).colored_lines()
}

pub fn build_diff_line_job(
    highlighted_line: Option<&[(Color32, String)]>,
    spans: &[InlineSpan],
    font_size: f32,
    emph_bg: Color32,
) -> LayoutJob {
    let mut job = LayoutJob::default();
    job.wrap.max_width = f32::INFINITY;
    let font_id = FontId::monospace(font_size);

    let Some(tokens) = highlighted_line else {
        for span in spans {
            job.append(
                &span.text,
                0.0,
                TextFormat {
                    font_id: font_id.clone(),
                    color: DEFAULT_FG,
                    background: if span.emphasized {
                        emph_bg
                    } else {
                        Color32::TRANSPARENT
                    },
                    ..Default::default()
                },
            );
        }
        return job;
    };

    if tokens.is_empty() || spans.is_empty() {
        return job;
    }

    // Check that total byte lengths match before sweeping; if they diverge
    // (e.g. edge-case CR handling), fall back gracefully to token colors.
    let token_bytes: usize = tokens.iter().map(|(_, s)| s.len()).sum();
    let span_bytes: usize = spans.iter().map(|s| s.text.len()).sum();
    if token_bytes != span_bytes {
        for (color, text) in tokens {
            job.append(
                text,
                0.0,
                TextFormat {
                    font_id: font_id.clone(),
                    color: *color,
                    ..Default::default()
                },
            );
        }
        return job;
    }

    // Two-pointer sweep over byte slices of syntax tokens and diff emphasis spans.
    let mut t_idx = 0usize;
    let mut t_off = 0usize;
    let mut s_idx = 0usize;
    let mut s_off = 0usize;

    while t_idx < tokens.len() && s_idx < spans.len() {
        let (t_color, ref t_str) = tokens[t_idx];
        let s_str = &spans[s_idx].text;
        let s_emph = spans[s_idx].emphasized;

        let t_rem = t_str.len() - t_off;
        let s_rem = s_str.len() - s_off;

        if t_rem == 0 {
            t_idx += 1;
            t_off = 0;
            continue;
        }
        if s_rem == 0 {
            s_idx += 1;
            s_off = 0;
            continue;
        }

        let take = t_rem.min(s_rem);
        // Both strings represent the exact same UTF-8 line, so slicing at `take`
        // aligns on valid UTF-8 boundaries unless malformed; guard with `is_char_boundary`.
        if t_str.is_char_boundary(t_off) && t_str.is_char_boundary(t_off + take) {
            let slice = &t_str[t_off..t_off + take];
            job.append(
                slice,
                0.0,
                TextFormat {
                    font_id: font_id.clone(),
                    color: t_color,
                    background: if s_emph {
                        emph_bg
                    } else {
                        Color32::TRANSPARENT
                    },
                    ..Default::default()
                },
            );
        }

        t_off += take;
        s_off += take;
        if t_off == t_str.len() {
            t_idx += 1;
            t_off = 0;
        }
        if s_off == s_str.len() {
            s_idx += 1;
            s_off = 0;
        }
    }

    job
}

#[derive(Clone, Debug, PartialEq)]
struct LineState {
    parse: ParseState,
    highlight: HighlightState,
}

impl LineState {
    fn at_start(hl: &Highlighter, highlighter: &SyntectHighlighter<'_>, path: &str) -> Self {
        Self {
            parse: ParseState::new(find_syntax(&hl.syntax_set, path)),
            highlight: HighlightState::new(highlighter, ScopeStack::new()),
        }
    }
}

#[derive(Debug)]
struct EditorLine {
    text: String,
    /// The state the line starts in; consecutive lines often share it.
    start: Arc<LineState>,
    /// Color and byte length of each token.
    tokens: Vec<(Color32, usize)>,
}

/// Colors the text of an editor, and after an edit only the lines the edit affects.
#[derive(Debug, Default)]
pub struct EditorHighlighter {
    lines: Vec<EditorLine>,
}

impl EditorHighlighter {
    pub fn for_text(path: &str, text: &str) -> Self {
        let mut highlighter = Self::default();
        if !text.is_empty() {
            highlighter.update(path, text);
        }
        highlighter
    }

    pub fn colored_lines(&self) -> Vec<Vec<(Color32, String)>> {
        self.lines
            .iter()
            .map(|line| {
                let mut rest = line.text.as_str();
                line.tokens
                    .iter()
                    .map(|&(color, len)| {
                        let (token, after) = rest.split_at(len);
                        rest = after;
                        (color, token.to_owned())
                    })
                    .collect()
            })
            .collect()
    }

    pub fn layout_job(&mut self, path: &str, text: &str, font_size: f32) -> LayoutJob {
        self.update(path, text);

        let mut job = LayoutJob::default();
        job.wrap.max_width = f32::INFINITY;
        let format = |color| TextFormat {
            font_id: FontId::monospace(font_size),
            color,
            ..Default::default()
        };
        for (i, (line, raw)) in self.lines.iter().zip(text.split('\n')).enumerate() {
            if i > 0 {
                job.append("\n", 0.0, format(DEFAULT_FG));
            }
            let mut rest = line.text.as_str();
            for &(color, len) in &line.tokens {
                let (token, after) = rest.split_at(len);
                job.append(token, 0.0, format(color));
                rest = after;
            }
            // Invisible, but the cursor counts characters of this job.
            if raw.ends_with('\r') {
                job.append("\r", 0.0, format(DEFAULT_FG));
            }
        }
        job
    }

    fn update(&mut self, path: &str, text: &str) {
        let hl = get_highlighter();
        let highlighter = SyntectHighlighter::new(&hl.theme);
        let new: Vec<&str> = text
            .split('\n')
            .map(|line| line.strip_suffix('\r').unwrap_or(line))
            .collect();

        let unchanged = self
            .lines
            .iter()
            .zip(&new)
            .take_while(|(old, new)| old.text == **new)
            .count();
        // The state after the last line is not kept, so lines added there start from it.
        let first = unchanged.min(self.lines.len().saturating_sub(1));
        let same_tail = self.lines[first..]
            .iter()
            .rev()
            .zip(new[first..].iter().rev())
            .take_while(|(old, new)| old.text == **new)
            .count();
        let tail_start = new.len() - same_tail;

        let mut old = self.lines.split_off(first);
        let mut state = match old.first() {
            Some(line) => Arc::clone(&line.start),
            None => Arc::new(LineState::at_start(hl, &highlighter, path)),
        };
        for (i, line) in new.iter().enumerate().skip(first) {
            if i >= tail_start {
                let same_line = old.len() - (new.len() - i);
                if old[same_line].start == state {
                    self.lines.extend(old.drain(same_line..));
                    return;
                }
            }
            let mut next = LineState::clone(&state);
            let tokens = highlight_line(&highlighter, &hl.syntax_set, &mut next, line);
            let next = if next == *state {
                Arc::clone(&state)
            } else {
                Arc::new(next)
            };
            self.lines.push(EditorLine {
                text: (*line).to_owned(),
                start: std::mem::replace(&mut state, next),
                tokens,
            });
        }
    }
}

fn highlight_line(
    highlighter: &SyntectHighlighter<'_>,
    syntax_set: &SyntaxSet,
    state: &mut LineState,
    line: &str,
) -> Vec<(Color32, usize)> {
    if line.len() > MAX_HIGHLIGHT_LINE_BYTES {
        return vec![(DEFAULT_FG, line.len())];
    }
    let Ok(ops) = state.parse.parse_line(line, syntax_set) else {
        return vec![(DEFAULT_FG, line.len())];
    };
    HighlightIterator::new(&mut state.highlight, &ops, line, highlighter)
        .map(|(style, piece)| {
            let fg = style.foreground;
            (Color32::from_rgb(fg.r, fg.g, fg.b), piece.len())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_edited_text_is_colored_like_a_freshly_opened_one() {
        let base = "fn a() {\n    let x = 1;\n}\n\nfn b() {\n    let s = \"hi\";\n}";
        let edits = [
            base.to_owned(),
            base.replace("x = 1", "x = 12"),
            // An open comment recolors everything below it, and closing it does so again.
            base.replace("let x", "/* let x"),
            base.replace("let x", "/* let */ x"),
            base.replace("\n\n", "\n\n\n// new\n"),
            base.replace("    let x = 1;\n", ""),
            format!("// top\n{base}"),
            format!("{base}\n/* tail"),
            format!("{base}\n/* tail\nmore"),
            base.replace('\n', "\r\n"),
            "}\n}\n}".to_owned(),
            "}\n}".to_owned(),
            String::new(),
            base.to_owned(),
        ];
        let mut edited = EditorHighlighter::default();
        for text in edits {
            let job = edited.layout_job("a.rs", &text, 13.0);
            let fresh = EditorHighlighter::default().layout_job("a.rs", &text, 13.0);
            assert!(
                job == fresh,
                "colored differently after editing to {text:?}"
            );
        }
    }

    #[test]
    fn a_text_colored_ahead_needs_no_more_work() {
        let text = "let a = 1;\nlet b = 2;";
        let mut ahead = EditorHighlighter::for_text("a.rs", text);
        let colored = ahead.lines[1].text.as_ptr();
        let job = ahead.layout_job("a.rs", text, 13.0);
        assert!(job == EditorHighlighter::default().layout_job("a.rs", text, 13.0));
        assert_eq!(ahead.lines[1].text.as_ptr(), colored);
        assert_eq!(ahead.colored_lines(), highlight_lines("a.rs", text));
    }

    #[test]
    fn an_edit_keeps_the_lines_below_it() {
        let mut highlighter = EditorHighlighter::default();
        let last_line = |highlighter: &EditorHighlighter| {
            highlighter.lines.last().expect("a line").text.as_ptr()
        };
        highlighter.update("a.rs", "let a = 1;\nlet b = 2;\nlet c = 3;");
        let before = last_line(&highlighter);
        highlighter.update("a.rs", "let a = 10;\nlet b = 2;\nlet c = 3;");
        assert_eq!(last_line(&highlighter), before);
    }
}
