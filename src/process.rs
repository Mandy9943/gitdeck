//! Runs external programs with a deadline, so one that hangs cannot block GitDeck.

use std::io::{self, Read, Write as _};
use std::process::{Child, Command, Output, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// How long a program gets to clean up (git removes its lock files) before it is killed.
const TERMINATE_GRACE: Duration = Duration::from_secs(2);

/// How often to check whether a program ended while its output is still open.
const EXIT_POLL: Duration = Duration::from_millis(50);
/// How long to keep reading once the program ended but something it left running (a git
/// hook's background process) holds its output open.
const DRAIN_GRACE: Duration = Duration::from_millis(200);

#[derive(Debug)]
pub enum RunError {
    Start(io::Error),
    TimedOut,
}

/// Runs `cmd` feeding it `input`, and stops it after `timeout`. Its output is read on
/// other threads, so a large one cannot fill the pipe and stall it.
pub fn run_with_timeout(
    cmd: &mut Command,
    input: Option<Vec<u8>>,
    timeout: Duration,
) -> Result<Output, RunError> {
    let deadline = Instant::now() + timeout;
    let stdin = if input.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    };
    let mut child = cmd
        .stdin(stdin)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(RunError::Start)?;

    if let (Some(bytes), Some(mut pipe)) = (input, child.stdin.take()) {
        thread::spawn(move || {
            let _ = pipe.write_all(&bytes);
        });
    }
    let (open_tx, open_rx) = mpsc::channel();
    let stdout = read_in_background(child.stdout.take(), open_tx.clone());
    let stderr = read_in_background(child.stderr.take(), open_tx);

    wait_for_output(&mut child, &open_rx, deadline);
    match wait_until(&mut child, deadline) {
        Some(status) => Ok(Output {
            status,
            stdout: take_bytes(&stdout),
            stderr: take_bytes(&stderr),
        }),
        None => {
            terminate(child);
            Err(RunError::TimedOut)
        }
    }
}

type SharedBytes = Arc<Mutex<Vec<u8>>>;

/// Collects what `pipe` delivers; `open` is dropped when it closes.
fn read_in_background(
    pipe: Option<impl Read + Send + 'static>,
    open: mpsc::Sender<()>,
) -> SharedBytes {
    let bytes = SharedBytes::default();
    let collected = Arc::clone(&bytes);
    thread::spawn(move || {
        let _open = open;
        let Some(mut pipe) = pipe else {
            return;
        };
        let mut chunk = vec![0; 64 * 1024];
        loop {
            match pipe.read(&mut chunk) {
                Ok(0) => break,
                // Nobody waits for it any more: keep the pipe flowing, but store nothing.
                Ok(_) if Arc::strong_count(&collected) == 1 => {}
                Ok(n) => collected
                    .lock()
                    .expect("output buffer poisoned")
                    .extend_from_slice(&chunk[..n]),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
    });
    bytes
}

fn take_bytes(bytes: &SharedBytes) -> Vec<u8> {
    std::mem::take(&mut *bytes.lock().expect("output buffer poisoned"))
}

/// Returns once the output is closed, `child` ended (plus a grace period) or time is up.
fn wait_for_output(child: &mut Child, open: &mpsc::Receiver<()>, deadline: Instant) {
    let is_open = |wait| open.recv_timeout(wait) == Err(RecvTimeoutError::Timeout);
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() || !is_open(remaining.min(EXIT_POLL)) {
            return;
        }
        if matches!(child.try_wait(), Ok(Some(_))) {
            is_open(DRAIN_GRACE);
            return;
        }
    }
}

fn wait_until(child: &mut Child, deadline: Instant) -> Option<std::process::ExitStatus> {
    loop {
        if let Ok(Some(status)) = child.try_wait() {
            return Some(status);
        }
        if Instant::now() >= deadline {
            return None;
        }
        thread::sleep(Duration::from_millis(1));
    }
}

fn terminate(mut child: Child) {
    let _ = Command::new("kill")
        .arg("-TERM")
        .arg(child.id().to_string())
        .stderr(Stdio::null())
        .status();
    if wait_until(&mut child, Instant::now() + TERMINATE_GRACE).is_none() {
        let _ = child.kill();
        let _ = child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_that_hangs_is_stopped_at_the_deadline() {
        let started = Instant::now();
        let result = run_with_timeout(
            Command::new("sleep").arg("5"),
            None,
            Duration::from_millis(200),
        );
        assert!(matches!(result, Err(RunError::TimedOut)));
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn a_background_process_holding_the_output_does_not_delay_the_result() {
        let started = Instant::now();
        let out = run_with_timeout(
            Command::new("sh").args(["-c", "sleep 5 & echo done"]),
            None,
            Duration::from_secs(3),
        )
        .unwrap();
        assert!(out.status.success());
        assert_eq!(out.stdout, b"done\n");
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn input_larger_than_a_pipe_buffer_comes_back_whole() {
        let input = vec![b'x'; 1_000_000];
        let out = run_with_timeout(
            &mut Command::new("cat"),
            Some(input.clone()),
            Duration::from_secs(10),
        )
        .unwrap();
        assert!(out.stdout == input);
    }
}
