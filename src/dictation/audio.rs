//! Microphone capture through the system's own recorder (`pw-record`, else `arecord`),
//! as GitDeck already uses the system's `git` and `curl`: building GitDeck then needs
//! no audio headers. The recorder delivers 16 kHz mono f32, so nothing is resampled.

use std::io::{ErrorKind, Read};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread;

pub enum AudioChunk {
    Samples(Vec<f32>),
    /// The recorder stopped on its own (microphone unplugged, taken, missing).
    Failed(String),
}

const RECORDERS: &[(&str, &[&str])] = &[
    (
        "pw-record",
        &["--rate", "16000", "--channels", "1", "--format", "f32", "-"],
    ),
    (
        "arecord",
        &[
            "-q", "-t", "raw", "-f", "FLOAT_LE", "-r", "16000", "-c", "1", "-",
        ],
    ),
];

/// A running recorder; dropping it stops the microphone.
pub struct Recording {
    child: Child,
    stopped: Arc<AtomicBool>,
}

impl Drop for Recording {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Relaxed);
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Records the default microphone and sends its audio through `tx`.
pub fn open_input(tx: mpsc::Sender<AudioChunk>) -> Result<Recording, String> {
    start_first(RECORDERS, tx)
}

fn start_first(
    candidates: &[(&str, &[&str])],
    tx: mpsc::Sender<AudioChunk>,
) -> Result<Recording, String> {
    for (program, args) in candidates {
        let spawned = Command::new(program)
            .args(*args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn();
        match spawned {
            Ok(child) => return Ok(watch(child, tx)),
            Err(e) if e.kind() == ErrorKind::NotFound => continue,
            Err(e) => return Err(format!("cannot start {program}: {e}")),
        }
    }
    Err("no audio recorder found: install pw-record (PipeWire) or arecord (alsa-utils)".to_owned())
}

fn watch(mut child: Child, tx: mpsc::Sender<AudioChunk>) -> Recording {
    let mut stdout = child.stdout.take().expect("stdout is piped");
    let mut stderr = child.stderr.take().expect("stderr is piped");
    let stopped = Arc::new(AtomicBool::new(false));
    let stopped_by_us = Arc::clone(&stopped);
    thread::spawn(move || {
        let mut buf = [0u8; 4096];
        // A read can end in the middle of a 4-byte sample.
        let mut pending = Vec::new();
        loop {
            match stdout.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    pending.extend_from_slice(&buf[..n]);
                    let whole = pending.len() / 4 * 4;
                    let samples: Vec<f32> = pending[..whole]
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .map(|b| f32::from_le_bytes(*b))
                        .collect();
                    pending.drain(..whole);
                    if !samples.is_empty() && tx.send(AudioChunk::Samples(samples)).is_err() {
                        return;
                    }
                }
            }
        }
        if !stopped_by_us.load(Ordering::Relaxed) {
            let mut why = String::new();
            let _ = stderr.read_to_string(&mut why);
            let msg = match why.trim() {
                "" => "the microphone recorder stopped".to_owned(),
                why => format!("the microphone stopped: {why}"),
            };
            let _ = tx.send(AudioChunk::Failed(msg));
        }
    });
    Recording { child, stopped }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    const MISSING: (&str, &[&str]) = ("/no/such/recorder", &[]);

    fn next(rx: &mpsc::Receiver<AudioChunk>) -> AudioChunk {
        rx.recv_timeout(Duration::from_secs(5))
            .expect("no audio event")
    }

    #[test]
    fn recorder_output_arrives_as_f32_samples() {
        // Two little-endian 1.0f32 values, split across writes mid-sample.
        let script = r"printf '\000\000\200'; sleep 0.1; printf '\077\000\000\200\077'; sleep 5";
        let (tx, rx) = mpsc::channel();
        let _rec = start_first(&[MISSING, ("sh", &["-c", script])], tx).unwrap();
        let mut samples = Vec::new();
        while samples.len() < 2 {
            match next(&rx) {
                AudioChunk::Samples(s) => samples.extend(s),
                AudioChunk::Failed(e) => panic!("{e}"),
            }
        }
        assert_eq!(samples, vec![1.0, 1.0]);
    }

    #[test]
    fn a_recorder_that_dies_reports_why() {
        let (tx, rx) = mpsc::channel();
        let _rec =
            start_first(&[("sh", &["-c", "echo 'no such device' >&2; exit 1"])], tx).unwrap();
        match next(&rx) {
            AudioChunk::Failed(e) => assert!(e.contains("no such device"), "{e}"),
            AudioChunk::Samples(_) => panic!("expected a failure"),
        }
    }

    #[test]
    fn stopping_the_recorder_is_not_a_failure() {
        let (tx, rx) = mpsc::channel();
        let rec = start_first(&[("sh", &["-c", "sleep 5"])], tx).unwrap();
        drop(rec);
        assert!(rx.recv_timeout(Duration::from_secs(2)).is_err());
    }

    #[test]
    fn no_recorder_installed_names_what_to_install() {
        let (tx, _rx) = mpsc::channel();
        let err = start_first(&[MISSING], tx).err().unwrap();
        assert!(err.contains("pw-record"), "{err}");
    }
}
