pub mod agent_term;
pub mod agent_view;
pub mod change_marks;
pub mod containers;
pub mod diff_view;
pub mod editor_view;
pub mod graph;
pub mod icons;
pub mod image_view;
pub mod modals;
pub mod palette;
pub mod panes;
pub mod search_highlight;
pub mod search_view;
pub mod sidebar;
pub mod term_text;
pub mod text_edits;
pub mod toolbar;

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{Color32, Galley, RichText, Ui};

use crate::git::files::FoundFile;
use crate::git::hunk::HunkRef;
use crate::git::{
    BranchInfo, CommitFile, CommitNode, ConflictSide, DiffDocument, DiffSource, FileChange,
    RepoEntry, RepoOperation, RepoStatus,
    worktree::{DirEntry, TreeRoot},
};
use crate::highlight;
use crate::theme;
use crate::ui::agent_view::AgentTabState;
use crate::ui::change_marks::{ChangeMark, change_marks};
use crate::ui::image_view::ImageTabState;
use crate::ui::palette::PaletteState;
use crate::ui::search_highlight::Needle;
use crate::ui::search_view::{FoundHit, SearchTabState};
use crate::worker::{EditorSeed, GitActionKind, OpenTarget};

pub fn section_label(text: impl Into<String>) -> RichText {
    RichText::new(text)
        .size(10.5)
        .strong()
        .color(theme::TEXT_MUTED)
}

/// A row of labels that opens or acts on something: clicks and right-clicks
/// anywhere on it, not only on its icon.
pub fn clickable_row(ui: &mut Ui, add_contents: impl FnOnce(&mut Ui)) -> egui::Response {
    ui.horizontal(|ui| {
        // Selectable labels take the click for text selection, leaving the row only
        // the gaps between them.
        ui.style_mut().interaction.selectable_labels = false;
        add_contents(ui);
    })
    .response
    .interact(egui::Sense::click())
    .on_hover_cursor(egui::CursorIcon::PointingHand)
}

