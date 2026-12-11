use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::Duration;

use egui::Context;
use gitdeck::herdr::client::{ClientError, Connection};
use gitdeck::herdr::model::{HerdrModel, Terminal};
use gitdeck::herdr::{endpoint, herdr_app};
use serde_json::{Value, json};

const INCOMPATIBLE_RETRY: Duration = Duration::from_secs(30);
/// How often the visible agent's screen is re-read; the UI repaints only on change.
const WATCH_INTERVAL: Duration = Duration::from_millis(250);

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
    Read {
        address: String,
        lines: u32,
    },
    Send {
        address: String,
        text: String,
        force: bool,
    },
    Interrupt {
        address: String,
    },
    Keys {
        address: String,
        keys: Vec<String>,
    },
    MarkSeen {
        address: String,
        turn: u64,
    },
    FocusInHerdr {
        address: String,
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
    Screen {
        address: String,
        text: String,
        complete: bool,
        why: Option<String>,
    },
    SendBlocked {
        address: String,
        text: String,
    },
    Done {
        address: Option<String>,
        label: String,
    },
    Launched {
        address: String,
    },
    Error {
        address: Option<String>,
        text: String,
    },
}

pub struct HerdrHandle {
    req_tx: mpsc::Sender<HerdrRequest>,
    evt_rx: mpsc::Receiver<HerdrEvent>,
    watched: Arc<Mutex<Option<String>>>,
}

impl HerdrHandle {
    pub fn start(ctx: Context) -> HerdrHandle {
        let (req_tx, req_rx) = mpsc::channel::<HerdrRequest>();
        let (evt_tx, evt_rx) = mpsc::channel::<HerdrEvent>();
        let emitter = Emitter { tx: evt_tx, ctx };

        let events = emitter.clone();
        thread::spawn(move || run_event_loop(&events));
        let watched = Arc::new(Mutex::new(None));
        let watcher = (emitter.clone(), Arc::clone(&watched));
        thread::spawn(move || run_screen_watcher(&watcher.0, &watcher.1));
        thread::spawn(move || {
            for req in req_rx {
                let emitter = emitter.clone();
                thread::spawn(move || handle_request(req, &emitter));
            }
        });
        HerdrHandle {
            req_tx,
            evt_rx,
            watched,
        }
    }

    /// The agent whose screen is on view, followed live; None stops following.
    pub fn watch(&self, address: Option<&str>) {
        if let Ok(mut w) = self.watched.lock()
            && w.as_deref() != address
        {
            *w = address.map(str::to_owned);
        }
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
    let path = endpoint::default_socket()
        .ok_or_else(|| ClientError::Io(std::io::ErrorKind::NotFound.into()))?;
    let conn = Connection::connect(&path)?;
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
        let n = stream.next()?;
        if model.apply(n) && !out.emit(HerdrEvent::Terminals(model.live())) {
            return Ok(());
        }
    }
}

/// Re-reads the watched screen on one long-lived connection and emits only changes,
/// so the agent tab follows the program without a thread and handshake per read.
fn run_screen_watcher(out: &Emitter, watched: &Mutex<Option<String>>) {
    let mut conn: Option<Connection> = None;
    let mut last: Option<(String, String)> = None;
    loop {
        thread::sleep(WATCH_INTERVAL);
        let Some(address) = watched.lock().ok().and_then(|w| w.clone()) else {
            last = None;
            continue;
        };
        if conn.is_none() {
            conn = endpoint::default_socket().and_then(|p| Connection::connect(&p).ok());
        }
        let Some(c) = conn.as_mut() else {
            continue;
        };
        let reply = match c.call("terminal.read", json!({"terminal": address, "lines": 200})) {
            Ok(r) => r,
            Err(_) => {
                conn = None;
                continue;
            }
        };
        let text = reply
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        if last.as_ref() == Some(&(address.clone(), text.clone())) {
            continue;
        }
        last = Some((address.clone(), text.clone()));
        let screen = HerdrEvent::Screen {
            complete: reply
                .get("complete")
                .and_then(Value::as_bool)
                .unwrap_or(true),
            why: reply.get("why").and_then(Value::as_str).map(str::to_owned),
            text,
            address,
        };
        if !out.emit(screen) {
            return;
        }
    }
}

fn call(method: &str, params: Value) -> Result<Value, ClientError> {
    let path = endpoint::default_socket()
        .ok_or_else(|| ClientError::Io(std::io::ErrorKind::NotFound.into()))?;
    Connection::connect(&path)?.call(method, params)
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
        HerdrRequest::Read { address, lines } => {
            match call(
                "terminal.read",
                json!({"terminal": address, "lines": lines}),
            ) {
                Ok(r) => out.emit(HerdrEvent::Screen {
                    text: r
                        .get("text")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                    complete: r.get("complete").and_then(Value::as_bool).unwrap_or(true),
                    why: r.get("why").and_then(Value::as_str).map(str::to_owned),
                    address,
                }),
                Err(e) => out.emit(HerdrEvent::Error {
                    address: Some(address),
                    text: error_text(&e),
                }),
            };
        }
        HerdrRequest::Send {
            address,
            text,
            force,
        } => {
            let params = json!({"terminal": address, "text": text, "force": force});
            match call("terminal.send", params) {
                Ok(_) => out.emit(HerdrEvent::Done {
                    address: Some(address),
                    label: "Message sent".into(),
                }),
                Err(e) if e.kind() == Some("blocked") && !force => {
                    out.emit(HerdrEvent::SendBlocked { address, text })
                }
                Err(e) => out.emit(HerdrEvent::Error {
                    address: Some(address),
                    text: error_text(&e),
                }),
            };
        }
        HerdrRequest::Interrupt { address } => {
            match call("terminal.interrupt", json!({"terminal": address})) {
                Ok(_) => out.emit(HerdrEvent::Done {
                    address: Some(address),
                    label: "Interrupted".into(),
                }),
                Err(e) => out.emit(HerdrEvent::Error {
                    address: Some(address),
                    text: error_text(&e),
                }),
            };
        }
        HerdrRequest::Keys { address, keys } => {
            match call("terminal.keys", json!({"terminal": address, "keys": keys})) {
                Ok(_) => {
                    // The program redraws right after the key; give it a moment before reading.
                    thread::sleep(Duration::from_millis(300));
                    handle_request(
                        HerdrRequest::Read {
                            address,
                            lines: 200,
                        },
                        out,
                    );
                }
                Err(e) => {
                    out.emit(HerdrEvent::Error {
                        address: Some(address),
                        text: error_text(&e),
                    });
                }
            }
        }
        HerdrRequest::MarkSeen { address, turn } => {
            let labels = json!({ gitdeck::herdr::model::SEEN_LABEL: turn.to_string() });
            if let Err(e) = call(
                "terminal.label",
                json!({"terminal": address, "labels": labels}),
            ) {
                out.emit(HerdrEvent::Error {
                    address: Some(address),
                    text: error_text(&e),
                });
            }
        }
        HerdrRequest::FocusInHerdr { address } => {
            if let Err(text) = run_herdr_app(&herdr_app::focus_args(&address)) {
                out.emit(HerdrEvent::Error {
                    address: Some(address),
                    text,
                });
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
                        address: None,
                        label: format!("Agent launched in {repo_name}"),
                    })
                }
                Err(text) => out.emit(HerdrEvent::Error {
                    address: None,
                    text,
                }),
            };
        }
    }
}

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
        Err("Open Herdr to use this action".to_owned())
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
