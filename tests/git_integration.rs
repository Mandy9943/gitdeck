use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use gitdeck::git::hunk::{HunkAction, HunkRef, apply_hunk};
use gitdeck::git::{
    ChangeKind, ConflictSide, DiffSource, RepoOperation, actions, diff, discovery, files,
    grep::{self, SearchQuery},
    log, status, worktree,
};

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

    actions::commit(&backend, "feat: initial backend", false).unwrap();
    actions::stage_file(&frontend, "README.md").unwrap();
    actions::commit(&frontend, "chore: initial frontend", false).unwrap();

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
    actions::commit(&backend, "fix(parser): bump version", false).unwrap();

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

fn commit_file(repo: &Path, path: &str, text: &str) {
    let full = repo.join(path);
    fs::create_dir_all(full.parent().unwrap()).unwrap();
    fs::write(full, text).unwrap();
    actions::stage_file(repo, path).unwrap();
    actions::commit(repo, "edit", false).unwrap();
}

fn read(repo: &Path, path: &str) -> String {
    fs::read_to_string(repo.join(path)).unwrap()
}

#[test]
fn file_actions_touch_only_the_exact_path() {
    let ws = TempWorkspace::new("paths");
    let repo = ws.path.join("app");
    init_repo(&repo);
    // As a git pattern, `[id]` also matches the folder `i`.
    commit_file(&repo, "app/[id]/page.ts", "old\n");
    commit_file(&repo, "app/i/page.ts", "old\n");
    fs::write(repo.join("app/[id]/page.ts"), "new\n").unwrap();
    fs::write(repo.join("app/i/page.ts"), "new\n").unwrap();

    let changes = status::get_repo_status(&repo).unwrap().unstaged;
    let dynamic = changes.iter().find(|c| c.path.contains("[id]")).unwrap();
    actions::discard_file(&repo, dynamic).unwrap();

    assert_eq!(read(&repo, "app/[id]/page.ts"), "old\n");
    assert_eq!(read(&repo, "app/i/page.ts"), "new\n");
}

#[test]
fn unstaging_a_rename_also_unstages_the_old_name() {
    let ws = TempWorkspace::new("rename");
    let repo = ws.path.join("app");
    init_repo(&repo);
    commit_file(&repo, "old.txt", "some content\n");
    run_git(&repo, &["mv", "old.txt", "new.txt"]);

    let staged = status::get_repo_status(&repo).unwrap().staged;
    assert_eq!(staged[0].orig_path.as_deref(), Some("old.txt"));
    actions::unstage_file(&repo, "new.txt", staged[0].orig_path.as_deref()).unwrap();

    assert!(status::get_repo_status(&repo).unwrap().staged.is_empty());
}

#[test]
fn a_hunk_is_staged_unstaged_and_discarded_on_its_own() {
    let ws = TempWorkspace::new("hunks");
    let repo = ws.path.join("app");
    init_repo(&repo);
    let path = "f.txt";
    commit_file(&repo, path, "a\nb\nc\nd\ne");
    fs::write(repo.join(path), "A\nb\nc\nd\nE\nextra").unwrap();

    let hunk = |source: DiffSource, index: usize| HunkRef {
        path: path.to_owned(),
        orig_path: None,
        index,
        fingerprint: diff::load_diff(&repo, source, false)
            .unwrap()
            .doc
            .fingerprint,
    };
    let unstaged = || DiffSource::Unstaged { path: path.into() };
    let staged = || DiffSource::Staged {
        path: path.into(),
        orig_path: None,
    };
    let index_text = || {
        let doc = diff::load_diff(&repo, staged(), false).unwrap();
        doc.right_raw
    };

    apply_hunk(&repo, HunkAction::Stage, &hunk(unstaged(), 1)).unwrap();
    assert_eq!(index_text(), "a\nb\nc\nd\nE\nextra");
    assert_eq!(read(&repo, path), "A\nb\nc\nd\nE\nextra");

    apply_hunk(&repo, HunkAction::Unstage, &hunk(staged(), 0)).unwrap();
    assert_eq!(index_text(), "a\nb\nc\nd\ne");

    // Checked out with CRLF, stored with LF: a hunk would mix both in the file.
    fs::write(repo.join(".gitattributes"), "f.txt eol=crlf\n").unwrap();
    let converted = hunk(unstaged(), 0);
    assert!(apply_hunk(&repo, HunkAction::Discard, &converted).is_err());
    fs::remove_file(repo.join(".gitattributes")).unwrap();

    let seen = hunk(unstaged(), 0);
    apply_hunk(&repo, HunkAction::Discard, &seen).unwrap();
    assert_eq!(read(&repo, path), "a\nb\nc\nd\nE\nextra");

    // The same reference again: the file is no longer the one it was taken from.
    assert!(apply_hunk(&repo, HunkAction::Discard, &seen).is_err());
    assert_eq!(read(&repo, path), "a\nb\nc\nd\nE\nextra");
}

