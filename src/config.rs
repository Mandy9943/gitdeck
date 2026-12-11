use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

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
    pub font_size: f32,
    pub sidebar_width: f32,
    pub history_height: f32,
    pub history_visible: bool,
    pub containers_view: bool,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            last_workspace: None,
            recent_workspaces: Vec::new(),
            disabled_repos: HashMap::new(),
            split_diff: true,
            font_size: 13.0,
            sidebar_width: 360.0,
            history_height: 260.0,
            history_visible: true,
            containers_view: false,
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
        let Ok(raw) = fs::read_to_string(&path) else {
            return Self::default();
        };
        let mut cfg: Self = serde_json::from_str(&raw).unwrap_or_default();
        cfg.font_size = cfg.font_size.clamp(10.0, 22.0);
        cfg.sidebar_width = cfg.sidebar_width.clamp(220.0, 720.0);
        cfg.history_height = cfg.history_height.clamp(120.0, 600.0);
        cfg
    }

    pub fn save(&self) {
        let Some(path) = Self::config_path() else {
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let tmp = path.with_extension("json.tmp");
            if fs::write(&tmp, json).is_ok() && fs::rename(&tmp, &path).is_err() {
                let _ = fs::remove_file(&tmp);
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
