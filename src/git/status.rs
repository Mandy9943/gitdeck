use std::path::Path;

use super::runner::run_git_read;
use super::{ChangeKind, FileChange, RepoOperation, RepoStatus, resolve_git_dir};

pub fn get_repo_status(repo: &Path) -> Result<RepoStatus, String> {
    let bytes = run_git_read(
        repo,
        &[
            "status",
            "--porcelain=v2",
            "-z",
            "--branch",
            "--show-stash",
            "-uall",
        ],
    )?;
    let text = String::from_utf8_lossy(&bytes);
    let mut status = parse_porcelain_v2(&text);
    status.operation = operation_in_progress(repo);
    Ok(status)
}

fn operation_in_progress(repo: &Path) -> Option<RepoOperation> {
    let git_dir = resolve_git_dir(repo)?;
    let has = |name: &str| git_dir.join(name).exists();
    // A rebase that stops on a conflict may also leave CHERRY_PICK_HEAD, so it goes first.
    // `git am` shares rebase-apply but is not a rebase.
    if has("rebase-merge") || (has("rebase-apply") && !has("rebase-apply/applying")) {
        Some(RepoOperation::Rebase)
    } else if has("MERGE_HEAD") {
        Some(RepoOperation::Merge)
    } else if has("CHERRY_PICK_HEAD") {
        Some(RepoOperation::CherryPick)
    } else if has("REVERT_HEAD") {
        Some(RepoOperation::Revert)
    } else {
        None
    }
}

/// Parses `git status --porcelain=v2 -z`: records end in NUL and paths come unquoted.
pub fn parse_porcelain_v2(output: &str) -> RepoStatus {
    let mut status = RepoStatus::default();
    let mut head_oid: Option<String> = None;

    let mut records = output.split('\0');
    while let Some(line) = records.next() {
        if let Some(rest) = line.strip_prefix("# ") {
            if let Some(oid) = rest.strip_prefix("branch.oid ") {
                if oid != "(initial)" {
                    head_oid = Some(oid.chars().take(7).collect());
                }
            } else if let Some(head) = rest.strip_prefix("branch.head ") {
                if head == "(detached)" {
                    status.detached = true;
                    status.branch = head_oid
                        .as_deref()
                        .map(|s| format!("HEAD@{s}"))
                        .unwrap_or_else(|| "HEAD (detached)".to_owned());
                } else {
                    status.detached = false;
                    status.branch = head.to_owned();
                }
            } else if let Some(upstream) = rest.strip_prefix("branch.upstream ") {
                status.upstream = Some(upstream.to_owned());
            } else if let Some(count) = rest.strip_prefix("stash ") {
                status.stash_count = count.parse().unwrap_or(0);
            } else if let Some(ab) = rest.strip_prefix("branch.ab ") {
                for part in ab.split_whitespace() {
                    if let Some(a) = part.strip_prefix('+') {
                        status.ahead = a.parse().unwrap_or(0);
                    } else if let Some(b) = part.strip_prefix('-') {
                        status.behind = b.parse().unwrap_or(0);
                    }
                }
            }
            continue;
        }

        if let Some(rest) = line.strip_prefix("1 ") {
            // Format: 1 <XY> <sub> <mH> <mI> <mW> <hH> <hI> <path>
            let parts: Vec<&str> = rest.splitn(8, ' ').collect();
            if parts.len() < 8 {
                continue;
            }
            let xy = parts[0];
            let path = parts[7];
            push_xy_changes(&mut status, xy, path, None);
        } else if let Some(rest) = line.strip_prefix("2 ") {
            // Format: 2 <XY> <sub> <mH> <mI> <mW> <hH> <hI> <X><score> <path>, then <origPath> as its own record
            let orig = records.next().map(str::to_owned);
            let parts: Vec<&str> = rest.splitn(9, ' ').collect();
            if parts.len() < 9 {
                continue;
            }
            let xy = parts[0];
            push_xy_changes(&mut status, xy, parts[8], orig);
        } else if let Some(rest) = line.strip_prefix("u ") {
            // Format: u <XY> <sub> <m1> <m2> <m3> <mW> <h1> <h2> <h3> <path>
            let parts: Vec<&str> = rest.splitn(10, ' ').collect();
            if parts.len() < 10 {
                continue;
            }
            let path = parts[9];
            status.conflicted.push(FileChange {
                path: path.to_owned(),
                orig_path: None,
                status: ChangeKind::Conflicted,
                staged: false,
            });
        } else if let Some(path) = line.strip_prefix("? ") {
            status.untracked.push(FileChange {
                path: path.to_owned(),
                orig_path: None,
                status: ChangeKind::Untracked,
                staged: false,
            });
        }
    }

    if status.branch.is_empty() {
        status.branch = "HEAD".to_owned();
    }

    status.staged.sort_by(|a, b| a.path.cmp(&b.path));
    status.unstaged.sort_by(|a, b| a.path.cmp(&b.path));
    status.untracked.sort_by(|a, b| a.path.cmp(&b.path));
    status.conflicted.sort_by(|a, b| a.path.cmp(&b.path));

    status
}

