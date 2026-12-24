//! Shows the desktop notice off the UI thread, through `session_bus`.

use std::io;
use std::os::unix::net::UnixStream;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use egui::Context;

use crate::app::notices::Notice;
use crate::session_bus::{self, Body, Call, Message, SessionBus};

const SERVICE: &str = "org.freedesktop.Notifications";
const OBJECT: &str = "/org/freedesktop/Notifications";
const REPLY_TIMEOUT: Duration = Duration::from_secs(5);
/// How long closing GitDeck waits for the notice to go away.
const QUIT_TIMEOUT: Duration = Duration::from_millis(500);
/// Agents write what they want, and a notice shows a couple of lines.
const MAX_CHARS: usize = 200;

enum Request {
    Show(Notice),
    Withdraw,
    /// The desktop closed the notice with this id.
    Closed(u32),
    Lost,
    Quit(mpsc::Sender<()>),
}

pub enum NoticeEvent {
    /// The notice went away without GitDeck asking for it.
    Closed,
    Failed(String),
}

pub struct NoticeHandle {
    tx: mpsc::Sender<Request>,
    rx: mpsc::Receiver<NoticeEvent>,
    /// The desktop shows no notices. It is reported once and not tried again.
    failed: bool,
}

impl NoticeHandle {
    pub fn start(ctx: Context) -> Self {
        let (tx, requests) = mpsc::channel();
        let (events, rx) = mpsc::channel();
        let mut service = Service {
            requests: tx.clone(),
            events,
            ctx,
            bus: None,
            open: None,
        };
        thread::spawn(move || service.run(&requests));
        Self {
            tx,
            rx,
            failed: false,
        }
    }

    /// Takes the place of the one on screen, if any.
    pub fn show(&self, notice: Notice) {
        if !self.failed {
            let _ = self.tx.send(Request::Show(notice));
        }
    }

    pub fn withdraw(&self) {
        let _ = self.tx.send(Request::Withdraw);
    }

    pub fn quit(&self) {
        let (done, wait) = mpsc::channel();
        let _ = self.tx.send(Request::Quit(done));
        let _ = wait.recv_timeout(QUIT_TIMEOUT);
    }

    pub fn try_recv(&mut self) -> Option<NoticeEvent> {
        let event = self.rx.try_recv().ok()?;
        if matches!(event, NoticeEvent::Failed(_)) && std::mem::replace(&mut self.failed, true) {
            return None;
        }
        Some(event)
    }
}

/// The connection stays open: GNOME removes the notices of whoever leaves the bus.
struct Bus {
    calls: SessionBus,
    replies: mpsc::Receiver<Message>,
}

struct Service {
    requests: mpsc::Sender<Request>,
    events: mpsc::Sender<NoticeEvent>,
    ctx: Context,
    bus: Option<Bus>,
    open: Option<u32>,
}

impl Service {
    fn run(&mut self, requests: &mpsc::Receiver<Request>) {
        for request in requests {
            match request {
                Request::Show(notice) => match self.show(&notice) {
                    Ok(id) => self.open = Some(id),
                    Err(e) => {
                        self.bus = None;
                        self.open = None;
                        self.emit(NoticeEvent::Failed(e.to_string()));
                    }
                },
                Request::Withdraw => self.withdraw(),
                Request::Closed(id) => {
                    if self.open == Some(id) {
                        self.open = None;
                        self.emit(NoticeEvent::Closed);
                    }
                }
                Request::Lost => {
                    self.bus = None;
                    self.open = None;
                }
                Request::Quit(done) => {
                    self.withdraw();
                    let _ = done.send(());
                }
            }
        }
    }

    fn emit(&self, event: NoticeEvent) {
        let _ = self.events.send(event);
        self.ctx.request_repaint();
    }

