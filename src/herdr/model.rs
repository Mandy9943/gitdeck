use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::Value;

#[derive(Debug, Clone, Deserialize)]
pub struct Status {
    pub state: String,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub msg: Option<String>,
    #[serde(default)]
    pub progress: Option<u8>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Foreground {
    #[serde(default)]
    pub pid: i32,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub cwd: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Terminal {
    pub address: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub cwd: String,
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub status: Option<Status>,
    #[serde(default)]
    pub reported: bool,
    #[serde(default)]
    pub turn: u64,
    #[serde(default)]
    pub labels: BTreeMap<String, String>,
    #[serde(default)]
    pub foreground: Option<Foreground>,
    #[serde(default)]
    pub argv: Vec<String>,
    /// The terminal that started it (`hc run` from inside an agent), set once at start.
    #[serde(default)]
    pub parent: Option<String>,
    #[serde(default)]
    pub cols: u16,
    #[serde(default)]
    pub rows: u16,
    /// GitDeck's own reading of an agent that reports no status (see `activity`).
    #[serde(skip)]
    pub inferred: Option<AgentState>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentState {
    NeedsYou,
    Working,
    Done,
    Idle,
    NoStatus,
}

impl AgentState {
    pub fn severity(self) -> u8 {
        match self {
            Self::NeedsYou => 4,
            Self::Working => 3,
            Self::Done => 2,
            Self::Idle => 1,
            Self::NoStatus => 0,
        }
    }
}

pub const SEEN_LABEL: &str = "herdr.seen";
/// A name the user gives a terminal in GitDeck, or the agent gives itself with
/// `hc label $HC_TERMINAL_ID gitdeck.title=...`.
pub const TITLE_LABEL: &str = "gitdeck.title";

/// `terminal.label` params that set the title; an empty one removes it.
pub fn rename_labels(address: &str, title: &str) -> serde_json::Value {
    serde_json::json!({ "terminal": address, "labels": { TITLE_LABEL: title.trim() } })
}

/// Marks the terminals GitDeck opened as plain shells (dev servers, commands).
pub const SHELL_LABEL: &str = "gitdeck.shell";

/// `terminal.run` params for an agent when the Herdr window is closed: the task
/// goes as its first argument, which is how claude and codex take a first prompt.
/// It is removed once it ends, like a shell.
pub fn agent_run_params(folder: &Path, argv: &[String], task: Option<&str>) -> serde_json::Value {
    let mut argv = argv.to_vec();
    if let Some(task) = task.map(str::trim).filter(|t| !t.is_empty()) {
        argv.push(task.to_owned());
    }
    serde_json::json!({
        "argv": argv,
        "cwd": folder.display().to_string(),
        "no_parent": true,
        "rm": true,
    })
}

/// `terminal.run` params for `argv` in `folder`; an empty `argv` is the machine's
/// shell. With no parent it keeps running after GitDeck closes (a dev server
/// survives a restart and shows up again under TERMINALS); `rm` lets `exit` or Kill
/// remove it.
pub fn shell_run_params(folder: &Path, argv: &[String]) -> serde_json::Value {
    serde_json::json!({
        "argv": argv,
        "cwd": folder.display().to_string(),
        "no_parent": true,
        "rm": true,
        "labels": { SHELL_LABEL: "1" },
    })
}

/// Coding agents that may not report OSC 7501 status (Claude Code does not); a terminal
/// running one counts as an agent even without status.
const KNOWN_AGENTS: [&str; 9] = [
    "claude",
    "codex",
    "gemini",
    "opencode",
    "aider",
    "amp",
    "goose",
    "cursor-agent",
    "pi",
];

fn non_empty(s: &Option<String>) -> Option<&str> {
    s.as_deref().filter(|s| !s.is_empty())
}

impl Terminal {
    /// Shared "seen" convention from herdr-app/docs/labels.md.
    pub fn agent_state(&self) -> AgentState {
        let Some(status) = &self.status else {
            return self.inferred.unwrap_or(AgentState::NoStatus);
        };
        match status.state.as_str() {
            "blocked" | "error" => AgentState::NeedsYou,
            "working" => AgentState::Working,
            _ => match self.seen_turn() {
                Some(seen) if self.turn > seen => AgentState::Done,
                _ => AgentState::Idle,
            },
        }
    }

    pub fn work_dir(&self) -> &str {
        match &self.foreground {
            Some(fg) if !fg.cwd.is_empty() => &fg.cwd,
            _ => &self.cwd,
        }
    }

    pub fn custom_title(&self) -> Option<&str> {
        self.labels
            .get(TITLE_LABEL)
            .map(|t| t.trim())
            .filter(|t| !t.is_empty())
    }

    /// The tab shows only a title someone chose; a shell's own title is a long prompt.
    pub fn tab_title(&self) -> &str {
        self.custom_title().unwrap_or(&self.address)
    }

    pub fn display_name(&self) -> &str {
        if let Some(title) = self.custom_title() {
            return title;
        }
        non_empty(&self.title)
            .or_else(|| non_empty(&self.name))
            .unwrap_or(&self.address)
    }

    pub fn seen_turn(&self) -> Option<u64> {
        self.labels.get(SEEN_LABEL)?.parse().ok()
    }

    pub fn is_gitdeck_shell(&self) -> bool {
        self.labels.contains_key(SHELL_LABEL)
    }

    pub fn is_agent(&self) -> bool {
        let is_known = |program: &str| {
            let name = Path::new(program)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(program);
            KNOWN_AGENTS.contains(&name)
        };
        self.reported
            || self
                .foreground
                .as_ref()
                .is_some_and(|fg| is_known(&fg.name))
            || self.argv.first().is_some_and(|p| is_known(p))
    }

    pub fn is_local_live(&self) -> bool {
        self.state == "live" && !self.address.contains('/')
    }
}

/// Agents that an agent open in a GitDeck tab starts with `hc run` (sub-agents, or
/// "siblings" with `--outlive-parent`) open in tabs of their own, without the Herdr window.
#[derive(Debug, Default)]
pub struct ChildTabs {
    /// Terminals already decided on; `None` until the first list arrives.
    seen: Option<HashSet<String>>,
}

impl ChildTabs {
    /// `(child, parent)` pairs to open now, given which addresses have a tab. The first
    /// list only records what already exists, so a restart or reconnect does not reopen
    /// tabs the user closed. A child that is not an agent yet (its program is still
    /// starting) is looked at again on the next change.
    pub fn to_open(
        &mut self,
        terminals: &[Terminal],
        has_tab: impl Fn(&str) -> bool,
    ) -> Vec<(String, String)> {
        if terminals.is_empty() {
            // Disconnected (or nothing runs): the next list is a fresh start.
            self.seen = None;
            return Vec::new();
        }
        let Some(seen) = self.seen.as_mut() else {
            self.seen = Some(terminals.iter().map(|t| t.address.clone()).collect());
            return Vec::new();
        };
        seen.retain(|a| terminals.iter().any(|t| &t.address == a));
        let mut open = Vec::new();
        for t in terminals {
            if seen.contains(&t.address) {
                continue;
            }
            match t.parent.as_deref().filter(|p| has_tab(p)) {
                Some(parent) if t.is_agent() => {
                    open.push((t.address.clone(), parent.to_owned()));
                    seen.insert(t.address.clone());
                }
                Some(_) => {}
                None => {
                    seen.insert(t.address.clone());
                }
            }
        }
        open
    }
}

#[derive(Debug, Clone)]
pub enum Notification {
    Event {
        seq: u64,
        kind: String,
        terminal: Option<String>,
        data: Value,
    },
    Heartbeat {
        seq: u64,
    },
    Missed {
        seq: u64,
        terminals: Vec<Terminal>,
    },
}

pub fn parse_notification(msg: &Value) -> Option<Notification> {
    if msg.get("id").is_some() {
        return None;
    }
    let params = msg.get("params")?;
    let seq = params.get("seq")?.as_u64()?;
    match msg.get("method")?.as_str()? {
        "event" => Some(Notification::Event {
            seq,
            kind: params.get("type")?.as_str()?.to_owned(),
            terminal: params
                .get("terminal")
                .and_then(Value::as_str)
                .map(str::to_owned),
            data: params.get("data").cloned().unwrap_or(Value::Null),
        }),
        "heartbeat" => Some(Notification::Heartbeat { seq }),
        "missed" => Some(Notification::Missed {
            seq,
            terminals: serde_json::from_value(params.get("terminals")?.clone()).ok()?,
        }),
        _ => None,
    }
}

#[derive(Debug, Default)]
pub struct HerdrModel {
    seq: u64,
    terminals: BTreeMap<String, Terminal>,
}

impl HerdrModel {
    pub fn from_snapshot(seq: u64, terminals: Vec<Terminal>) -> Self {
        Self {
            seq,
            terminals: terminals
                .into_iter()
                .map(|t| (t.address.clone(), t))
                .collect(),
        }
    }

    /// Applies one notification as described in herdr-core/schema/README.md ("Events").
    /// Returns whether any terminal changed.
    pub fn apply(&mut self, n: Notification) -> bool {
        match n {
            Notification::Heartbeat { .. } => false,
            Notification::Missed { seq, terminals } => {
                *self = Self::from_snapshot(seq, terminals);
                true
            }
            Notification::Event {
                seq,
                kind,
                terminal,
                data,
            } => {
                if seq <= self.seq {
                    return false;
                }
                self.seq = seq;
                match terminal {
                    Some(address) => self.apply_event(&kind, address, data),
                    None => false,
                }
            }
        }
    }

    fn apply_event(&mut self, kind: &str, address: String, data: Value) -> bool {
        match kind {
            "created" | "restarted" => match serde_json::from_value::<Terminal>(data) {
                Ok(t) => {
                    self.terminals.insert(address, t);
                    true
                }
                Err(_) => false,
            },
            "removed" => self.terminals.remove(&address).is_some(),
            _ => {
                let Some(t) = self.terminals.get_mut(&address) else {
                    return false;
                };
                apply_field_event(t, kind, &data)
            }
        }
    }

    pub fn live(&self) -> Vec<Terminal> {
        self.terminals
            .values()
            .filter(|t| t.is_local_live())
            .cloned()
            .collect()
    }
}

fn apply_field_event(t: &mut Terminal, kind: &str, data: &Value) -> bool {
    match kind {
        "status" => {
            if let Some(status) = data.get("status") {
                t.status = serde_json::from_value(status.clone()).ok();
            }
            if let Some(reported) = data.get("reported").and_then(Value::as_bool) {
                t.reported = reported;
            }
        }
        "turn" => {
            if let Some(turn) = data.get("turn").and_then(Value::as_u64) {
                t.turn = turn;
            }
        }
        "title" => t.title = data.get("title").and_then(Value::as_str).map(str::to_owned),
        "labels" => {
            if let Some(labels) = data
                .get("labels")
                .and_then(|l| serde_json::from_value(l.clone()).ok())
            {
                t.labels = labels;
            }
        }
        "foreground" => t.foreground = serde_json::from_value(data.clone()).ok(),
        "finished" => {
            t.state = "finished".to_owned();
            t.foreground = None;
        }
        "lost" => t.foreground = None,
        _ => return false,
    }
    true
}

/// Longest repository root that contains `dir`, compared by path components.
pub fn repo_for<'a>(dir: &Path, roots: &'a [PathBuf]) -> Option<&'a Path> {
    roots
        .iter()
        .filter(|root| dir.starts_with(root))
        .max_by_key(|root| root.components().count())
        .map(PathBuf::as_path)
}

fn canonical(p: &Path) -> PathBuf {
    p.canonicalize().unwrap_or_else(|_| p.to_path_buf())
}

/// Live terminals grouped under the repository they work in, most urgent first;
/// terminals that never reported a status (plain shells) go last.
pub fn agents_by_repo(
    terminals: &[Terminal],
    roots: &[PathBuf],
) -> HashMap<PathBuf, Vec<Terminal>> {
    let canonical_roots: Vec<PathBuf> = roots.iter().map(|r| canonical(r)).collect();
    let mut grouped: HashMap<PathBuf, Vec<Terminal>> = HashMap::new();
    for t in terminals {
        let dir = canonical(Path::new(t.work_dir()));
        let Some(found) = repo_for(&dir, &canonical_roots) else {
            continue;
        };
        let idx = canonical_roots
            .iter()
            .position(|r| r == found)
            .unwrap_or_default();
        grouped
            .entry(roots[idx].clone())
            .or_default()
            .push(t.clone());
    }
    for list in grouped.values_mut() {
        list.sort_by_key(|t| {
            (
                !t.is_agent(),
                Reverse(t.agent_state().severity()),
                t.address.clone(),
            )
        });
    }
    grouped
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::path::{Path, PathBuf};

    fn term(v: serde_json::Value) -> Terminal {
        let mut base = json!({"address": "t1", "cwd": "/w/app", "state": "live"});
        for (k, val) in v.as_object().unwrap() {
            base[k] = val.clone();
        }
        serde_json::from_value(base).unwrap()
    }

    fn event(seq: u64, kind: &str, terminal: &str, data: serde_json::Value) -> Notification {
        Notification::Event {
            seq,
            kind: kind.to_owned(),
            terminal: Some(terminal.to_owned()),
            data,
        }
    }

    #[test]
    fn agent_state_rules() {
        let st = |state: &str| json!({"state": state});
        assert_eq!(
            term(json!({"status": st("blocked")})).agent_state(),
            AgentState::NeedsYou
        );
        assert_eq!(
            term(json!({"status": st("error")})).agent_state(),
            AgentState::NeedsYou
        );
        assert_eq!(
            term(json!({"status": st("working")})).agent_state(),
            AgentState::Working
        );
        let idle = |seen: Option<&str>| {
            let mut labels = json!({});
            if let Some(s) = seen {
                labels["herdr.seen"] = json!(s);
            }
            term(json!({"status": st("idle"), "turn": 3, "labels": labels}))
        };
        assert_eq!(idle(Some("2")).agent_state(), AgentState::Done);
        assert_eq!(idle(Some("3")).agent_state(), AgentState::Idle);
        assert_eq!(idle(None).agent_state(), AgentState::Idle);
        assert_eq!(
            term(json!({"status": null})).agent_state(),
            AgentState::NoStatus
        );
    }

    #[test]
    fn work_dir_prefers_foreground() {
        let t = term(json!({"foreground": {"pid": 9, "name": "claude", "cwd": "/w/app/sub"}}));
        assert_eq!(t.work_dir(), "/w/app/sub");
        assert_eq!(term(json!({})).work_dir(), "/w/app");
    }

    #[test]
    fn an_agent_started_without_the_herdr_window_gets_its_task_as_the_first_prompt() {
        let argv = vec!["claude".to_owned()];
        let params = agent_run_params(Path::new("/w/api"), &argv, Some("fix the login"));
        assert_eq!(params["argv"], json!(["claude", "fix the login"]));
        assert_eq!(params["cwd"], "/w/api");
        assert_eq!(params["no_parent"], true);
        assert!(params["labels"].get(SHELL_LABEL).is_none(), "an agent, not a shell");
        let blank = agent_run_params(Path::new("/w/api"), &argv, Some("  "));
        assert_eq!(blank["argv"], json!(["claude"]));
    }

    #[test]
    fn agents_started_by_an_open_agent_open_beside_it() {
        let t = |addr: &str, parent: Option<&str>, argv: &[&str]| {
            term(json!({"address": addr, "parent": parent, "argv": argv}))
        };
        let open = |a: &str| a == "t1";
        let mut tabs = ChildTabs::default();
        let first = vec![t("t1", None, &["claude"]), t("t2", Some("t1"), &["claude"])];
        assert!(tabs.to_open(&first, open).is_empty(), "what exists at start stays as it is");

        let mut next = first.clone();
        next.push(t("t3", Some("t1"), &["claude", "audit deps"]));
        next.push(t("t4", Some("t9"), &["claude"]));
        next.push(t("t5", None, &["codex"]));
        next.push(t("t6", Some("t1"), &["npm", "test"]));
        assert_eq!(
            tabs.to_open(&next, open),
            vec![("t3".to_owned(), "t1".to_owned())],
            "only agents whose parent has a tab"
        );
        assert!(tabs.to_open(&next, open).is_empty(), "opened once");

        // t6's program turns out to be an agent (a wrapper script that runs claude).
        next[5] = term(json!({"address": "t6", "parent": "t1", "argv": ["run.sh"],
            "foreground": {"pid": 1, "name": "claude", "cwd": "/w"}}));
        assert_eq!(tabs.to_open(&next, open), vec![("t6".to_owned(), "t1".to_owned())]);

        assert!(tabs.to_open(&[], open).is_empty());
        assert!(
            tabs.to_open(&next, open).is_empty(),
            "after a reconnect the list is a fresh start"
        );
    }

    #[test]
    fn a_gitdeck_shell_starts_in_its_folder_and_cleans_up_after_exit() {
        let params = shell_run_params(Path::new("/w/api"), &[]);
        assert_eq!(params["cwd"], "/w/api");
        assert_eq!(
            params["argv"],
            json!([]),
            "empty argv is the machine's own shell"
        );
        assert_eq!(params["rm"], true);
        assert_eq!(params["no_parent"], true);
        let shell = term(json!({ "labels": params["labels"].clone() }));
        assert!(shell.is_gitdeck_shell());
        assert!(!term(json!({})).is_gitdeck_shell());
    }

    #[test]
    fn a_title_given_in_gitdeck_or_by_the_agent_wins_everywhere() {
        let named = term(json!({"address": "t16", "title": "cesar@host: ~/aulas",
            "labels": {"gitdeck.title": "dev server"}}));
        assert_eq!(named.display_name(), "dev server");
        assert_eq!(named.tab_title(), "dev server");
        let plain = term(json!({"address": "t16", "title": "cesar@host: ~/aulas"}));
        assert_eq!(plain.tab_title(), "t16", "a shell's long title stays off the tab");
        let blank = term(json!({"address": "t16", "labels": {"gitdeck.title": "  "}}));
        assert_eq!(blank.tab_title(), "t16");
    }

    #[test]
    fn renaming_trims_and_an_empty_name_clears_the_label() {
        let set = rename_labels("t16", " api ");
        assert_eq!(set["labels"]["gitdeck.title"], "api");
        let clear = rename_labels("t16", "");
        assert_eq!(clear["labels"]["gitdeck.title"], "", "hc removes a label set to empty");
    }

    #[test]
    fn display_name_fallbacks() {
        assert_eq!(
            term(json!({"title": "fix", "name": "api"})).display_name(),
            "fix"
        );
        assert_eq!(
            term(json!({"title": "", "name": "api"})).display_name(),
            "api"
        );
        assert_eq!(
            term(json!({"title": null, "name": ""})).display_name(),
            "t1"
        );
    }

    #[test]
    fn snapshot_replaces_previous_state() {
        let mut m = HerdrModel::from_snapshot(
            3,
            vec![
                term(json!({"address": "t1"})),
                term(json!({"address": "t2"})),
            ],
        );
        let changed = m.apply(Notification::Missed {
            seq: 5,
            terminals: vec![term(json!({"address": "t3"}))],
        });
        assert!(changed);
        let live: Vec<String> = m.live().into_iter().map(|t| t.address).collect();
        assert_eq!(live, vec!["t3"]);
        assert!(!m.apply(event(4, "title", "t3", json!({"title": "old"}))));
        assert_eq!(m.live()[0].title, None);
    }

    #[test]
    fn events_update_terminals() {
        let mut m = HerdrModel::from_snapshot(1, vec![term(json!({"address": "t1"}))]);
        assert!(m.apply(event(
            2,
            "created",
            "t2",
            json!({"address": "t2", "cwd": "/w", "state": "live"})
        )));
        assert_eq!(m.live().len(), 2);

        m.apply(event(
            3,
            "status",
            "t1",
            json!({"status": {"state": "working"}, "reported": true}),
        ));
        let t1 = &m.live()[0];
        assert_eq!(t1.status.as_ref().unwrap().state, "working");
        assert!(t1.reported);
        m.apply(event(4, "status", "t1", json!({"status": null})));
        assert!(m.live()[0].status.is_none());

        m.apply(event(5, "turn", "t1", json!({"turn": 7, "state": "idle"})));
        assert_eq!(m.live()[0].turn, 7);
        m.apply(event(
            6,
            "labels",
            "t1",
            json!({"labels": {"herdr.seen": "7"}}),
        ));
        assert_eq!(m.live()[0].seen_turn(), Some(7));
        m.apply(event(
            7,
            "foreground",
            "t1",
            json!({"pid": 5, "name": "claude", "cwd": "/w/x"}),
        ));
        assert_eq!(m.live()[0].work_dir(), "/w/x");
        m.apply(event(8, "foreground", "t1", json!(null)));
        assert!(m.live()[0].foreground.is_none());
        m.apply(event(9, "title", "t1", json!({"title": "hi"})));
        assert_eq!(m.live()[0].title.as_deref(), Some("hi"));

        m.apply(event(
            10,
            "restarted",
            "t2",
            json!({"address": "t2", "cwd": "/z", "state": "live"}),
        ));
        assert_eq!(m.live()[1].cwd, "/z");

        m.apply(event(
            11,
            "finished",
            "t1",
            json!({"reason": "exited", "exit_code": 0, "signal": null, "finished_ms": 1}),
        ));
        assert_eq!(m.live().len(), 1);
        m.apply(event(12, "removed", "t2", json!({})));
        assert!(m.live().is_empty());
    }

    #[test]
    fn unknown_event_and_fields_are_ignored() {
        let mut m =
            HerdrModel::from_snapshot(1, vec![term(json!({"address": "t1", "brand_new": [1, 2]}))]);
        assert!(!m.apply(event(2, "nuevo", "t1", json!({"x": 1}))));
        assert!(!m.apply(Notification::Event {
            seq: 3,
            kind: "doc".into(),
            terminal: None,
            data: json!({"name": "a"})
        }));
        assert_eq!(m.live().len(), 1);
    }

    #[test]
    fn remote_terminals_are_not_live() {
        let m = HerdrModel::from_snapshot(1, vec![term(json!({"address": "rohan/t7"}))]);
        assert!(m.live().is_empty());
    }

    #[test]
    fn repo_for_respects_path_components() {
        let roots = vec![
            PathBuf::from("/w/app"),
            PathBuf::from("/w/app-api"),
            PathBuf::from("/w/app/wt"),
        ];
        assert_eq!(
            repo_for(Path::new("/w/app-api/src"), &roots),
            Some(Path::new("/w/app-api"))
        );
        assert_eq!(
            repo_for(Path::new("/w/app/wt/x"), &roots),
            Some(Path::new("/w/app/wt"))
        );
        assert_eq!(
            repo_for(Path::new("/w/app/"), &roots),
            Some(Path::new("/w/app"))
        );
        assert_eq!(repo_for(Path::new("/w/other"), &roots), None);
    }

    #[test]
    fn parse_notification_shapes() {
        let ev = parse_notification(&json!({"jsonrpc": "2.0", "method": "event",
            "params": {"seq": 42, "type": "status", "terminal": "t7", "data": {}}}));
        assert!(
            matches!(ev, Some(Notification::Event { seq: 42, ref kind, .. }) if kind == "status")
        );
        let hb = parse_notification(
            &json!({"jsonrpc": "2.0", "method": "heartbeat", "params": {"seq": 9}}),
        );
        assert!(matches!(hb, Some(Notification::Heartbeat { seq: 9 })));
        let missed = parse_notification(&json!({"jsonrpc": "2.0", "method": "missed",
            "params": {"seq": 57, "terminals": [{"address": "t1", "cwd": "/", "state": "live"}]}}));
        assert!(
            matches!(missed, Some(Notification::Missed { seq: 57, ref terminals }) if terminals.len() == 1)
        );
        assert!(parse_notification(&json!({"jsonrpc": "2.0", "id": 1, "result": {}})).is_none());
    }

    #[test]
    fn agents_by_repo_groups_and_orders() {
        let roots = vec![PathBuf::from("/w/a"), PathBuf::from("/w/b")];
        let st = |s: &str| json!({"state": s});
        let terminals = vec![
            term(json!({"address": "t1", "cwd": "/w/a", "reported": false})),
            term(
                json!({"address": "t2", "cwd": "/w/a/src", "status": st("working"), "reported": true}),
            ),
            term(
                json!({"address": "t3", "cwd": "/w/a", "status": st("blocked"), "reported": true}),
            ),
            term(json!({"address": "t4", "cwd": "/w/b", "status": st("idle"), "reported": true})),
            term(
                json!({"address": "t5", "cwd": "/elsewhere", "status": st("working"), "reported": true}),
            ),
        ];
        let grouped = agents_by_repo(&terminals, &roots);
        let addrs = |root: &str| -> Vec<String> {
            grouped[Path::new(root)]
                .iter()
                .map(|t| t.address.clone())
                .collect()
        };
        assert_eq!(addrs("/w/a"), vec!["t3", "t2", "t1"]);
        assert_eq!(addrs("/w/b"), vec!["t4"]);
        assert_eq!(grouped.len(), 2);
    }

    #[test]
    fn is_agent_by_status_or_known_program() {
        assert!(term(json!({"reported": true})).is_agent());
        let fg = |name: &str| json!({"foreground": {"pid": 1, "name": name, "cwd": "/w"}});
        assert!(term(fg("claude")).is_agent());
        assert!(term(fg("codex")).is_agent());
        assert!(!term(fg("bash")).is_agent());
        assert!(term(json!({"argv": ["/usr/local/bin/claude", "--resume"]})).is_agent());
        assert!(!term(json!({"argv": ["bash"]})).is_agent());
        assert!(!term(json!({})).is_agent());
    }

    #[test]
    fn inferred_state_fills_in_only_without_status() {
        let mut t = term(json!({}));
        t.inferred = Some(AgentState::Working);
        assert_eq!(t.agent_state(), AgentState::Working);
        let mut reported = term(json!({"status": {"state": "idle"}}));
        reported.inferred = Some(AgentState::Working);
        assert_eq!(reported.agent_state(), AgentState::Idle);
    }
}
