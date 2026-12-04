use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};

pub const SKIP_DIRS: &[&str] = &[
    "node_modules",
    "target",
    ".git",
    "dist",
    "build",
    "out",
    ".next",
    ".nuxt",
    ".turbo",
    ".cache",
    ".venv",
    "venv",
    "__pycache__",
    "vendor",
    ".idea",
    ".vscode",
    ".pnpm-store",
];

fn should_skip_dir(name: &str) -> bool {
    SKIP_DIRS.contains(&name)
}

fn has_git_marker(dir: &Path) -> bool {
    let marker = dir.join(".git");
    // Works for both standard `.git` directories and worktree/submodule `.git` files.
    fs::symlink_metadata(&marker).is_ok()
}

pub struct WorkspaceScan {
    pub repos: Vec<PathBuf>,
    /// Non-repo directories visited, in BFS order. A new repo can only show up inside one of them.
    pub containers: Vec<PathBuf>,
}

/// Discovers Git repositories under `root` up to `max_depth` directory levels.
/// When a directory contains `.git` (dir or file), it is recorded and its subtree
/// is not descended into further.
pub fn discover_repos(root: &Path, max_depth: usize) -> Vec<PathBuf> {
    scan_workspace(root, max_depth).repos
}

pub fn scan_workspace(root: &Path, max_depth: usize) -> WorkspaceScan {
    let mut repos = Vec::new();
    let mut containers = Vec::new();
    if !root.is_dir() {
        return WorkspaceScan { repos, containers };
    }

    let mut queue = VecDeque::new();
    queue.push_back((root.to_path_buf(), 0usize));

    while let Some((dir, depth)) = queue.pop_front() {
        if has_git_marker(&dir) {
            repos.push(dir);
            continue;
        }
        containers.push(dir.clone());

        if depth >= max_depth {
            continue;
        }

        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };

        for entry in entries.flatten() {
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if !ft.is_dir() || ft.is_symlink() {
                continue;
            }
            let name = entry.file_name();
            let Some(name_str) = name.to_str() else {
                continue;
            };
            if should_skip_dir(name_str) {
                continue;
            }
            queue.push_back((entry.path(), depth + 1));
        }
    }

    repos.sort_by(|a, b| {
        let rel_a = a.strip_prefix(root).unwrap_or(a);
        let rel_b = b.strip_prefix(root).unwrap_or(b);
        rel_a.cmp(rel_b)
    });
    WorkspaceScan { repos, containers }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn make_temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "gitdeck_discovery_{label}_{}_{}",
            std::process::id(),
            nanos
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn discovers_sibling_repos_under_non_git_parent_and_skips_ignored() {
        let root = make_temp_dir("multi");
        let repo_a = root.join("service-api");
        let repo_b = root.join("nested").join("web-app");
        let worktree_c = root.join("worktree-app");
        let ignored_nm = root.join("node_modules").join("fake-repo");
        let ignored_target = root.join("target").join("fake-target-repo");
        let nested_inside_repo = repo_a.join("subpackage");

        fs::create_dir_all(repo_a.join(".git")).unwrap();
        fs::create_dir_all(nested_inside_repo.join(".git")).unwrap();
        fs::create_dir_all(repo_b.join(".git")).unwrap();
        fs::create_dir_all(&worktree_c).unwrap();
        fs::write(worktree_c.join(".git"), "gitdir: ../.git/worktrees/wt").unwrap();
        fs::create_dir_all(ignored_nm.join(".git")).unwrap();
        fs::create_dir_all(ignored_target.join(".git")).unwrap();

        let scan = scan_workspace(&root, 4);
        assert_eq!(scan.repos, vec![repo_b, repo_a, worktree_c]);
        assert_eq!(scan.containers, vec![root.clone(), root.join("nested")]);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn discovers_root_when_root_is_itself_a_repo() {
        let root = make_temp_dir("root_repo");
        fs::create_dir_all(root.join(".git")).unwrap();
        fs::create_dir_all(root.join("child").join(".git")).unwrap();

        let found = discover_repos(&root, 4);
        assert_eq!(found, vec![root.clone()]);

        let _ = fs::remove_dir_all(&root);
    }
}
