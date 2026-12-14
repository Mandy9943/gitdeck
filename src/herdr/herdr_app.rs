use std::path::Path;

use serde_json::{Map, Value, json};

fn do_args(command: &str, args: Value) -> Vec<String> {
    vec!["do".to_owned(), command.to_owned(), args.to_string()]
}

pub fn focus_args(address: &str) -> Vec<String> {
    do_args("pane.focus", json!({ "terminal": address }))
}

/// What an agent started from GitDeck needs to know up front: it runs in herdr-core,
/// whose CLI is `hc`. The older `herdr` CLI (and skills written for it, which check
/// `HERDR_ENV=1`) does not apply and reports `server_not_running`. Editable in GitDeck.
pub const DEFAULT_AGENT_PROMPT: &str = "You are running inside herdr-core (Herdr), not the older `herdr` \
terminal multiplexer: `$HC_TERMINAL_ID` is your terminal address. To start, talk to, wait \
for or read other agents and programs, use the `hc` CLI; run `hc --skill` once to learn it \
(for example `hc run` in a repo folder to start a sub-agent, `hc send` to message one, \
`hc wait` to wait for its result). Do not use the `herdr` CLI or skills that require \
HERDR_ENV=1: they do not apply here. The user watches you in GitDeck: an agent you start \
with `hc run` (keep yourself as its parent: no `--no-parent`) opens by itself as a GitDeck \
tab next to yours, so never use `herdr-app` or wait for the Herdr window to open one; add \
`--outlive-parent` when it must keep running after you end. When asked to name or rename \
your tab, run `hc label $HC_TERMINAL_ID gitdeck.title=\"short name\"` (`gitdeck.title=` \
removes it); label agents you start the same way with their address.";

/// Adds `prompt` to a Claude launch, unless it is empty or the user already passed one.
pub fn with_briefing(argv: &[String], prompt: &str) -> Vec<String> {
    let program = argv
        .first()
        .map(|p| Path::new(p).file_name().unwrap_or_default());
    let is_claude = program.is_some_and(|p| p == "claude");
    let has_own = argv.iter().any(|a| a.starts_with("--append-system-prompt"));
    let mut out = argv.to_vec();
    if is_claude && !has_own && !prompt.trim().is_empty() {
        out.push("--append-system-prompt".to_owned());
        out.push(prompt.trim().to_owned());
    }
    out
}

pub fn launch_args(
    space: Option<&str>,
    name: &str,
    folder: &Path,
    argv: &[String],
    task: Option<&str>,
) -> Vec<String> {
    let mut args = Map::new();
    let command = match space {
        Some(id) => {
            args.insert("space".into(), json!(id));
            "tab.new"
        }
        None => {
            args.insert("name".into(), json!(name));
            "space.new"
        }
    };
    args.insert("folder".into(), json!(folder.to_string_lossy()));
    args.insert("argv".into(), json!(argv));
    if let Some(task) = task.map(str::trim).filter(|t| !t.is_empty()) {
        args.insert("task".into(), json!(task));
    }
    do_args(command, Value::Object(args))
}

/// Reads `herdr-app ls` (its `world()` reply in herdr-app src/window.rs): a space whose
/// folder is the repo wins over one that only shares its name.
pub fn find_space(ls_output: &str, folder: &Path, name: &str) -> Option<String> {
    let world: Value = serde_json::from_str(ls_output).ok()?;
    let spaces = world.get("spaces")?.as_array()?;
    let field = |s: &Value, key: &str| s.get(key).and_then(Value::as_str).map(str::to_owned);
    let local = spaces.iter().filter(|s| {
        s.get("machine")
            .and_then(Value::as_str)
            .is_none_or(str::is_empty)
    });
    let by_folder = local
        .clone()
        .find(|s| field(s, "folder").is_some_and(|f| Path::new(&f) == folder));
    by_folder
        .or_else(|| {
            local
                .clone()
                .find(|s| field(s, "name").as_deref() == Some(name))
        })
        .and_then(|s| field(s, "id"))
}

