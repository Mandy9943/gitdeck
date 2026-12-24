use std::path::PathBuf;
use std::process::Command;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use egui::Context;
use gitdeck::herdr::client::{ClientError, Connection};
use gitdeck::herdr::model::{self, HerdrModel, Terminal};
use gitdeck::herdr::{endpoint, herdr_app};
use serde_json::{Value, json};

const INCOMPATIBLE_RETRY: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, PartialEq)]
pub enum ConnState {
    Connecting,
    Disconnected,
    Connected { version: Option<String> },
    Incompatible,
    Denied,
}

#[derive(Debug, Clone)]
pub enum HerdrRequest {
    Interrupt {
        address: String,
    },
    MarkSeen {
        address: String,
        turn: u64,
    },
    FocusInHerdr {
        address: String,
    },
    /// A shell, or `argv` (docker logs, docker exec) when given, in a GitDeck tab.
    OpenShell {
        folder: PathBuf,
        argv: Vec<String>,
    },
    Kill {
        address: String,
    },
    Rename {
        address: String,
        title: String,
    },
    LaunchAgent {
        repo_name: String,
        folder: PathBuf,
        argv: Vec<String>,
        task: Option<String>,
    },
}

#[derive(Debug, Clone)]
pub enum HerdrEvent {
    Conn(ConnState),
    Terminals(Vec<Terminal>),
    Done { label: String },
    Launched { address: String },
    Error { text: String },
}

pub struct HerdrHandle {
    req_tx: mpsc::Sender<HerdrRequest>,
    evt_rx: mpsc::Receiver<HerdrEvent>,
}

impl HerdrHandle {
    pub fn start(ctx: Context) -> HerdrHandle {
        let (req_tx, req_rx) = mpsc::channel::<HerdrRequest>();
        let (evt_tx, evt_rx) = mpsc::channel::<HerdrEvent>();
        let emitter = Emitter { tx: evt_tx, ctx };

        let events = emitter.clone();
        thread::spawn(move || run_event_loop(&events));
        thread::spawn(move || {
            for req in req_rx {
                let emitter = emitter.clone();
                thread::spawn(move || handle_request(req, &emitter));
            }
        });
        HerdrHandle { req_tx, evt_rx }
    }

    pub fn request(&self, r: HerdrRequest) {
        let _ = self.req_tx.send(r);
    }

    pub fn try_recv(&self) -> Option<HerdrEvent> {
        self.evt_rx.try_recv().ok()
    }
}

#[derive(Clone)]
struct Emitter {
    tx: mpsc::Sender<HerdrEvent>,
    ctx: Context,
}

impl Emitter {
    /// False once the UI is gone, so background threads can stop.
    fn emit(&self, e: HerdrEvent) -> bool {
        let alive = self.tx.send(e).is_ok();
        self.ctx.request_repaint();
        alive
    }
}

pub fn backoff_delay(attempt: u32) -> Duration {
    Duration::from_secs((2u64 << attempt.min(4)).min(30))
}

fn run_event_loop(out: &Emitter) {
    let mut attempt = 0;
    loop {
        if !out.emit(HerdrEvent::Conn(ConnState::Connecting)) {
            return;
        }
        let wait = match stream_events(out, &mut attempt) {
            Ok(()) => return,
            Err(e) => match e.kind() {
                Some("unsupported_generation") => {
                    out.emit(HerdrEvent::Conn(ConnState::Incompatible));
                    INCOMPATIBLE_RETRY
                }
                Some("denied") => {
                    out.emit(HerdrEvent::Conn(ConnState::Denied));
                    INCOMPATIBLE_RETRY
                }
                _ => {
                    out.emit(HerdrEvent::Conn(ConnState::Disconnected));
                    out.emit(HerdrEvent::Terminals(Vec::new()));
                    let d = backoff_delay(attempt);
                    attempt = attempt.saturating_add(1);
                    d
                }
            },
        };
        thread::sleep(wait);
    }
}

/// Ok(()) only when the UI went away; any connection problem is an Err.
fn stream_events(out: &Emitter, attempt: &mut u32) -> Result<(), ClientError> {
    let conn = connect()?;
    let version = conn.core_version.clone();
    let (seq, terminals, mut stream) = conn.subscribe()?;
    *attempt = 0;
    let mut model = HerdrModel::from_snapshot(seq, terminals);
    if !out.emit(HerdrEvent::Conn(ConnState::Connected { version }))
        || !out.emit(HerdrEvent::Terminals(model.live()))
    {
        return Ok(());
    }
    loop {
        let n = stream.next_notification()?;
        if model.apply(n) && !out.emit(HerdrEvent::Terminals(model.live())) {
            return Ok(());
        }
    }
}

fn call(method: &str, params: Value) -> Result<Value, ClientError> {
    connect()?.call(method, params)
}

/// After a reboot nothing has started hc yet: the Herdr window or any `hc` command
/// would, but GitDeck talks to the socket directly, so it starts the server itself.
fn connect() -> Result<Connection, ClientError> {
    match open_socket() {
        Err(ClientError::Io(e)) if core_not_running(&e) => {
            start_core()?;
            open_socket()
        }
        other => other,
    }
}

fn open_socket() -> Result<Connection, ClientError> {
    let path = endpoint::default_socket()
        .ok_or_else(|| ClientError::Io(std::io::ErrorKind::NotFound.into()))?;
    Connection::connect(&path)
}

fn core_not_running(e: &std::io::Error) -> bool {
    matches!(
        e.kind(),
        std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
    )
}

