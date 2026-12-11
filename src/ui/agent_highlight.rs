//! Approximate colors for an agent's screen. `terminal.read` returns plain text, so
//! this recognizes the line shapes coding agents (Claude Code, Codex) print.

use std::ops::Range;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Plain,
    Prompt,
    Bullet,
    ToolName,
    Muted,
    Success,
    Error,
    Warning,
    Heading,
    Code,
    Path,
}

const MUTED_STARTS: [&str; 8] = ["⎿", "…", "* ", "✻", "✢", "✽", "·", "↳"];

pub fn highlight(text: &str) -> Vec<(Range<usize>, Tone)> {
    let mut spans = Vec::new();
    let mut start = 0;
    for line in text.split_inclusive('\n') {
        let body = line.strip_suffix('\n').unwrap_or(line);
        highlight_line(body, start, &mut spans);
        if body.len() < line.len() {
            spans.push((start + body.len()..start + line.len(), Tone::Plain));
        }
        start += line.len();
    }
    spans
}

fn highlight_line(line: &str, offset: usize, spans: &mut Vec<(Range<usize>, Tone)>) {
    if line.is_empty() {
        return;
    }
    let trimmed = line.trim_start();
    let indent = line.len() - trimmed.len();
    if let Some(tone) = whole_line_tone(trimmed) {
        spans.push((offset..offset + line.len(), tone));
        return;
    }
    if let Some(rest) = trimmed
        .strip_prefix("● ")
        .or_else(|| trimmed.strip_prefix("⏺ "))
    {
        let bullet_end = line.len() - rest.len();
        spans.push((offset..offset + bullet_end, Tone::Bullet));
        let name_len = tool_name_len(rest);
        if name_len > 0 {
            spans.push((
                offset + bullet_end..offset + bullet_end + name_len,
                Tone::ToolName,
            ));
        }
        let rest_start = bullet_end + name_len;
        inline_spans(&line[rest_start..], offset + rest_start, spans);
        return;
    }
    if indent > 0 {
        spans.push((offset..offset + indent, Tone::Plain));
    }
    inline_spans(trimmed, offset + indent, spans);
}

fn whole_line_tone(trimmed: &str) -> Option<Tone> {
    let starts = |prefixes: &[&str]| prefixes.iter().any(|p| trimmed.starts_with(p));
    if starts(&["❯", "> "]) {
        Some(Tone::Prompt)
    } else if starts(&MUTED_STARTS) || trimmed.chars().all(|c| matches!(c, '─' | '━' | '-' | ' '))
    {
        Some(Tone::Muted)
    } else if starts(&["✓", "✔"]) {
        Some(Tone::Success)
    } else if starts(&["✗", "✘", "Error", "error:", "FAIL"]) {
        Some(Tone::Error)
    } else if starts(&["⚠"]) {
        Some(Tone::Warning)
    } else if starts(&["#"]) {
        Some(Tone::Heading)
    } else {
        None
    }
}

/// `Bash(` or `Update(`: a capitalized identifier right before a parenthesis.
fn tool_name_len(rest: &str) -> usize {
    let name_len = rest
        .char_indices()
        .find(|(_, c)| !c.is_ascii_alphanumeric() && *c != '_')
        .map_or(rest.len(), |(i, _)| i);
    let capitalized = rest.chars().next().is_some_and(|c| c.is_ascii_uppercase());
    if capitalized && rest[name_len..].starts_with('(') {
        name_len
    } else {
        0
    }
}

fn inline_spans(text: &str, offset: usize, spans: &mut Vec<(Range<usize>, Tone)>) {
    let mut plain_from = 0;
    let mut i = 0;
    while i < text.len() {
        let rest = &text[i..];
        let found = if rest.starts_with('`') {
            rest[1..].find('`').map(|end| (end + 2, Tone::Code))
        } else if (rest.starts_with('/') || rest.starts_with("~/"))
            && (i == 0 || text[..i].ends_with([' ', '(', '"', '\'']))
        {
            let len = rest
                .find(|c: char| {
                    c.is_whitespace() || matches!(c, '`' | ')' | ',' | ';' | '"' | '\'')
                })
                .unwrap_or(rest.len());
            let len = rest[..len].trim_end_matches(['.', ':']).len();
            (rest[..len].matches('/').count() >= 2).then_some((len, Tone::Path))
        } else {
            None
        };
        match found {
            Some((len, tone)) => {
                if plain_from < i {
                    spans.push((offset + plain_from..offset + i, Tone::Plain));
                }
                spans.push((offset + i..offset + i + len, tone));
                i += len;
                plain_from = i;
            }
            None => i += rest.chars().next().map_or(1, char::len_utf8),
        }
    }
    if plain_from < text.len() {
        spans.push((offset + plain_from..offset + text.len(), Tone::Plain));
    }
}

pub struct InputSplit {
    pub screen: String,
    pub suggestion: Option<String>,
}

