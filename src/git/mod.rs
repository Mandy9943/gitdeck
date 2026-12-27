pub mod actions;
pub mod diff;
pub mod discovery;
pub mod files;
pub mod grep;
pub mod hunk;
pub mod log;
pub mod runner;
pub mod status;
pub mod worktree;

use std::fs;
use std::path::{Component, Path, PathBuf};

/// Resolves `rel_path` strictly inside `repo`, rejecting path traversal (`..`),
/// absolute/prefix components, intermediate directory symlinks escaping `repo`,
/// and (unless `allow_symlink_leaf` is true) symlink leaf targets.
pub fn resolve_repo_path(
    repo: &Path,
    rel_path: &str,
    allow_symlink_leaf: bool,
) -> Result<PathBuf, String> {
    if rel_path.is_empty() {
        return Err("Empty repository path".to_owned());
    }
    let rel = Path::new(rel_path);
    let mut has_normal = false;
    for comp in rel.components() {
        match comp {
            Component::Normal(_) => has_normal = true,
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(format!("Unsafe path component in '{rel_path}'"));
            }
        }
    }
    if !has_normal {
        return Err(format!("Invalid repository path '{rel_path}'"));
    }

    let repo_canon = fs::canonicalize(repo)
        .map_err(|e| format!("Cannot resolve repository root {}: {e}", repo.display()))?;
    let joined = repo.join(rel);

    // Verify the deepest existing ancestor stays inside `repo_canon`.
    let mut ancestor = if allow_symlink_leaf {
        joined.parent().unwrap_or(repo)
    } else {
        joined.as_path()
    };
    while !ancestor.exists() {
        match ancestor.parent() {
            Some(p) => ancestor = p,
            None => break,
        }
    }
    let ancestor_canon = fs::canonicalize(ancestor)
        .map_err(|e| format!("Cannot resolve path ancestor {}: {e}", ancestor.display()))?;
    if !ancestor_canon.starts_with(&repo_canon) {
        return Err(format!("Path '{rel_path}' escapes repository directory"));
    }

    if !allow_symlink_leaf
        && let Ok(meta) = fs::symlink_metadata(&joined)
        && meta.file_type().is_symlink()
    {
        return Err(format!("Refusing symlink target '{rel_path}'"));
    }

    Ok(joined)
}

/// The repository's own git directory: `.git`, or where a worktree's `.git` file points.
pub fn resolve_git_dir(repo: &Path) -> Option<PathBuf> {
    let dot_git = repo.join(".git");
    if dot_git.is_dir() {
        return Some(dot_git);
    }
    if dot_git.is_file()
        && let Ok(content) = fs::read_to_string(&dot_git)
        && let Some(raw) = content
            .lines()
            .next()
            .and_then(|l| l.strip_prefix("gitdir:"))
    {
        let candidate = PathBuf::from(raw.trim());
        let resolved = if candidate.is_absolute() {
            candidate
        } else {
            repo.join(candidate)
        };
        if resolved.is_dir() {
            return Some(resolved);
        }
    }
    None
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RepoId(pub usize);

#[derive(Debug, Clone)]
pub struct RepoEntry {
    pub id: RepoId,
    pub name: String,
    pub root: PathBuf,
    pub rel_path: String,
    pub enabled: bool,
    pub status: RepoStatus,
    pub loading: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct RepoStatus {
    pub branch: String,
    pub detached: bool,
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    pub staged: Vec<FileChange>,
    pub unstaged: Vec<FileChange>,
    pub untracked: Vec<FileChange>,
    pub conflicted: Vec<FileChange>,
    pub stash_count: usize,
    pub operation: Option<RepoOperation>,
}

/// Something git left half done, waiting for the user to resolve conflicts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepoOperation {
    Merge,
    Rebase,
    CherryPick,
    Revert,
}

impl RepoOperation {
    /// Its git subcommand, which also names it for the user.
    pub fn command(self) -> &'static str {
        match self {
            Self::Merge => "merge",
            Self::Rebase => "rebase",
            Self::CherryPick => "cherry-pick",
            Self::Revert => "revert",
        }
    }
}

/// Which version of a conflicted file to keep.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictSide {
    Ours,
    Theirs,
}

impl ConflictSide {
    /// Whose version it is. A rebase replays your commits on the other branch, so there
    /// git calls yours "theirs".
    pub fn describe(self, operation: Option<RepoOperation>) -> &'static str {
        match (self, operation == Some(RepoOperation::Rebase)) {
            (Self::Ours, false) => "the version of your current branch (HEAD)",
            (Self::Theirs, false) => "the incoming version",
            (Self::Ours, true) => "the version of the branch you are rebasing onto",
            (Self::Theirs, true) => "the version of your own commit being rebased",
        }
    }
}

impl RepoStatus {
    pub fn total_changes(&self) -> usize {
        self.staged.len() + self.unstaged.len() + self.untracked.len() + self.conflicted.len()
    }

    pub fn working_changes_count(&self) -> usize {
        self.unstaged.len() + self.untracked.len() + self.conflicted.len()
    }

