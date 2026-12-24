//! A live view of one hc terminal: `terminal.attach` on a framed connection, its
//! bytes fed to a vt100 emulator, keys and size sent back on the same channel.
//!
//! Framed mode (herdr-core `wire.rs`): `[channel u32 LE][kind u8][len u32 LE][payload]`.
//! Channel 0 carries JSON-RPC; the attach reply names the stream's channel.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::Shutdown;
use std::num::NonZeroU16;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;

use serde_json::{Value, json};

use super::client::{PROTOCOL_GENERATION, parse_rpc_error};

pub const DATA: u8 = 0;
pub const CREDIT: u8 = 1;
pub const CLOSE: u8 = 2;
pub const RESIZE: u8 = 3;
pub const FOCUS: u8 = 4;

const HEADER: usize = 9;
/// hc refuses larger frames; anything past it means the stream is out of step.
const MAX_PAYLOAD: usize = 16 << 20;
const ATTACH_ID: u64 = 1;
/// Lines of history asked of hc (it sends about 3000 at most) and kept to scroll back.
/// Observers only read the live screen, so they keep none.
const HISTORY_LINES: usize = 10_000;

fn history(observe: bool) -> usize {
    if observe { 0 } else { HISTORY_LINES }
}

pub fn encode(channel: u32, kind: u8, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(HEADER + payload.len());
    out.extend_from_slice(&channel.to_le_bytes());
    out.push(kind);
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(payload);
    out
}

fn read_frame(r: &mut impl Read) -> io::Result<(u32, u8, Vec<u8>)> {
    let mut header = [0u8; HEADER];
    r.read_exact(&mut header)?;
    let channel = u32::from_le_bytes([header[0], header[1], header[2], header[3]]);
    let len = u32::from_le_bytes([header[5], header[6], header[7], header[8]]) as usize;
    if len > MAX_PAYLOAD {
        return Err(io::Error::other(format!("frame of {len} bytes")));
    }
    let mut payload = vec![0; len];
    r.read_exact(&mut payload)?;
    Ok((channel, header[4], payload))
}

#[derive(Debug, Clone, PartialEq)]
pub enum AttachState {
    Connecting,
    Live,
    /// hc closed the stream (the program exited, or the attach was refused).
    Ended(String),
    /// The connection dropped; the program most likely still runs.
    Lost(String),
}

pub struct TermView {
    pub parser: vt100::Parser,
    pub state: AttachState,
}

struct Link {
    writer: Option<UnixStream>,
    channel: Option<u32>,
    /// The size the viewer wants; a resize before the stream is live is sent once it is.
    size: (u16, u16),
    /// Set by Drop: the reader stops at its next step, even mid-connect.
    closed: Arc<AtomicBool>,
}

pub struct AttachSession {
    view: Arc<Mutex<TermView>>,
    link: Arc<Mutex<Link>>,
    observe: bool,
}

fn size(n: u16) -> NonZeroU16 {
    NonZeroU16::new(n).unwrap_or(NonZeroU16::MIN)
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

impl AttachSession {
    /// Connects in the background as the terminal's viewer: it types and sets the size.
    /// `on_change` runs after every repaint-worthy change.
    pub fn start(
        socket: PathBuf,
        terminal: String,
        cols: u16,
        rows: u16,
        on_change: impl Fn() + Send + 'static,
    ) -> AttachSession {
        Self::open(socket, terminal, (cols, rows), false, on_change)
    }

    /// Watches without typing or resizing; hc reports the terminal's own size.
    pub fn observe(
        socket: PathBuf,
        terminal: String,
        cols: u16,
        rows: u16,
        on_change: impl Fn() + Send + 'static,
    ) -> AttachSession {
        Self::open(socket, terminal, (cols, rows), true, on_change)
    }

    fn open(
        socket: PathBuf,
        terminal: String,
        (cols, rows): (u16, u16),
        observe: bool,
        on_change: impl Fn() + Send + 'static,
    ) -> AttachSession {
        let view = Arc::new(Mutex::new(TermView {
            parser: vt100::Parser::new(size(rows), size(cols), history(observe)),
            state: AttachState::Connecting,
        }));
        let link = Arc::new(Mutex::new(Link {
            writer: None,
            channel: None,
            size: (cols, rows),
            closed: Arc::new(AtomicBool::new(false)),
        }));
        let (v, l) = (Arc::clone(&view), Arc::clone(&link));
        thread::spawn(move || {
            let outcome = run(
                &socket,
                &terminal,
                (cols, rows),
                observe,
                &v,
                &l,
                &on_change,
            );
            let mut view = lock(&v);
            if view.state == AttachState::Live || view.state == AttachState::Connecting {
                view.state = match outcome {
                    Ok(why) => AttachState::Ended(why),
                    Err(e) => AttachState::Lost(e.to_string()),
                };
            }
            drop(view);
            lock(&l).writer = None;
            on_change();
        });
        AttachSession {
            view,
            link,
            observe,
        }
    }

    pub fn view(&self) -> MutexGuard<'_, TermView> {
        lock(&self.view)
    }

    /// Keys and pastes, as the bytes a terminal would send. Dropped until live.
    pub fn input(&self, bytes: &[u8]) {
        if !bytes.is_empty() && !self.observe {
            self.send(DATA, bytes);
        }
    }

    pub fn resize(&self, cols: u16, rows: u16) {
        if self.observe {
            return;
        }
        lock(&self.view).parser.set_size(size(rows), size(cols));
        lock(&self.link).size = (cols, rows);
        let mut payload = cols.to_le_bytes().to_vec();
        payload.extend(rows.to_le_bytes());
        self.send(RESIZE, &payload);
    }

    fn send(&self, kind: u8, payload: &[u8]) {
        let mut link = lock(&self.link);
        let Some(channel) = link.channel else {
            return;
        };
        if let Some(w) = link.writer.as_mut()
            && w.write_all(&encode(channel, kind, payload)).is_err()
        {
            link.writer = None;
        }
    }
}