    fn show(&mut self, notice: &Notice) -> io::Result<u32> {
        let bus = match &mut self.bus {
            Some(bus) => bus,
            None => self.bus.insert(connect(self.requests.clone())?),
        };
        let mut body = Body::default();
        body.string("GitDeck");
        body.u32(self.open.unwrap_or(0));
        body.string("");
        body.string(&title_text(&notice.title));
        body.string(&body_text(&notice.body));
        body.empty_array();
        body.string_dict(&[("desktop-entry", "gitdeck")]);
        body.i32(-1);
        let serial = bus
            .calls
            .send(&call("Notify", "susssasa{sv}i", true), &body)?;
        let reply = loop {
            let reply = bus
                .replies
                .recv_timeout(REPLY_TIMEOUT)
                .map_err(|_| io::Error::other("the desktop did not answer"))?;
            if reply.reply_to == Some(serial) {
                break reply;
            }
        };
        reply.first_u32().ok_or_else(|| {
            let reason = reply.first_string().or(reply.error);
            io::Error::other(reason.unwrap_or_else(|| "unexpected answer".to_owned()))
        })
    }

    fn withdraw(&mut self) {
        let (Some(id), Some(bus)) = (self.open.take(), &mut self.bus) else {
            return;
        };
        let mut body = Body::default();
        body.u32(id);
        // Nothing to do if it fails: the notice is gone or the connection is.
        let _ = bus
            .calls
            .send(&call("CloseNotification", "u", false), &body);
    }
}

fn call<'a>(member: &'a str, signature: &'a str, expects_reply: bool) -> Call<'a> {
    Call {
        destination: SERVICE,
        path: OBJECT,
        interface: SERVICE,
        member,
        signature,
        expects_reply,
    }
}

fn connect(requests: mpsc::Sender<Request>) -> io::Result<Bus> {
    let mut calls = SessionBus::connect()?;
    // GNOME sends the signal to the sender alone; other desktops, to whoever asks for it.
    let mut body = Body::default();
    body.string(
        "type='signal',interface='org.freedesktop.Notifications',member='NotificationClosed'",
    );
    let add_match = Call {
        destination: "org.freedesktop.DBus",
        path: "/org/freedesktop/DBus",
        interface: "org.freedesktop.DBus",
        member: "AddMatch",
        signature: "s",
        expects_reply: false,
    };
    calls.send(&add_match, &body)?;
    let incoming = calls.incoming()?;
    let (replies_tx, replies) = mpsc::channel();
    thread::spawn(move || listen(incoming, &replies_tx, &requests));
    Ok(Bus { calls, replies })
}

fn listen(
    mut incoming: UnixStream,
    replies: &mpsc::Sender<Message>,
    requests: &mpsc::Sender<Request>,
) {
    while let Ok(message) = session_bus::read_message(&mut incoming) {
        match message.kind {
            session_bus::METHOD_RETURN | session_bus::ERROR => {
                let _ = replies.send(message);
            }
            session_bus::SIGNAL
                if message.interface.as_deref() == Some(SERVICE)
                    && message.member.as_deref() == Some("NotificationClosed") =>
            {
                if let Some(id) = message.first_u32() {
                    let _ = requests.send(Request::Closed(id));
                }
            }
            _ => {}
        }
    }
    let _ = requests.send(Request::Lost);
}

fn title_text(text: &str) -> String {
    let mut out: String = text
        .chars()
        .take(MAX_CHARS)
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    if text.chars().nth(MAX_CHARS).is_some() {
        out.push('…');
    }
    out
}

/// The body, unlike the title, allows markup.
fn body_text(text: &str) -> String {
    title_text(text)
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agent_text_is_only_text() {
        assert_eq!(
            body_text("<b>a</b> & b\nc\u{1b}[0m"),
            "&lt;b&gt;a&lt;/b&gt; &amp; b c [0m"
        );
        let long = body_text(&"&".repeat(5000));
        assert_eq!(long.matches("&amp;").count(), MAX_CHARS);
        assert!(long.ends_with('…'));
        assert_eq!(title_text("a & b\0"), "a & b ", "titles have no markup");
    }
}
