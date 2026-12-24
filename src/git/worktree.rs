use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};

use super::resolve_repo_path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirEntry {
    pub name: String,
    pub is_dir: bool,
}

/// The folder a file tree browses: the whole opened workspace, or one repository.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum TreeRoot {
    Workspace(PathBuf),
    Repo(PathBuf),
}

impl TreeRoot {
    pub fn path(&self) -> &Path {
        match self {
            Self::Workspace(p) | Self::Repo(p) => p,
        }
    }
}

pub fn join_rel(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        name.to_owned()
    } else {
        format!("{dir}/{name}")
    }
}

fn reject_git_internals(rel_path: &str) -> Result<(), String> {
    if Path::new(rel_path)
        .components()
        .any(|c| c.as_os_str() == ".git")
    {
        return Err(format!("'{rel_path}' is inside .git"));
    }
    Ok(())
}

/// Lists one working-tree directory (`""` is the repo root), directories first.
/// Git-ignored entries are included; only `.git` itself is hidden.
pub fn list_dir(repo: &Path, rel_dir: &str) -> Result<Vec<DirEntry>, String> {
    reject_git_internals(rel_dir)?;
    let full = if rel_dir.is_empty() {
        repo.to_path_buf()
    } else {
        resolve_repo_path(repo, rel_dir, false)?
    };
    let reader =
        fs::read_dir(&full).map_err(|e| format!("Failed to read {}: {e}", full.display()))?;

    let mut entries = Vec::new();
    for item in reader {
        let item = item.map_err(|e| format!("Failed to read {}: {e}", full.display()))?;
        let name = item.file_name().to_string_lossy().into_owned();
        if name == ".git" {
            continue;
        }
        // file_type() does not follow symlinks, so a linked directory is listed as a
        // file and can never be expanded outside the repo.
        let is_dir = item.file_type().is_ok_and(|t| t.is_dir());
        entries.push(DirEntry { name, is_dir });
    }
    entries.sort_by_cached_key(|e| (!e.is_dir, e.name.to_lowercase()));
    Ok(entries)
}

/// Creates an empty file inside `repo`. Fails if it already exists, so an existing
/// file is never truncated.
pub fn create_file(repo: &Path, rel_path: &str) -> Result<(), String> {
    reject_git_internals(rel_path)?;
    let full = resolve_repo_path(repo, rel_path, false)?;
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&full)
        .map(|_| ())
        .map_err(|e| format!("Failed to create {}: {e}", full.display()))
}

/// The path of an existing file as the workspace sees it, or `None` when it lives outside.
pub fn workspace_relative(workspace: &Path, path: &Path) -> Option<String> {
    let workspace = workspace.canonicalize().ok()?;
    let path = path.canonicalize().ok()?;
    Some(path.strip_prefix(workspace).ok()?.to_str()?.to_owned())
}

/// Maps a workspace-relative path to the deepest repository in `repo_roots` that
/// contains it, returning that root and the path relative to it. `None` means the
/// path belongs to no repository (or is a repository root itself).
pub fn owning_repo<'a>(
    workspace: &Path,
    rel_path: &str,
    repo_roots: impl IntoIterator<Item = &'a Path>,
) -> Option<(&'a Path, String)> {
    let full = workspace.join(rel_path);
    repo_roots
        .into_iter()
        .filter_map(|root| {
            let inner = full.strip_prefix(root).ok()?;
            let parts: Vec<&str> = inner
                .components()
                .map(|c| c.as_os_str().to_str())
                .collect::<Option<_>>()?;
            (!parts.is_empty()).then(|| (root, parts.join("/")))
        })
        .max_by_key(|(root, _)| root.as_os_str().len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_paths_inside_the_workspace_open_here() {
        let base = std::env::temp_dir().join(format!("gitdeck-inside-{}", std::process::id()));
        let ws = base.join("ws");
        fs::create_dir_all(ws.join("repo")).unwrap();
        fs::create_dir_all(base.join("other")).unwrap();
        fs::write(ws.join("repo/a.rs"), "").unwrap();
        fs::write(base.join("other/a.rs"), "").unwrap();
        std::os::unix::fs::symlink(base.join("other"), ws.join("link")).unwrap();
        let inside = |path: &str| workspace_relative(&ws, &ws.join(path));
        assert_eq!(inside("repo/../repo/a.rs").as_deref(), Some("repo/a.rs"));
        assert_eq!(inside("../other/a.rs"), None);
        assert_eq!(inside("link/a.rs"), None, "it really lives outside");
        assert_eq!(inside("repo/gone.rs"), None);
        fs::remove_dir_all(&base).unwrap();
    }
}
