//! Lines exchanged with the `gitdeck --dictate` child: commands on its stdin, events
//! as one JSON object per line on its stdout.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChildEvent {
    Ready,
    Listening,
    Text(String),
    Idle,
    Error(String),
}

#[derive(Serialize, Deserialize)]
struct Wire {
    ev: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    msg: Option<String>,
}

impl ChildEvent {
    pub fn encode(&self) -> String {
        let (ev, text, msg) = match self {
            ChildEvent::Ready => ("ready", None, None),
            ChildEvent::Listening => ("listening", None, None),
            ChildEvent::Text(t) => ("text", Some(t.clone()), None),
            ChildEvent::Idle => ("idle", None, None),
            ChildEvent::Error(m) => ("error", None, Some(m.clone())),
        };
        let wire = Wire {
            ev: ev.to_owned(),
            text,
            msg,
        };
        serde_json::to_string(&wire).expect("plain strings always serialize")
    }

    pub fn parse(line: &str) -> Option<ChildEvent> {
        let wire: Wire = serde_json::from_str(line.trim()).ok()?;
        match wire.ev.as_str() {
            "ready" => Some(ChildEvent::Ready),
            "listening" => Some(ChildEvent::Listening),
            "text" => wire.text.map(ChildEvent::Text),
            "idle" => Some(ChildEvent::Idle),
            "error" => Some(ChildEvent::Error(wire.msg.unwrap_or_default())),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChildCommand {
    Start,
    Stop,
}

impl ChildCommand {
    pub fn encode(&self) -> &'static str {
        match self {
            ChildCommand::Start => "start",
            ChildCommand::Stop => "stop",
        }
    }

    pub fn parse(line: &str) -> Option<ChildCommand> {
        match line.trim() {
            "start" => Some(ChildCommand::Start),
            "stop" => Some(ChildCommand::Stop),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_roundtrip_through_one_line() {
        for ev in [
            ChildEvent::Ready,
            ChildEvent::Listening,
            ChildEvent::Idle,
            ChildEvent::Text("hola \"mundo\"\nsegunda".into()),
            ChildEvent::Error("sin micrófono".into()),
        ] {
            let line = ev.encode();
            assert!(!line.contains('\n'));
            assert_eq!(ChildEvent::parse(&line), Some(ev));
        }
        assert_eq!(
            ChildEvent::parse(r#"{"ev":"text","text":"a"}"#),
            Some(ChildEvent::Text("a".into()))
        );
        assert_eq!(ChildEvent::parse("basura"), None);
        assert_eq!(ChildCommand::parse(" stop \n"), Some(ChildCommand::Stop));
        assert_eq!(
            ChildCommand::parse(ChildCommand::Start.encode()),
            Some(ChildCommand::Start)
        );
    }
}