#[test]
fn a_conflicted_merge_is_resolved_or_aborted() {
    let ws = TempWorkspace::new("conflict");
    let repo = ws.path.join("app");
    init_repo(&repo);
    commit_file(&repo, "both.txt", "base\n");
    commit_file(&repo, "gone.txt", "base\n");
    actions::create_branch(&repo, "feature", None).unwrap();
    commit_file(&repo, "both.txt", "theirs\n");
    run_git(&repo, &["rm", "-q", "gone.txt"]);
    actions::commit(&repo, "remove", false).unwrap();
    actions::switch_branch(&repo, "main", false).unwrap();
    commit_file(&repo, "both.txt", "ours\n");
    commit_file(&repo, "gone.txt", "ours\n");
    let merge = || {
        Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(["merge", "feature"])
            .output()
            .unwrap()
    };

    merge();
    let st = status::get_repo_status(&repo).unwrap();
    assert_eq!(st.operation, Some(RepoOperation::Merge));
    assert_eq!(st.conflicted.len(), 2);
    actions::abort_operation(&repo, RepoOperation::Merge).unwrap();
    let st = status::get_repo_status(&repo).unwrap();
    assert_eq!(st.operation, None);
    assert_eq!(read(&repo, "both.txt"), "ours\n");

    merge();
    actions::resolve_conflict(&repo, "gone.txt", ConflictSide::Ours).unwrap();
    assert_eq!(read(&repo, "gone.txt"), "ours\n");
    // Staged as it is, with the conflict markers in it.
    actions::stage_file(&repo, "both.txt").unwrap();
    let err = actions::continue_operation(&repo, RepoOperation::Merge).unwrap_err();
    assert!(err.contains("both.txt"), "{err}");
    let err = actions::commit(&repo, "merge", false).unwrap_err();
    assert!(err.contains("both.txt"), "{err}");
    actions::abort_operation(&repo, RepoOperation::Merge).unwrap();

    merge();
    actions::resolve_conflict(&repo, "both.txt", ConflictSide::Theirs).unwrap();
    // Their side deleted this one, so keeping theirs removes it.
    actions::resolve_conflict(&repo, "gone.txt", ConflictSide::Theirs).unwrap();
    actions::continue_operation(&repo, RepoOperation::Merge).unwrap();
    let st = status::get_repo_status(&repo).unwrap();
    assert_eq!(st.operation, None);
    assert!(!st.has_changes());
    assert_eq!(read(&repo, "both.txt"), "theirs\n");
    assert!(!repo.join("gone.txt").exists());

    // Git still lists the file as resolved; a Markdown heading in it is not a marker.
    commit_file(&repo, "both.txt", "Heading\n=======\n");
}

#[test]
fn stash_and_amend_keep_the_work() {
    let ws = TempWorkspace::new("stash");
    let repo = ws.path.join("app");
    init_repo(&repo);
    commit_file(&repo, "a.txt", "one\n");
    fs::write(repo.join("new.txt"), "untracked\n").unwrap();

    actions::stash_push(&repo).unwrap();
    assert!(!repo.join("new.txt").exists());
    assert_eq!(status::get_repo_status(&repo).unwrap().stash_count, 1);
    actions::stash_pop(&repo).unwrap();
    assert_eq!(read(&repo, "new.txt"), "untracked\n");

    actions::stage_file(&repo, "new.txt").unwrap();
    actions::commit(&repo, "", true).unwrap();
    let commits = log::get_commit_log(&repo, 10, 0, false).unwrap();
    assert_eq!(commits.len(), 1);
    assert_eq!(commits[0].subject, "edit");
    let files = log::get_commit_files(&repo, &commits[0].hash).unwrap();
    assert_eq!(files.len(), 2);
}

#[test]
fn listing_files_follows_git() {
    let ws = TempWorkspace::new("listing");
    let repo = ws.path.join("app");
    init_repo(&repo);
    let write = |path: &str| {
        let full = ws.path.join(path);
        fs::create_dir_all(full.parent().unwrap()).unwrap();
        fs::write(full, "x\n").unwrap();
    };
    write("app/src/kept.ts");
    write("app/gone.ts");
    fs::write(repo.join(".gitignore"), "*.log\n").unwrap();
    run_git(&repo, &["add", "."]);
    fs::remove_file(repo.join("gone.ts")).unwrap();
    write("app/con espacio ñ.txt");
    write("app/debug.log");
    init_repo(&repo.join("inner"));
    write("app/inner/other.ts");
    write("notas/a.md");
    write("node_modules/x.js");

    let mut listed = files::list_files(&repo).unwrap();
    listed.sort();
    assert_eq!(listed, [".gitignore", "con espacio ñ.txt", "src/kept.ts"]);
    assert_eq!(files::list_loose_files(&ws.path, 4), ["notas/a.md"]);
}

