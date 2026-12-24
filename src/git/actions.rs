use std::fs;
use std::path::Path;

use super::runner::{FETCH_TIMEOUT, run_git_read, run_git_write, run_git_write_with};
use super::{BranchInfo, ChangeKind, ConflictSide, FileChange, RepoOperation, resolve_repo_path};

pub fn validate_ref_name(name: &str) -> Result<&str, String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err("Branch or ref name cannot be empty".to_owned());
    }
    if trimmed.starts_with('-') {
        return Err(format!("Ref name cannot start with '-': '{trimmed}'"));
    }
    if trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(format!(
            "Ref name cannot contain whitespace or control characters: '{trimmed}'"
        ));
    }
    if trimmed.contains("..") || trimmed.ends_with(".lock") || trimmed.contains("@{") {
        return Err(format!("Invalid git ref syntax: '{trimmed}'"));
    }
    Ok(trimmed)
}

/// Runs a command on exact paths. Without the flag git reads `[id]` or `*` in a file
/// name as a pattern and also touches other files that match it.
fn run_on_paths(repo: &Path, args: &[&str]) -> Result<String, String> {
    let mut full = vec!["--literal-pathspecs"];
    full.extend(args);
    run_git_write(repo, &full)
}

pub fn stage_file(repo: &Path, path: &str) -> Result<String, String> {
    run_on_paths(repo, &["add", "--", path])
}

/// `orig_path` is the old name of a staged rename: its deletion is unstaged too.
pub fn unstage_file(repo: &Path, path: &str, orig_path: Option<&str>) -> Result<String, String> {
    let mut paths = vec![path];
    if let Some(orig) = orig_path {
        // A copy keeps its original in the index, possibly with staged changes of its own.
        let still_there =
            !run_git_read(repo, &["--literal-pathspecs", "ls-files", "-z", "--", orig])?.is_empty();
        if !still_there {
            paths.push(orig);
        }
    }
    let mut reset = vec!["reset", "-q", "HEAD", "--"];
    reset.extend(&paths);
    match run_on_paths(repo, &reset) {
        Ok(out) => Ok(out),
        Err(err) if is_unborn_head_error(&err) => {
            run_on_paths(repo, &["rm", "--cached", "-q", "--", path])
        }
        Err(err) => Err(err),
    }
}

pub fn stage_all(repo: &Path) -> Result<String, String> {
    run_git_write(repo, &["add", "-A"])
}

pub fn unstage_all(repo: &Path) -> Result<String, String> {
    match run_git_write(repo, &["reset", "-q", "HEAD"]) {
        Ok(out) => Ok(out),
        Err(err) if is_unborn_head_error(&err) => {
            run_git_write(repo, &["rm", "-r", "--cached", "-q", "."])
        }
        Err(err) => Err(err),
    }
}

pub fn discard_file(repo: &Path, change: &FileChange) -> Result<String, String> {
    if change.status == ChangeKind::Untracked {
        let full = resolve_repo_path(repo, &change.path, true)?;
        match fs::symlink_metadata(&full) {
            Ok(meta) => {
                if !meta.file_type().is_symlink() && meta.is_dir() {
                    fs::remove_dir_all(&full).map_err(|e| {
                        format!("Failed to remove directory {}: {e}", full.display())
                    })?;
                } else {
                    fs::remove_file(&full)
                        .map_err(|e| format!("Failed to remove file {}: {e}", full.display()))?;
                }
                Ok(format!("Removed untracked {}", change.path))
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                Ok(format!("Untracked path already absent: {}", change.path))
            }
            Err(err) => Err(format!("Failed to inspect {}: {err}", full.display())),
        }
    } else {
        run_on_paths(repo, &["restore", "--worktree", "--", &change.path])
    }
}

/// An amend with an empty message keeps the one the commit had.
pub fn commit(repo: &Path, message: &str, amend: bool) -> Result<String, String> {
    let resolved = files_resolved_from_conflict(repo)?;
    if !resolved.is_empty() {
        let mut unresolved = files_with_conflict_markers(repo);
        unresolved.retain(|file| resolved.contains(file) && has_conflict_block(repo, file));
        reject_conflict_markers(&unresolved)?;
    }
    match (message.trim(), amend) {
        ("", false) => Err("Commit message cannot be empty".to_owned()),
        ("", true) => run_git_write(repo, &["commit", "--amend", "--no-edit"]),
        (text, false) => run_git_write(repo, &["commit", "-m", text]),
        (text, true) => run_git_write(repo, &["commit", "--amend", "-m", text]),
    }
}

