use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gitdeck::herdr::attach::{AttachSession, AttachState, CLOSE, CREDIT, DATA, RESIZE, encode};
use serde_json::{Value, json};

const STREAM: u32 = 5;

struct Frame {
    channel: u32,
    kind: u8,
    payload: Vec<u8>,
}

fn read_frame(r: &mut impl Read) -> Option<Frame> {
    let mut header = [0u8; 9];
    r.read_exact(&mut header).ok()?;
    let channel = u32::from_le_bytes(header[0..4].try_into().unwrap());
    let len = u32::from_le_bytes(header[5..9].try_into().unwrap()) as usize;
    let mut payload = vec![0; len];
    r.read_exact(&mut payload).ok()?;
    Some(Frame {
        channel,
        kind: header[4],
        payload,
    })
}

/// Fake framed core: line hello, then `terminal.attach` answered with channel 5 and
/// `first_paint` on it. Every later frame the viewer sends is forwarded to the test.
fn fake_core(
    first_paint: &'static [u8],
) -> (PathBuf, mpsc::Receiver<Frame>, mpsc::Receiver<UnixStream>) {
    fake_core_slow(first_paint, Duration::ZERO)
}

/// Like `fake_core`, but the hello reply waits `delay`: the viewer is still connecting.
fn fake_core_slow(
    first_paint: &'static [u8],
    delay: Duration,
) -> (PathBuf, mpsc::Receiver<Frame>, mpsc::Receiver<UnixStream>) {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path = std::env::temp_dir().join(format!("gd-attach-{nanos}.sock"));
    let listener = UnixListener::bind(&path).unwrap();
    let (frames_tx, frames_rx) = mpsc::channel();
    let (core_tx, core_rx) = mpsc::channel();
    thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut writer = stream.try_clone().unwrap();
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let hello: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(hello["params"]["framed"], true);
        thread::sleep(delay);
        let reply = json!({"jsonrpc": "2.0", "id": hello["id"], "result": {"generation": 1}});
        writeln!(writer, "{reply}").unwrap();

        let attach = read_frame(&mut reader).unwrap();
        assert_eq!((attach.channel, attach.kind), (0, DATA));
        let req: Value = serde_json::from_slice(&attach.payload).unwrap();
        assert_eq!(req["method"], "terminal.attach");
        assert_eq!(req["params"]["terminal"], "t5");
        assert_eq!(
            (
                req["params"]["cols"].as_u64(),
                req["params"]["rows"].as_u64()
            ),
            (Some(40), Some(10))
        );
        let result = json!({"jsonrpc": "2.0", "id": req["id"], "result": {"channel": STREAM,
            "terminal": {}, "resize_notifications": false, "automatic_input": false, "size_control": false}});
        writer
            .write_all(&encode(0, DATA, result.to_string().as_bytes()))
            .unwrap();
        writer
            .write_all(&encode(STREAM, DATA, first_paint))
            .unwrap();
        core_tx.send(writer).unwrap();
        while let Some(frame) = read_frame(&mut reader) {
            if frames_tx.send(frame).is_err() {
                break;
            }
        }
    });
    (path, frames_rx, core_rx)
}

fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !done() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        thread::sleep(Duration::from_millis(10));
    }
}

fn next_of_kind(frames: &mpsc::Receiver<Frame>, kind: u8) -> Frame {
    loop {
        let frame = frames.recv_timeout(Duration::from_secs(5)).expect("frame");
        if frame.kind == kind {
            return frame;
        }
    }
}

#[test]
fn paints_the_stream_and_returns_credit() {
    let (path, frames, _core) = fake_core(b"hello \x1b[31mred\x1b[0m");
    let session = AttachSession::start(path, "t5".into(), 40, 10, || {});
    wait_for("first paint", || {
        session
            .view()
            .parser
            .screen()
            .contents()
            .contains("hello red")
    });
    let red = session.view().parser.screen().cell(0, 6).unwrap().fgcolor();
    assert_eq!(red, vt100::Color::Idx(1));
    assert_eq!(session.view().state, AttachState::Live);

    let credit = next_of_kind(&frames, CREDIT);
    assert_eq!(credit.channel, STREAM);
    assert_eq!(
        u32::from_le_bytes(credit.payload[..4].try_into().unwrap()),
        18
    );
}

#[test]
fn keys_and_size_go_to_the_stream_channel() {
    let (path, frames, _core) = fake_core(b"$ ");
    let session = AttachSession::start(path, "t5".into(), 40, 10, || {});
    wait_for("live", || session.view().state == AttachState::Live);

    session.input(b"\x1b[A");
    let data = next_of_kind(&frames, DATA);
    assert_eq!(
        (data.channel, data.payload.as_slice()),
        (STREAM, b"\x1b[A".as_slice())
    );

    session.resize(100, 30);
    let resize = next_of_kind(&frames, RESIZE);
    assert_eq!(resize.channel, STREAM);
    assert_eq!(
        resize.payload,
        [100u16.to_le_bytes(), 30u16.to_le_bytes()].concat()
    );
    assert_eq!(session.view().parser.screen().size().1.get(), 100);
}

#[test]
fn close_from_the_core_ends_the_session() {
    let (path, _frames, core) = fake_core(b"bye");
    let session = AttachSession::start(path, "t5".into(), 40, 10, || {});
    wait_for("live", || session.view().state == AttachState::Live);
    let mut writer = core.recv_timeout(Duration::from_secs(5)).unwrap();
    writer
        .write_all(&encode(STREAM, CLOSE, br#"{"why":"exited","code":0}"#))
        .unwrap();
    wait_for("ended", || {
        matches!(session.view().state, AttachState::Ended(_))
    });
    assert!(session.view().parser.screen().contents().contains("bye"));
}

#[test]
fn observer_follows_the_core_size_and_never_types() {
    let (path, frames, core) = fake_core(b"watching");
    let session = AttachSession::observe(path, "t5".into(), 40, 10, || {});
    wait_for("live", || session.view().state == AttachState::Live);
    let mut writer = core.recv_timeout(Duration::from_secs(5)).unwrap();
    let size = [120u16.to_le_bytes(), 33u16.to_le_bytes()].concat();
    writer.write_all(&encode(STREAM, RESIZE, &size)).unwrap();
    wait_for("core size", || {
        session.view().parser.screen().size().1.get() == 120
    });

    session.input(b"x");
    session.resize(10, 10);
    thread::sleep(Duration::from_millis(200));
    while let Ok(frame) = frames.try_recv() {
        assert!(
            frame.kind != DATA && frame.kind != RESIZE,
            "an observer sent kind {}",
            frame.kind
        );
    }
}

#[test]
fn a_resize_while_connecting_is_sent_once_live() {
    let (path, frames, _core) = fake_core_slow(b"$ ", Duration::from_millis(300));
    let session = AttachSession::start(path, "t5".into(), 40, 10, || {});
    session.resize(100, 30);
    wait_for("live", || session.view().state == AttachState::Live);
    let resize = next_of_kind(&frames, RESIZE);
    assert_eq!(
        resize.payload,
        [100u16.to_le_bytes(), 30u16.to_le_bytes()].concat()
    );
}

#[test]
fn dropping_while_connecting_lets_go_of_the_terminal() {
    let (path, frames, _core) = fake_core_slow(b"$ ", Duration::from_millis(300));
    let session = AttachSession::start(path, "t5".into(), 40, 10, || {});
    thread::sleep(Duration::from_millis(50));
    drop(session);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match frames.recv_timeout(Duration::from_millis(100)) {
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            _ => assert!(Instant::now() < deadline, "the viewer kept the stream open"),
        }
    }
}
