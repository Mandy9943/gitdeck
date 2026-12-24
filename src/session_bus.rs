//! The little of D-Bus that desktop notices need: method calls with basic arguments, and
//! their replies and signals. The notices have to come from GitDeck's own connection:
//! GNOME reports a closed notice only to whoever sent it, and lets nobody else close it.

use std::io::{self, Read, Write};
use std::os::linux::net::SocketAddrExt as _;
use std::os::unix::ffi::OsStringExt as _;
use std::os::unix::fs::MetadataExt as _;
use std::os::unix::net::{SocketAddr, UnixStream};
use std::path::PathBuf;
use std::time::Duration;

const METHOD_CALL: u8 = 1;
pub const METHOD_RETURN: u8 = 2;
pub const ERROR: u8 = 3;
pub const SIGNAL: u8 = 4;

const NO_REPLY_EXPECTED: u8 = 1;
const FIXED_HEADER: usize = 16;
/// Far above anything a notice exchanges; a longer one means the stream is broken.
const MAX_MESSAGE: usize = 1 << 20;
const IO_TIMEOUT: Duration = Duration::from_secs(5);

const HELLO: Call = Call {
    destination: "org.freedesktop.DBus",
    path: "/org/freedesktop/DBus",
    interface: "org.freedesktop.DBus",
    member: "Hello",
    signature: "",
    expects_reply: true,
};

pub struct Call<'a> {
    pub destination: &'a str,
    pub path: &'a str,
    pub interface: &'a str,
    pub member: &'a str,
    /// Of the arguments, in D-Bus notation.
    pub signature: &'a str,
    pub expects_reply: bool,
}

#[derive(Debug, Default)]
pub struct Message {
    pub kind: u8,
    pub interface: Option<String>,
    pub member: Option<String>,
    pub error: Option<String>,
    /// The call this one answers.
    pub reply_to: Option<u32>,
    pub signature: String,
    pub body: Vec<u8>,
}

impl Message {
    /// The first argument, when it is a number.
    pub fn first_u32(&self) -> Option<u32> {
        if !self.signature.starts_with('u') {
            return None;
        }
        Reader::new(&self.body).u32()
    }

    /// The first argument, when it is a text. Errors carry their explanation there.
    pub fn first_string(&self) -> Option<String> {
        if !self.signature.starts_with('s') {
            return None;
        }
        Reader::new(&self.body).string()
    }
}

pub struct SessionBus {
    stream: UnixStream,
    serial: u32,
}

impl SessionBus {
    pub fn connect() -> io::Result<Self> {
        let address = match std::env::var("DBUS_SESSION_BUS_ADDRESS") {
            Ok(address) => parse_address(&address),
            Err(_) => dirs::runtime_dir().map(|dir| Address::Path(dir.join("bus"))),
        };
        let address = address.ok_or_else(|| invalid("no session bus address"))?;
        let mut stream = match address {
            Address::Path(path) => UnixStream::connect(path)?,
            Address::Abstract(name) => {
                UnixStream::connect_addr(&SocketAddr::from_abstract_name(name)?)?
            }
        };
        stream.set_read_timeout(Some(IO_TIMEOUT))?;
        stream.set_write_timeout(Some(IO_TIMEOUT))?;
        authenticate(&mut stream)?;
        let mut bus = Self { stream, serial: 0 };
        bus.send(&HELLO, &Body::default())?;
        let hello = read_message(&mut bus.stream)?;
        if hello.kind != METHOD_RETURN {
            return Err(invalid("the session bus refused the connection"));
        }
        bus.stream.set_read_timeout(None)?;
        Ok(bus)
    }

    /// Returns the serial that the reply will carry.
    pub fn send(&mut self, call: &Call, body: &Body) -> io::Result<u32> {
        self.serial += 1;
        let message = encode(METHOD_CALL, self.serial, call, body);
        self.stream.write_all(&message)?;
        Ok(self.serial)
    }

