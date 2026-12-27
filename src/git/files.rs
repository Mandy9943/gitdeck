//! Every file a search can reach, asked to git each time so it is never out of date.

use std::fs;
use std::path::{Path, PathBuf};

use super::discovery::scan_workspace;
use super::runner::run_git_read;

/// `root` is the repository, or the workspace for a file that belongs to none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundFile {
    pub root: PathBuf,
    pub path: String,
}

impl FoundFile {
    pub fn full_path(&self) -> PathBuf {
        self.root.join(&self.path)
    }
}

/// The files of a repository, new ones included and ignored ones not.
pub fn list_files(repo: &Path) -> Result<Vec<String>, String> {
    let listed = run_git_read(repo, &["ls-files", "-co", "--exclude-standard", "-z"])?;
    let mut files: Vec<String> = listed
        .split(|&b| b == 0)
        .filter_map(|path| std::str::from_utf8(path).ok())
        // Git also lists what was deleted without telling it, submodules and nested repos.
        .filter(|path| !path.is_empty() && repo.join(path).is_file())
        .map(str::to_owned)
        .collect();
    // A file with conflicts comes once per version.
    files.dedup();
    Ok(files)
}

/// The files of the workspace that are in no repository.
pub fn list_loose_files(workspace: &Path, max_depth: usize) -> Vec<String> {
    scan_workspace(workspace, max_depth)
        .containers
        .iter()
        .filter_map(|dir| fs::read_dir(dir).ok())
        .flat_map(|entries| entries.flatten())
        .map(|entry| entry.path())
        .filter(|path| path.is_file())
        .filter_map(|path| Some(path.strip_prefix(workspace).ok()?.to_str()?.to_owned()))
        .collect()
}