#[derive(Debug, Clone)]
pub enum UiCommand {
    PickFolder,
    OpenAgent {
        address: String,
    },
    OpenNewAgentModal(PathBuf),
    /// A file chosen by name.
    OpenFound {
        file: FoundFile,
        line: Option<usize>,
        other_side: bool,
    },
    /// In the file on the focused side.
    GoToLine(usize),
    /// The query of the search tab, as it is now.
    RunSearch,
    OpenHit {
        hit: FoundHit,
        /// On the side of the list, instead of across from it.
        beside: bool,
    },
    /// The next result no longer takes the place of this tab.
    KeepTab(u64),
    AgentInterrupt(String),
    /// Starts or stops dictating into this agent.
    ToggleDictation(String),
    /// Fetches the voice model, then dictates into this agent.
    DownloadDictationModel(String),
    /// Pick image files and paste their paths into this agent.
    AttachImages(String),
    ToggleHistory,
    ToggleSidebar,
    ToggleAgentNotifications,
    AgentFocusInHerdr(String),
    /// A shell in this folder, in a new tab.
    NewTerminal(PathBuf),
    /// The sidebar shows containers instead of repositories.
    ShowContainers(bool),
    Docker(gitdeck::docker::Action, gitdeck::docker::Target),
    ConfirmDocker(gitdeck::docker::Action, gitdeck::docker::Target),
    DockerLogs(gitdeck::docker::Target),
    DockerShell(String),
    KillTerminal(String),
    RenameTerminal(String),
    /// Asks first for an agent, whose conversation ends with it.
    ConfirmKill(String),
    SetTerminalTitle {
        address: String,
        title: String,
    },
    LaunchAgent {
        project: PathBuf,
        folder: PathBuf,
        argv: Vec<String>,
        task: Option<String>,
    },
    SaveAgentPrompts {
        project: PathBuf,
        global: String,
        project_text: String,
    },
    OpenWorkspace(PathBuf),
    ForceOpenWorkspace(PathBuf),
    RefreshAll,
    RefreshRepo(PathBuf),
    SetRepoEnabled {
        repo_root: PathBuf,
        enabled: bool,
    },
    SelectActiveRepo(PathBuf),
    LoadLog {
        repo_root: PathBuf,
        append: bool,
    },
    ToggleAllBranches {
        repo_root: PathBuf,
        all_branches: bool,
    },
    ToggleCommitExpand {
        repo_root: PathBuf,
        hash: String,
    },
    OpenDiff {
        repo_root: PathBuf,
        repo_name: String,
        source: DiffSource,
        force_large: bool,
        start_in_edit: bool,
    },
    RunAction {
        repo_root: PathBuf,
        action: GitActionKind,
    },
    RequestDiscard {
        repo_root: PathBuf,
        change: FileChange,
    },
    RequestDiscardHunk {
        repo_root: PathBuf,
        hunk: HunkRef,
    },
    RequestResolve {
        repo_root: PathBuf,
        path: String,
        side: ConflictSide,
        operation: Option<RepoOperation>,
    },
    RequestAbort {
        repo_root: PathBuf,
        repo_name: String,
        operation: RepoOperation,
    },
    FetchAll,
    /// Save a tab's edits even though its file changed on disk.
    OverwriteFile(u64),
    /// Drop a tab's edits and show the file as it is on disk.
    ReloadFromDisk(u64),
    SaveAllAndQuit,
    QuitWithoutSaving,
    OpenBranchDropdown(PathBuf),
    OpenCreateBranchModal(PathBuf),
    /// A click inside a side, which takes the focus.
    PaneClicked(Side),
    MoveTab(u64),
    SelectTab(usize),
    CloseTab(usize),
    CloseTabs(Side, TabScope),
    ForceCloseTabIds(Vec<u64>),
    SaveAndCloseTabIds(Vec<u64>),
    SaveTab(usize),
    SaveAllAndOpenWorkspace(PathBuf),
    RevertTab(usize),
    SetSplitDiff(bool),
    AdjustFontSize(f32),
    ShowErrorDetails {
        title: String,
        details: String,
    },
    OpenFile {
        repo_root: PathBuf,
        path: String,
        target: OpenTarget,
    },
    /// A file or folder clicked in an agent's output, maybe with a line.
    OpenPath {
        path: PathBuf,
        line: Option<usize>,
    },
    ToggleFileTree(PathBuf),
    ToggleWorkspaceTree,
    ToggleTreeDir {
        tree: TreeRoot,
        dir: String,
    },
    RequestNewFile {
        tree: TreeRoot,
        dir: String,
    },
    CreateFile {
        tree: TreeRoot,
        path: String,
    },
    /// A file picked in the workspace tree, relative to the workspace root. It opens
    /// in its repository when it is inside one, as a plain file otherwise.
    OpenWorkspaceFile {
        path: String,
    },
}

#[derive(Debug, Clone)]
pub enum DirListing {
    Loading,
    Loaded(Vec<DirEntry>),
    Error(String),
}

/// Browsable folder (one repo, or the whole workspace). Hidden until the user asks for it.
#[derive(Debug, Clone, Default)]
pub struct FileTreeState {
    pub visible: bool,
    /// Listings keyed by directory relative to the tree's root (`""` is the root itself).
    pub dirs: HashMap<String, DirListing>,
    pub expanded: HashSet<String>,
}

#[derive(Debug, Clone)]
pub enum CommitFilesState {
    Loading,
    Loaded(Vec<CommitFile>),
    Error(String),
}

#[derive(Debug, Clone)]
pub struct RepoGraphState {
    pub commits: Vec<CommitNode>,
    pub loading: bool,
    pub log_seq: u64,
    pub pending_log_refresh: bool,
    pub all_branches: bool,
    pub search: String,
    pub limit: usize,
    pub has_more: bool,
    pub expanded_commit: Option<String>,
    pub commit_files: HashMap<String, CommitFilesState>,
    pub error: Option<String>,
}