impl Drop for AttachSession {
    fn drop(&mut self) {
        lock(&self.link).closed.store(true, Ordering::SeqCst);
        self.send(CLOSE, &[]);
        if let Some(w) = lock(&self.link).writer.take() {
            let _ = w.shutdown(Shutdown::Both);
        }
    }
}

/// Ok(reason) when hc ends the stream, Err when the connection fails.
fn run(
    socket: &PathBuf,
    terminal: &str,
    (cols, rows): (u16, u16),
    observe: bool,
    view: &Mutex<TermView>,
    link: &Mutex<Link>,
    on_change: &dyn Fn(),
) -> io::Result<String> {
    let closed = Arc::clone(&lock(link).closed);
    let dropped = || io::Error::other("viewer closed");
    let stream = UnixStream::connect(socket)?;
    let mut writer = stream.try_clone()?;
    let mut reader = BufReader::new(stream);

    let hello = json!({"jsonrpc": "2.0", "id": 0, "method": "hello",
        "params": {"generation": PROTOCOL_GENERATION, "framed": true}});
    writeln!(writer, "{hello}")?;
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let reply: Value = serde_json::from_str(&line).map_err(io::Error::other)?;
    if let Some(err) = reply.get("error") {
        return Ok(parse_rpc_error(err).message);
    }

    let attach = json!({"jsonrpc": "2.0", "id": ATTACH_ID, "method": "terminal.attach",
        "params": {"terminal": terminal, "cols": cols, "rows": rows, "history": history(observe),
            "observe": observe, "resize_notifications": observe}});
    writer.write_all(&encode(0, DATA, attach.to_string().as_bytes()))?;
    lock(link).writer = Some(writer);

    loop {
        if closed.load(Ordering::SeqCst) {
            return Err(dropped());
        }
        let (channel, kind, payload) = read_frame(&mut reader)?;
        if closed.load(Ordering::SeqCst) {
            return Err(dropped());
        }
        let stream_channel = lock(link).channel;
        if channel == 0 {
            if kind != DATA {
                continue;
            }
            let msg: Value = serde_json::from_slice(&payload).map_err(io::Error::other)?;
            if msg.get("id").and_then(Value::as_u64) != Some(ATTACH_ID) {
                continue;
            }
            if let Some(err) = msg.get("error") {
                return Ok(parse_rpc_error(err).message);
            }
            let Some(ch) = msg.pointer("/result/channel").and_then(Value::as_u64) else {
                return Ok("hc returned no stream channel".to_owned());
            };
            let mut l = lock(link);
            l.channel = Some(ch as u32);
            let wanted = l.size;
            if !observe && let Some(w) = l.writer.as_mut() {
                w.write_all(&encode(ch as u32, FOCUS, &[1]))?;
                if wanted != (cols, rows) {
                    let mut payload = wanted.0.to_le_bytes().to_vec();
                    payload.extend(wanted.1.to_le_bytes());
                    w.write_all(&encode(ch as u32, RESIZE, &payload))?;
                }
            }
            drop(l);
            lock(view).state = AttachState::Live;
            on_change();
        } else if Some(channel) == stream_channel {
            match kind {
                DATA => {
                    lock(view).parser.process(&payload);
                    if let Some(w) = lock(link).writer.as_mut() {
                        w.write_all(&encode(
                            channel,
                            CREDIT,
                            &(payload.len() as u32).to_le_bytes(),
                        ))?;
                    }
                    on_change();
                }
                CLOSE => return Ok(close_reason(&payload)),
                // Core → observer: the terminal's own size changed.
                RESIZE if payload.len() >= 4 => {
                    let cols = u16::from_le_bytes([payload[0], payload[1]]);
                    let rows = u16::from_le_bytes([payload[2], payload[3]]);
                    lock(view).parser.set_size(size(rows), size(cols));
                }
                _ => {}
            }
        }
    }
}

fn close_reason(payload: &[u8]) -> String {
    let Ok(v) = serde_json::from_slice::<Value>(payload) else {
        return "The terminal closed".to_owned();
    };
    let text = |key: &str| v.get(key).and_then(Value::as_str).map(str::to_owned);
    text("message")
        .or_else(|| text("why"))
        .or_else(|| text("reason"))
        .unwrap_or_else(|| "The terminal closed".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_round_trip() {
        let bytes = encode(7, RESIZE, &[1, 2, 3, 4]);
        assert_eq!(bytes.len(), HEADER + 4);
        assert_eq!(
            read_frame(&mut bytes.as_slice()).unwrap(),
            (7, RESIZE, vec![1, 2, 3, 4])
        );
    }
}
