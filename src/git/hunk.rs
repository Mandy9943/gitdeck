//! Stages, unstages or discards one hunk of a file's diff.

use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::Path;

use similar::{DiffOp, TextDiff};

use super::resolve_repo_path;
use super::runner::{WRITE_TIMEOUT, run_git_read, run_git_write, run_git_write_with};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HunkAction {
    Stage,
    Unstage,
    Discard,
}

/// One hunk of the diff on screen.
#[derive(Debug, Clone)]
pub struct HunkRef {
    pub path: String,
    /// The old name of a staged rename, which is where its HEAD version is.
    pub orig_path: Option<String>,
    pub index: usize,
    /// `diff_fingerprint` of the diff the user saw: if the file changed since, the
    /// same index may be another hunk.
    pub fingerprint: u64,
}

pub fn diff_fingerprint(left: &str, right: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    left.hash(&mut hasher);
    right.hash(&mut hasher);
    hasher.finish()
}

pub fn apply_hunk(repo: &Path, action: HunkAction, hunk: &HunkRef) -> Result<String, String> {
    let path = hunk.path.as_str();
    let mode = index_mode(repo, path)?;
    let index_text = read_blob(repo, &format!(":0:{path}"))?;
    if action != HunkAction::Unstage {
        check_same_format(repo, path, &index_text)?;
    }
    match action {
        HunkAction::Stage => {
            let working = read_working_text(repo, path)?;
            check_unchanged(hunk, &index_text, &working)?;
            let staged = with_one_hunk(&index_text, &working, hunk.index, Side::New)?;
            // The working copy still needs the repo's filters (line endings), hence --path.
            let filter = format!("--path={path}");
            write_index(
                repo,
                path,
                &mode,
                staged,
                &["hash-object", "-w", "--stdin", &filter],
            )?;
            Ok("hunk staged".to_owned())
        }
        HunkAction::Unstage => {
            let head_path = hunk.orig_path.as_deref().unwrap_or(path);
            let head = read_blob(repo, &format!("HEAD:{head_path}"))
                .map_err(|_| "This file is new; unstage it as a whole".to_owned())?;
            check_unchanged(hunk, &head, &index_text)?;
            let unstaged = with_one_hunk(&head, &index_text, hunk.index, Side::Old)?;
            write_index(
                repo,
                path,
                &mode,
                unstaged,
                &["hash-object", "-w", "--stdin"],
            )?;
            Ok("hunk unstaged".to_owned())
        }
        HunkAction::Discard => {
            let working = read_working_text(repo, path)?;
            check_unchanged(hunk, &index_text, &working)?;
            let kept = with_one_hunk(&index_text, &working, hunk.index, Side::Old)?;
            let full = resolve_repo_path(repo, path, false)?;
            fs::write(&full, kept).map_err(|e| format!("Failed to write {path}: {e}"))?;
            Ok("hunk discarded".to_owned())
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Old,
    New,
}

/// The file with hunk `index` taken from `side` and every other hunk from the opposite
/// one. Hunks are numbered as the diff view does: runs of changes between equal lines.
fn with_one_hunk(old: &str, new: &str, index: usize, side: Side) -> Result<String, String> {
    let diff = TextDiff::from_lines(old, new);
    let mut text = String::with_capacity(old.len().max(new.len()));
    let mut hunks_seen = 0;
    let mut in_hunk = false;
    for op in diff.ops() {
        if matches!(op, DiffOp::Equal { .. }) {
            in_hunk = false;
        } else if !in_hunk {
            in_hunk = true;
            hunks_seen += 1;
        }
        let selected = in_hunk && hunks_seen == index + 1;
        let take_new = selected == (side == Side::New);
        let lines = if take_new {
            op.new_range()
                .filter_map(|i| diff.new_slice(i))
                .collect::<String>()
        } else {
            op.old_range()
                .filter_map(|i| diff.old_slice(i))
                .collect::<String>()
        };
        text.push_str(&lines);
    }
    if index >= hunks_seen {
        return Err("That hunk is no longer in the diff".to_owned());
    }
    Ok(text)
}

fn check_unchanged(hunk: &HunkRef, left: &str, right: &str) -> Result<(), String> {
    if diff_fingerprint(left, right) == hunk.fingerprint {
        Ok(())
    } else {
        Err("The file changed since this diff was shown; review it and try again".to_owned())
    }
}

/// Git may store a file differently from how it checks it out (line endings, LFS); lines
/// of one cannot be mixed with the other.
fn check_same_format(repo: &Path, path: &str, index_text: &str) -> Result<(), String> {
    let spec = format!(":0:{path}");
    if run_git_read(repo, &["cat-file", "--filters", &spec])? == index_text.as_bytes() {
        Ok(())
    } else {
        Err("Git converts this file on checkout; stage or discard it as a whole".to_owned())
    }
}

fn read_blob(repo: &Path, spec: &str) -> Result<String, String> {
    String::from_utf8(run_git_read(repo, &["cat-file", "blob", spec])?)
        .map_err(|_| "Hunks need a UTF-8 file".to_owned())
}

fn read_working_text(repo: &Path, path: &str) -> Result<String, String> {
    let full = resolve_repo_path(repo, path, false)?;
    if !full.exists() {
        return Err("The file was deleted; stage or discard it as a whole".to_owned());
    }
    fs::read_to_string(&full).map_err(|e| format!("Failed to read {path}: {e}"))
}

/// File mode of `path` in the index, when it is there without conflicts.
fn index_mode(repo: &Path, path: &str) -> Result<String, String> {
    let out = run_git_read(
        repo,
        &["--literal-pathspecs", "ls-files", "-s", "-z", "--", path],
    )?;
    let text = String::from_utf8_lossy(&out);
    let mut fields = text.split([' ', '\t']);
    match (fields.next(), fields.next(), fields.next()) {
        (Some(mode), Some(_hash), Some("0")) => Ok(mode.to_owned()),
        (Some(_), Some(_), Some(_)) => Err("Resolve the conflict first".to_owned()),
        _ => Err("The file is not tracked; use the whole-file actions".to_owned()),
    }
}

fn write_index(
    repo: &Path,
    path: &str,
    mode: &str,
    text: String,
    hash_args: &[&str],
) -> Result<(), String> {
    let hash = run_git_write_with(repo, hash_args, Some(text.into_bytes()), WRITE_TIMEOUT)?;
    // Filters may print warnings after the hash.
    let hash = hash.lines().next().unwrap_or_default();
    let entry = format!("{mode},{hash},{path}");
    run_git_write(repo, &["update-index", "--cacheinfo", &entry]).map(|_| ())
}