fn start_core() -> Result<(), ClientError> {
    let output = Command::new("hc").args(["server", "start"]).output()?;
    if output.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        Err(ClientError::Io(std::io::Error::other(format!(
            "hc server start: {}",
            stderr.trim()
        ))))
    }
}

fn error_text(e: &ClientError) -> String {
    match e.kind() {
        Some("unavailable") => "The agent is waiting for its new shell".to_owned(),
        _ => match e {
            ClientError::Io(_) => format!("Herdr is not responding: {e}"),
            _ => e.to_string(),
        },
    }
}

fn handle_request(req: HerdrRequest, out: &Emitter) {
    match req {
        HerdrRequest::Interrupt { address } => {
            match call("terminal.interrupt", json!({"terminal": address})) {
                Ok(_) => out.emit(HerdrEvent::Done {
                    label: "Interrupted".into(),
                }),
                Err(e) => out.emit(HerdrEvent::Error {
                    text: error_text(&e),
                }),
            };
        }
        HerdrRequest::MarkSeen { address, turn } => {
            let labels = json!({ gitdeck::herdr::model::SEEN_LABEL: turn.to_string() });
            if let Err(e) = call(
                "terminal.label",
                json!({"terminal": address, "labels": labels}),
            ) {
                out.emit(HerdrEvent::Error {
                    text: error_text(&e),
                });
            }
        }
        HerdrRequest::OpenShell { folder, argv } => {
            let params = gitdeck::herdr::model::shell_run_params(&folder, &argv);
            match call("terminal.run", params) {
                Ok(reply) => match reply["address"].as_str() {
                    Some(address) => out.emit(HerdrEvent::Launched {
                        address: address.to_owned(),
                    }),
                    None => out.emit(HerdrEvent::Error {
                        text: "Herdr did not say which terminal it opened".to_owned(),
                    }),
                },
                Err(e) => out.emit(HerdrEvent::Error {
                    text: error_text(&e),
                }),
            };
        }
        HerdrRequest::Rename { address, title } => {
            let params = gitdeck::herdr::model::rename_labels(&address, &title);
            if let Err(e) = call("terminal.label", params) {
                out.emit(HerdrEvent::Error {
                    text: error_text(&e),
                });
            }
        }
        HerdrRequest::Kill { address } => {
            // Kill ends the program, rm drops the finished terminal so it does not
            // linger in the lists. Either may find it already gone (a shell's own `rm`,
            // or a program that ended by itself): what Kill wanted has happened.
            let target = json!({"terminal": address});
            let result = call("terminal.kill", target.clone())
                .or_else(|e| {
                    if e.kind() == Some("not_found") {
                        Ok(Value::Null)
                    } else {
                        Err(e)
                    }
                })
                .and_then(|_| call("terminal.rm", target));
            if let Err(e) = result
                && e.kind() != Some("not_found")
            {
                out.emit(HerdrEvent::Error {
                    text: error_text(&e),
                });
            }
        }
        HerdrRequest::FocusInHerdr { address } => {
            if let Err(text) = run_herdr_app(&herdr_app::focus_args(&address)) {
                out.emit(HerdrEvent::Error { text });
            }
        }
        HerdrRequest::LaunchAgent {
            repo_name,
            folder,
            argv,
            task,
        } => {
            let result = run_herdr_app(&["ls".to_owned()]).and_then(|ls| {
                let space = herdr_app::find_space(&ls, &folder, &repo_name);
                let args = herdr_app::launch_args(
                    space.as_deref(),
                    &repo_name,
                    &folder,
                    &argv,
                    task.as_deref(),
                );
                run_herdr_app(&args)
            });
            match result {
                Ok(reply) => {
                    if let Some(address) = herdr_app::launched_terminal(&reply) {
                        out.emit(HerdrEvent::Launched { address });
                    }
                    out.emit(HerdrEvent::Done {
                        label: format!("Agent launched in {repo_name}"),
                    })
                }
                // Without the Herdr window the agent still runs in hc, in a GitDeck tab.
                Err(text) if text == NO_HERDR_WINDOW => {
                    let params = model::agent_run_params(&folder, &argv, task.as_deref());
                    match call("terminal.run", params) {
                        Ok(reply) => {
                            if let Some(address) = reply["address"].as_str() {
                                out.emit(HerdrEvent::Launched {
                                    address: address.to_owned(),
                                });
                            }
                            out.emit(HerdrEvent::Done {
                                label: format!("Agent launched in {repo_name}"),
                            });
                        }
                        Err(e) => {
                            out.emit(HerdrEvent::Error {
                                text: error_text(&e),
                            });
                        }
                    }
                    true
                }
                Err(text) => out.emit(HerdrEvent::Error { text }),
            };
        }
    }
}

const NO_HERDR_WINDOW: &str = "Open Herdr to use this action";

fn run_herdr_app(args: &[String]) -> Result<String, String> {
    let output = Command::new("herdr-app").args(args).output().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            "herdr-app is not installed (not on PATH)".to_owned()
        } else {
            format!("herdr-app: {e}")
        }
    })?;
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    if output.status.success() {
        return Ok(stdout);
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let detail = if stderr.trim().is_empty() {
        stdout.trim().to_owned()
    } else {
        stderr.trim().to_owned()
    };
    if detail.contains("no Herdr window") {
        Err(NO_HERDR_WINDOW.to_owned())
    } else {
        Err(format!("herdr-app: {detail}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn backoff_delay_caps_at_30s() {
        let secs: Vec<u64> = (0..7).map(|a| backoff_delay(a).as_secs()).collect();
        assert_eq!(secs, vec![2, 4, 8, 16, 30, 30, 30]);
        assert_eq!(backoff_delay(u32::MAX), Duration::from_secs(30));
    }
}
