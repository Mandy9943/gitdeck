use std::fs;
use std::path::Path;

use super::runner::{run_git_read, run_git_write};
use super::{BranchInfo, ChangeKind, FileChange, resolve_repo_path};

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

pub fn stage_file(repo: &Path, path: &str) -> Result<String, String> {
    run_git_write(repo, &["add", "--", path])
}

pub fn unstage_file(repo: &Path, path: &str) -> Result<String, String> {
    match run_git_write(repo, &["reset", "-q", "HEAD", "--", path]) {
        Ok(out) => Ok(out),
        Err(err) if is_unborn_head_error(&err) => {
            run_git_write(repo, &["rm", "--cached", "-q", "--", path])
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
        run_git_write(repo, &["restore", "--worktree", "--", &change.path])
    }
}

pub fn commit(repo: &Path, message: &str) -> Result<String, String> {
    let trimmed = message.trim();
    if trimmed.is_empty() {
        return Err("Commit message cannot be empty".to_owned());
    }
    run_git_write(repo, &["commit", "-m", trimmed])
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
    run_git_write(repo, &["fetch", "--all", "--prune"])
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
