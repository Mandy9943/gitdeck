use std::path::Path;

use super::runner::run_git_read;
use super::{ChangeKind, CommitFile, CommitNode, GitRef, LaneEdge, LaneSegment, RefKind};

const FIELD_SEP: char = '\x1f';
const RECORD_SEP: char = '\x1e';

pub fn get_commit_log(
    repo: &Path,
    limit: usize,
    skip: usize,
    all_branches: bool,
) -> Result<Vec<CommitNode>, String> {
    let limit_arg = format!("-n{limit}");
    let skip_arg = format!("--skip={skip}");
    let format_arg = "--format=%H%x1f%h%x1f%P%x1f%an%x1f%cr%x1f%ci%x1f%D%x1f%s%x1e";

    let mut args = vec!["log", "--topo-order", "--decorate=short", &limit_arg, &skip_arg, format_arg];
    if all_branches {
        args.push("--all");
    }

    match run_git_read(repo, &args) {
        Ok(bytes) => {
            let remotes = run_git_read(repo, &["remote"])
                .map(|b| {
                    String::from_utf8_lossy(&b)
                        .lines()
                        .map(|s| s.trim().to_owned())
                        .filter(|s| !s.is_empty())
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            let text = String::from_utf8_lossy(&bytes);
            let mut commits = parse_git_log_with_remotes(&text, &remotes);
            assign_graph_lanes(&mut commits);
            Ok(commits)
        }
        Err(err) => {
            let lower = err.to_lowercase();
            if lower.contains("does not have any commits yet")
                || lower.contains("bad default revision 'head'")
                || lower.contains("unknown revision")
            {
                Ok(Vec::new())
            } else {
                Err(err)
            }
        }
    }
}

pub fn get_commit_files(repo: &Path, hash: &str) -> Result<Vec<CommitFile>, String> {
    let bytes = run_git_read(
        repo,
        &[
            "diff-tree",
            "--no-commit-id",
            "--name-status",
            "-r",
            "-M",
            "--root",
            "--first-parent",
            hash,
        ],
    )?;
    let text = String::from_utf8_lossy(&bytes);
    Ok(parse_commit_files(&text))
}

pub fn parse_commit_files(raw: &str) -> Vec<CommitFile> {
    let mut files = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim_end_matches('\r');
        if trimmed.is_empty() {
            continue;
        }
        let parts: Vec<&str> = trimmed.split('\t').collect();
        if parts.len() < 2 {
            continue;
        }
        let code = parts[0].chars().next().unwrap_or('M');
        let status = ChangeKind::from_status_char(code);
        let (path, orig_path) = if (code == 'R' || code == 'C') && parts.len() >= 3 {
            (parts[2].to_owned(), Some(parts[1].to_owned()))
        } else {
            (parts[1].to_owned(), None)
        };
        files.push(CommitFile {
            path,
            orig_path,
            status,
        });
    }
    files
}

pub fn parse_git_log(raw: &str) -> Vec<CommitNode> {
    parse_git_log_with_remotes(raw, &[])
}

pub fn parse_git_log_with_remotes(raw: &str, remotes: &[String]) -> Vec<CommitNode> {
    let mut commits = Vec::new();
    for record in raw.split(RECORD_SEP) {
        let record = record.trim_matches(['\r', '\n']);
        if record.is_empty() {
            continue;
        }
        let fields: Vec<&str> = record.split(FIELD_SEP).collect();
        if fields.len() < 8 {
            continue;
        }
        let hash = fields[0].trim().to_owned();
        if hash.is_empty() {
            continue;
        }
        let short_hash = fields[1].trim().to_owned();
        let parents: Vec<String> = fields[2]
            .split_whitespace()
            .filter(|s| !s.is_empty())
            .map(|s| s.to_owned())
            .collect();
        let author = fields[3].trim().to_owned();
        let date_relative = fields[4].trim().to_owned();
        let date_iso = fields[5].trim().to_owned();
        let (refs, is_head) = parse_refs(fields[6], remotes);
        let subject = fields[7].to_owned();

        commits.push(CommitNode {
            hash,
            short_hash,
            parents,
            author,
            date_relative,
            date_iso,
            subject,
            refs,
            is_head,
            lane: 0,
            color_idx: 0,
            active_lanes: Vec::new(),
            incoming_edges: Vec::new(),
            connections: Vec::new(),
        });
    }
    commits
}

fn parse_refs(raw: &str, remotes: &[String]) -> (Vec<GitRef>, bool) {
    let mut refs = Vec::new();
    let mut is_head = false;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return (refs, false);
    }

    for part in trimmed.split(", ") {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        if let Some(branch) = part.strip_prefix("HEAD -> ") {
            is_head = true;
            refs.push(GitRef {
                name: branch.to_owned(),
                kind: RefKind::Head,
            });
        } else if part == "HEAD" {
            is_head = true;
            refs.push(GitRef {
                name: "HEAD".to_owned(),
                kind: RefKind::Head,
            });
        } else if let Some(tag) = part.strip_prefix("tag: ") {
            refs.push(GitRef {
                name: tag.to_owned(),
                kind: RefKind::Tag,
            });
        } else if part.contains('/') && is_likely_remote_ref(part, remotes) {
            refs.push(GitRef {
                name: part.to_owned(),
                kind: RefKind::RemoteBranch,
            });
        } else {
            refs.push(GitRef {
                name: part.to_owned(),
                kind: RefKind::LocalBranch,
            });
        }
    }

    (refs, is_head)
}

