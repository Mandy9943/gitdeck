use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use gitdeck::git::{ChangeKind, DiffSource, actions, diff, discovery, log, status, worktree};

struct TempWorkspace {
    path: PathBuf,
}

impl TempWorkspace {
    fn new(label: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "gitdeck_integ_{label}_{}_{}",
            std::process::id(),
            nanos
        ));
        fs::create_dir_all(&path).unwrap();
        Self { path }
    }
}

impl Drop for TempWorkspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn run_git(repo: &Path, args: &[&str]) {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {:?} failed in {}: {}",
        args,
        repo.display(),
        String::from_utf8_lossy(&out.stderr)
    );
}

fn init_repo(dir: &Path) {
    fs::create_dir_all(dir).unwrap();
    let out = Command::new("git")
        .arg("init")
        .arg("-b")
        .arg("main")
        .arg(dir)
        .output()
        .unwrap();
    assert!(out.status.success());
    run_git(dir, &["config", "user.name", "GitDeck Test"]);
    run_git(dir, &["config", "user.email", "test@gitdeck.local"]);
    run_git(dir, &["config", "commit.gpgsign", "false"]);
}

#[test]
fn multi_repo_end_to_end_workflow() {
    let ws = TempWorkspace::new("workflow");
    let backend = ws.path.join("service-api");
    let frontend = ws.path.join("web-app");
    init_repo(&backend);
    init_repo(&frontend);

    // 1. Discovery finds both sibling repos under non-git parent
    let discovered = discovery::discover_repos(&ws.path, 4);
    assert_eq!(discovered, vec![backend.clone(), frontend.clone()]);

    // 2. Untracked file -> Untracked diff -> Stage -> Staged diff -> Commit
    fs::create_dir_all(backend.join("src")).unwrap();
    fs::write(
        backend.join("src/index.ts"),
        "export const version = 1;\nexport const name = 'app';\n",
    )
    .unwrap();
    fs::write(frontend.join("README.md"), "# Frontend\n").unwrap();

    let st_b = status::get_repo_status(&backend).unwrap();
    assert_eq!(st_b.untracked.len(), 1);
    assert_eq!(st_b.untracked[0].path, "src/index.ts");

    let untracked_diff = diff::load_diff(
        &backend,
        DiffSource::Untracked {
            path: "src/index.ts".into(),
        },
        false,
    )
    .unwrap()
    .doc;
    assert_eq!(untracked_diff.additions, 2);
    assert_eq!(untracked_diff.deletions, 0);

    actions::stage_file(&backend, "src/index.ts").unwrap();
    let st_b2 = status::get_repo_status(&backend).unwrap();
    assert_eq!(st_b2.staged.len(), 1);
    assert_eq!(st_b2.staged[0].status, ChangeKind::Added);

    let staged_diff = diff::load_diff(
        &backend,
        DiffSource::Staged {
            path: "src/index.ts".into(),
            orig_path: None,
        },
        false,
    )
    .unwrap()
    .doc;
    assert_eq!(staged_diff.additions, 2);

    actions::commit(&backend, "feat: initial backend").unwrap();
    actions::stage_file(&frontend, "README.md").unwrap();
    actions::commit(&frontend, "chore: initial frontend").unwrap();

    // 3. Create branch, modify file, check Unstaged diff, commit, verify log & commit files
    actions::create_branch(&backend, "fix/parser", None).unwrap();
    let branches = actions::list_branches(&backend).unwrap();
    assert!(
        branches
            .iter()
            .any(|b| b.name == "fix/parser" && b.is_current)
    );
    assert!(branches.iter().any(|b| b.name == "main" && !b.is_current));

    fs::write(
        backend.join("src/index.ts"),
        "export const version = 2;\nexport const name = 'app-v2';\n",
    )
    .unwrap();
    let unstaged_diff = diff::load_diff(
        &backend,
        DiffSource::Unstaged {
            path: "src/index.ts".into(),
        },
        false,
    )
    .unwrap()
    .doc;
    assert_eq!(unstaged_diff.additions, 2);
    assert_eq!(unstaged_diff.deletions, 2);

    actions::stage_all(&backend).unwrap();
    actions::commit(&backend, "fix(parser): bump version").unwrap();

    let commits = log::get_commit_log(&backend, 50, 0, true).unwrap();
    assert_eq!(commits.len(), 2);
    assert_eq!(commits[0].subject, "fix(parser): bump version");
    assert!(commits[0].is_head);
    assert_eq!(commits[1].subject, "feat: initial backend");

    let head_files = log::get_commit_files(&backend, &commits[0].hash).unwrap();
    assert_eq!(head_files.len(), 1);
    assert_eq!(head_files[0].path, "src/index.ts");
    assert_eq!(head_files[0].status, ChangeKind::Modified);

    let root_files = log::get_commit_files(&backend, &commits[1].hash).unwrap();
    assert_eq!(root_files.len(), 1);
    assert_eq!(root_files[0].status, ChangeKind::Added);

    let commit_diff = diff::load_diff(
        &backend,
        DiffSource::CommitFile {
            hash: commits[0].hash.clone(),
            parent_hash: commits[0].parents.first().cloned(),
            path: "src/index.ts".into(),
            orig_path: None,
        },
        false,
    )
    .unwrap()
    .doc;
    assert_eq!(commit_diff.additions, 2);
    assert_eq!(commit_diff.deletions, 2);

    // 4. Switch back to main and verify status
    actions::switch_branch(&backend, "main", false).unwrap();
    let st_main = status::get_repo_status(&backend).unwrap();
    assert_eq!(st_main.branch, "main");
    assert!(!st_main.has_changes());
}