/// The terminal address in a `tab.new`/`space.new` reply, wherever the reply nests it.
pub fn launched_terminal(reply: &str) -> Option<String> {
    fn find(v: &Value) -> Option<String> {
        match v {
            Value::Object(map) => map
                .get("terminal")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .or_else(|| map.values().find_map(find)),
            _ => None,
        }
    }
    find(&serde_json::from_str(reply.trim()).ok()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    const LS: &str = include_str!("../../tests/fixtures/herdr_app_ls.json");

    #[test]
    fn focus_args_json() {
        let args = focus_args("t7");
        assert_eq!(args[..2], ["do", "pane.focus"]);
        let v: serde_json::Value = serde_json::from_str(&args[2]).unwrap();
        assert_eq!(v, serde_json::json!({"terminal": "t7"}));
    }

    #[test]
    fn launch_uses_tab_when_space_exists() {
        let argv = vec!["claude".to_owned()];
        let args = launch_args(
            Some("s1"),
            "gitdeck",
            Path::new("/p/gitdeck"),
            &argv,
            Some("fix it"),
        );
        assert_eq!(args[..2], ["do", "tab.new"]);
        let v: serde_json::Value = serde_json::from_str(&args[2]).unwrap();
        assert_eq!(
            v,
            serde_json::json!({"space": "s1", "folder": "/p/gitdeck", "argv": ["claude"], "task": "fix it"})
        );
    }

    #[test]
    fn launch_uses_space_new_otherwise() {
        let argv = vec!["codex".to_owned()];
        let args = launch_args(None, "gitdeck", Path::new("/p/gitdeck"), &argv, Some("go"));
        assert_eq!(args[..2], ["do", "space.new"]);
        let v: serde_json::Value = serde_json::from_str(&args[2]).unwrap();
        assert_eq!(
            v,
            serde_json::json!({"name": "gitdeck", "folder": "/p/gitdeck", "argv": ["codex"], "task": "go"})
        );
    }

    #[test]
    fn claude_is_told_it_runs_in_herdr_core() {
        let argv = vec![
            "claude".to_owned(),
            "--model".to_owned(),
            "haiku".to_owned(),
        ];
        assert_eq!(
            with_briefing(&argv, "  "),
            argv,
            "an empty prompt adds nothing"
        );
        let briefed = with_briefing(&argv, DEFAULT_AGENT_PROMPT);
        assert_eq!(briefed[..3], argv[..]);
        assert_eq!(briefed[3], "--append-system-prompt");
        assert!(briefed[4].contains("hc --skill"));
        assert!(briefed[4].contains("--outlive-parent"));

        let own = vec![
            "/usr/bin/claude".to_owned(),
            "--append-system-prompt".to_owned(),
            "mine".to_owned(),
        ];
        assert_eq!(
            with_briefing(&own, DEFAULT_AGENT_PROMPT),
            own,
            "a prompt the user passed stays the only one"
        );
        let codex = vec!["codex".to_owned()];
        assert_eq!(with_briefing(&codex, DEFAULT_AGENT_PROMPT), codex);
    }

    #[test]
    fn launch_omits_empty_task() {
        let argv = vec!["claude".to_owned()];
        for task in [None, Some(""), Some("  ")] {
            let args = launch_args(None, "x", Path::new("/p"), &argv, task);
            let v: serde_json::Value = serde_json::from_str(&args[2]).unwrap();
            assert!(v.get("task").is_none(), "task {task:?} should be omitted");
        }
    }

    #[test]
    fn find_space_by_folder_then_name() {
        assert_eq!(
            find_space(LS, Path::new("/home/u/projects/gitdeck"), "zzz").as_deref(),
            Some("s1")
        );
        assert_eq!(
            find_space(LS, Path::new("/nowhere"), "api").as_deref(),
            Some("s2")
        );
        assert_eq!(find_space(LS, Path::new("/nowhere"), "nope"), None);
        assert_eq!(find_space("not json", Path::new("/x"), "api"), None);
    }

    #[test]
    fn launched_terminal_reads_the_reply() {
        assert_eq!(
            launched_terminal(r#"{"space":"s1","tab":"c2","terminal":"t9"}"#).as_deref(),
            Some("t9")
        );
        assert_eq!(
            launched_terminal(r#"{"ok":{"pending":true,"terminal":"t3"}}"#).as_deref(),
            Some("t3")
        );
        assert_eq!(launched_terminal("done"), None);
        assert_eq!(launched_terminal(r#"{"terminal":null}"#), None);
    }
}
