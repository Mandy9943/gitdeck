use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

use gitdeck::herdr::client::{ClientError, Connection};
use gitdeck::herdr::model::Notification;
use serde_json::{Value, json};

fn hello_ok() -> Value {
    json!({"generation": 1, "version": "0.1.23", "core": {}, "framed": false, "methods": [], "features": []})
}

/// Fake hc core: answers each request with `reply(method, params)`, a list of raw lines to send.
fn fake_core(reply: impl Fn(&str, &Value, &Value) -> Vec<Value> + Send + 'static) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path = std::env::temp_dir().join(format!("gd-hc-{nanos}.sock"));
    let listener = UnixListener::bind(&path).unwrap();
    thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut writer = stream.try_clone().unwrap();
        for line in BufReader::new(stream).lines() {
            let Ok(line) = line else { break };
            let msg: Value = serde_json::from_str(&line).unwrap();
            let method = msg["method"].as_str().unwrap_or_default().to_owned();
            for out in reply(&method, &msg["id"], &msg["params"]) {
                writeln!(writer, "{out}").unwrap();
            }
        }
    });
    path
}

fn ok(id: &Value, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

#[test]
fn handshake_and_call() {
    let path = fake_core(|method, id, _| match method {
        "hello" => vec![ok(id, hello_ok())],
        "terminal.list" => vec![ok(id, json!({"terminals": [], "hidden_finished": 0}))],
        _ => vec![],
    });
    let mut conn = Connection::connect(&path).unwrap();
    assert_eq!(conn.core_version.as_deref(), Some("0.1.23"));
    let result = conn.call("terminal.list", json!({})).unwrap();
    assert_eq!(result["hidden_finished"], 0);
}

#[test]
fn rpc_error_carries_kind() {
    let path = fake_core(|method, id, _| match method {
        "hello" => vec![ok(id, hello_ok())],
        _ => vec![json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32000,
            "message": "no terminal t9", "data": {"kind": "not_found", "hint": "h"}}})],
    });
    let mut conn = Connection::connect(&path).unwrap();
    match conn.call("terminal.read", json!({"terminal": "t9"})) {
        Err(ClientError::Rpc(e)) => {
            assert_eq!(e.kind.as_deref(), Some("not_found"));
            assert_eq!(e.hint.as_deref(), Some("h"));
            assert_eq!(e.message, "no terminal t9");
        }
        other => panic!("expected rpc error, got {other:?}"),
    }
}

#[test]
fn unsupported_generation_is_reported() {
    let path = fake_core(|_, id, _| {
        vec![json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32000,
            "message": "unsupported_generation", "data": {"kind": "unsupported_generation"}}})]
    });
    match Connection::connect(&path) {
        Err(ClientError::Rpc(e)) => assert_eq!(e.kind.as_deref(), Some("unsupported_generation")),
        other => panic!("expected rpc error, got {:?}", other.map(|_| ())),
    }
}

#[test]
fn subscribe_then_events() {
    let path = fake_core(|method, id, _| match method {
        "hello" => vec![ok(id, hello_ok())],
        "events.subscribe" => vec![
            ok(
                id,
                json!({"seq": 3, "terminals": [{"address": "t1", "cwd": "/w", "state": "live"}]}),
            ),
            json!({"jsonrpc": "2.0", "method": "event", "params": {"seq": 4, "type": "status",
                "terminal": "t1", "data": {"status": {"state": "working"}}}}),
        ],
        _ => vec![],
    });
    let conn = Connection::connect(&path).unwrap();
    let (seq, terminals, mut stream) = conn.subscribe().unwrap();
    assert_eq!(seq, 3);
    assert_eq!(terminals[0].address, "t1");
    match stream.next_notification().unwrap() {
        Notification::Event { seq, kind, .. } => {
            assert_eq!(seq, 4);
            assert_eq!(kind, "status");
        }
        other => panic!("expected event, got {other:?}"),
    }
}

#[test]
fn silent_core_times_out() {
    let path = fake_core(|_, _, _| vec![]);
    let started = std::time::Instant::now();
    let result = Connection::connect_with_timeout(&path, std::time::Duration::from_millis(300));
    assert!(matches!(result, Err(ClientError::Io(_))));
    assert!(started.elapsed() < std::time::Duration::from_secs(3));
}
