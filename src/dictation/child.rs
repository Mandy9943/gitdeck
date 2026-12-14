//! `gitdeck --dictate <model-dir>`: a windowless process that listens while told to and
//! prints each phrase it hears. It holds the model, so GitDeck itself never does, and
//! all of that memory returns to the system when it exits.

use std::io::{BufRead, Write};
use std::path::Path;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use sherpa_onnx::LinearResampler;

use super::audio::open_input;
use super::engine::{ParakeetEngine, SAMPLE_RATE, Segmenter, Transcriber};
use super::protocol::{ChildCommand, ChildEvent};

pub const IDLE_EXIT: Duration = Duration::from_secs(60);
/// Leaves the rest of the CPU to the user's other programs.
const THREADS: i32 = 2;
const VAD_FILE: &str = "silero_vad.onnx";

struct Listening {
    _stream: cpal::Stream,
    audio: mpsc::Receiver<Vec<f32>>,
    resampler: LinearResampler,
}

pub fn run_child(
    model_dir: &Path,
    input: impl BufRead + Send + 'static,
    mut out: impl Write,
) -> i32 {
    let loaded = ParakeetEngine::load(model_dir, THREADS)
        .and_then(|engine| Segmenter::load(&model_dir.join(VAD_FILE)).map(|seg| (engine, seg)));
    let (engine, mut segmenter) = match loaded {
        Ok(parts) => parts,
        Err(msg) => {
            let _ = emit(&mut out, &ChildEvent::Error(msg));
            return 1;
        }
    };
    if emit(&mut out, &ChildEvent::Ready).is_err() {
        return 0;
    }

    let commands = read_commands(input);
    let mut listening: Option<Listening> = None;
    let mut last_stop = Instant::now();
    loop {
        match commands.recv_timeout(Duration::from_millis(50)) {
            Ok(Some(ChildCommand::Start)) => {
                if listening.is_none() {
                    match start_listening() {
                        Ok(l) => listening = Some(l),
                        Err(msg) => {
                            if emit(&mut out, &ChildEvent::Error(msg)).is_err() {
                                return 0;
                            }
                            continue;
                        }
                    }
                }
                if emit(&mut out, &ChildEvent::Listening).is_err() {
                    return 0;
                }
            }
            Ok(Some(ChildCommand::Stop)) => {
                if let Some(l) = listening.take() {
                    let rest = drain(&l, true);
                    drop(l);
                    let mut segments = segmenter.push(&rest);
                    segments.extend(segmenter.flush());
                    if emit_texts(&mut out, &engine, segments).is_err() {
                        return 0;
                    }
                }
                if emit(&mut out, &ChildEvent::Idle).is_err() {
                    return 0;
                }
                last_stop = Instant::now();
            }
            Ok(None) | Err(mpsc::RecvTimeoutError::Disconnected) => return 0,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        if let Some(l) = &listening {
            let samples = drain(l, false);
            let segments = segmenter.push(&samples);
            if emit_texts(&mut out, &engine, segments).is_err() {
                return 0;
            }
        } else if last_stop.elapsed() >= IDLE_EXIT {
            return 0;
        }
    }
}

/// Commands from stdin; `None` once stdin closes, which means GitDeck is gone.
fn read_commands(input: impl BufRead + Send + 'static) -> mpsc::Receiver<Option<ChildCommand>> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        for line in input.lines() {
            let Ok(line) = line else { break };
            if let Some(cmd) = ChildCommand::parse(&line)
                && tx.send(Some(cmd)).is_err()
            {
                return;
            }
        }
        let _ = tx.send(None);
    });
    rx
}

fn start_listening() -> Result<Listening, String> {
    let (tx, audio) = mpsc::channel();
    let (stream, rate) = open_input(None, tx)?;
    let resampler = LinearResampler::create(rate as i32, SAMPLE_RATE)
        .ok_or_else(|| format!("cannot resample the microphone's {rate} Hz"))?;
    Ok(Listening {
        _stream: stream,
        audio,
        resampler,
    })
}

/// The audio captured since the last call, at 16 kHz.
fn drain(l: &Listening, flush: bool) -> Vec<f32> {
    let raw: Vec<f32> = l.audio.try_iter().flatten().collect();
    l.resampler.resample(&raw, flush)
}

fn emit_texts(
    out: &mut impl Write,
    engine: &impl Transcriber,
    segments: Vec<Vec<f32>>,
) -> std::io::Result<()> {
    for segment in segments {
        let text = engine.transcribe(&segment);
        if !text.is_empty() {
            emit(out, &ChildEvent::Text(text))?;
        }
    }
    Ok(())
}

fn emit(out: &mut impl Write, event: &ChildEvent) -> std::io::Result<()> {
    writeln!(out, "{}", event.encode())?;
    out.flush()
}
