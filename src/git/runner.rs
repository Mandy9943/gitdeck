use std::path::Path;
use std::process::{Command, Output};
use std::time::Duration;

use crate::process::{RunError, run_with_timeout};

const READ_TIMEOUT: Duration = Duration::from_secs(60);
/// Long because it also covers hooks (tests before a push) and slow transfers.
pub const WRITE_TIMEOUT: Duration = Duration::from_secs(15 * 60);
pub const FETCH_TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// Executes a read-only git command without acquiring optional index locks
/// and with terminal prompts disabled so background refreshes never block.
pub fn run_git_read(repo: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let mut cmd = git_command(repo);
    cmd.arg("--no-optional-locks").args(args);
    let output = run(cmd, repo, args, None, READ_TIMEOUT)?;

    if output.status.success() {
        Ok(output.stdout)
    } else {
        let stderr = to_string_lossy_trimmed(&output.stderr);
        let stdout = to_string_lossy_trimmed(&output.stdout);
        let msg = if !stderr.is_empty() { stderr } else { stdout };
        Err(message_or_status(msg, args, &output))
    }
}

/// Like `run_git_read`, for `git grep`: it exits with 1 when nothing matches.
pub fn run_git_search(root: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let mut cmd = git_command(root);
    cmd.args(args);
    let output = run(cmd, root, &["grep"], None, READ_TIMEOUT)?;
    let nothing_found = output.status.code() == Some(1) && output.stderr.is_empty();
    if output.status.success() || nothing_found {
        Ok(output.stdout)
    } else {
        let message = to_string_lossy_trimmed(&output.stderr);
        Err(message_or_status(message, &["grep"], &output))
    }
}

/// Executes a mutating git command and captures combined stdout + stderr
/// so hook failures (e.g. Husky/commitlint) and remote messages are preserved.
pub fn run_git_write(repo: &Path, args: &[&str]) -> Result<String, String> {
    run_git_write_with(repo, args, None, WRITE_TIMEOUT)
}

pub fn run_git_write_with(
    repo: &Path,
    args: &[&str],
    input: Option<Vec<u8>>,
    timeout: Duration,
) -> Result<String, String> {
    let mut cmd = git_command(repo);
    // There is no terminal to edit in: merges and `--continue` keep git's own message.
    cmd.env("GIT_EDITOR", "true").args(args);
    let output = run(cmd, repo, args, input, timeout)?;

    let stdout = to_string_lossy_trimmed(&output.stdout);
    let stderr = to_string_lossy_trimmed(&output.stderr);
    let combined = match (stdout.is_empty(), stderr.is_empty()) {
        (true, true) => String::new(),
        (false, true) => stdout,
        (true, false) => stderr,
        (false, false) => format!("{stdout}\n{stderr}"),
    };

    if output.status.success() {
        Ok(combined)
    } else {
        Err(message_or_status(combined, args, &output))
    }
}

fn git_command(repo: &Path) -> Command {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(repo)
        .arg("-c")
        .arg("core.quotepath=false")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_MESSAGES", "C")
        .env("LANGUAGE", "C");
    cmd
}

fn run(
    mut cmd: Command,
    repo: &Path,
    args: &[&str],
    input: Option<Vec<u8>>,
    timeout: Duration,
) -> Result<Output, String> {
    run_with_timeout(&mut cmd, input, timeout).map_err(|e| match e {
        RunError::Start(e) => format!("Failed to invoke git in {}: {e}", repo.display()),
        RunError::TimedOut => format!(
            "git {} did not finish in {} s and was stopped",
            args.first().unwrap_or(&""),
            timeout.as_secs()
        ),
    })
}

fn message_or_status(message: String, args: &[&str], output: &Output) -> String {
    if message.is_empty() {
        format!("git {args:?} exited with {}", output.status)
    } else {
        message
    }
}

pub fn to_string_lossy_trimmed(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes)
        .trim_end_matches(['\r', '\n'])
        .to_owned()
}
