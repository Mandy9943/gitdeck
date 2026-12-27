use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use egui::{Color32, Context};
use notify::event::{CreateKind, ModifyKind, RemoveKind};
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};

use crate::desktop;
use crate::git::files::{self, FoundFile};
use crate::git::grep::{self, MAX_HITS, SearchHit, SearchQuery};
use crate::git::hunk::{HunkAction, HunkRef, apply_hunk};
use crate::git::{
    BranchInfo, CommitFile, CommitNode, ConflictSide, DiffDocument, DiffSource, FileChange,
    RepoOperation, RepoStatus, actions, diff, discovery, log, resolve_git_dir, resolve_repo_path,
    status, worktree,
};
use crate::highlight::{self, EditorHighlighter};
use gitdeck::media::{self, ImagePreview};

const WORKER_THREADS: usize = 4;
const PARALLEL_REPOS: usize = 4;
const MAX_DISCOVERY_DEPTH: usize = 4;
const MAX_WATCHED_DIRS: usize = 2000;
const WATCH_DEBOUNCE: Duration = Duration::from_millis(350);
/// Longest a change waits while others keep arriving (an agent writing non-stop).
const WATCH_MAX_DELAY: Duration = Duration::from_secs(2);
const MAX_WORKSPACE_WATCHED_DIRS: usize = 1024;
const WORKSPACE_RESCAN_DELAY: Duration = Duration::from_millis(600);

#[derive(Debug, Clone)]
pub enum GitActionKind {
    StageFile(String),
    UnstageFile {
        path: String,
        orig_path: Option<String>,
    },
    StageAll,
    UnstageAll,
    DiscardFile(FileChange),
    Commit {
        message: String,
        amend: bool,
    },
    Hunk(HunkAction, HunkRef),
    ResolveConflict {
        path: String,
        side: ConflictSide,
    },
    AbortOperation(RepoOperation),
    ContinueOperation(RepoOperation),
    StashPush,
    StashPop,
    SwitchBranch {
        name: String,
        is_remote: bool,
    },
    CreateBranch {
        name: String,
        base: Option<String>,
    },
    Fetch,
    Pull,
    Push,
}

impl GitActionKind {
    pub fn label(&self) -> String {
        match self {
            Self::StageFile(p) => format!("Stage {p}"),
            Self::UnstageFile { path, .. } => format!("Unstage {path}"),
            Self::StageAll => "Stage all".to_owned(),
            Self::UnstageAll => "Unstage all".to_owned(),
            Self::DiscardFile(f) => format!("Discard {}", f.path),
            Self::Commit { .. } => "Commit".to_owned(),
            Self::Hunk(_, hunk) => hunk.path.clone(),
            Self::ResolveConflict { path, .. } => format!("Resolve {path}"),
            Self::AbortOperation(op) => format!("Abort {}", op.command()),
            Self::ContinueOperation(op) => format!("Continue {}", op.command()),
            Self::StashPush => "Stash".to_owned(),
            Self::StashPop => "Pop stash".to_owned(),
            Self::SwitchBranch { name, .. } => format!("Switch to {name}"),
            Self::CreateBranch { name, .. } => format!("Create branch {name}"),
            Self::Fetch => "Fetch".to_owned(),
            Self::Pull => "Pull".to_owned(),
            Self::Push => "Push".to_owned(),
        }
    }

    /// Whether it writes the index or the working tree.
    pub fn changes_checkout(&self) -> bool {
        !matches!(self, Self::Fetch | Self::Push)
    }

