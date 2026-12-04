use std::path::Path;
use std::process::Command;

/// Executes a read-only git command without acquiring optional index locks
/// and with terminal prompts disabled so background refreshes never block.
pub fn run_git_read(repo: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo)
        .arg("-c")
        .arg("core.quotepath=false")
        .arg("--no-optional-locks")
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_MESSAGES", "C")
        .env("LANGUAGE", "C")
        .output()
        .map_err(|e| format!("Failed to invoke git in {}: {e}", repo.display()))?;

    if output.status.success() {
        Ok(output.stdout)
    } else {
        let stderr = to_string_lossy_trimmed(&output.stderr);
        let stdout = to_string_lossy_trimmed(&output.stdout);
        let msg = if !stderr.is_empty() { stderr } else { stdout };
        Err(if msg.is_empty() {
            format!("git {:?} exited with {}", args, output.status)
        } else {
            msg
        })
    }
}

/// Executes a mutating git command and captures combined stdout + stderr
/// so hook failures (e.g. Husky/commitlint) and remote messages are preserved.
pub fn run_git_write(repo: &Path, args: &[&str]) -> Result<String, String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo)
        .arg("-c")
        .arg("core.quotepath=false")
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_MESSAGES", "C")
        .env("LANGUAGE", "C")
        .output()
        .map_err(|e| format!("Failed to invoke git in {}: {e}", repo.display()))?;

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
        Err(if combined.is_empty() {
            format!("git {:?} exited with {}", args, output.status)
        } else {
            combined
        })
    }
}

pub fn to_string_lossy_trimmed(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes)
        .trim_end_matches(['\r', '\n'])
        .to_owned()
}
