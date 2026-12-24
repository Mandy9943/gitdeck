use std::fmt;
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};

use super::model::{Notification, Terminal, parse_notification};

pub(crate) const PROTOCOL_GENERATION: u32 = 1;
/// hc sends a heartbeat every 15 s on an idle event stream; three missed ones mean it is gone.
const EVENT_READ_TIMEOUT: Duration = Duration::from_secs(45);
/// `terminal.send` may wait up to 60 s for a person's draft and `interrupt` watches ~10 s,
/// so a request only counts as hung well past that.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(90);

#[derive(Debug, Clone)]
pub struct RpcError {
    pub code: i64,
    pub message: String,
    pub kind: Option<String>,
    pub hint: Option<String>,
}

#[derive(Debug)]
pub enum ClientError {
    Io(io::Error),
    Rpc(RpcError),
    Protocol(String),
}

impl ClientError {
    pub fn kind(&self) -> Option<&str> {
        match self {
            Self::Rpc(e) => e.kind.as_deref(),
            _ => None,
        }
    }
}

impl fmt::Display for ClientError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "{e}"),
            Self::Rpc(e) => match &e.hint {
                Some(hint) if !hint.is_empty() => write!(f, "{} — {hint}", e.message),
                _ => write!(f, "{}", e.message),
            },
            Self::Protocol(msg) => write!(f, "protocol error: {msg}"),
        }
    }
}

impl From<io::Error> for ClientError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

pub struct Connection {
    reader: BufReader<UnixStream>,
    writer: UnixStream,
    next_id: u64,
    pub core_version: Option<String>,
}

impl Connection {
    pub fn connect(path: &Path) -> Result<Connection, ClientError> {
        Self::connect_with_timeout(path, REQUEST_TIMEOUT)
    }

    pub fn connect_with_timeout(path: &Path, timeout: Duration) -> Result<Connection, ClientError> {
        let stream = UnixStream::connect(path)?;
        stream.set_read_timeout(Some(timeout))?;
        let writer = stream.try_clone()?;
        let mut conn = Connection {
            reader: BufReader::new(stream),
            writer,
            next_id: 1,
            core_version: None,
        };
        let hello = conn.call("hello", json!({"generation": PROTOCOL_GENERATION}))?;
        conn.core_version = hello
            .get("version")
            .and_then(Value::as_str)
            .map(str::to_owned);
        Ok(conn)
    }

    pub fn call(&mut self, method: &str, params: Value) -> Result<Value, ClientError> {
        let id = self.next_id;
        self.next_id += 1;
        let request = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        writeln!(self.writer, "{request}")?;
        self.writer.flush()?;
        loop {
            let msg = read_message(&mut self.reader)?;
            if msg.get("id").and_then(Value::as_u64) != Some(id) {
                continue;
            }
            if let Some(err) = msg.get("error") {
                return Err(ClientError::Rpc(parse_rpc_error(err)));
            }
            return Ok(msg.get("result").cloned().unwrap_or(Value::Null));
        }
    }

    /// In plain mode the connection then carries only notifications.
    pub fn subscribe(mut self) -> Result<(u64, Vec<Terminal>, EventStream), ClientError> {
        let result = self.call("events.subscribe", json!({}))?;
        let seq = result
            .get("seq")
            .and_then(Value::as_u64)
            .ok_or_else(|| ClientError::Protocol("subscribe without seq".into()))?;
        let terminals =
            serde_json::from_value(result.get("terminals").cloned().unwrap_or_default())
                .map_err(|e| ClientError::Protocol(e.to_string()))?;
        self.reader
            .get_ref()
            .set_read_timeout(Some(EVENT_READ_TIMEOUT))?;
        Ok((
            seq,
            terminals,
            EventStream {
                reader: self.reader,
            },
        ))
    }
}

pub struct EventStream {
    reader: BufReader<UnixStream>,
}

impl EventStream {
    pub fn next_notification(&mut self) -> Result<Notification, ClientError> {
        loop {
            let msg = read_message(&mut self.reader)?;
            if let Some(n) = parse_notification(&msg) {
                return Ok(n);
            }
        }
    }
}

fn read_message(reader: &mut BufReader<UnixStream>) -> Result<Value, ClientError> {
    let mut line = String::new();
    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 {
            return Err(ClientError::Io(io::ErrorKind::UnexpectedEof.into()));
        }
        if !line.trim().is_empty() {
            return serde_json::from_str(&line).map_err(|e| ClientError::Protocol(e.to_string()));
        }
    }
}

pub(crate) fn parse_rpc_error(err: &Value) -> RpcError {
    let data = err.get("data");
    let text = |v: Option<&Value>| v.and_then(Value::as_str).map(str::to_owned);
    RpcError {
        code: err.get("code").and_then(Value::as_i64).unwrap_or_default(),
        message: text(err.get("message")).unwrap_or_default(),
        kind: text(data.and_then(|d| d.get("kind"))),
        hint: text(data.and_then(|d| d.get("hint"))),
    }
}
