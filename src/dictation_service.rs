//! Runs the `--dictate` child for GitDeck: starts it on demand, reuses it while it
//! lives, and relays what it hears to the UI.

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread;

use egui::Context;
use gitdeck::dictation::protocol::{ChildCommand, ChildEvent};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServiceEvent {
    Child(ChildEvent),
    /// The child closed its output: it exited, on purpose or not.
    Exited,
}

struct Running {
    child: Child,
    stdin: ChildStdin,
    events: mpsc::Receiver<ServiceEvent>,
    exited: Arc<AtomicBool>,
}

pub struct DictationService {
    program: PathBuf,
    /// Arguments before `--dictate`; empty in the app, a shell script in tests.
    leading_args: Vec<String>,
    model_dir: PathBuf,
    running: Option<Running>,
    repaint: Option<Context>,
}

impl DictationService {
    pub fn new(program: PathBuf, model_dir: PathBuf) -> Self {
        Self {
            program,
            leading_args: Vec::new(),
            model_dir,
            running: None,
            repaint: None,
        }
    }

    pub fn set_repaint(&mut self, ctx: Context) {
        self.repaint = Some(ctx);
    }

    pub fn is_running(&self) -> bool {
        self.running
            .as_ref()
            .is_some_and(|r| !r.exited.load(Ordering::Relaxed))
    }

    /// Starts listening, launching a new child when none is alive.
    pub fn start(&mut self) -> Result<(), String> {
        if !self.is_running() {
            if let Some(mut old) = self.running.take() {
                let _ = old.child.wait();
            }
            self.running = Some(self.spawn()?);
        }
        self.send(ChildCommand::Start)
    }

    pub fn stop(&mut self) {
        let _ = self.send(ChildCommand::Stop);
    }

    pub fn poll(&mut self) -> Vec<ServiceEvent> {
        let Some(running) = self.running.as_mut() else {
            return Vec::new();
        };
        let events: Vec<ServiceEvent> = running.events.try_iter().collect();
        if events.contains(&ServiceEvent::Exited) {
            let _ = running.child.wait();
        }
        events
    }

    fn send(&mut self, cmd: ChildCommand) -> Result<(), String> {
        let Some(running) = self.running.as_mut() else {
            return Ok(());
        };
        writeln!(running.stdin, "{}", cmd.encode())
            .and_then(|()| running.stdin.flush())
            .map_err(|e| format!("the dictation process stopped answering: {e}"))
    }

    fn spawn(&self) -> Result<Running, String> {
        let mut child = Command::new(&self.program)
            .args(&self.leading_args)
            .arg("--dictate")
            .arg(&self.model_dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("cannot start dictation: {e}"))?;
        let stdin = child.stdin.take().expect("stdin is piped");
        let stdout = child.stdout.take().expect("stdout is piped");
        let (tx, events) = mpsc::channel();
        let exited = Arc::new(AtomicBool::new(false));
        let exited_flag = Arc::clone(&exited);
        let repaint = self.repaint.clone();
        thread::Builder::new()
            .name("dictation-reader".into())
            .spawn(move || {
                let notify = |ev: ServiceEvent| {
                    let _ = tx.send(ev);
                    if let Some(ctx) = &repaint {
                        ctx.request_repaint();
                    }
                };
                for line in BufReader::new(stdout).lines() {
                    let Ok(line) = line else { break };
                    if let Some(ev) = ChildEvent::parse(&line) {
                        notify(ServiceEvent::Child(ev));
                    }
                }
                exited_flag.store(true, Ordering::Relaxed);
                notify(ServiceEvent::Exited);
            })
            .map_err(|e| format!("cannot start dictation: {e}"))?;
        Ok(Running {
            child,
            stdin,
            events,
            exited,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    /// Runs `body` with `sh -c` rather than writing it to a file: a file written while
    /// another test forks can fail to exec with "Text file busy".
    fn service_with_script(body: &str) -> DictationService {
        let mut svc = DictationService::new(PathBuf::from("/bin/sh"), PathBuf::from("/unused"));
        svc.leading_args = vec!["-c".into(), body.into(), "child".into()];
        svc
    }

    fn poll_until(
        svc: &mut DictationService,
        done: impl Fn(&ServiceEvent) -> bool,
    ) -> Vec<ServiceEvent> {
        let start = Instant::now();
        let mut seen = Vec::new();
        while start.elapsed() < Duration::from_secs(5) {
            let batch = svc.poll();
            let finished = batch.iter().any(&done);
            seen.extend(batch);
            if finished {
                return seen;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("timed out; saw {seen:?}");
    }

    #[test]
    fn events_from_child_reach_poll() {
        let mut svc = service_with_script(
            r#"read l; echo '{"ev":"ready"}'; echo '{"ev":"text","text":"hola"}'; read l"#,
        );
        svc.start().unwrap();
        let evs = poll_until(&mut svc, |e| {
            *e == ServiceEvent::Child(ChildEvent::Text("hola".into()))
        });
        assert_eq!(evs[0], ServiceEvent::Child(ChildEvent::Ready));
    }

    #[test]
    fn exited_child_is_reaped() {
        let mut svc = service_with_script(r#"read l; exit 0"#);
        svc.start().unwrap();
        let pid = svc.running.as_ref().unwrap().child.id();
        poll_until(&mut svc, |e| *e == ServiceEvent::Exited);
        let state = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
        assert!(!state.contains(") Z "), "child left as a zombie: {state}");
    }

    #[test]
    fn unexpected_exit_reports_error_and_allows_restart() {
        let mut svc = service_with_script(r#"read l; echo '{"ev":"listening"}'; exit 3"#);
        svc.start().unwrap();
        poll_until(&mut svc, |e| *e == ServiceEvent::Exited);
        assert!(!svc.is_running());
        svc.start().unwrap();
        assert!(svc.is_running());
    }
}