pub fn stash_push(repo: &Path) -> Result<String, String> {
    run_git_write(repo, &["stash", "push", "--include-untracked"])
}

pub fn stash_pop(repo: &Path) -> Result<String, String> {
    run_git_write(repo, &["stash", "pop"])
}

/// Keeps one side of a conflicted file and marks it resolved.
pub fn resolve_conflict(repo: &Path, path: &str, side: ConflictSide) -> Result<String, String> {
    let (stage, flag) = match side {
        ConflictSide::Ours => ("2", "--ours"),
        ConflictSide::Theirs => ("3", "--theirs"),
    };
    let entries = run_git_read(
        repo,
        &["--literal-pathspecs", "ls-files", "-u", "-z", "--", path],
    )?;
    let entries = String::from_utf8_lossy(&entries);
    // Each entry is `<mode> <hash> <stage>\t<path>`.
    let stages: Vec<&str> = entries
        .split('\0')
        .filter_map(|e| e.split('\t').next()?.split(' ').nth(2))
        .collect();
    if stages.is_empty() {
        return Err(format!("{path} is no longer in conflict"));
    }
    if !stages.contains(&stage) {
        // That side deleted the file.
        return run_on_paths(repo, &["rm", "-q", "--", path]);
    }
    run_on_paths(repo, &["checkout", flag, "--", path])?;
    stage_file(repo, path)
}

pub fn abort_operation(repo: &Path, operation: RepoOperation) -> Result<String, String> {
    run_git_write(repo, &[operation.command(), "--abort"])
}

/// Staged files marked as resolved with `<<<<<<<` lines still in them.
fn files_with_conflict_markers(repo: &Path) -> Vec<String> {
    // It also checks whitespace and fails when it finds anything, so its findings
    // arrive as an error: `<path>:<line>: leftover conflict marker`.
    let report = match run_git_read(repo, &["diff", "--cached", "--check"]) {
        Ok(_) => return Vec::new(),
        Err(report) => report,
    };
    let mut files: Vec<String> = report
        .lines()
        .filter_map(|line| line.strip_suffix(": leftover conflict marker"))
        .filter_map(|place| Some(place.rsplit_once(':')?.0.to_owned()))
        .collect();
    files.dedup();
    files
}

/// Files that were in conflict and got staged, after a merge, a rebase or a stash pop.
fn files_resolved_from_conflict(repo: &Path) -> Result<Vec<String>, String> {
    let entries = run_git_read(repo, &["ls-files", "--resolve-undo", "-z"])?;
    // Each entry is `<mode> <hash> <stage>\t<path>`.
    Ok(String::from_utf8_lossy(&entries)
        .split('\0')
        .filter_map(|entry| Some(entry.split_once('\t')?.1.to_owned()))
        .collect())
}

/// Whether the staged file has a line that opens or closes a conflict. A `=======` alone
/// may be a Markdown heading, and git keeps listing a file as resolved after its commit.
fn has_conflict_block(repo: &Path, path: &str) -> bool {
    run_git_read(repo, &["cat-file", "blob", &format!(":0:{path}")]).is_ok_and(|text| {
        text.split(|&byte| byte == b'\n')
            .any(|line| line.starts_with(b"<<<<<<< ") || line.starts_with(b">>>>>>> "))
    })
}

fn reject_conflict_markers(files: &[String]) -> Result<(), String> {
    if files.is_empty() {
        return Ok(());
    }
    Err(format!(
        "Conflict markers are still in: {}",
        files.join(", ")
    ))
}

pub fn continue_operation(repo: &Path, operation: RepoOperation) -> Result<String, String> {
    reject_conflict_markers(&files_with_conflict_markers(repo))?;
    run_git_write(repo, &[operation.command(), "--continue"])
}

pub fn list_branches(repo: &Path) -> Result<Vec<BranchInfo>, String> {
    let bytes = run_git_read(
        repo,
        &[
            "for-each-ref",
            "--sort=-committerdate",
            "--format=%(refname)%09%(HEAD)%09%(refname:short)%09%(upstream:short)",
            "refs/heads",
            "refs/remotes",
        ],
    )?;
    let text = String::from_utf8_lossy(&bytes);
    let mut branches = Vec::new();
    for line in text.lines() {
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() < 4 {
            continue;
        }
        let full_ref = parts[0];
        let is_current = parts[1].trim() == "*";
        let short = parts[2].trim().to_owned();
        let upstream = {
            let u = parts[3].trim();
            if u.is_empty() {
                None
            } else {
                Some(u.to_owned())
            }
        };
        let is_remote = full_ref.starts_with("refs/remotes/");
        if is_remote && short.ends_with("/HEAD") {
            continue;
        }
        branches.push(BranchInfo {
            name: short,
            is_current,
            is_remote,
            upstream,
        });
    }
    Ok(branches)
}

