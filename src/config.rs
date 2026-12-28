use std::collections::HashMap;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use gitdeck::herdr::herdr_app::DEFAULT_AGENT_PROMPT;
use serde::{Deserialize, Serialize};

const MAX_RECENT_WORKSPACES: usize = 10;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub last_workspace: Option<PathBuf>,
    pub recent_workspaces: Vec<PathBuf>,
    /// Map of canonical/display workspace path -> list of disabled repo relative paths.
    pub disabled_repos: HashMap<String, Vec<String>>,
    pub split_diff: bool,
    /// Share of the central area that the left side takes, when both are shown.
    pub pane_split: f32,
    pub font_size: f32,
    pub sidebar_visible: bool,
    pub sidebar_width: f32,
    pub history_height: f32,
    pub history_visible: bool,
    pub containers_view: bool,
    /// Desktop notices when an agent needs you or finishes.
    pub agent_notifications: bool,
    /// None follows GitDeck's default prompt, so its updates still reach you.
    pub agent_prompt: Option<String>,
    /// Project folder -> text added under the global prompt for its agents.
    pub project_agent_prompts: HashMap<String, String>,
    /// Phrase -> its correction in dictated text, on top of the built-in ones.
    /// Edited by hand in the file, so the copy on disk always wins over this one.
    pub dictation_replacements: Vec<(String, String)>,
    /// Something about the settings file the user has to know; the app shows and clears it.
    #[serde(skip)]
    pub notice: Option<String>,
    /// The file could not be read or backed up; saving would destroy what it holds.
    #[serde(skip)]
    keep_file: bool,
}

enum StoredConfig {
    Missing,
    Valid(Box<AppConfig>),
    /// Not valid settings; the untouched original was moved here.
    BackedUp(PathBuf),
    /// Unreadable, or invalid and impossible to move.
    Unsafe(String),
}

fn read_stored(path: &Path) -> StoredConfig {
    let raw = match fs::read(path) {
        Ok(raw) => raw,
        Err(e) if e.kind() == ErrorKind::NotFound => return StoredConfig::Missing,
        Err(e) => return StoredConfig::Unsafe(e.to_string()),
    };
    if let Ok(cfg) = serde_json::from_slice(&raw) {
        return StoredConfig::Valid(Box::new(cfg));
    }
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let backup = path.with_extension(format!("invalid-{secs}.json"));
    match fs::rename(path, &backup) {
        Ok(()) => StoredConfig::BackedUp(backup),
        Err(e) => StoredConfig::Unsafe(e.to_string()),
    }
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            last_workspace: None,
            recent_workspaces: Vec::new(),
            disabled_repos: HashMap::new(),
            split_diff: true,
            pane_split: 0.5,
            font_size: 13.0,
            sidebar_visible: true,
            sidebar_width: 360.0,
            history_height: 260.0,
            history_visible: true,
            containers_view: false,
            agent_notifications: true,
            agent_prompt: None,
            project_agent_prompts: HashMap::new(),
            dictation_replacements: Vec::new(),
            notice: None,
            keep_file: false,
        }
    }
}

impl AppConfig {
    pub fn config_path() -> Option<PathBuf> {
        dirs::config_dir().map(|d| d.join("gitdeck").join("state.json"))
    }

    pub fn load() -> Self {
        let Some(path) = Self::config_path() else {
            return Self::default();
        };
        Self::load_from(&path)
    }

    fn load_from(path: &Path) -> Self {
        let mut cfg = match read_stored(path) {
            StoredConfig::Missing => Self::default(),
            StoredConfig::Valid(cfg) => *cfg,
            StoredConfig::BackedUp(backup) => Self {
                notice: Some(format!(
                    "Settings file is not valid; using defaults. Yours is in {}",
                    backup.display()
                )),
                ..Self::default()
            },
            StoredConfig::Unsafe(err) => Self {
                notice: Some(format!(
                    "Settings could not be read and will not be saved: {err}"
                )),
                keep_file: true,
                ..Self::default()
            },
        };
        cfg.font_size = cfg.font_size.clamp(10.0, 22.0);
        cfg.sidebar_width = cfg
            .sidebar_width
            .clamp(crate::ui::sidebar::MIN_SIDEBAR_WIDTH, 680.0);
        cfg.history_height = cfg.history_height.clamp(120.0, 600.0);
        cfg
    }

    pub fn save(&mut self) {
        if let Some(path) = Self::config_path() {
            self.save_to(&path);
        }
    }

