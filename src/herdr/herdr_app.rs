use std::path::Path;

use serde_json::{Map, Value, json};

fn do_args(command: &str, args: Value) -> Vec<String> {
    vec!["do".to_owned(), command.to_owned(), args.to_string()]
}

pub fn focus_args(address: &str) -> Vec<String> {
    do_args("pane.focus", json!({ "terminal": address }))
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