pub fn switch_branch(repo: &Path, name: &str, is_remote: bool) -> Result<String, String> {
    let safe_name = validate_ref_name(name)?;
    if is_remote {
        match run_git_write(repo, &["switch", "--track", safe_name]) {
            Ok(out) => Ok(out),
            Err(err) if err.contains("already exists") => {
                if let Some((_, local)) = safe_name.split_once('/') {
                    let safe_local = validate_ref_name(local)?;
                    run_git_write(repo, &["switch", safe_local])
                } else {
                    Err(err)
                }
            }
            Err(err) => Err(err),
        }
    } else {
        run_git_write(repo, &["switch", safe_name])
    }
}

pub fn create_branch(repo: &Path, name: &str, base: Option<&str>) -> Result<String, String> {
    let safe_name = validate_ref_name(name)?;
    run_git_read(repo, &["check-ref-format", "--branch", safe_name])
        .map_err(|_| format!("Invalid branch name: '{safe_name}'"))?;

    match base.map(str::trim).filter(|s| !s.is_empty()) {
        Some(b) => {
            let safe_base = validate_ref_name(b)?;
            run_git_write(repo, &["switch", "-c", safe_name, safe_base])
        }
        None => run_git_write(repo, &["switch", "-c", safe_name]),
    }
}

pub fn fetch(repo: &Path) -> Result<String, String> {
    run_git_write_with(repo, &["fetch", "--all", "--prune"], None, FETCH_TIMEOUT)
}

pub fn pull(repo: &Path) -> Result<String, String> {
    run_git_write(repo, &["pull"])
}

pub fn push(repo: &Path) -> Result<String, String> {
    match run_git_write(repo, &["push"]) {
        Ok(out) => Ok(out),
        Err(err) if err.contains("has no upstream branch") || err.contains("set-upstream") => {
            let branch_bytes = run_git_read(repo, &["branch", "--show-current"])?;
            let branch = String::from_utf8_lossy(&branch_bytes).trim().to_owned();
            if branch.is_empty() {
                run_git_write(repo, &["push", "-u", "origin", "HEAD"])
            } else {
                let safe_branch = validate_ref_name(&branch)?;
                run_git_write(repo, &["push", "-u", "origin", safe_branch])
            }
        }
        Err(err) => Err(err),
    }
}

fn is_unborn_head_error(err: &str) -> bool {
    let lower = err.to_lowercase();
    lower.contains("failed to resolve 'head'")
        || lower.contains("ambiguous argument 'head'")
        || lower.contains("not a valid object name head")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn make_temp_repo(label: &str) -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "gitdeck_actions_{label}_{}_{}",
            std::process::id(),
            nanos
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn rejects_flag_injection_and_invalid_branch_names() {
        assert!(validate_ref_name("-f").is_err());
        assert!(validate_ref_name("--orphan=main").is_err());
        assert!(validate_ref_name("feat..bar").is_err());
        assert!(validate_ref_name("feat bar").is_err());
        assert!(validate_ref_name("fix/1234-parser").is_ok());
    }

    #[test]
    fn discard_untracked_removes_dangling_symlink_and_dirs_safely() {
        let repo = make_temp_repo("discard");
        let dir = repo.join("untracked_dir");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("a.txt"), "hello").unwrap();

        let dangling = repo.join("dangling_link");
        symlink("/nonexistent/outside/target", &dangling).unwrap();

        discard_file(
            &repo,
            &FileChange {
                path: "dangling_link".into(),
                orig_path: None,
                status: ChangeKind::Untracked,
                staged: false,
            },
        )
        .unwrap();
        assert!(fs::symlink_metadata(&dangling).is_err());

        discard_file(
            &repo,
            &FileChange {
                path: "untracked_dir".into(),
                orig_path: None,
                status: ChangeKind::Untracked,
                staged: false,
            },
        )
        .unwrap();
        assert!(!dir.exists());

        // Path traversal must be rejected
        assert!(
            discard_file(
                &repo,
                &FileChange {
                    path: "../escape.txt".into(),
                    orig_path: None,
                    status: ChangeKind::Untracked,
                    staged: false,
                },
            )
            .is_err()
        );

        let _ = fs::remove_dir_all(&repo);
    }
}