fn is_rule(line: &str) -> bool {
    let line = line.trim();
    line.chars().count() >= 10 && line.chars().all(|c| c == '─')
}

/// Claude Code draws its input box last, between two rules: `❯ <text>`. With the box
/// empty, that text is the suggested next message (drawn dimmed, which plain text
/// cannot show). The box leaves the screen and its text becomes the suggestion.
pub fn split_input_box(screen: &str) -> InputSplit {
    let lines: Vec<&str> = screen.split_inclusive('\n').collect();
    let rules: Vec<usize> = (0..lines.len()).filter(|&i| is_rule(lines[i])).collect();
    let untouched = || InputSplit {
        screen: screen.to_owned(),
        suggestion: None,
    };
    let [.., open, close] = rules[..] else {
        return untouched();
    };
    let inside = &lines[open + 1..close];
    let Some(prompt) = inside.first().and_then(|l| {
        l.trim_start()
            .strip_prefix('❯')
            .or_else(|| l.trim_start().strip_prefix('>'))
    }) else {
        return untouched();
    };
    let text = std::iter::once(prompt)
        .chain(inside[1..].iter().copied())
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    InputSplit {
        screen: lines[..open].concat() + &lines[close + 1..].concat(),
        suggestion: (!text.is_empty()).then_some(text),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tones(line: &str) -> Vec<(String, Tone)> {
        highlight(line)
            .into_iter()
            .map(|(r, t)| (line[r].to_owned(), t))
            .collect()
    }

    #[test]
    fn prompt_line_is_accented() {
        assert_eq!(
            tones("❯ esto tiene tests ?"),
            vec![("❯ esto tiene tests ?".into(), Tone::Prompt)]
        );
    }

    #[test]
    fn tool_call_splits_bullet_name_and_args() {
        assert_eq!(
            tones("● Bash(git status)"),
            vec![
                ("● ".into(), Tone::Bullet),
                ("Bash".into(), Tone::ToolName),
                ("(git status)".into(), Tone::Plain),
            ]
        );
    }

    #[test]
    fn tool_output_and_status_lines_are_muted() {
        assert_eq!(tones("  ⎿  Allowed by auto mode")[0].1, Tone::Muted);
        assert_eq!(
            tones("     … +5 lines (ctrl+o to expand)")[0].1,
            Tone::Muted
        );
        assert_eq!(tones("* Brewed for 10s · done 7:26 PM")[0].1, Tone::Muted);
        assert_eq!(tones("──────────")[0].1, Tone::Muted);
    }

    #[test]
    fn outcome_lines_get_semantic_tones() {
        assert_eq!(
            tones("     ✓ packages/daemon/test/config.test.ts (8 tests)")[0].1,
            Tone::Success
        );
        assert_eq!(tones("Error: no test files found")[0].1, Tone::Error);
        assert_eq!(tones("⚠ Transcript saving is off")[0].1, Tone::Warning);
    }

    #[test]
    fn inline_code_and_paths_are_highlighted() {
        assert_eq!(
            tones("usa `readMcp` en /home/u/a.ts ya"),
            vec![
                ("usa ".into(), Tone::Plain),
                ("`readMcp`".into(), Tone::Code),
                (" en ".into(), Tone::Plain),
                ("/home/u/a.ts".into(), Tone::Path),
                (" ya".into(), Tone::Plain),
            ]
        );
    }

    #[test]
    fn spans_cover_multiline_text_without_gaps() {
        let text = "❯ hola\n● Read(x)\nlisto";
        let spans = highlight(text);
        let mut pos = 0;
        for (r, _) in &spans {
            assert_eq!(r.start, pos);
            pos = r.end;
        }
        assert_eq!(pos, text.len());
    }

    const RULE: &str = "──────────────────────────────";

    #[test]
    fn input_box_becomes_suggestion_and_leaves_screen() {
        let screen = format!(
            "● Done\n* Brewed for 10s\n\n{RULE}\n❯ corré todos los tests\n{RULE}\n  ⚠ Transcript saving is off\n"
        );
        let split = split_input_box(&screen);
        assert_eq!(split.suggestion.as_deref(), Some("corré todos los tests"));
        assert_eq!(
            split.screen,
            "● Done\n* Brewed for 10s\n\n  ⚠ Transcript saving is off\n"
        );
    }

    #[test]
    fn empty_input_box_has_no_suggestion() {
        let screen = format!("hola\n{RULE}\n❯ \n{RULE}\n");
        let split = split_input_box(&screen);
        assert_eq!(split.suggestion, None);
        assert_eq!(split.screen, "hola\n");
    }

    #[test]
    fn screen_without_input_box_is_untouched() {
        let screen = format!("a\n{RULE}\nb\n");
        let split = split_input_box(&screen);
        assert_eq!(split.suggestion, None);
        assert_eq!(split.screen, screen);
    }
}