    /// The incoming side, to read from another thread.
    pub fn incoming(&self) -> io::Result<UnixStream> {
        self.stream.try_clone()
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Address {
    Path(PathBuf),
    Abstract(Vec<u8>),
}

/// `unix:path=/run/user/1000/bus,guid=…`, maybe several separated by `;`.
fn parse_address(addresses: &str) -> Option<Address> {
    addresses
        .split(';')
        .filter_map(|address| address.strip_prefix("unix:"))
        .flat_map(|options| options.split(','))
        .find_map(|option| match option.split_once('=')? {
            ("path", path) => Some(Address::Path(PathBuf::from(std::ffi::OsString::from_vec(
                unescape(path),
            )))),
            ("abstract", name) => Some(Address::Abstract(unescape(name))),
            _ => None,
        })
}

/// Undoes `%20` and the like.
fn unescape(text: &str) -> Vec<u8> {
    let mut parts = text.split('%');
    let mut out = parts.next().unwrap_or_default().as_bytes().to_vec();
    for part in parts {
        let byte = part.get(..2).and_then(|h| u8::from_str_radix(h, 16).ok());
        match byte {
            Some(byte) => {
                out.push(byte);
                out.extend_from_slice(&part.as_bytes()[2..]);
            }
            None => {
                out.push(b'%');
                out.extend_from_slice(part.as_bytes());
            }
        }
    }
    out
}

fn authenticate(stream: &mut UnixStream) -> io::Result<()> {
    let uid = std::fs::metadata("/proc/self")?.uid().to_string();
    let hex: String = uid.bytes().map(|b| format!("{b:02x}")).collect();
    stream.write_all(format!("\0AUTH EXTERNAL {hex}\r\n").as_bytes())?;
    let mut answer = Vec::new();
    while !answer.ends_with(b"\r\n") {
        let mut byte = [0];
        stream.read_exact(&mut byte)?;
        answer.push(byte[0]);
        if answer.len() > 1024 {
            return Err(invalid("unexpected answer from the session bus"));
        }
    }
    if !answer.starts_with(b"OK ") {
        return Err(invalid("the session bus refused the user"));
    }
    stream.write_all(b"BEGIN\r\n")
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

/// Values in D-Bus wire format, each aligned to its own size.
#[derive(Default)]
pub struct Body(Vec<u8>);

impl Body {
    fn align(&mut self, to: usize) {
        self.0.resize(self.0.len().next_multiple_of(to), 0);
    }

    pub fn u32(&mut self, value: u32) {
        self.align(4);
        self.0.extend_from_slice(&value.to_le_bytes());
    }

    pub fn i32(&mut self, value: i32) {
        self.align(4);
        self.0.extend_from_slice(&value.to_le_bytes());
    }

    pub fn string(&mut self, value: &str) {
        self.u32(value.len() as u32);
        self.0.extend_from_slice(value.as_bytes());
        self.0.push(0);
    }

    fn signature(&mut self, value: &str) {
        self.0.push(value.len() as u8);
        self.0.extend_from_slice(value.as_bytes());
        self.0.push(0);
    }

    pub fn empty_array(&mut self) {
        self.u32(0);
    }

    /// An `a{sv}` whose values are all texts.
    pub fn string_dict(&mut self, entries: &[(&str, &str)]) {
        self.u32(0);
        let length_at = self.0.len() - 4;
        self.align(8);
        let start = self.0.len();
        for (key, value) in entries {
            self.align(8);
            self.string(key);
            self.signature("s");
            self.string(value);
        }
        let length = (self.0.len() - start) as u32;
        self.0[length_at..length_at + 4].copy_from_slice(&length.to_le_bytes());
    }
}

fn encode(kind: u8, serial: u32, call: &Call, body: &Body) -> Vec<u8> {
    let flags = if call.expects_reply {
        0
    } else {
        NO_REPLY_EXPECTED
    };
    let mut out = Body(vec![b'l', kind, flags, 1]);
    out.u32(body.0.len() as u32);
    out.u32(serial);
    out.u32(0);
    let texts = [
        (1, "o", call.path),
        (2, "s", call.interface),
        (3, "s", call.member),
        (6, "s", call.destination),
    ];
    for (field, signature, value) in texts {
        out.align(8);
        out.0.push(field);
        out.signature(signature);
        out.string(value);
    }
    if !call.signature.is_empty() {
        out.align(8);
        out.0.push(8);
        out.signature("g");
        out.signature(call.signature);
    }
    let fields = (out.0.len() - FIXED_HEADER) as u32;
    out.0[12..16].copy_from_slice(&fields.to_le_bytes());
    out.align(8);
    out.0.extend_from_slice(&body.0);
    out.0
}

pub fn read_message(stream: &mut impl Read) -> io::Result<Message> {
    let mut fixed = [0; FIXED_HEADER];
    stream.read_exact(&mut fixed)?;
    if fixed[0] != b'l' {
        return Err(invalid("unsupported byte order"));
    }
    let number = |at: usize| {
        let bytes = [fixed[at], fixed[at + 1], fixed[at + 2], fixed[at + 3]];
        u32::from_le_bytes(bytes) as usize
    };
    let (body_len, fields_len) = (number(4), number(12));
    if body_len > MAX_MESSAGE || fields_len > MAX_MESSAGE {
        return Err(invalid("message too long"));
    }
    // The fixed header takes 16 bytes, so the fields start aligned.
    let mut fields = vec![0; fields_len.next_multiple_of(8)];
    stream.read_exact(&mut fields)?;
    let mut body = vec![0; body_len];
    stream.read_exact(&mut body)?;
    let mut message = Message {
        kind: fixed[1],
        body,
        ..Default::default()
    };
    read_fields(&fields[..fields_len], &mut message).ok_or_else(|| invalid("malformed message"))?;
    Ok(message)
}

fn read_fields(fields: &[u8], message: &mut Message) -> Option<()> {
    let mut reader = Reader::new(fields);
    while reader.at < fields.len() {
        reader.align(8);
        let field = reader.byte()?;
        match reader.signature()?.as_str() {
            "s" | "o" => {
                let value = reader.string()?;
                match field {
                    2 => message.interface = Some(value),
                    3 => message.member = Some(value),
                    4 => message.error = Some(value),
                    _ => {}
                }
            }
            "g" => {
                let value = reader.signature()?;
                if field == 8 {
                    message.signature = value;
                }
            }
            "u" => {
                let value = reader.u32()?;
                if field == 5 {
                    message.reply_to = Some(value);
                }
            }
            _ => return None,
        }
    }
    Some(())
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, at: 0 }
    }

    fn align(&mut self, to: usize) {
        self.at = self.at.next_multiple_of(to);
    }

    fn take(&mut self, len: usize) -> Option<&'a [u8]> {
        let taken = self.bytes.get(self.at..self.at.checked_add(len)?)?;
        self.at += len;
        Some(taken)
    }