fn push_xy_changes(status: &mut RepoStatus, xy: &str, path: &str, orig_path: Option<String>) {
    let mut chars = xy.chars();
    let x = chars.next().unwrap_or('.');
    let y = chars.next().unwrap_or('.');

    if x != '.' {
        status.staged.push(FileChange {
            path: path.to_owned(),
            orig_path: orig_path.clone(),
            status: ChangeKind::from_status_char(x),
            staged: true,
        });
    }
    if y != '.' {
        status.unstaged.push(FileChange {
            path: path.to_owned(),
            orig_path: if x == '.' { orig_path } else { None },
            status: ChangeKind::from_status_char(y),
            staged: false,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_branch_ab_dual_status_renames_and_spaces() {
        let raw = "\
# branch.oid 0123456789abcdef0123456789abcdef01234567
# branch.head fix/1234-parser-cleanup
# branch.upstream origin/fix/1234-parser-cleanup
# branch.ab +3 -1
# stash 2
1 MM N... 100644 100644 100644 abc def src/modules/billing/my file.ts
1 A. N... 000000 100644 100644 000 111 src/new.ts
1 .D N... 100644 100644 000000 222 222 src/deleted.ts
2 R. N... 100644 100644 100644 333 333 R100 src/renamed new.ts
src/old name.ts
u UU N... 100644 100644 100644 100644 444 555 666 src/conflict.ts
? src/untracked \"file\".json
";
        let st = parse_porcelain_v2(&raw.replace('\n', "\0"));
        assert_eq!(st.branch, "fix/1234-parser-cleanup");
        assert!(!st.detached);
        assert_eq!(
            st.upstream.as_deref(),
            Some("origin/fix/1234-parser-cleanup")
        );
        assert_eq!(st.ahead, 3);
        assert_eq!(st.behind, 1);
        assert_eq!(st.stash_count, 2);

        assert_eq!(st.staged.len(), 3);
        assert_eq!(st.staged[0].path, "src/modules/billing/my file.ts");
        assert_eq!(st.staged[0].status, ChangeKind::Modified);
        assert!(st.staged[0].staged);
        assert_eq!(st.staged[1].path, "src/new.ts");
        assert_eq!(st.staged[1].status, ChangeKind::Added);
        assert_eq!(st.staged[2].path, "src/renamed new.ts");
        assert_eq!(st.staged[2].orig_path.as_deref(), Some("src/old name.ts"));
        assert_eq!(st.staged[2].status, ChangeKind::Renamed);

        assert_eq!(st.unstaged.len(), 2);
        assert_eq!(st.unstaged[0].path, "src/deleted.ts");
        assert_eq!(st.unstaged[0].status, ChangeKind::Deleted);
        assert_eq!(st.unstaged[1].path, "src/modules/billing/my file.ts");
        assert_eq!(st.unstaged[1].status, ChangeKind::Modified);

        assert_eq!(st.conflicted.len(), 1);
        assert_eq!(st.conflicted[0].path, "src/conflict.ts");

        assert_eq!(st.untracked.len(), 1);
        assert_eq!(st.untracked[0].path, "src/untracked \"file\".json");
        assert_eq!(st.untracked[0].status, ChangeKind::Untracked);
    }

    #[test]
    fn parses_detached_head() {
        let raw = "\
# branch.oid 9ca95ca1234567890
# branch.head (detached)
";
        let st = parse_porcelain_v2(&raw.replace('\n', "\0"));
        assert!(st.detached);
        assert_eq!(st.branch, "HEAD@9ca95ca");
    }
}
