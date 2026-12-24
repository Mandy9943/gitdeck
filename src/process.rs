//! Runs external programs with a deadline, so one that hangs cannot block GitDeck.

use std::io::{self, Read, Write as _};
use std::process::{Child, Command, Output, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

/// How long a program gets to clean up (git removes its lock files) before it is killed.
const TERMINATE_GRACE: Duration = Duration::from_secs(2);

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
    let stdout = read_in_background(child.stdout.take());
    let stderr = read_in_background(child.stderr.take());

    let remaining = || deadline.saturating_duration_since(Instant::now());
    let out = stdout.recv_timeout(remaining());
    let err = stderr.recv_timeout(remaining());
    let (Ok(stdout), Ok(stderr)) = (out, err) else {
        terminate(child);
        return Err(RunError::TimedOut);
    };
    match wait_until(&mut child, deadline) {
        Some(status) => Ok(Output {
            status,
            stdout,
            stderr,
        }),
        None => {
            terminate(child);
            Err(RunError::TimedOut)
        }
    }
}

fn read_in_background(pipe: Option<impl Read + Send + 'static>) -> mpsc::Receiver<Vec<u8>> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(mut pipe) = pipe {
            let _ = pipe.read_to_end(&mut bytes);
        }
        let _ = tx.send(bytes);
    });
    rx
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