    pub fn mutates_history(&self) -> bool {
        matches!(
            self,
            Self::Commit { .. }
                | Self::AbortOperation(_)
                | Self::ContinueOperation(_)
                | Self::StashPush
                | Self::StashPop
                | Self::SwitchBranch { .. }
                | Self::CreateBranch { .. }
                | Self::Fetch
                | Self::Pull
                | Self::Push
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenTarget {
    RevealInFileManager,
    DefaultApp,
}

/// What an editor opens with, already colored: on a big file that takes long.
#[derive(Debug)]
pub struct EditorSeed {
    pub text: String,
    pub base: Option<String>,
    pub highlighter: EditorHighlighter,
}

#[derive(Debug)]
pub struct DiffPayload {
    pub doc: DiffDocument,
    pub left_highlighted: Vec<Vec<(Color32, String)>>,
    pub right_highlighted: Vec<Vec<(Color32, String)>>,
    pub editor_seed: Option<EditorSeed>,
    pub image: Option<Box<ImagePreview>>,
    /// Text to render in the Markdown preview: the newer side of the file.
    pub preview_text: Option<String>,
}

#[derive(Debug)]
pub enum WorkerRequest {
    DiscoverRepos {
        generation: u64,
        root: PathBuf,
    },
    RefreshRepo {
        generation: u64,
        status_seq: u64,
        repo_root: PathBuf,
    },
    LoadLog {
        generation: u64,
        log_seq: u64,
        repo_root: PathBuf,
        limit: usize,
        all_branches: bool,
    },
    LoadCommitFiles {
        generation: u64,
        repo_root: PathBuf,
        hash: String,
    },
    LoadDiff {
        generation: u64,
        tab_id: u64,
        load_id: u64,
        repo_root: PathBuf,
        source: DiffSource,
        force_large: bool,
    },
    ListBranches {
        generation: u64,
        repo_root: PathBuf,
    },
    RunAction {
        generation: u64,
        status_seq: u64,
        repo_root: PathBuf,
        action: GitActionKind,
    },
    FetchAll {
        generation: u64,
        repo_roots: Vec<PathBuf>,
    },
    PickFolder {
        initial_dir: Option<PathBuf>,
    },
    /// For the agent terminal at `address`.
    PickImages {
        address: String,
    },
    OpenFile {
        repo_root: PathBuf,
        path: String,
        target: OpenTarget,
    },
    /// An absolute path clicked in an agent terminal.
    OpenPath(PathBuf),
    ListFiles {
        seq: u64,
        repos: Vec<PathBuf>,
        workspace: PathBuf,
    },
    ListDir {
        generation: u64,
        tree: worktree::TreeRoot,
        dir: String,
    },
}

#[derive(Debug)]
pub enum WorkerEvent {
    ReposDiscovered {
        generation: u64,
        root: PathBuf,
        repos: Vec<PathBuf>,
    },
    RepoStatusLoaded {
        generation: u64,
        status_seq: u64,
        repo_root: PathBuf,
        result: Result<RepoStatus, String>,
    },
    LogLoaded {
        generation: u64,
        log_seq: u64,
        repo_root: PathBuf,
        result: Result<Vec<CommitNode>, String>,
    },
    CommitFilesLoaded {
        generation: u64,
        repo_root: PathBuf,
        hash: String,
        result: Result<Vec<CommitFile>, String>,
    },
    DiffLoaded {
        generation: u64,
        tab_id: u64,
        load_id: u64,
        result: Result<Box<DiffPayload>, String>,
    },
    BranchesLoaded {
        generation: u64,
        repo_root: PathBuf,
        result: Result<Vec<BranchInfo>, String>,
    },
    ActionFinished {
        generation: u64,
        status_seq: u64,
        repo_root: PathBuf,
        label: String,
        result: Result<String, String>,
        status_after: Option<Result<RepoStatus, String>>,
        refresh_log: bool,
        changed_checkout: bool,
    },
    FetchAllFinished {
        generation: u64,
        results: Vec<(PathBuf, Result<String, String>)>,
    },
    FolderPicked(Option<PathBuf>),
    ImagesPicked {
        address: String,
        paths: Vec<PathBuf>,
    },
    OpenFileFinished(Result<(), String>),
    RepoFsChanged(PathBuf),
    /// What a search found in one repository, or outside all of them.
    SearchFound {
        seq: u64,
        root: PathBuf,
        result: Result<Vec<SearchHit>, String>,
    },
    SearchDone {
        seq: u64,
    },
    FilesListed {
        seq: u64,
        files: Vec<FoundFile>,
        errors: Vec<(PathBuf, String)>,
    },
    DirListed {
        generation: u64,
        tree: worktree::TreeRoot,
        dir: String,
        result: Result<Vec<worktree::DirEntry>, String>,
    },
}

pub struct WorkerHandle {
    req_tx: mpsc::Sender<WorkerRequest>,
    evt_rx: mpsc::Receiver<WorkerEvent>,
    evt_tx: mpsc::Sender<WorkerEvent>,
    /// The search whose results are still wanted.
    current_search: Arc<Mutex<u64>>,
    ctx: Context,
}

impl WorkerHandle {
    pub fn new(ctx: Context) -> Self {
        let (req_tx, req_rx) = mpsc::channel::<WorkerRequest>();
        let (evt_tx, evt_rx) = mpsc::channel::<WorkerEvent>();
        let shared_rx = Arc::new(Mutex::new(req_rx));

        for idx in 0..WORKER_THREADS {
            let rx = Arc::clone(&shared_rx);
            let tx = evt_tx.clone();
            let worker_ctx = ctx.clone();
            let _ = thread::Builder::new()
                .name(format!("gitdeck-worker-{idx}"))
                .spawn(move || {
                    loop {
                        let next_req = {
                            let guard = rx.lock().expect("worker queue poisoned");
                            guard.recv()
                        };
                        let Ok(req) = next_req else {
                            break;
                        };
                        let evt = execute_request(req);
                        if tx.send(evt).is_err() {
                            break;
                        }
                        worker_ctx.request_repaint();
                    }
                });
        }

        Self {
            req_tx,
            evt_rx,
            evt_tx,
            current_search: Arc::default(),
            ctx,
        }
    }

    pub fn send(&self, req: WorkerRequest) {
        // Dialogs wait on the user, opening can block for seconds (D-Bus activation,
        // xdg-open) and git actions wait on hooks and the network, so each gets its own
        // thread instead of a worker: statuses and diffs keep loading meanwhile.
        if matches!(
            req,
            WorkerRequest::PickFolder { .. }
                | WorkerRequest::PickImages { .. }
                | WorkerRequest::OpenFile { .. }
                | WorkerRequest::RunAction { .. }
                | WorkerRequest::FetchAll { .. }
        ) {
            let tx = self.evt_tx.clone();
            let ctx = self.ctx.clone();
            let _ = thread::Builder::new()
                .name("gitdeck-task".to_owned())
                .spawn(move || {
                    let _ = tx.send(execute_request(req));
                    ctx.request_repaint();
                });
            return;
        }
        let _ = self.req_tx.send(req);
    }

    /// Searches every repository and the loose files, on its own thread. The search
    /// before it stops: nothing of it is reported from here on.
    pub fn search(&self, seq: u64, repos: Vec<PathBuf>, workspace: PathBuf, query: SearchQuery) {
        self.stop_search(seq);
        let current = Arc::clone(&self.current_search);
        let tx = self.evt_tx.clone();
        let ctx = self.ctx.clone();
        let _ = thread::Builder::new()
            .name("gitdeck-search".to_owned())
            .spawn(move || {
                let report = |event| {
                    let current = current.lock().expect("search number poisoned");
                    if *current == seq {
                        let _ = tx.send(event);
                        ctx.request_repaint();
                    }
                };
                let found = AtomicUsize::new(0);
                let mut places: Vec<_> = repos.into_iter().map(SearchPlace::Repo).collect();
                places.push(SearchPlace::Loose(workspace));
                in_parallel(places, |place| {
                    let wanted = *current.lock().expect("search number poisoned") == seq;
                    if !wanted || found.load(Ordering::Relaxed) > MAX_HITS {
                        return;
                    }
                    let (root, result) = place.search(&query);
                    let hits = result.as_ref().map_or(1, Vec::len);
                    if hits > 0 {
                        found.fetch_add(hits, Ordering::Relaxed);
                        report(WorkerEvent::SearchFound { seq, root, result });
                    }
                });
                report(WorkerEvent::SearchDone { seq });
            });
    }

    /// Drops the search in progress; `seq` is the next one wanted.
    pub fn stop_search(&self, seq: u64) {
        *self.current_search.lock().expect("search number poisoned") = seq;
    }

    pub fn try_recv(&self) -> Option<WorkerEvent> {
        self.evt_rx.try_recv().ok()
    }

    pub fn event_sender(&self) -> mpsc::Sender<WorkerEvent> {
        self.evt_tx.clone()
    }
}

fn execute_request(req: WorkerRequest) -> WorkerEvent {
    match req {
        WorkerRequest::DiscoverRepos { generation, root } => {
            let repos = discovery::discover_repos(&root, MAX_DISCOVERY_DEPTH);
            WorkerEvent::ReposDiscovered {
                generation,
                root,
                repos,
            }
        }
        WorkerRequest::RefreshRepo {
            generation,
            status_seq,
            repo_root,
        } => {
            let result = status::get_repo_status(&repo_root);
            WorkerEvent::RepoStatusLoaded {
                generation,
                status_seq,
                repo_root,
                result,
            }
        }
        WorkerRequest::LoadLog {
            generation,
            log_seq,
            repo_root,
            limit,
            all_branches,
        } => {
            let result = log::get_commit_log(&repo_root, limit, 0, all_branches);
            WorkerEvent::LogLoaded {
                generation,
                log_seq,
                repo_root,
                result,
            }
        }
        WorkerRequest::LoadCommitFiles {
            generation,
            repo_root,
            hash,
        } => {
            let result = log::get_commit_files(&repo_root, &hash);
            WorkerEvent::CommitFilesLoaded {
                generation,
                repo_root,
                hash,
                result,
            }
        }
        WorkerRequest::LoadDiff {
            generation,
            tab_id,
            load_id,
            repo_root,
            source,
            force_large,
        } => {
            let result = diff::load_diff(&repo_root, source, force_large).map(|loaded| {
                let preview_text = (media::is_markdown_path(&loaded.doc.file_path)
                    && !loaded.doc.is_binary
                    && !loaded.doc.is_too_large)
                    .then(|| loaded.right_raw.clone());
                let path = &loaded.doc.file_path;
                let (left_highlighted, right) = if !loaded.doc.is_binary && !loaded.doc.is_too_large
                {
                    color_both_sides(path, &loaded.left_raw, &loaded.right_raw)
                } else {
                    Default::default()
                };
                Box::new(DiffPayload {
                    doc: loaded.doc,
                    left_highlighted,
                    right_highlighted: right.colored_lines(),
                    editor_seed: loaded.editor_seed.map(|text| EditorSeed {
                        text,
                        base: loaded.base,
                        highlighter: right,
                    }),
                    image: loaded
                        .image_bytes
                        .map(|(before, after)| Box::new(media::decode_preview(&before, &after))),
                    preview_text,
                })
            });
            WorkerEvent::DiffLoaded {
                generation,
                tab_id,
                load_id,
                result,
            }
        }
        WorkerRequest::ListBranches {
            generation,
            repo_root,
        } => {
            let result = actions::list_branches(&repo_root);
            WorkerEvent::BranchesLoaded {
                generation,
                repo_root,
                result,
            }
        }
        WorkerRequest::RunAction {
            generation,
            status_seq,
            repo_root,
            action,
        } => {
            let label = action.label();
            let refresh_log = action.mutates_history();
            let result = match &action {
                GitActionKind::StageFile(p) => actions::stage_file(&repo_root, p),
                GitActionKind::UnstageFile { path, orig_path } => {
                    actions::unstage_file(&repo_root, path, orig_path.as_deref())
                }
                GitActionKind::StageAll => actions::stage_all(&repo_root),
                GitActionKind::UnstageAll => actions::unstage_all(&repo_root),
                GitActionKind::DiscardFile(f) => actions::discard_file(&repo_root, f),
                GitActionKind::Commit { message, amend } => {
                    actions::commit(&repo_root, message, *amend)
                }
                GitActionKind::Hunk(action, hunk) => apply_hunk(&repo_root, *action, hunk),
                GitActionKind::ResolveConflict { path, side } => {
                    actions::resolve_conflict(&repo_root, path, *side)
                }
                GitActionKind::AbortOperation(op) => actions::abort_operation(&repo_root, *op),
                GitActionKind::ContinueOperation(op) => {
                    actions::continue_operation(&repo_root, *op)
                }
                GitActionKind::StashPush => actions::stash_push(&repo_root),
                GitActionKind::StashPop => actions::stash_pop(&repo_root),
                GitActionKind::SwitchBranch { name, is_remote } => {
                    actions::switch_branch(&repo_root, name, *is_remote)
                }
                GitActionKind::CreateBranch { name, base } => {
                    actions::create_branch(&repo_root, name, base.as_deref())
                }
                GitActionKind::Fetch => actions::fetch(&repo_root),
                GitActionKind::Pull => actions::pull(&repo_root),
                GitActionKind::Push => actions::push(&repo_root),
            };
            let status_after = Some(status::get_repo_status(&repo_root));
            WorkerEvent::ActionFinished {
                generation,
                status_seq,
                repo_root,
                label,
                result,
                status_after,
                refresh_log,
                changed_checkout: action.changes_checkout(),
            }
        }
        WorkerRequest::FetchAll {
            generation,
            repo_roots,
        } => WorkerEvent::FetchAllFinished {
            generation,
            results: fetch_all(repo_roots),
        },
        WorkerRequest::PickFolder { initial_dir } => {
            WorkerEvent::FolderPicked(pick_folder_dialog(initial_dir.as_deref()))
        }
        WorkerRequest::PickImages { address } => WorkerEvent::ImagesPicked {
            address,
            paths: pick_images_dialog(),
        },
        WorkerRequest::OpenFile {
            repo_root,
            path,
            target,
        } => WorkerEvent::OpenFileFinished(open_repo_file(&repo_root, &path, target)),
        WorkerRequest::ListFiles {
            seq,
            repos,
            workspace,
        } => {
            let (files, errors) = list_all_files(repos, workspace);
            WorkerEvent::FilesListed { seq, files, errors }
        }
        WorkerRequest::OpenPath(path) => WorkerEvent::OpenFileFinished(open_clicked_path(&path)),
        WorkerRequest::ListDir {
            generation,
            tree,
            dir,
        } => {
            let result = worktree::list_dir(tree.path(), &dir);
            WorkerEvent::DirListed {
                generation,
                tree,
                dir,
                result,
            }
        }
    }
}

/// Fetches a few repositories at a time, so many of them do not open as many connections.
/// Each side of a big file takes about a second, so an unchanged one is colored once.
fn color_both_sides(
    path: &str,
    left: &str,
    right: &str,
) -> (Vec<Vec<(Color32, String)>>, EditorHighlighter) {
    if left == right {
        let right = EditorHighlighter::for_text(path, right);
        return (right.colored_lines(), right);
    }
    thread::scope(|scope| {
        let left = scope.spawn(|| highlight::highlight_lines(path, left));
        let right = EditorHighlighter::for_text(path, right);
        (left.join().expect("coloring panicked"), right)
    })
}

fn fetch_all(repo_roots: Vec<PathBuf>) -> Vec<(PathBuf, Result<String, String>)> {
    in_parallel(repo_roots, |repo| {
        let result = actions::fetch(&repo);
        (repo, result)
    })
}

enum SearchPlace {
    Repo(PathBuf),
    /// The files of the workspace that are in no repository.
    Loose(PathBuf),
}

impl SearchPlace {
    fn search(self, query: &SearchQuery) -> (PathBuf, Result<Vec<SearchHit>, String>) {
        match self {
            Self::Repo(repo) => {
                let result = grep::search_repo(&repo, query);
                (repo, result)
            }
            Self::Loose(workspace) => {
                let files = files::list_loose_files(&workspace, MAX_DISCOVERY_DEPTH);
                let result = grep::search_files(&workspace, &files, query);
                (workspace, result)
            }
        }
    }
}

fn list_all_files(
    repos: Vec<PathBuf>,
    workspace: PathBuf,
) -> (Vec<FoundFile>, Vec<(PathBuf, String)>) {
    let found_in = |root: &Path, paths: Vec<String>| {
        let root = root.to_path_buf();
        paths.into_iter().map(move |path| FoundFile {
            root: root.clone(),
            path,
        })
    };
    let loose = files::list_loose_files(&workspace, MAX_DISCOVERY_DEPTH);
    let mut found: Vec<FoundFile> = found_in(&workspace, loose).collect();
    let mut errors = Vec::new();
    for (repo, listed) in in_parallel(repos, |repo| {
        let listed = files::list_files(&repo);
        (repo, listed)
    }) {
        match listed {
            Ok(paths) => found.extend(found_in(&repo, paths)),
            Err(err) => errors.push((repo, err)),
        }
    }
    (found, errors)
}

/// Runs `work` on every item, a few at a time, and keeps their order.
fn in_parallel<T: Send, R: Send>(items: Vec<T>, work: impl Fn(T) -> R + Sync) -> Vec<R> {
    let queue = Mutex::new(items.into_iter().enumerate());
    let results = Mutex::new(Vec::new());
    thread::scope(|scope| {
        for _ in 0..PARALLEL_REPOS {
            scope.spawn(|| {
                loop {
                    let Some((i, item)) = queue.lock().expect("work queue poisoned").next() else {
                        break;
                    };
                    let result = work(item);
                    results
                        .lock()
                        .expect("work results poisoned")
                        .push((i, result));
                }
            });
        }
    });
    let mut results = results.into_inner().expect("work results poisoned");
    results.sort_by_key(|(i, _)| *i);
    results.into_iter().map(|(_, result)| result).collect()
}

fn open_repo_file(repo_root: &Path, rel_path: &str, target: OpenTarget) -> Result<(), String> {
    // Opening follows the path, so a symlink leaf could launch a file outside the
    // repo; revealing only shows the link itself.
    let allow_symlink_leaf = target == OpenTarget::RevealInFileManager;
    let full = resolve_repo_path(repo_root, rel_path, allow_symlink_leaf)?;
    if fs::symlink_metadata(&full).is_err() {
        return Err(format!("{rel_path} is not in the working tree"));
    }
    match target {
        OpenTarget::RevealInFileManager => desktop::reveal_in_file_manager(&full),
        OpenTarget::DefaultApp => desktop::open_with_default_app(&full),
    }
}

/// Extensions `xdg-open` may hand to something that runs them instead of showing them.
const LAUNCHER_EXTENSIONS: &[&str] = &[
    "desktop", "appimage", "jar", "exe", "msi", "bat", "cmd", "com", "run", "bin", "deb", "rpm",
];

/// Opens a path printed by an agent. Agent output is not trusted, so a click never
/// starts a program: executables and launcher files are refused, folders open in the
/// file manager.
fn open_clicked_path(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt as _;

    let shown = path.display();
    let meta = fs::metadata(path).map_err(|e| format!("{shown}: {e}"))?;
    if meta.is_dir() {
        return desktop::open_with_default_app(path);
    }
    let launcher = path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| LAUNCHER_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()));
    if !meta.is_file() || meta.permissions().mode() & 0o111 != 0 || launcher {
        return Err(format!(
            "{shown} could run a program, so a click does not open it. Open it yourself if you trust it."
        ));
    }
    desktop::open_with_default_app(path)
}

fn pick_folder_dialog(initial_dir: Option<&Path>) -> Option<PathBuf> {
    let mut zenity = Command::new("zenity");
    zenity
        .arg("--file-selection")
        .arg("--directory")
        .arg("--title=Select Workspace or Repository Folder");
    zenity_start_in(&mut zenity, initial_dir.filter(|dir| dir.is_dir()));
    let picked = run_dialog(&mut zenity).unwrap_or_else(|| {
        let start = initial_dir
            .filter(|p| p.is_dir())
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|| ".".to_owned());
        let mut kdialog = Command::new("kdialog");
        kdialog.arg("--getexistingdirectory").arg(start);
        run_dialog(&mut kdialog).flatten()
    });
    picked.map(PathBuf::from)
}