fn searching(text: &str) -> SearchQuery {
    SearchQuery {
        text: text.to_owned(),
        ..Default::default()
    }
}

/// `path:line` of each result, in order.
fn places(repo: &Path, query: &SearchQuery) -> Vec<String> {
    let mut places: Vec<String> = grep::search_repo(repo, query)
        .unwrap()
        .iter()
        .map(|hit| format!("{}:{}", hit.path, hit.line))
        .collect();
    places.sort();
    places
}

#[test]
fn searching_reads_what_is_on_disk() {
    let ws = TempWorkspace::new("search");
    let repo = ws.path.join("app");
    init_repo(&repo);
    fs::write(repo.join(".gitignore"), "*.log\n").unwrap();
    fs::write(repo.join("added.ts"), "x\nneedle\n").unwrap();
    fs::write(repo.join("changed.ts"), "old\n").unwrap();
    run_git(&repo, &["add", "."]);
    fs::write(repo.join("changed.ts"), "a\nb\nneedle\n").unwrap();
    fs::write(repo.join("con espacio ñ.txt"), "needle\n").unwrap();
    fs::write(repo.join("debug.log"), "needle\n").unwrap();
    fs::write(repo.join("data.bin"), b"\0needle\n").unwrap();
    init_repo(&repo.join("inner"));
    fs::write(repo.join("inner/other.ts"), "needle\n").unwrap();

    let expected = ["added.ts:2", "changed.ts:3", "con espacio ñ.txt:1"];
    assert_eq!(places(&repo, &searching("needle")), expected);
    assert_eq!(grep::search_repo(&repo, &searching("absent")), Ok(vec![]));

    // Loose files: the ones asked for, whatever their name.
    fs::write(ws.path.join("[a].md"), "x\nneedle\n").unwrap();
    fs::write(ws.path.join("a.md"), "needle\n").unwrap();
    let loose = ["[a].md".to_owned()];
    let hits = grep::search_files(&ws.path, &loose, &searching("needle")).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!((hits[0].path.as_str(), hits[0].line), ("[a].md", 2));
}

#[test]
fn the_search_options_are_respected() {
    let ws = TempWorkspace::new("search_options");
    init_repo(&ws.path);
    let lines = "useCart()\ncart\naxb a.b\n--flag\n";
    fs::write(ws.path.join("a.ts"), lines).unwrap();
    // Settings of a person's own git that change what it prints.
    run_git(&ws.path, &["config", "grep.column", "true"]);
    run_git(&ws.path, &["config", "submodule.recurse", "true"]);
    run_git(&ws.path, &["config", "grep.patternType", "perl"]);
    run_git(&ws.path, &["config", "color.grep.filename", "blue"]);

    let found = |query: SearchQuery| places(&ws.path, &query);
    assert_eq!(found(searching("CART")), ["a.ts:1", "a.ts:2"]);
    let match_case = SearchQuery {
        match_case: true,
        ..searching("cart")
    };
    assert_eq!(found(match_case), ["a.ts:2"]);
    let whole_word = SearchQuery {
        whole_word: true,
        ..searching("cart")
    };
    assert_eq!(found(whole_word), ["a.ts:2"]);
    assert_eq!(found(searching("--flag")), ["a.ts:4"]);
    assert_eq!(found(searching("(")), ["a.ts:1"]);

    let text = |query| grep::search_repo(&ws.path, &query).unwrap()[0].clone();
    assert_eq!(text(searching("a.b")).matches[0], 4..7);
    let regex = |text| SearchQuery {
        regex: true,
        ..searching(text)
    };
    assert_eq!(text(regex("a.b")).matches, [0..3, 4..7]);
    let error = grep::search_repo(&ws.path, &regex("(")).unwrap_err();
    assert!(error.contains("Unmatched"), "{error}");
}

#[test]
fn each_match_is_located_in_its_line() {
    let ws = TempWorkspace::new("search_places");
    init_repo(&ws.path);
    let long = format!("{}uno{}", "ñ".repeat(5000), "z".repeat(5000));
    fs::write(ws.path.join("a.txt"), format!("  ñ uno UNO\r\n{long}\n")).unwrap();
    let hits = grep::search_repo(&ws.path, &searching("uno")).unwrap();
    assert_eq!(hits[0].text, "ñ uno UNO");
    assert_eq!(hits[0].matches, [3..6, 7..10]);
    assert_eq!(hits[1].text.chars().count(), 250);
    let place = hits[1].matches[0].clone();
    assert_eq!(&hits[1].text[place], "uno");
}
