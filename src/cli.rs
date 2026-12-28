//! Command line: `gitdeck [--wait] [PATH]`, opened the way `code .` is.
//!
//! Started from a terminal, GitDeck runs itself again in the background and gives the
//! prompt back at once; `--wait` keeps it in the foreground.

use std::ffi::OsString;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub const USAGE: &str = "\
Usage: gitdeck [OPTIONS] [PATH]

Opens PATH (a repository or a folder of repositories) in GitDeck.
A file opens in a tab, inside the repository that holds it (or its folder).
Without PATH, opens the last workspace.

Options:
  -w, --wait     Stay attached to the terminal until the window closes
  -h, --help     Print this help
  -V, --version  Print the version";

#[derive(Debug, PartialEq, Eq)]
pub enum Action {
    Help,
    Version,
    Open { path: Option<PathBuf>, wait: bool },
}

/// Reads the arguments after the program name. `cwd` resolves a relative PATH.
pub fn parse(args: impl IntoIterator<Item = OsString>, cwd: &Path) -> Result<Action, String> {
    let mut path = None;
    let mut wait = false;
    let mut only_paths = false;
    for arg in args {
        let text = arg.to_string_lossy();
        if !only_paths && text.starts_with('-') && text != "-" {
            match text.as_ref() {
                "-h" | "--help" => return Ok(Action::Help),
                "-V" | "--version" => return Ok(Action::Version),
                "-w" | "--wait" => wait = true,
                "--" => only_paths = true,
                _ => return Err(format!("unknown option '{text}'")),
            }
            continue;
        }
        if path.is_some() {
            return Err("only one PATH can be opened at a time".to_owned());
        }
        path = Some(resolve(Path::new(&arg), cwd)?);
    }
    Ok(Action::Open { path, wait })
}

fn resolve(arg: &Path, cwd: &Path) -> Result<PathBuf, String> {
    let joined = cwd.join(arg);
    if !joined.exists() {
        return Err(format!("'{}' does not exist", arg.display()));
    }
    Ok(joined.canonicalize().unwrap_or(joined))
}

/// What to open for a PATH: the folder becomes the workspace; a file opens inside the
/// repository that holds it, or inside its own folder when it is in none.
#[derive(Debug, PartialEq, Eq)]
pub struct Target {
    pub workspace: PathBuf,
    /// The file to open in a tab, relative to `workspace`.
    pub file: Option<String>,
}

pub fn target(path: &Path) -> Target {
    if path.is_dir() {
        return Target {
            workspace: path.to_path_buf(),
            file: None,
        };
    }
    let folder = path.parent().unwrap_or(path);
    // `.git` is a folder in a clone and a file in a worktree or submodule.
    let workspace = folder
        .ancestors()
        .find(|dir| dir.join(".git").exists())
        .unwrap_or(folder)
        .to_path_buf();
    let file = path
        .strip_prefix(&workspace)
        .ok()
        .map(|rel| rel.to_string_lossy().into_owned());
    Target { workspace, file }
}

/// From a terminal, starts GitDeck again detached from it and returns true: the caller
/// then exits. Returns false when GitDeck should run in this process.
pub fn relaunch_detached(path: Option<&Path>) -> bool {
    if !std::io::stdout().is_terminal() && !std::io::stderr().is_terminal() {
        return false;
    }
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let mut command = Command::new(exe);
    command.arg("--wait");
    if let Some(path) = path {
        command.arg("--").arg(path);
    }
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        // Its own process group: Ctrl+C in the terminal and the shell's hangup on close
        // do not reach it.
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    command.spawn().is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<OsString> {
        list.iter().map(OsString::from).collect()
    }

    #[test]
    fn no_arguments_opens_the_last_workspace_detached() {
        let cwd = std::env::temp_dir();
        assert_eq!(
            parse(args(&[]), &cwd),
            Ok(Action::Open {
                path: None,
                wait: false
            })
        );
    }

    #[test]
    fn dot_resolves_to_the_current_folder() {
        let cwd = std::env::temp_dir();
        let expected = cwd.canonicalize().unwrap();
        assert_eq!(
            parse(args(&[".", "--wait"]), &cwd),
            Ok(Action::Open {
                path: Some(expected),
                wait: true
            })
        );
    }

    #[test]
    fn help_and_version_win_over_the_rest() {
        let cwd = std::env::temp_dir();
        assert_eq!(parse(args(&["--wait", "-h"]), &cwd), Ok(Action::Help));
        assert_eq!(parse(args(&["--version"]), &cwd), Ok(Action::Version));
    }

    #[test]
    fn rejects_unknown_options_and_missing_paths() {
        let cwd = std::env::temp_dir();
        assert!(parse(args(&["--frobnicate"]), &cwd).is_err());
        assert!(parse(args(&["no-such-folder-gitdeck-test"]), &cwd).is_err());
        assert!(parse(args(&[".", "."]), &cwd).is_err());
    }

    #[test]
    fn a_file_opens_inside_the_repository_that_holds_it() {
        let root = std::env::temp_dir().join("gitdeck-cli-test-repo");
        let docs = root.join("docs");
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::create_dir_all(&docs).unwrap();
        std::fs::write(docs.join("notes.md"), "").unwrap();
        let parsed = parse(args(&["docs/notes.md"]), &root);
        let in_repo = target(&docs.join("notes.md"));
        std::fs::remove_dir_all(root.join(".git")).unwrap();
        let loose = target(&docs.join("notes.md"));
        std::fs::remove_dir_all(&root).unwrap();
        assert!(matches!(parsed, Ok(Action::Open { path: Some(_), .. })));
        assert_eq!(
            in_repo,
            Target {
                workspace: root.clone(),
                file: Some("docs/notes.md".into())
            }
        );
        assert_eq!(
            loose,
            Target {
                workspace: docs,
                file: Some("notes.md".into())
            }
        );
    }

    #[test]
    fn a_double_dash_allows_a_path_that_starts_with_a_dash() {
        let cwd = std::env::temp_dir().join("gitdeck-cli-test-dash");
        let folder = cwd.join("-odd");
        std::fs::create_dir_all(&folder).unwrap();
        let result = parse(args(&["--", "-odd"]), &cwd);
        std::fs::remove_dir_all(&cwd).unwrap();
        assert!(matches!(
            result,
            Ok(Action::Open {
                path: Some(_),
                wait: false
            })
        ));
    }
}