/// Starts in the pictures folder, where screenshots usually land.
fn pick_images_dialog() -> Vec<PathBuf> {
    let start = dirs::picture_dir().or_else(dirs::home_dir);
    let mut zenity = Command::new("zenity");
    zenity
        .arg("--file-selection")
        .arg("--multiple")
        .arg("--separator=\n")
        .arg("--title=Attach Images")
        .arg("--file-filter=Images | *.png *.jpg *.jpeg *.gif *.webp *.PNG *.JPG *.JPEG")
        .arg("--file-filter=All files | *");
    zenity_start_in(&mut zenity, start.as_deref());
    let picked = run_dialog(&mut zenity).unwrap_or_else(|| {
        let mut kdialog = Command::new("kdialog");
        kdialog
            .arg("--getopenfilename")
            .arg(start.unwrap_or_else(|| PathBuf::from(".")))
            .arg("image/png image/jpeg image/gif image/webp")
            .arg("--multiple")
            .arg("--separate-output");
        run_dialog(&mut kdialog).flatten()
    });
    picked
        .map(|text| text.lines().map(PathBuf::from).collect())
        .unwrap_or_default()
}

/// The trailing slash makes zenity open inside the folder instead of selecting it.
fn zenity_start_in(zenity: &mut Command, dir: Option<&Path>) {
    if let Some(dir) = dir {
        let mut arg = dir.as_os_str().to_os_string();
        arg.push("/");
        zenity.arg("--filename").arg(arg);
    }
}

