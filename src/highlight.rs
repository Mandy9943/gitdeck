use std::path::Path;
use std::sync::OnceLock;

use egui::text::{LayoutJob, TextFormat};
use egui::{Color32, FontId};
use two_face::re_exports::syntect::easy::HighlightLines;
use two_face::re_exports::syntect::highlighting::Theme;
use two_face::re_exports::syntect::parsing::{SyntaxReference, SyntaxSet};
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
    if text.is_empty() {
        return Vec::new();
    }
    let hl = get_highlighter();
    let syntax = find_syntax(&hl.syntax_set, path);
    let mut state = HighlightLines::new(syntax, &hl.theme);
    let mut result = Vec::new();

    for raw_line in text.split('\n') {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if line.len() > MAX_HIGHLIGHT_LINE_BYTES {
            result.push(vec![(DEFAULT_FG, line.to_owned())]);
            continue;
        }
        match state.highlight_line(line, &hl.syntax_set) {
            Ok(ranges) => {
                let mut tokens = Vec::with_capacity(ranges.len());
                for (style, piece) in ranges {
                    let fg = style.foreground;
                    let color = Color32::from_rgb(fg.r, fg.g, fg.b);
                    tokens.push((color, piece.to_owned()));
                }
                result.push(tokens);
            }
            Err(_) => {
                result.push(vec![(DEFAULT_FG, line.to_owned())]);
            }
        }
    }
    result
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

pub fn build_editor_job(path: &str, text: &str, font_size: f32) -> LayoutJob {
    let mut job = LayoutJob::default();
    job.wrap.max_width = f32::INFINITY;
    let font_id = FontId::monospace(font_size);

    if text.is_empty() {
        return job;
    }

    let hl = get_highlighter();
    let syntax = find_syntax(&hl.syntax_set, path);
    let mut state = HighlightLines::new(syntax, &hl.theme);

    let mut first = true;
    for raw_line in text.split('\n') {
        if !first {
            job.append(
                "\n",
                0.0,
                TextFormat {
                    font_id: font_id.clone(),
                    color: DEFAULT_FG,
                    ..Default::default()
                },
            );
        }
        first = false;
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if line.len() > MAX_HIGHLIGHT_LINE_BYTES {
            job.append(
                line,
                0.0,
                TextFormat {
                    font_id: font_id.clone(),
                    color: DEFAULT_FG,
                    ..Default::default()
                },
            );
            continue;
        }
        match state.highlight_line(line, &hl.syntax_set) {
            Ok(ranges) => {
                for (style, piece) in ranges {
                    let fg = style.foreground;
                    job.append(
                        piece,
                        0.0,
                        TextFormat {
                            font_id: font_id.clone(),
                            color: Color32::from_rgb(fg.r, fg.g, fg.b),
                            ..Default::default()
                        },
                    );
                }
            }
            Err(_) => {
                job.append(
                    line,
                    0.0,
                    TextFormat {
                        font_id: font_id.clone(),
                        color: DEFAULT_FG,
                        ..Default::default()
                    },
                );
            }
        }
    }

    job
}