#[test]
fn file_tree_reaches_ignored_files_and_creates_only_inside_repo() {
    let ws = TempWorkspace::new("filetree");
    let repo = ws.path.join("app");
    init_repo(&repo);
    fs::create_dir_all(repo.join("src")).unwrap();
    fs::write(repo.join("src/main.rs"), "fn main() {}\n").unwrap();
    fs::write(repo.join(".gitignore"), ".env\n").unwrap();
    fs::write(repo.join(".env"), "API_URL=http://localhost\n").unwrap();
    fs::write(repo.join("Zeta.txt"), "z\n").unwrap();

    let names: Vec<String> = worktree::list_dir(&repo, "")
        .unwrap()
        .into_iter()
        .map(|e| e.name)
        .collect();
    assert_eq!(names, ["src", ".env", ".gitignore", "Zeta.txt"]);

    let ignored = diff::load_diff(
        &repo,
        DiffSource::WorkingFile {
            path: ".env".to_owned(),
        },
        false,
    )
    .unwrap();
    assert_eq!(
        ignored.editor_seed.as_deref(),
        Some("API_URL=http://localhost\n")
    );

    worktree::create_file(&repo, "src/settings.toml").unwrap();
    assert_eq!(fs::read(repo.join("src/settings.toml")).unwrap(), b"");

    assert!(worktree::create_file(&repo, "Zeta.txt").is_err());
    assert_eq!(fs::read(repo.join("Zeta.txt")).unwrap(), b"z\n");

    assert!(worktree::create_file(&repo, "../escaped.txt").is_err());
    assert!(!ws.path.join("escaped.txt").exists());

    assert!(worktree::create_file(&repo, ".git/hooks/pre-commit").is_err());
    assert!(!repo.join(".git/hooks/pre-commit").exists());
}

#[test]
fn workspace_tree_reaches_files_outside_every_repo() {
    let ws = TempWorkspace::new("wstree");
    let repo = ws.path.join("services").join("api");
    init_repo(&repo);
    fs::write(ws.path.join("notes.md"), "# todo\n").unwrap();
    fs::create_dir_all(ws.path.join("docs")).unwrap();
    fs::write(ws.path.join("docs/plan.txt"), "plan\n").unwrap();

    let names: Vec<String> = worktree::list_dir(&ws.path, "")
        .unwrap()
        .into_iter()
        .map(|e| e.name)
        .collect();
    assert_eq!(names, ["docs", "services", "notes.md"]);

    // A file outside any repo loads straight from disk, with no git involved.
    let loose = diff::load_diff(
        &ws.path,
        DiffSource::LooseFile {
            path: "docs/plan.txt".to_owned(),
        },
        false,
    )
    .unwrap();
    assert_eq!(loose.editor_seed.as_deref(), Some("plan\n"));
    assert_eq!((loose.doc.additions, loose.doc.deletions), (0, 0));

    let repos = [repo.as_path()];
    assert_eq!(worktree::owning_repo(&ws.path, "notes.md", repos), None);
    assert_eq!(worktree::owning_repo(&ws.path, "services", repos), None);
    assert_eq!(worktree::owning_repo(&ws.path, "services/api", repos), None);
    assert_eq!(
        worktree::owning_repo(&ws.path, "services/api/src/lib.rs", repos),
        Some((repo.as_path(), "src/lib.rs".to_owned()))
    );

    // The innermost repo wins when repos are nested.
    let nested = repo.join("vendor").join("lib");
    let both = [repo.as_path(), nested.as_path()];
    assert_eq!(
        worktree::owning_repo(&ws.path, "services/api/vendor/lib/x.rs", both),
        Some((nested.as_path(), "x.rs".to_owned()))
    );

    worktree::create_file(&ws.path, "docs/new.txt").unwrap();
    assert!(ws.path.join("docs/new.txt").exists());
    assert!(worktree::create_file(&ws.path, "services/api/.git/config").is_err());
}
