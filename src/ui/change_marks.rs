//! Which lines of the editor differ from the version in git.

use std::ops::Range;
use std::time::{Duration, Instant};

use similar::{Algorithm, DiffOp, capture_diff_slices_deadline};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarkKind {
    Added,
    Modified,
    Removed,
}

/// Lines count from 0. For `Removed` the range is empty, at the line that was left after
/// the cut; past the last line when the end of the file is gone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangeMark {
    pub lines: Range<usize>,
    pub kind: MarkKind,
}

/// Past it the marks may be coarser, but the window does not freeze.
const DIFF_LIMIT: Duration = Duration::from_millis(50);

pub fn change_marks(base: &str, text: &str) -> Vec<ChangeMark> {
    // Without their line breaks: adding a line at the end does not change the one before.
    let old: Vec<&str> = base.split('\n').collect();
    let new: Vec<&str> = text.split('\n').collect();
    let deadline = Some(Instant::now() + DIFF_LIMIT);
    capture_diff_slices_deadline(Algorithm::Myers, &old, &new, deadline)
        .iter()
        .filter_map(|op| {
            let kind = match op {
                DiffOp::Equal { .. } => return None,
                DiffOp::Insert { .. } => MarkKind::Added,
                DiffOp::Replace { .. } => MarkKind::Modified,
                DiffOp::Delete { .. } => MarkKind::Removed,
            };
            let lines = op.new_range();
            Some(ChangeMark { lines, kind })
        })
        .collect()
}

/// The line of the change after or before `line`, going around the ends. `last` is the
/// last line of the text.
pub fn next_change(marks: &[ChangeMark], line: usize, last: usize, forward: bool) -> Option<usize> {
    let lines = || marks.iter().map(|m| m.lines.start.min(last));
    if forward {
        lines().find(|&at| at > line).or_else(|| lines().next())
    } else {
        let before = marks.iter().filter(|m| !m.lines.contains(&line));
        let mut before = before.map(|m| m.lines.start.min(last));
        before
            .rfind(|&at| at < line)
            .or_else(|| lines().next_back())
    }
}

#[cfg(test)]
mod tests {
    use super::MarkKind::*;
    use super::*;

    #[test]
    fn each_change_is_marked_where_it_is() {
        let marks = |base: &str, text: &str| -> Vec<(Range<usize>, MarkKind)> {
            let marks = change_marks(base, text).into_iter();
            marks.map(|m| (m.lines, m.kind)).collect()
        };
        let base = "a\nb\nc\n";
        assert_eq!(marks(base, base), []);
        assert_eq!(marks(base, "x\na\nb\nc\n"), [(0..1, Added)]);
        assert_eq!(marks(base, "a\nx\ny\nb\nc\n"), [(1..3, Added)]);
        assert_eq!(marks(base, "a\nb\nc\nx\n"), [(3..4, Added)]);
        assert_eq!(marks("a\nb", "a\nb\nx"), [(2..3, Added)], "no last break");
        assert_eq!(
            marks(base, "x\nb\nz\n"),
            [(0..1, Modified), (2..3, Modified)]
        );
        assert_eq!(marks(base, "a\nx\ny\nz\nc\n"), [(1..4, Modified)]);
        assert_eq!(marks(base, "b\nc\n"), [(0..0, Removed)]);
        assert_eq!(marks(base, "a\nc\n"), [(1..1, Removed)]);
        assert_eq!(marks("a\nb\nc", "a\nb"), [(2..2, Removed)]);
        assert_eq!(marks("a\r\nb\r\nc\n", "a\nb\nc\n"), [(0..2, Modified)]);
    }

    #[test]
    fn changes_are_visited_in_order_and_go_round() {
        let mark = |lines, kind| ChangeMark { lines, kind };
        // The end of the file is gone: there is no line 9 to go to.
        let marks = [mark(2..5, Added), mark(7..7, Removed), mark(9..9, Removed)];
        let next = |line| next_change(&marks, line, 8, true);
        let previous = |line| next_change(&marks, line, 8, false);
        assert_eq!([0, 2, 3, 7, 8].map(next), [2, 7, 7, 8, 2].map(Some));
        assert_eq!([0, 2, 4, 7, 8].map(previous), [8, 8, 8, 2, 7].map(Some));
        assert_eq!(next_change(&[], 3, 8, true), None);
    }
}