    pub fn has_changes(&self) -> bool {
        self.total_changes() > 0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeKind {
    Modified,
    Added,
    Deleted,
    Renamed,
    Copied,
    Untracked,
    Conflicted,
}

impl ChangeKind {
    pub fn from_status_char(c: char) -> Self {
        match c {
            'M' | 'T' => Self::Modified,
            'A' => Self::Added,
            'D' => Self::Deleted,
            'R' => Self::Renamed,
            'C' => Self::Copied,
            'U' => Self::Conflicted,
            '?' => Self::Untracked,
            _ => Self::Modified,
        }
    }

    pub fn short_code(self) -> &'static str {
        match self {
            Self::Modified => "M",
            Self::Added => "A",
            Self::Deleted => "D",
            Self::Renamed => "R",
            Self::Copied => "C",
            Self::Untracked => "U",
            Self::Conflicted => "!",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Modified => "Modified",
            Self::Added => "Added",
            Self::Deleted => "Deleted",
            Self::Renamed => "Renamed",
            Self::Copied => "Copied",
            Self::Untracked => "Untracked",
            Self::Conflicted => "Conflicted",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileChange {
    pub path: String,
    pub orig_path: Option<String>,
    pub status: ChangeKind,
    pub staged: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RefKind {
    Head,
    LocalBranch,
    RemoteBranch,
    Tag,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitRef {
    pub name: String,
    pub kind: RefKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LaneSegment {
    pub lane: usize,
    pub color_idx: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LaneEdge {
    pub from_lane: usize,
    pub to_lane: usize,
    pub color_idx: usize,
}

#[derive(Debug, Clone)]
pub struct CommitNode {
    pub hash: String,
    pub short_hash: String,
    pub parents: Vec<String>,
    pub author: String,
    pub date_relative: String,
    pub date_iso: String,
    pub subject: String,
    pub refs: Vec<GitRef>,
    pub is_head: bool,
    pub lane: usize,
    pub color_idx: usize,
    /// Pass-through / vertical lane segments entering and leaving this row.
    pub active_lanes: Vec<LaneSegment>,
    /// Edges from top of this row into `lane` (converging branches).
    pub incoming_edges: Vec<LaneEdge>,
    /// Edges from `lane` (or continuing lanes) toward the bottom of this row.
    pub connections: Vec<LaneEdge>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitFile {
    pub path: String,
    pub orig_path: Option<String>,
    pub status: ChangeKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchInfo {
    pub name: String,
    pub is_current: bool,
    pub is_remote: bool,
    pub upstream: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiffSource {
    Unstaged {
        path: String,
    },
    Staged {
        path: String,
        orig_path: Option<String>,
    },
    Untracked {
        path: String,
    },
    CommitFile {
        hash: String,
        parent_hash: Option<String>,
        path: String,
        orig_path: Option<String>,
    },
    /// A working-tree file opened from the file tree, whatever its git status
    /// (clean, ignored, untracked or modified).
    WorkingFile {
        path: String,
    },
    /// A file of the opened folder that belongs to no repository. `path` is relative
    /// to the workspace root, which the tab uses as its root; git is never consulted.
    LooseFile {
        path: String,
    },
}

impl DiffSource {
    pub fn file_path(&self) -> &str {
        match self {
            Self::Unstaged { path }
            | Self::Staged { path, .. }
            | Self::Untracked { path }
            | Self::CommitFile { path, .. }
            | Self::WorkingFile { path }
            | Self::LooseFile { path } => path,
        }
    }

    /// Path of the file on disk when the tab's right side is the working copy.
    pub fn working_path(&self) -> Option<&str> {
        match self {
            Self::Unstaged { path }
            | Self::Untracked { path }
            | Self::WorkingFile { path }
            | Self::LooseFile { path } => Some(path),
            Self::Staged { .. } | Self::CommitFile { .. } => None,
        }
    }

    pub fn is_working_tree_editable(&self) -> bool {
        self.working_path().is_some()
    }

    /// False for historical versions: the file on disk may differ from what the tab shows.
    pub fn shows_working_copy(&self) -> bool {
        !matches!(self, Self::CommitFile { .. })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InlineSpan {
    pub text: String,
    pub emphasized: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffLineKind {
    Context,
    Added,
    Removed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffSideLine {
    pub line_no: Option<usize>,
    pub spans: Vec<InlineSpan>,
    pub kind: DiffLineKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffRow {
    pub left: Option<DiffSideLine>,
    pub right: Option<DiffSideLine>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InlineRow {
    pub old_line: Option<usize>,
    pub new_line: Option<usize>,
    pub spans: Vec<InlineSpan>,
    pub kind: DiffLineKind,
}

#[derive(Debug, Clone)]
pub struct DiffDocument {
    pub title: String,
    pub subtitle: String,
    pub repo_root: PathBuf,
    pub file_path: String,
    pub source: DiffSource,
    pub rows: Vec<DiffRow>,
    pub inline_rows: Vec<InlineRow>,
    pub hunk_starts: Vec<usize>,
    pub inline_hunk_starts: Vec<usize>,
    pub additions: usize,
    pub deletions: usize,
    pub is_binary: bool,
    pub is_too_large: bool,
    pub is_valid_utf8: bool,
    pub file_size_bytes: u64,
    /// Identifies the two texts compared, to act on a hunk only if they are still these.
    pub fingerprint: u64,
}