/// None when the dialog program could not run (try another); Some(None) when the
/// user cancelled or picked nothing.
fn run_dialog(dialog: &mut Command) -> Option<Option<String>> {
    let out = dialog.output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let text = text.strip_suffix('\n').unwrap_or(&text);
    Some((out.status.success() && !text.is_empty()).then(|| text.to_owned()))
}

/// Smart filesystem watcher that monitors enabled repo trees fairly (round-robin BFS)
/// without descending into heavy artifact directories, watches git refs recursively,
/// dynamically watches newly created directories, and debounces events per repo.
pub struct RepoWatcher {
    watcher: Option<Arc<Mutex<RecommendedWatcher>>>,
    _debouncer: Option<thread::JoinHandle<()>>,
    watched_repos: Vec<PathBuf>,
}

impl RepoWatcher {
    pub fn empty() -> Self {
        Self {
            watcher: None,
            _debouncer: None,
            watched_repos: Vec::new(),
        }
    }

    pub fn set_repos(
        &mut self,
        repos: Vec<PathBuf>,
        evt_tx: mpsc::Sender<WorkerEvent>,
        ctx: Context,
    ) {
        if self.watched_repos == repos && self.watcher.is_some() {
            return;
        }
        // Drop previous watcher first so old fs_tx closes and debouncer exits immediately.
        self.watcher = None;
        self._debouncer = None;
        self.watched_repos = repos.clone();

        if repos.is_empty() {
            return;
        }

        let (fs_tx, fs_rx) = mpsc::channel::<notify::Result<notify::Event>>();
        let Ok(mut watcher) = notify::recommended_watcher(fs_tx) else {
            return;
        };

        let mut gitdir_map: Vec<(PathBuf, PathBuf)> = Vec::new();
        let mut watched = WatchedDirs {
            dirs: HashSet::new(),
            budget: MAX_WATCHED_DIRS,
        };

        register_repos_round_robin(&mut watcher, &repos, &mut watched, &mut gitdir_map);

        let watcher_arc = Arc::new(Mutex::new(watcher));
        let watcher_weak = Arc::downgrade(&watcher_arc);
        let repos_for_thread = repos;
        let handle = thread::Builder::new()
            .name("gitdeck-watcher".to_owned())
            .spawn(move || {
                run_debounce_loop(
                    fs_rx,
                    watcher_weak,
                    watched,
                    repos_for_thread,
                    gitdir_map,
                    evt_tx,
                    ctx,
                );
            })
            .ok();

        self.watcher = Some(watcher_arc);
        self._debouncer = handle;
    }
}