fn is_likely_remote_ref(name: &str, remotes: &[String]) -> bool {
    remotes.iter().any(|r| {
        name.strip_prefix(r.as_str())
            .is_some_and(|rest| rest.starts_with('/'))
    }) || name.starts_with("origin/")
        || name.starts_with("upstream/")
        || name.ends_with("/HEAD")
        || name.starts_with("remotes/")
}

pub fn assign_graph_lanes(commits: &mut [CommitNode]) {
    // Each slot holds (expected_commit_hash, color_idx).
    let mut lanes: Vec<Option<(String, usize)>> = Vec::new();
    let mut next_color: usize = 0;

    for commit in commits.iter_mut() {
        let mut matching_lanes: Vec<usize> = lanes
            .iter()
            .enumerate()
            .filter_map(|(idx, slot)| {
                slot.as_ref()
                    .and_then(|(h, _)| (h == &commit.hash).then_some(idx))
            })
            .collect();

        let (node_lane, node_color, had_incoming_on_node_lane) = if !matching_lanes.is_empty() {
            let primary = matching_lanes.remove(0);
            let col = lanes[primary].as_ref().map(|(_, c)| *c).unwrap_or(0);
            (primary, col, true)
        } else {
            let free = lanes
                .iter()
                .position(Option::is_none)
                .unwrap_or_else(|| {
                    lanes.push(None);
                    lanes.len() - 1
                });
            let col = next_color;
            next_color = next_color.wrapping_add(1);
            (free, col, false)
        };

        commit.lane = node_lane;
        commit.color_idx = node_color;

        if had_incoming_on_node_lane {
            commit.incoming_edges.push(LaneEdge {
                from_lane: node_lane,
                to_lane: node_lane,
                color_idx: node_color,
            });
        }

        // Other lanes also pointing at this commit merge into `node_lane` from top.
        for extra_lane in matching_lanes {
            if let Some((_, col)) = lanes[extra_lane].take() {
                commit.incoming_edges.push(LaneEdge {
                    from_lane: extra_lane,
                    to_lane: node_lane,
                    color_idx: col,
                });
            }
        }

        // Pass-through lanes stay vertical across the full row.
        for (idx, slot) in lanes.iter().enumerate() {
            if idx != node_lane
                && let Some((_, col)) = slot
            {
                commit.active_lanes.push(LaneSegment {
                    lane: idx,
                    color_idx: *col,
                });
            }
        }

        // Clear node lane before assigning parents.
        lanes[node_lane] = None;

        for (p_idx, parent_hash) in commit.parents.iter().enumerate() {
            if p_idx == 0 {
                lanes[node_lane] = Some((parent_hash.clone(), node_color));
                commit.connections.push(LaneEdge {
                    from_lane: node_lane,
                    to_lane: node_lane,
                    color_idx: node_color,
                });
            } else {
                // Secondary (merge) parent: connect to an existing lane tracking it, or open a new lane.
                let existing = lanes.iter().enumerate().find_map(|(idx, slot)| {
                    slot.as_ref()
                        .and_then(|(h, col)| (h == parent_hash).then_some((idx, *col)))
                });
                if let Some((target_lane, col)) = existing {
                    commit.connections.push(LaneEdge {
                        from_lane: node_lane,
                        to_lane: target_lane,
                        color_idx: col,
                    });
                } else {
                    let target_lane = lanes
                        .iter()
                        .position(Option::is_none)
                        .unwrap_or_else(|| {
                            lanes.push(None);
                            lanes.len() - 1
                        });
                    let col = next_color;
                    next_color = next_color.wrapping_add(1);
                    lanes[target_lane] = Some((parent_hash.clone(), col));
                    commit.connections.push(LaneEdge {
                        from_lane: node_lane,
                        to_lane: target_lane,
                        color_idx: col,
                    });
                }
            }
        }

        while matches!(lanes.last(), Some(None)) {
            lanes.pop();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_log_with_refs_and_special_characters() {
        let raw = concat!(
            "aaaa1111\x1faaaa111\x1fbbbb2222 cccc3333\x1fArmando Cesar\x1f2 hours ago\x1f2026-12-04 08:00:00 -0300\x1fHEAD -> fix/1234-parser, origin/develop, tag: v1.0\x1ffix(parser): soporte | pipes & \"comillas\"\x1e\n",
            "bbbb2222\x1fbbbb222\x1f\x1fArmando Cesar\x1f3 days ago\x1f2026-12-01 10:00:00 -0300\x1f\x1finitial commit\x1e\n"
        );
        let commits = parse_git_log(raw);
        assert_eq!(commits.len(), 2);
        assert!(commits[0].is_head);
        assert_eq!(commits[0].parents, vec!["bbbb2222", "cccc3333"]);
        assert_eq!(
            commits[0].subject,
            "fix(parser): soporte | pipes & \"comillas\""
        );
        assert_eq!(commits[0].refs.len(), 3);
        assert_eq!(commits[0].refs[0].kind, RefKind::Head);
        assert_eq!(commits[0].refs[1].kind, RefKind::RemoteBranch);
        assert_eq!(commits[0].refs[2].kind, RefKind::Tag);
        assert!(commits[1].parents.is_empty());
    }

    #[test]
    fn assigns_lanes_for_merge_and_branch_convergence() {
        let raw = concat!(
            "c_merge\x1fc_m\x1fc_main c_feat\x1fDev\x1f1h\x1f2026\x1fHEAD -> main\x1fMerge branch feat\x1e",
            "c_feat\x1fc_f\x1fc_base\x1fDev\x1f2h\x1f2026\x1ffeat\x1fFeature work\x1e",
            "c_main\x1fc_ma\x1fc_base\x1fDev\x1f3h\x1f2026\x1f\x1fMain work\x1e",
            "c_base\x1fc_b\x1f\x1fDev\x1f4h\x1f2026\x1f\x1fBase\x1e"
        );
        let mut commits = parse_git_log(raw);
        assign_graph_lanes(&mut commits);

        assert_eq!(commits[0].lane, 0);
        // Merge opens lane 1 for second parent c_feat
        assert_eq!(commits[0].connections.len(), 2);
        assert_eq!(commits[0].connections[1].to_lane, 1);

        assert_eq!(commits[1].lane, 1);
        assert_eq!(commits[2].lane, 0);
        // c_base sits in lane 0 and receives incoming merge from lane 1
        assert_eq!(commits[3].lane, 0);
        assert!(commits[3]
            .incoming_edges
            .iter()
            .any(|e| e.from_lane == 1 && e.to_lane == 0));
    }

    #[test]
    fn parses_commit_files_including_renames() {
        let raw = "A\tsrc/a.ts\nM\tsrc/b.ts\nR100\tsrc/old.ts\tsrc/new.ts\nD\tsrc/del.ts\n";
        let files = parse_commit_files(raw);
        assert_eq!(files.len(), 4);
        assert_eq!(files[0].status, ChangeKind::Added);
        assert_eq!(files[2].status, ChangeKind::Renamed);
        assert_eq!(files[2].orig_path.as_deref(), Some("src/old.ts"));
        assert_eq!(files[2].path, "src/new.ts");
        assert_eq!(files[3].status, ChangeKind::Deleted);
    }
}