    fn byte(&mut self) -> Option<u8> {
        self.take(1).map(|b| b[0])
    }

    fn u32(&mut self) -> Option<u32> {
        self.align(4);
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }

    fn text(&mut self, len: usize) -> Option<String> {
        let text = String::from_utf8(self.take(len)?.to_vec()).ok()?;
        self.take(1)?;
        Some(text)
    }

    fn string(&mut self) -> Option<String> {
        let len = self.u32()? as usize;
        self.text(len)
    }

    fn signature(&mut self) -> Option<String> {
        let len = self.byte()? as usize;
        self.text(len)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_is_read_back_as_it_was_written() {
        let mut body = Body::default();
        body.string("añb");
        body.u32(7);
        let sent = encode(
            METHOD_CALL,
            9,
            &Call {
                destination: "org.example",
                path: "/org/example",
                interface: "org.example.Iface",
                member: "Do",
                signature: "su",
                expects_reply: true,
            },
            &body,
        );
        let read = read_message(&mut sent.as_slice()).unwrap();
        assert_eq!(read.member.as_deref(), Some("Do"));
        assert_eq!(read.signature, "su");
        assert_eq!(read.body, body.0);
        assert_eq!(
            sent.len() % 8,
            read.body.len() % 8,
            "the body starts aligned"
        );
    }

    #[test]
    fn a_cut_or_huge_message_is_an_error() {
        let body = Body::default();
        let sent = encode(METHOD_CALL, 1, &HELLO, &body);
        assert!(read_message(&mut &sent[..sent.len() - 3]).is_err());
        let mut huge = sent;
        huge[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(read_message(&mut huge.as_slice()).is_err());
    }

    #[test]
    fn the_address_names_a_path_or_an_abstract_socket() {
        let path = |p: &str| Some(Address::Path(PathBuf::from(p)));
        assert_eq!(
            parse_address("unix:path=/run/user/1000/bus"),
            path("/run/user/1000/bus")
        );
        assert_eq!(
            parse_address("tcp:host=x;unix:guid=1,path=/a%20b"),
            path("/a b")
        );
        assert_eq!(
            parse_address("unix:abstract=/tmp/dbus-1,guid=2"),
            Some(Address::Abstract(b"/tmp/dbus-1".to_vec()))
        );
        assert_eq!(parse_address("tcp:host=x"), None);
    }
}