struct WatchedDirs {
    dirs: HashSet<PathBuf>,
    /// How many more directories may be watched.
    budget: usize,
}

fn register_repos_round_robin(
    watcher: &mut RecommendedWatcher,
    repos: &[PathBuf],
    watched: &mut WatchedDirs,
    gitdir_map: &mut Vec<(PathBuf, PathBuf)>,
) {
    let mut queues: Vec<VecDeque<PathBuf>> = Vec::with_capacity(repos.len());

    // First register each repo's `.git` control dir and recursive refs so commits/checkouts always trigger.
    for repo in repos {
        if let Some(git_dir) = resolve_git_dir(repo) {
            if watched.budget > 0 && watcher.watch(&git_dir, RecursiveMode::NonRecursive).is_ok() {
                watched.budget -= 1;
            }
            for sub in [
                git_dir.join("refs").join("heads"),
                git_dir.join("refs").join("remotes"),
            ] {
                if watched.budget > 0
                    && sub.is_dir()
                    && watcher.watch(&sub, RecursiveMode::Recursive).is_ok()
                {
                    watched.budget -= 1;
                }
            }
            if !git_dir.starts_with(repo) {
                gitdir_map.push((git_dir, repo.to_path_buf()));
            }
        }
        let mut q = VecDeque::new();
        q.push_back(repo.to_path_buf());
        queues.push(q);
    }

    // Round-robin BFS step across all enabled repos so one huge repo cannot starve siblings.
    while watched.budget > 0 {
        let mut progressed = false;
        for q in &mut queues {
            if watched.budget == 0 {
                break;
            }
            let Some(dir) = q.pop_front() else {
                continue;
            };
            progressed = true;
            if watcher.watch(&dir, RecursiveMode::NonRecursive).is_ok() {
                watched.budget -= 1;
                watched.dirs.insert(dir.clone());
            }
            q.extend(watchable_subdirs(&dir));
        }
        if !progressed {
            break;
        }
    }
}