impl Default for RepoGraphState {
    fn default() -> Self {
        Self {
            commits: Vec::new(),
            loading: false,
            log_seq: 0,
            pending_log_refresh: false,
            all_branches: false,
            search: String::new(),
            limit: 200,
            has_more: true,
            expanded_commit: None,
            commit_files: HashMap::new(),
            error: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct RepoUiState {
    pub entry: RepoEntry,
    pub status_seq: u64,
    /// Sequence of the newest status shown; answers can arrive out of order.
    pub status_shown_seq: u64,
    /// An action that writes the index or the working tree is running.
    pub action_busy: bool,
    pub amend: bool,
    pub changes_expanded: bool,
    pub commit_message: String,
    pub branches: Vec<BranchInfo>,
    pub branches_loading: bool,
    pub graph: RepoGraphState,
    pub files: FileTreeState,
}

impl RepoUiState {
    /// Shows a status answer unless a newer one is already on screen.
    pub fn apply_status(&mut self, seq: u64, result: Result<RepoStatus, String>) {
        if seq < self.status_shown_seq {
            return;
        }
        self.status_shown_seq = seq;
        self.entry.loading = seq != self.status_seq;
        match result {
            Ok(status) => {
                self.entry.status = status;
                self.entry.error = None;
            }
            Err(err) => self.entry.error = Some(err),
        }
    }

    /// Amending rewrites the last commit, so not once it is on the remote.
    pub fn can_amend(&self) -> bool {
        let status = &self.entry.status;
        status.operation.is_none() && (status.upstream.is_none() || status.ahead > 0)
    }

    pub fn new(entry: RepoEntry) -> Self {
        Self {
            entry,
            status_seq: 0,
            status_shown_seq: 0,
            action_busy: false,
            amend: false,
            changes_expanded: true,
            commit_message: String::new(),
            branches: Vec::new(),
            branches_loading: false,
            graph: RepoGraphState::default(),
            files: FileTreeState::default(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TabMode {
    Diff,
    Edit,
    /// Rendered Markdown (only offered for Markdown files).
    Preview,
}

pub struct EditorRenderCache {
    pub cached_hash: u64,
    pub cached_font_bits: u32,
    pub cached_galley: Option<Arc<Galley>>,
    pub highlighter: highlight::EditorHighlighter,
}

impl EditorRenderCache {
    pub fn layout_cached(
        &mut self,
        ui: &Ui,
        path: &str,
        text: &str,
        font_size: f32,
    ) -> Arc<Galley> {
        let text_hash = hash_str(text);
        let font_bits = font_size.to_bits();
        if let Some(galley) = &self.cached_galley
            && self.cached_hash == text_hash
            && self.cached_font_bits == font_bits
        {
            return Arc::clone(galley);
        }
        let job = self.highlighter.layout_job(path, text, font_size);
        let galley = ui.fonts_mut(|f| f.layout_job(job));
        self.cached_hash = text_hash;
        self.cached_font_bits = font_bits;
        self.cached_galley = Some(Arc::clone(&galley));
        galley
    }
}

/// How long after the last key the change marks are computed again.
pub const MARKS_DELAY: Duration = Duration::from_millis(200);

pub struct EditorBuffer {
    pub text: String,
    pub saved_text: String,
    pub dirty: bool,
    pub line_count: usize,
    /// Goes up with every change, so what was computed from the text can tell it is old.
    revision: u64,
    pub gutter: String,
    /// The version in git it is compared against; None when there is none.
    pub base: Option<String>,
    pub marks: Vec<ChangeMark>,
    /// When the text last changed, until its marks are brought up to date.
    edited_at: Option<Instant>,
    /// Every line of the file ends in `\r\n`. Here they end in `\n`, and saving puts it
    /// back: what is drawn has no `\r`, and the cursor counts what is drawn.
    windows_lines: bool,
    /// Keys that came in the same frame after one of the editor's own; they go next.
    pub queued_keys: Vec<egui::Event>,
    pub cache: EditorRenderCache,
}

impl EditorBuffer {
    pub fn load(seed: EditorSeed) -> Self {
        let EditorSeed {
            text,
            base,
            highlighter,
        } = seed;
        let windows_lines =
            text.contains('\n') && text.matches('\n').count() == text.matches("\r\n").count();
        let (text, base) = if windows_lines {
            let unix = |text: String| text.replace("\r\n", "\n");
            (unix(text), base.map(unix))
        } else {
            (text, base)
        };
        let mut buf = Self {
            saved_text: text.clone(),
            text,
            dirty: false,
            line_count: 1,
            revision: 0,
            gutter: String::new(),
            marks: Vec::new(),
            edited_at: None,
            base,
            windows_lines,
            queued_keys: Vec::new(),
            cache: EditorRenderCache {
                cached_hash: 0,
                cached_font_bits: 0,
                cached_galley: None,
                highlighter,
            },
        };
        buf.rebuild_gutter();
        buf.refresh_marks();
        buf
    }

    /// Takes the file as it is on disk now. Unsaved edits stay, and so does what is on
    /// screen when the text is the same: drawing a big file again freezes the window.
    pub fn reload(&mut self, seed: EditorSeed) {
        let fresh = Self::load(seed);
        let same = self.text == fresh.text && self.windows_lines == fresh.windows_lines;
        if same {
            self.base = fresh.base;
            self.marks = fresh.marks;
        } else if self.dirty {
            self.base = fresh.base;
            self.edited_at = Some(Instant::now());
        } else {
            let revision = self.revision + 1;
            *self = Self { revision, ..fresh };
        }
    }

    #[cfg(test)]
    pub fn from_text(text: String) -> Self {
        Self::load(EditorSeed {
            text,
            base: None,
            highlighter: Default::default(),
        })
    }

    /// `text` with the line ends of the file.
    pub fn on_disk<'a>(&self, text: &'a str) -> Cow<'a, str> {
        if self.windows_lines {
            // A paste may have brought some of its own.
            Cow::Owned(text.replace("\r\n", "\n").replace('\n', "\r\n"))
        } else {
            Cow::Borrowed(text)
        }
    }

    /// After the text changed.
    pub fn edited(&mut self) {
        self.revision += 1;
        self.dirty = self.text != self.saved_text;
        self.edited_at = Some(Instant::now());
        self.rebuild_gutter();
    }

    fn refresh_marks(&mut self) {
        self.edited_at = None;
        self.marks = match &self.base {
            Some(base) => change_marks(base, &self.text),
            None => Vec::new(),
        };
    }

    /// Brings the marks up to date once the typing stops. Returns how long is left.
    pub fn marks_due(&mut self) -> Option<Duration> {
        let left = MARKS_DELAY.saturating_sub(self.edited_at?.elapsed());
        if left.is_zero() {
            self.refresh_marks();
            return None;
        }
        Some(left)
    }

    pub fn revert(&mut self) {
        self.text = self.saved_text.clone();
        self.cache.cached_galley = None;
        self.edited();
    }

    pub fn rebuild_gutter(&mut self) {
        self.line_count = self.text.bytes().filter(|&b| b == b'\n').count() + 1;
        let digits = self.line_count.to_string().len().max(3);
        self.gutter.clear();
        self.gutter.reserve(self.line_count * (digits + 1));
        for i in 1..=self.line_count {
            if i > 1 {
                self.gutter.push('\n');
            }
            let _ = write!(&mut self.gutter, "{i:>digits$}");
        }
    }
}

/// Context-menu entries to reveal a repo file in the file manager or open it with
/// its default application. `can_open` is false when the working copy is not the
/// version being shown (history) or does not exist (deleted).
pub fn file_location_menu(
    ui: &mut Ui,
    repo_root: &Path,
    path: &str,
    can_open: bool,
    commands: &mut Vec<UiCommand>,
) {
    let items = [
        (
            "Reveal in File Manager",
            true,
            OpenTarget::RevealInFileManager,
        ),
        ("Open with Default App", can_open, OpenTarget::DefaultApp),
    ];
    for (label, enabled, target) in items {
        if ui.add_enabled(enabled, egui::Button::new(label)).clicked() {
            commands.push(UiCommand::OpenFile {
                repo_root: repo_root.to_path_buf(),
                path: path.to_owned(),
                target,
            });
            ui.close();
        }
    }
}

fn hash_str(s: &str) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut hasher);
    hasher.finish()
}

/// The two groups of tabs, next to each other.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Side {
    Left,
    Right,
}

impl Side {
    pub fn other(self) -> Self {
        match self {
            Self::Left => Self::Right,
            Self::Right => Self::Left,
        }
    }
}

pub struct OpenTab {
    pub id: u64,
    pub side: Side,
    /// The user just brought it to the front; it takes the keyboard once drawn.
    pub just_shown: bool,
    pub repo_root: PathBuf,
    pub repo_name: String,
    pub source: DiffSource,
    pub title: String,
    pub subtitle: String,
    pub doc: Option<DiffDocument>,
    pub image: Option<ImageTabState>,
    pub agent: Option<AgentTabState>,
    pub search: Option<SearchTabState>,
    /// Opened from a list of results; the next result takes its place.
    pub passing: bool,
    pub left_highlighted: Vec<Vec<(Color32, String)>>,
    pub right_highlighted: Vec<Vec<(Color32, String)>>,
    /// Nothing to show yet, as opposed to refreshing what is on screen.
    pub loading: bool,
    /// What it shows may be outdated; reloaded once the tab is in front.
    pub stale: bool,
    /// The load being waited for; the answer to any other one is ignored.
    pub load_id: Option<u64>,
    /// The user chose to load it despite its size.
    pub force_large: bool,
    pub error: Option<String>,
    pub mode: TabMode,
    pub editor: Option<EditorBuffer>,
    /// Newer side of a Markdown file as loaded; the preview prefers the edit buffer.
    pub preview_text: Option<String>,
    pub preview_cache: egui_commonmark::CommonMarkCache,
    pub current_hunk: usize,
    pub h_scroll: f32,
    /// How its diff is laid out where it was last drawn.
    pub split_diff: bool,
    pub scroll_to_row: Option<usize>,
    /// A line (from 1) to show in Edit once the file is loaded.
    pub goto_line: Option<usize>,
    pub search_open: bool,
    pub search_query: String,
    /// The find bar tells `User` from `user`.
    pub search_case: bool,
    /// The find bar takes the keyboard the next time it is drawn.
    pub search_focus: bool,
    pub replace_with: String,
    pub search_matches: Vec<usize>,
    pub search_idx: usize,
    /// What the matches were computed against (see `search_key`); Diff counts rows,
    /// Edit/Preview byte offsets.
    pub search_key: (TabMode, u64),
    /// A jump whose estimated position showed no match; retried once with fresh layout.
    pub search_jump_retry: Option<usize>,
    /// Content-space y of the current match in Edit/Preview, which have no rows to jump to.
    pub search_target_y: Option<f32>,
    /// Content height of the last Edit/Preview frame, to turn a match's line into a scroll offset.
    pub search_content_h: f32,
}

impl OpenTab {
    pub fn is_file_tab(&self) -> bool {
        self.agent.is_none() && self.search.is_none()
    }

    pub fn new_loading(
        id: u64,
        repo_root: PathBuf,
        repo_name: String,
        source: DiffSource,
        start_in_edit: bool,
    ) -> Self {
        let title = std::path::Path::new(source.file_path())
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(source.file_path())
            .to_owned();
        // Markdown opens rendered unless editing was asked for explicitly or the tab
        // is about a change (modified, staged or committed), whose diff is what the
        // user came to see. A file that turns out not to be previewable falls back
        // to Diff once loaded.
        let shows_change = matches!(
            source,
            DiffSource::Unstaged { .. } | DiffSource::Staged { .. } | DiffSource::CommitFile { .. }
        );
        let mode = if start_in_edit {
            TabMode::Edit
        } else if !shows_change && gitdeck::media::is_markdown_path(source.file_path()) {
            TabMode::Preview
        } else {
            TabMode::Diff
        };
        Self {
            id,
            side: Side::Left,
            just_shown: false,
            repo_root,
            repo_name,
            source,
            title,
            subtitle: "Loading...".to_owned(),
            doc: None,
            image: None,
            agent: None,
            search: None,
            passing: false,
            left_highlighted: Vec::new(),
            right_highlighted: Vec::new(),
            loading: true,
            stale: true,
            load_id: None,
            force_large: false,
            error: None,
            mode,
            editor: None,
            preview_text: None,
            preview_cache: egui_commonmark::CommonMarkCache::default(),
            current_hunk: 0,
            h_scroll: 0.0,
            split_diff: true,
            scroll_to_row: None,
            goto_line: None,
            search_open: false,
            search_query: String::new(),
            search_case: false,
            search_focus: false,
            replace_with: String::new(),
            search_matches: Vec::new(),
            search_idx: 0,
            search_key: (TabMode::Diff, 0),
            search_jump_retry: None,
            search_target_y: None,
            search_content_h: 0.0,
        }
    }

    /// What the Markdown preview shows: unsaved edits win over the loaded file.
    pub fn markdown_source(&self) -> Option<&str> {
        if !gitdeck::media::is_markdown_path(self.source.file_path()) {
            return None;
        }
        self.editor
            .as_ref()
            .map(|e| e.text.as_str())
            .or(self.preview_text.as_deref())
    }

    /// What the find bar looks for, open or not.
    pub fn needle(&self) -> Needle {
        Needle::new(&self.search_query, self.search_case)
    }

    /// What is highlighted: nothing with the find bar closed.
    pub fn visible_needle(&self) -> Needle {
        if self.search_open {
            self.needle()
        } else {
            Needle::default()
        }
    }

    /// Changes when the searched content does: the mode, or the length of its text.
    /// An edit that keeps the length is missed, which only leaves a stale count.
    pub fn search_key(&self) -> (TabMode, u64) {
        let version = match self.mode {
            TabMode::Edit => self.editor.as_ref().map_or(0, |e| e.revision),
            TabMode::Preview => self.markdown_source().map_or(0, str::len) as u64,
            TabMode::Diff => {
                self.doc
                    .as_ref()
                    .map_or(0, |d| d.rows.len() + d.inline_rows.len()) as u64
            }
        };
        (self.mode, version)
    }

    /// Asks for a fresh load, dropping the one in progress: it may predate the reason.
    pub fn reload(&mut self) {
        self.stale = true;
        self.load_id = None;
    }

    pub fn wants_load(&self) -> bool {
        self.stale && self.load_id.is_none() && (self.loading || !self.is_dirty())
    }

    /// Shows a line in Edit. A file that turned out not to be editable stays as it is.
    pub fn go_to_line(&mut self, line: usize) {
        if self.loading || self.editor.is_some() {
            self.mode = TabMode::Edit;
            self.goto_line = Some(line);
        }
    }

    pub fn is_dirty(&self) -> bool {
        self.editor.as_ref().is_some_and(|e| e.dirty)
    }

    /// Goes to the next match, or the previous one, around the ends.
    pub fn step_match(&mut self, forward: bool) {
        let total = self.search_matches.len();
        if total == 0 {
            return;
        }
        let step = if forward { 1 } else { total - 1 };
        self.go_to_match((self.search_idx.min(total - 1) + step) % total);
    }

    pub fn go_to_match(&mut self, idx: usize) {
        if let Some(&position) = self.search_matches.get(idx) {
            self.search_idx = idx;
            self.scroll_to_row = Some(position);
        }
    }

    pub fn step_hunk(&mut self, forward: bool) {
        let Some(doc) = &self.doc else {
            return;
        };
        let hunks = if self.split_diff {
            &doc.hunk_starts
        } else {
            &doc.inline_hunk_starts
        };
        if hunks.is_empty() {
            return;
        }
        let len = hunks.len();
        let cur = self.current_hunk.min(len - 1);
        self.current_hunk = if forward {
            (cur + 1) % len
        } else if cur == 0 {
            len - 1
        } else {
            cur - 1
        };
        if let Some(&row) = hunks.get(self.current_hunk) {
            self.scroll_to_row = Some(row);
        }
    }
}

/// Which tabs of a side a bulk close acts on, relative to the tab it was requested from.
#[derive(Debug, Clone, Copy)]
pub enum TabScope {
    All,
    Others(usize),
    ToTheRight(usize),
    Saved,
}

#[derive(Debug, Clone)]
pub enum ModalState {
    Palette(PaletteState),
    DictationModel {
        /// The agent that asked to dictate; dictation starts there once the model is in.
        address: String,
        progress: Option<gitdeck::dictation::model::DownloadProgress>,
    },
    NewAgent {
        /// The repo or workspace the modal was opened for; its prompt is the project one.
        project: PathBuf,
        folder: String,
        program: String,
        task: String,
        global_prompt: String,
        project_prompt: String,
    },
    ConfirmDiscard {
        repo_root: PathBuf,
        change: FileChange,
        is_dir: bool,
        is_symlink: bool,
    },
    ConfirmDiscardHunk {
        repo_root: PathBuf,
        hunk: HunkRef,
    },
    ConfirmResolve {
        repo_root: PathBuf,
        path: String,
        side: ConflictSide,
        operation: Option<RepoOperation>,
    },
    ConfirmAbort {
        repo_root: PathBuf,
        repo_name: String,
        operation: RepoOperation,
    },
    /// The file changed on disk since the edit buffer was loaded.
    ConfirmOverwrite {
        tab_id: u64,
        title: String,
    },
    ConfirmQuit {
        dirty_count: usize,
    },
    ConfirmCloseTab {
        tab_id: u64,
        title: String,
    },
    ConfirmCloseWorkspace {
        target: PathBuf,
        dirty_count: usize,
    },
    ConfirmCloseTabs {
        tab_ids: Vec<u64>,
    },
    CreateBranch {
        repo_root: PathBuf,
        name: String,
        base: String,
    },
    RenameTerminal {
        address: String,
        name: String,
    },
    ConfirmKill {
        address: String,
        name: String,
    },
    ConfirmDocker {
        action: gitdeck::docker::Action,
        target: gitdeck::docker::Target,
    },
    ErrorDetails {
        title: String,
        details: String,
    },
    NewFile {
        tree: TreeRoot,
        dir: String,
        name: String,
    },
}

#[derive(Debug, Clone)]
pub struct Toast {
    pub text: String,
    pub details: Option<String>,
    pub is_error: bool,
    pub expires_at: Instant,
}

#[cfg(test)]
mod row_tests {
    use super::*;
    use egui::{Event, PointerButton, Pos2, RawInput, Rect, Response, vec2};

    fn frame(ctx: &egui::Context, events: Vec<Event>, row: &mut Option<Response>, text: &mut Rect) {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(600.0, 200.0))),
            events,
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            let resp = clickable_row(ui, |ui| {
                ui.label("o");
                *text = ui.label("nst-coreaulas t17 claude").rect;
            });
            *row = Some(resp);
        });
        output.textures_delta.clear();
    }

    #[test]
    fn a_click_on_the_row_text_reaches_the_row() {
        let ctx = egui::Context::default();
        let (mut row, mut text) = (None, Rect::NOTHING);
        frame(&ctx, vec![], &mut row, &mut text);
        let at = text.center();
        let press = |pressed| Event::PointerButton {
            pos: at,
            button: PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        frame(&ctx, vec![Event::PointerMoved(at)], &mut row, &mut text);
        frame(&ctx, vec![press(true)], &mut row, &mut text);
        frame(&ctx, vec![press(false)], &mut row, &mut text);
        assert!(
            row.expect("row drawn").clicked(),
            "clicking the name must open it"
        );
    }

    #[test]
    fn an_older_status_answer_does_not_replace_a_newer_one() {
        let mut repo = RepoUiState::new(RepoEntry {
            id: crate::git::RepoId(0),
            name: "app".into(),
            root: PathBuf::from("/app"),
            rel_path: ".".into(),
            enabled: true,
            status: RepoStatus::default(),
            loading: true,
            error: None,
        });
        let on_branch = |name: &str| {
            Ok(RepoStatus {
                branch: name.into(),
                ..RepoStatus::default()
            })
        };
        repo.status_seq = 3;
        repo.apply_status(2, on_branch("newer"));
        assert!(repo.entry.loading, "answer 3 is still on its way");
        repo.apply_status(1, on_branch("older"));
        assert_eq!(repo.entry.status.branch, "newer");
        repo.apply_status(3, on_branch("last"));
        assert_eq!(repo.entry.status.branch, "last");
        assert!(!repo.entry.loading);
    }

    #[test]
    fn a_tab_loads_once_at_a_time_and_never_over_unsaved_edits() {
        let source = DiffSource::Unstaged {
            path: "a.txt".into(),
        };
        let mut tab = OpenTab::new_loading(1, PathBuf::new(), String::new(), source, false);
        assert!(tab.wants_load());
        tab.stale = false;
        tab.load_id = Some(1);

        tab.stale = true;
        assert!(!tab.wants_load(), "one is in progress");
        tab.reload();
        assert!(tab.wants_load(), "that one was dropped");

        tab.loading = false;
        let mut editor = EditorBuffer::from_text("loaded".into());
        editor.dirty = true;
        tab.editor = Some(editor);
        assert!(!tab.wants_load());
    }

    #[test]
    fn reloading_the_same_text_keeps_the_editor() {
        let seed = |text: &str, base: &str| EditorSeed {
            text: text.into(),
            base: Some(base.into()),
            highlighter: Default::default(),
        };
        let mut editor = EditorBuffer::load(seed("a\nb", "a"));
        let ctx = egui::Context::default();
        let mut output = ctx.run_ui(Default::default(), |ui| {
            editor.cache.layout_cached(ui, "a.rs", "a\nb", 13.0);
        });
        output.textures_delta.clear();

        editor.reload(seed("a\nb", "staged"));
        assert!(editor.cache.cached_galley.is_some());
        assert_eq!(editor.base.as_deref(), Some("staged"));

        editor.text = "mine".into();
        editor.dirty = true;
        editor.reload(seed("an agent wrote this", "staged again"));
        assert_eq!((editor.text.as_str(), editor.dirty), ("mine", true));
        assert_eq!(editor.saved_text, "a\nb", "saving has to notice it");
        assert_eq!(editor.base.as_deref(), Some("staged again"));

        editor.revert();
        editor.reload(seed("one\ntwo\nthree", "staged"));
        assert_eq!(editor.text, "one\ntwo\nthree");
        assert_eq!(editor.saved_text, editor.text);
        assert_eq!(editor.line_count, 3);
        assert!(editor.cache.cached_galley.is_none());
    }
}
