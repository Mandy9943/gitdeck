//! Reads `docker ps` in the background and runs container actions off the UI thread.

use std::process::Command;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::Duration;

use egui::Context;
use gitdeck::docker::{self, Action, Group, Image, Target};
use gitdeck::process::{RunError, run_with_timeout};

/// While the Containers panel is open; otherwise only the status bar count needs it.
const POLL_SHOWN: Duration = Duration::from_secs(3);
const POLL_HIDDEN: Duration = Duration::from_secs(30);
/// A daemon that stops answering must not freeze the panel.
const LIST_TIMEOUT: Duration = Duration::from_secs(10);
/// `compose down` of a big project legitimately takes a while.
const ACTION_TIMEOUT: Duration = Duration::from_secs(120);

enum Request {
    Shown(bool),
    Refresh,
    /// `refresh` is how the action's thread asks for a new list once it is done; the
    /// loop holds no sender of its own, so dropping the handle ends it.
    Run {
        action: Action,
        target: Target,
        refresh: mpsc::Sender<Request>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    pub groups: Vec<Group>,
    pub images: Vec<Image>,
}

#[derive(Debug, Clone)]
pub enum DockerEvent {
    Snapshot(Result<Snapshot, String>),
    Done(String),
    Error(String),
}

pub struct DockerHandle {
    tx: mpsc::Sender<Request>,
    rx: mpsc::Receiver<DockerEvent>,
}

impl DockerHandle {
    pub fn start(ctx: Context) -> DockerHandle {
        let (tx, req_rx) = mpsc::channel();
        let (evt_tx, rx) = mpsc::channel();
        thread::spawn(move || run(&req_rx, &evt_tx, &ctx));
        DockerHandle { tx, rx }
    }

    pub fn set_shown(&self, shown: bool) {
        let _ = self.tx.send(Request::Shown(shown));
    }

    pub fn run(&self, action: Action, target: Target) {
        let refresh = self.tx.clone();
        let _ = self.tx.send(Request::Run {
            action,
            target,
            refresh,
        });
    }

    pub fn try_recv(&self) -> Option<DockerEvent> {
        self.rx.try_recv().ok()
    }
}

fn run(requests: &mpsc::Receiver<Request>, events: &mpsc::Sender<DockerEvent>, ctx: &Context) {
    let mut shown = false;
    let mut last: Option<Result<Snapshot, String>> = None;
    loop {
        let now = snapshot();
        if last.as_ref() != Some(&now) {
            let _ = events.send(DockerEvent::Snapshot(now.clone()));
            ctx.request_repaint();
            last = Some(now);
        }
        let wait = if shown { POLL_SHOWN } else { POLL_HIDDEN };
        match requests.recv_timeout(wait) {
            Ok(Request::Shown(now)) => shown = now,
            Ok(Request::Refresh) | Err(RecvTimeoutError::Timeout) => {}
            Ok(Request::Run {
                action,
                target,
                refresh,
            }) => {
                let events = events.clone();
                let ctx = ctx.clone();
                thread::spawn(move || {
                    let args = docker::action_args(action, &target);
                    let event = match docker_cmd(&args, ACTION_TIMEOUT) {
                        Ok(_) => DockerEvent::Done(format!("{} {}", action.label(), name(&target))),
                        Err(e) => DockerEvent::Error(e),
                    };
                    let _ = events.send(event);
                    let _ = refresh.send(Request::Refresh);
                    ctx.request_repaint();
                });
            }
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

fn name(target: &Target) -> &str {
    match target {
        Target::Container(id) | Target::Project(id) | Target::Image(id) => id,
        Target::DanglingImages => "unused images",
    }
}

fn snapshot() -> Result<Snapshot, String> {
    let containers = docker_cmd(&docker::ps_args(), LIST_TIMEOUT)?;
    let images = docker_cmd(&docker::images_args(), LIST_TIMEOUT)?;
    Ok(Snapshot {
        groups: docker::group(docker::parse_ps(&containers)),
        images: docker::parse_images(&images),
    })
}

fn docker_cmd(args: &[String], timeout: Duration) -> Result<String, String> {
    run_program("docker", args, timeout)
}

fn run_program(program: &str, args: &[String], timeout: Duration) -> Result<String, String> {
    let output =
        run_with_timeout(Command::new(program).args(args), None, timeout).map_err(|e| match e {
            RunError::Start(e) => format!("`{program}` is not available: {e}"),
            RunError::TimedOut => {
                format!("`{program}` did not answer in {}s", timeout.as_secs())
            }
        })?;
    let status = output.status;
    let out = String::from_utf8_lossy(&output.stdout).into_owned();
    let err = String::from_utf8_lossy(&output.stderr);
    if status.success() {
        return Ok(out);
    }
    // The first lines say what went wrong; a toast has no room for a whole trace.
    let first: Vec<&str> = err
        .lines()
        .filter(|l| !l.trim().is_empty())
        .take(2)
        .collect();
    if first.is_empty() {
        Err(format!("`{program}` failed ({status})"))
    } else {
        Err(first.join(" "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failure_without_stderr_still_says_something() {
        let err = run_program("false", &[], Duration::from_secs(5)).unwrap_err();
        assert!(err.contains("failed"), "{err}");
    }
}