fn is_skipped_dir(name: &OsStr) -> bool {
    name.to_str()
        .is_none_or(|name| discovery::SKIP_DIRS.contains(&name))
}

fn watchable_subdirs(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        // file_type() does not follow symlinks, so linked directories are left out.
        .filter(|entry| entry.file_type().is_ok_and(|ft| ft.is_dir()))
        .filter(|entry| !is_skipped_dir(&entry.file_name()))
        .map(|entry| entry.path())
        .collect()
}

/// Only the part inside the repository counts: it may itself live under a `build` folder.
fn should_watch_new_dir(path: &Path, repo: &Path) -> bool {
    path.strip_prefix(repo)
        .is_ok_and(|inner| !inner.iter().any(is_skipped_dir))
        && fs::symlink_metadata(path).is_ok_and(|m| m.is_dir())
}

/// Watches a new directory and everything already in it: with `mkdir -p` or a move, the
/// inner directories exist before the outer one is watched and raise no event.
fn watch_new_tree(watcher: &mut RecommendedWatcher, dir: &Path, watched: &mut WatchedDirs) {
    let mut queue = VecDeque::from([dir.to_path_buf()]);
    while let Some(dir) = queue.pop_front() {
        if watched.budget == 0 && !watched.dirs.contains(&dir) {
            continue;
        }
        // Watched before its subdirectories are listed, so none slips in between. One
        // that was deleted and recreated needs its watch again but is not counted twice.
        if watcher.watch(&dir, RecursiveMode::NonRecursive).is_err() {
            continue;
        }
        if watched.dirs.insert(dir.clone()) {
            watched.budget -= 1;
        }
        queue.extend(watchable_subdirs(&dir));
    }
}

fn should_ignore_fs_event(event: &notify::Event) -> bool {
    if matches!(event.kind, EventKind::Access(_)) {
        return true;
    }
    if event.paths.is_empty() {
        return true;
    }
    event.paths.iter().all(|p| {
        let s = p.to_string_lossy();
        s.ends_with("index.lock") || s.contains("/.git/objects")
    })
}

fn find_owning_repo<'a>(
    path: &Path,
    repos: &'a [PathBuf],
    gitdir_map: &'a [(PathBuf, PathBuf)],
) -> Option<&'a PathBuf> {
    let mut best: Option<&PathBuf> = None;
    let mut best_len = 0usize;
    for repo in repos {
        if path.starts_with(repo) {
            let len = repo.as_os_str().len();
            if len >= best_len {
                best = Some(repo);
                best_len = len;
            }
        }
    }
    if best.is_some() {
        return best;
    }
    for (git_dir, repo) in gitdir_map {
        if path.starts_with(git_dir) {
            return Some(repo);
        }
    }
    None
}

/// Groups bursts of file events per repository.
#[derive(Default)]
struct Debounce {
    /// First and latest event not reported yet.
    pending: HashMap<PathBuf, (Instant, Instant)>,
}

impl Debounce {
    fn touch(&mut self, repo: &Path, now: Instant) {
        self.pending
            .entry(repo.to_path_buf())
            .and_modify(|(_, latest)| *latest = now)
            .or_insert((now, now));
    }

    fn deadline((first, latest): (Instant, Instant)) -> Instant {
        (latest + WATCH_DEBOUNCE).min(first + WATCH_MAX_DELAY)
    }

    fn next_deadline(&self) -> Option<Instant> {
        self.pending.values().copied().map(Self::deadline).min()
    }

    fn take_ready(&mut self, now: Instant) -> Vec<PathBuf> {
        let ready: Vec<PathBuf> = self
            .pending
            .iter()
            .filter(|(_, events)| Self::deadline(**events) <= now)
            .map(|(repo, _)| repo.clone())
            .collect();
        for repo in &ready {
            self.pending.remove(repo);
        }
        ready
    }
}

