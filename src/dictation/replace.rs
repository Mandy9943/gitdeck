//! Fixed corrections for words the speech model keeps getting wrong.

/// Mistakes seen in the model benchmark of 2026-12-14.
pub const DEFAULT_REPLACEMENTS: &[(&str, &str)] = &[
    ("Cloud Code", "Claude Code"),
    ("Header", "Herdr"),
    ("Hedder", "Herdr"),
];

/// The defaults plus the user's own, which win when both name the same phrase.
pub fn effective_replacements(user: &[(String, String)]) -> Vec<(String, String)> {
    let mut map: Vec<(String, String)> = DEFAULT_REPLACEMENTS
        .iter()
        .filter(|(from, _)| {
            !user
                .iter()
                .any(|(u, _)| u.to_lowercase() == from.to_lowercase())
        })
        .map(|(from, to)| ((*from).to_owned(), (*to).to_owned()))
        .collect();
    map.extend(user.iter().cloned());
    map
}

pub fn apply_replacements(text: &str, map: &[(String, String)]) -> String {
    map.iter().fold(text.to_owned(), |acc, (from, to)| {
        replace_word(&acc, from, to)
    })
}

/// Replaces `from` wherever it appears as whole words, ignoring case.
fn replace_word(text: &str, from: &str, to: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let needle: Vec<char> = from.chars().flat_map(char::to_lowercase).collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        if word_starts_at(&chars, i, &needle) {
            out.push_str(to);
            i += needle.len();
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

fn word_starts_at(chars: &[char], at: usize, needle: &[char]) -> bool {
    let end = at + needle.len();
    if needle.is_empty() || end > chars.len() {
        return false;
    }
    let same = chars[at..end]
        .iter()
        .zip(needle)
        .all(|(c, n)| c.to_lowercase().eq(std::iter::once(*n)));
    let left_ok = at == 0 || !chars[at - 1].is_alphanumeric();
    let right_ok = end == chars.len() || !chars[end].is_alphanumeric();
    same && left_ok && right_ok
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replacements_match_whole_words_ignoring_case() {
        let map = effective_replacements(&[]);
        assert_eq!(
            apply_replacements("usá cloud code y Header", &map),
            "usá Claude Code y Herdr"
        );
        assert_eq!(
            apply_replacements("Headers y Cloud Codex", &map),
            "Headers y Cloud Codex"
        );
        assert_eq!(apply_replacements("(Hedder).", &map), "(Herdr).");
    }

    #[test]
    fn user_replacements_override_defaults() {
        let map = effective_replacements(&[("header".into(), "HEADER".into())]);
        assert_eq!(apply_replacements("el Header", &map), "el HEADER");
    }
}