    fn save_to(&mut self, path: &Path) {
        self.sync_from_file(path);
        if self.keep_file {
            return;
        }
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let tmp = path.with_extension("json.tmp");
            if fs::write(&tmp, json).is_ok() && fs::rename(&tmp, path).is_err() {
                let _ = fs::remove_file(&tmp);
            }
        }
    }

    /// Picks up the dictation replacements edited in the file while the app is open. An
    /// edit that is not valid yet is left alone.
    pub fn reload_replacements(&mut self) {
        let stored = Self::config_path()
            .and_then(|path| fs::read(path).ok())
            .and_then(|raw| serde_json::from_slice::<Self>(&raw).ok());
        if let Some(stored) = stored {
            self.dictation_replacements = stored.dictation_replacements;
        }
    }

    fn sync_from_file(&mut self, path: &Path) {
        if self.keep_file {
            return;
        }
        match read_stored(path) {
            StoredConfig::Missing => {}
            StoredConfig::Valid(stored) => {
                self.dictation_replacements = stored.dictation_replacements;
            }
            StoredConfig::BackedUp(backup) => {
                self.notice = Some(format!(
                    "The settings file had an error and was replaced. Your edit is in {}",
                    backup.display()
                ));
            }
            StoredConfig::Unsafe(err) => {
                self.notice = Some(format!("Settings were not saved: {err}"));
                self.keep_file = true;
            }
        }
    }

    pub fn record_workspace(&mut self, path: &Path) {
        let pb = path.to_path_buf();
        self.last_workspace = Some(pb.clone());
        self.recent_workspaces.retain(|p| p != &pb);
        self.recent_workspaces.insert(0, pb);
        self.recent_workspaces.truncate(MAX_RECENT_WORKSPACES);
    }

    pub fn containers_on_screen(&self) -> bool {
        self.sidebar_visible && self.containers_view
    }

    pub fn show_containers(&mut self, show: bool) {
        self.containers_view = show;
        self.sidebar_visible |= show;
    }

    pub fn agent_prompt_global(&self) -> &str {
        self.agent_prompt.as_deref().unwrap_or(DEFAULT_AGENT_PROMPT)
    }

    pub fn agent_prompt_project(&self, project: &Path) -> &str {
        self.project_agent_prompts
            .get(project.to_string_lossy().as_ref())
            .map_or("", String::as_str)
    }

    /// The prompt an agent started for `project` gets: global, then the project's own.
    pub fn agent_prompt_for(&self, project: &Path) -> String {
        combine_agent_prompts(
            self.agent_prompt_global(),
            self.agent_prompt_project(project),
        )
    }

    pub fn set_agent_prompts(&mut self, project: &Path, global: &str, project_text: &str) {
        let global = global.trim();
        self.agent_prompt = (global != DEFAULT_AGENT_PROMPT).then(|| global.to_owned());
        let key = project.to_string_lossy().into_owned();
        match project_text.trim() {
            "" => self.project_agent_prompts.remove(&key),
            text => self.project_agent_prompts.insert(key, text.to_owned()),
        };
    }

    pub fn is_repo_enabled(&self, workspace: &Path, rel_path: &str) -> bool {
        let key = workspace.to_string_lossy();
        !self
            .disabled_repos
            .get(key.as_ref())
            .is_some_and(|list| list.iter().any(|r| r == rel_path))
    }

    pub fn set_repo_enabled(&mut self, workspace: &Path, rel_path: &str, enabled: bool) {
        let key = workspace.to_string_lossy().into_owned();
        let entry = self.disabled_repos.entry(key).or_default();
        entry.retain(|r| r != rel_path);
        if !enabled {
            entry.push(rel_path.to_owned());
        }
    }
}

pub fn combine_agent_prompts(global: &str, project: &str) -> String {
    [global.trim(), project.trim()]
        .into_iter()
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agent_prompt_is_global_then_project() {
        let mut cfg = AppConfig::default();
        let project = Path::new("/w/aulas");
        assert_eq!(cfg.agent_prompt_global(), DEFAULT_AGENT_PROMPT);
        assert_eq!(cfg.agent_prompt_for(project), DEFAULT_AGENT_PROMPT);

        cfg.set_agent_prompts(project, "Be brief.", "Only touch git.");
        assert_eq!(
            cfg.agent_prompt_for(project),
            "Be brief.\n\nOnly touch git."
        );
        assert_eq!(cfg.agent_prompt_for(Path::new("/w/other")), "Be brief.");

        cfg.set_agent_prompts(project, "  ", "");
        assert_eq!(
            cfg.agent_prompt_for(project),
            "",
            "cleared on purpose, not back to the default"
        );
        assert!(cfg.project_agent_prompts.is_empty());
    }

    #[test]
    fn containers_come_with_the_sidebar_they_live_in() {
        let mut cfg = AppConfig {
            sidebar_visible: false,
            containers_view: true,
            ..Default::default()
        };
        assert!(!cfg.containers_on_screen());
        cfg.show_containers(true);
        assert!(cfg.containers_on_screen());
        cfg.show_containers(false);
        assert!(cfg.sidebar_visible, "back to the repositories");
    }

    #[test]
    fn an_untouched_default_keeps_following_new_versions() {
        let mut cfg = AppConfig::default();
        cfg.set_agent_prompts(Path::new("/w"), DEFAULT_AGENT_PROMPT, "");
        assert_eq!(cfg.agent_prompt, None);
    }

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("gitdeck_config_{label}_{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn backups(&self) -> Vec<String> {
            fs::read_dir(&self.0)
                .unwrap()
                .map(|e| e.unwrap().path())
                .filter(|p| p.to_string_lossy().contains("invalid-"))
                .map(|p| fs::read_to_string(p).unwrap())
                .collect()
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn an_invalid_settings_file_is_backed_up_before_being_replaced() {
        let dir = TempDir::new("invalid");
        let path = dir.0.join("state.json");
        let broken = r#"{"agent_prompt": "mine","#;
        fs::write(&path, broken).unwrap();

        let mut cfg = AppConfig::load_from(&path);
        assert!(cfg.notice.is_some());
        cfg.save_to(&path);

        assert_eq!(dir.backups(), vec![broken.to_owned()]);
        assert!(AppConfig::load_from(&path).notice.is_none());
    }

    #[test]
    fn replacements_edited_while_the_app_is_open_survive_a_save() {
        let dir = TempDir::new("edited");
        let path = dir.0.join("state.json");
        let mut open = AppConfig::default();
        open.save_to(&path);
        fs::write(&path, r#"{"dictation_replacements": [["foo", "bar"]]}"#).unwrap();

        open.font_size = 15.0;
        open.save_to(&path);

        let stored = AppConfig::load_from(&path);
        assert_eq!(stored.font_size, 15.0);
        assert_eq!(
            stored.dictation_replacements,
            vec![("foo".to_owned(), "bar".to_owned())]
        );
    }
}