fn run_debounce_loop(
    fs_rx: mpsc::Receiver<notify::Result<notify::Event>>,
    watcher_weak: Weak<Mutex<RecommendedWatcher>>,
    mut watched: WatchedDirs,
    repos: Vec<PathBuf>,
    gitdir_map: Vec<(PathBuf, PathBuf)>,
    evt_tx: mpsc::Sender<WorkerEvent>,
    ctx: Context,
) {
    let mut pending = Debounce::default();

    loop {
        let msg = match pending.next_deadline() {
            None => match fs_rx.recv() {
                Ok(ev) => Some(ev),
                Err(_) => break,
            },
            Some(deadline) => {
                let wait = deadline.saturating_duration_since(Instant::now());
                match fs_rx.recv_timeout(wait) {
                    Ok(ev) => Some(ev),
                    Err(mpsc::RecvTimeoutError::Timeout) => None,
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
        };

        // A watcher error (e.g. the kernel queue overflowed) means events were lost.
        if matches!(msg, Some(Err(_))) {
            for repo in &repos {
                pending.touch(repo, Instant::now());
            }
        }
        if let Some(Ok(event)) = msg
            && !should_ignore_fs_event(&event)
        {
            if matches!(
                event.kind,
                EventKind::Create(CreateKind::Folder | CreateKind::Any)
                    | EventKind::Modify(ModifyKind::Name(_))
            ) && let Some(watcher_arc) = watcher_weak.upgrade()
                && let Ok(mut w) = watcher_arc.lock()
            {
                for path in &event.paths {
                    if find_owning_repo(path, &repos, &gitdir_map)
                        .is_some_and(|repo| should_watch_new_dir(path, repo))
                    {
                        watch_new_tree(&mut w, path, &mut watched);
                    }
                }
            }

            for path in &event.paths {
                if let Some(repo) = find_owning_repo(path, &repos, &gitdir_map) {
                    pending.touch(repo, Instant::now());
                }
            }
        }

        let ready = pending.take_ready(Instant::now());
        if !ready.is_empty() {
            for repo in ready {
                let _ = evt_tx.send(WorkerEvent::RepoFsChanged(repo));
            }
            ctx.request_repaint();
        }
    }
}

/// Watches the workspace layout (not file contents) so repositories created, cloned,
/// moved or deleted while the app is open show up without reopening the folder.
pub struct WorkspaceWatcher {
    watcher: Option<Arc<Mutex<RecommendedWatcher>>>,
    _rescanner: Option<thread::JoinHandle<()>>,
    watching: Option<(PathBuf, u64)>,
}

impl WorkspaceWatcher {
    pub fn empty() -> Self {
        Self {
            watcher: None,
            _rescanner: None,
            watching: None,
        }
    }

    /// `known_repos` is what the app currently shows; the watcher only reports when a
    /// rescan differs from it. Calling this again for the same workspace is a no-op.
    pub fn start(
        &mut self,
        root: PathBuf,
        generation: u64,
        known_repos: Vec<PathBuf>,
        evt_tx: mpsc::Sender<WorkerEvent>,
        ctx: Context,
    ) {
        let target = (root, generation);
        if self.watcher.is_some() && self.watching.as_ref() == Some(&target) {
            return;
        }
        // Drop the previous watcher first so its channel closes and the old thread exits.
        *self = Self::empty();

        let (fs_tx, fs_rx) = mpsc::channel::<notify::Result<notify::Event>>();
        let Ok(watcher) = notify::recommended_watcher(fs_tx) else {
            return;
        };
        let watcher_arc = Arc::new(Mutex::new(watcher));
        let watcher_weak = Arc::downgrade(&watcher_arc);
        let (root, generation) = target.clone();
        let handle = thread::Builder::new()
            .name("gitdeck-workspace-watcher".to_owned())
            .spawn(move || {
                run_workspace_rescan_loop(
                    fs_rx,
                    watcher_weak,
                    root,
                    generation,
                    known_repos,
                    evt_tx,
                    ctx,
                );
            })
            .ok();

        self.watcher = Some(watcher_arc);
        self._rescanner = handle;
        self.watching = Some(target);
    }
}

fn is_layout_event(event: &notify::Event, known_repos: &[PathBuf]) -> bool {
    let touches_git_marker = event
        .paths
        .iter()
        .any(|path| path.file_name().is_some_and(|name| name == ".git"));
    match event.kind {
        // A worktree's `.git` is a plain file; no other plain file changes the layout.
        EventKind::Create(CreateKind::File) | EventKind::Remove(RemoveKind::File) => {
            touches_git_marker
        }
        EventKind::Create(_) | EventKind::Remove(_) | EventKind::Modify(ModifyKind::Name(_)) => {
            // Inside a repo root everything but `.git` is ordinary working-tree churn.
            touches_git_marker
                || event.paths.iter().any(|path| {
                    !path
                        .parent()
                        .is_some_and(|parent| known_repos.iter().any(|repo| repo == parent))
                })
        }
        _ => false,
    }
}

/// Returns whether a directory that was not watched before is watched now.
fn sync_layout_watches(
    watcher: &mut RecommendedWatcher,
    scan: &discovery::WorkspaceScan,
    watched: &mut HashSet<PathBuf>,
) -> bool {
    let wanted: HashSet<&PathBuf> = scan
        .containers
        .iter()
        .chain(&scan.repos)
        .take(MAX_WORKSPACE_WATCHED_DIRS)
        .collect();

    for stale in watched.iter().filter(|dir| !wanted.contains(dir)) {
        let _ = watcher.unwatch(stale);
    }
    let previous = std::mem::take(watched);
    let mut watching_new_dir = false;
    // Re-register every directory, not only the new ones: one deleted and recreated
    // between two rescans keeps its path but has lost its OS-level watch.
    for dir in wanted {
        if watcher.watch(dir, RecursiveMode::NonRecursive).is_ok() {
            watching_new_dir |= !previous.contains(dir);
            watched.insert(dir.clone());
        }
    }
    watching_new_dir
}

fn run_workspace_rescan_loop(
    fs_rx: mpsc::Receiver<notify::Result<notify::Event>>,
    watcher_weak: Weak<Mutex<RecommendedWatcher>>,
    root: PathBuf,
    generation: u64,
    mut known_repos: Vec<PathBuf>,
    evt_tx: mpsc::Sender<WorkerEvent>,
    ctx: Context,
) {
    let mut watched: HashSet<PathBuf> = HashSet::new();
    // The first pass runs right away: it registers the watches and catches anything
    // that changed between the app's own discovery and this thread starting.
    let mut rescan_at = Some(Instant::now());

    loop {
        let msg = match rescan_at {
            None => match fs_rx.recv() {
                Ok(ev) => Some(ev),
                Err(_) => break,
            },
            Some(deadline) => {
                let wait = deadline.saturating_duration_since(Instant::now());
                match fs_rx.recv_timeout(wait) {
                    Ok(ev) => Some(ev),
                    Err(mpsc::RecvTimeoutError::Timeout) => None,
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
        };

        // The deadline is not pushed back by later events, so constant churn cannot starve the rescan.
        let needs_rescan = match &msg {
            Some(Ok(event)) => is_layout_event(event, &known_repos),
            // A watcher error (e.g. the kernel queue overflowed) means events were lost.
            Some(Err(_)) => true,
            None => false,
        };
        if needs_rescan && rescan_at.is_none() {
            rescan_at = Some(Instant::now() + WORKSPACE_RESCAN_DELAY);
        }

        if rescan_at.is_some_and(|deadline| deadline <= Instant::now()) {
            rescan_at = None;
            let scan = discovery::scan_workspace(&root, MAX_DISCOVERY_DEPTH);
            let Some(watcher_arc) = watcher_weak.upgrade() else {
                break;
            };
            if let Ok(mut watcher) = watcher_arc.lock()
                && sync_layout_watches(&mut watcher, &scan, &mut watched)
            {
                // A repo created in a directory between its scan and its watch raised no
                // event, so look once more now that the watch is in place.
                rescan_at = Some(Instant::now() + WORKSPACE_RESCAN_DELAY);
            }
            // A missing root would report every repo as gone; keep the list until it is back.
            if root.is_dir() && scan.repos != known_repos {
                known_repos = scan.repos.clone();
                let discovered = WorkerEvent::ReposDiscovered {
                    generation,
                    root: root.clone(),
                    repos: scan.repos,
                };
                if evt_tx.send(discovered).is_err() {
                    break;
                }
                ctx.request_repaint();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constant_changes_are_still_reported() {
        let start = Instant::now();
        let repo = PathBuf::from("/repo");
        let mut debounce = Debounce::default();
        debounce.touch(&repo, start);
        assert!(debounce.take_ready(start).is_empty());

        // One event every 100 ms: the quiet period never comes.
        let step = Duration::from_millis(100);
        let mut now = start;
        while now < start + WATCH_MAX_DELAY {
            assert!(debounce.take_ready(now).is_empty());
            debounce.touch(&repo, now);
            now += step;
        }
        assert_eq!(debounce.take_ready(now), vec![repo]);
        assert_eq!(debounce.next_deadline(), None);
    }

    #[test]
    fn only_the_last_search_reports() {
        let root = std::env::temp_dir().join(format!("gitdeck_search_{}", std::process::id()));
        let mut repos = Vec::new();
        for i in 0..12 {
            let repo = root.join(format!("repo{i}"));
            fs::create_dir_all(&repo).unwrap();
            let mut init = Command::new("git");
            let init = init.arg("init").arg("-q").arg(&repo).status().unwrap();
            assert!(init.success());
            fs::write(repo.join("a.txt"), "first\nsecond\n").unwrap();
            repos.push(repo);
        }
        fs::write(root.join("loose.txt"), "second\n").unwrap();

        let worker = WorkerHandle::new(Context::default());
        let search = |seq, text: &str| {
            let query = SearchQuery {
                text: text.to_owned(),
                ..Default::default()
            };
            worker.search(seq, repos.clone(), root.clone(), query);
        };
        search(1, "first");
        search(2, "second");
        let mut seen = Vec::new();
        let mut done = false;
        loop {
            let wait = if done { 200 } else { 10_000 };
            let event = worker.evt_rx.recv_timeout(Duration::from_millis(wait));
            let Ok(event) = event else {
                break;
            };
            match event {
                WorkerEvent::SearchFound { seq, root, result } => {
                    assert!(seq == 2 || !done, "an old result after the last one");
                    if seq == 2 {
                        assert_eq!(result.unwrap().len(), 1);
                        seen.push(root);
                    }
                }
                WorkerEvent::SearchDone { seq } => {
                    assert_eq!((seq, done), (2, false));
                    done = true;
                }
                other => panic!("unexpected {other:?}"),
            }
        }
        fs::remove_dir_all(&root).unwrap();
        assert!(done);
        seen.sort();
        let mut expected = repos.clone();
        expected.push(root);
        expected.sort();
        assert_eq!(seen, expected);
    }

    #[test]
    fn changes_inside_new_nested_directories_are_reported() {
        // The repository sits under a folder whose name is skipped inside repositories.
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("gitdeck_repowatch_{}", std::process::id()));
        let repo = root.join("build").join("project");
        fs::create_dir_all(repo.join(".git")).unwrap();
        let made_outside = root.join("moved");
        fs::create_dir_all(made_outside.join("inner")).unwrap();

        let (evt_tx, evt_rx) = mpsc::channel();
        let mut watcher = RepoWatcher::empty();
        watcher.set_repos(vec![repo.clone()], evt_tx, Context::default());

        fs::create_dir_all(repo.join("a/b/c")).unwrap();
        fs::rename(&made_outside, repo.join("moved")).unwrap();
        let settle = WATCH_DEBOUNCE * 2;
        while evt_rx.recv_timeout(settle).is_ok() {}

        let reported: Vec<bool> = ["a/b/c/file", "moved/inner/file"]
            .into_iter()
            .map(|file| {
                fs::write(repo.join(file), "text").unwrap();
                let seen = evt_rx.recv_timeout(Duration::from_secs(2)).is_ok();
                while evt_rx.recv_timeout(settle).is_ok() {}
                seen
            })
            .collect();
        let _ = fs::remove_dir_all(&root);
        assert_eq!(reported, [true, true]);
    }

    #[test]
    fn workspace_watcher_reports_repo_created_after_start() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("gitdeck_wswatch_{}_{nanos}", std::process::id()));
        let project = root.join("project");
        fs::create_dir_all(&project).unwrap();

        let (evt_tx, evt_rx) = mpsc::channel();
        let mut watcher = WorkspaceWatcher::empty();
        watcher.start(root.clone(), 7, Vec::new(), evt_tx, Context::default());

        // Wait out the first pass and its follow-up rescan, so the repo is found through
        // a filesystem event and not by one of those scans.
        thread::sleep(WORKSPACE_RESCAN_DELAY + Duration::from_millis(400));
        fs::create_dir_all(project.join(".git")).unwrap();

        let event = evt_rx.recv_timeout(Duration::from_secs(5));
        let _ = fs::remove_dir_all(&root);

        match event {
            Ok(WorkerEvent::ReposDiscovered {
                generation, repos, ..
            }) => {
                assert_eq!(generation, 7);
                assert_eq!(repos, vec![project]);
            }
            other => panic!("expected ReposDiscovered, got {other:?}"),
        }
    }
}
