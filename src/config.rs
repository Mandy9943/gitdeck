use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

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
    pub font_size: f32,
    pub sidebar_width: f32,
    pub history_height: f32,
    pub history_visible: bool,
    pub containers_view: bool,
    /// None follows GitDeck's default prompt, so its updates still reach you.
    pub agent_prompt: Option<String>,
    /// Project folder -> text added under the global prompt for its agents.
    pub project_agent_prompts: HashMap<String, String>,
    /// Phrase -> its correction in dictated text, on top of the built-in ones.
    pub dictation_replacements: Vec<(String, String)>,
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
            agent_prompt: None,
            project_agent_prompts: HashMap::new(),
            dictation_replacements: Vec::new(),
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
    fn an_untouched_default_keeps_following_new_versions() {
        let mut cfg = AppConfig::default();
        cfg.set_agent_prompts(Path::new("/w"), DEFAULT_AGENT_PROMPT, "");
        assert_eq!(cfg.agent_prompt, None);
    }
}
