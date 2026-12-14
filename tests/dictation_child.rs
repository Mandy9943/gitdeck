use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use gitdeck::dictation::engine::{ParakeetEngine, Segmenter, Transcriber};

/// Points at an installed model folder (with `silero_vad.onnx`); tests that need the
/// model are skipped without it.
fn model_dir_from_env() -> Option<PathBuf> {
    std::env::var_os("GITDECK_TEST_MODEL_DIR").map(PathBuf::from)
}

fn spawn_child(model_dir: impl AsRef<Path>) -> Child {
    Command::new(env!("CARGO_BIN_EXE_gitdeck"))
        .arg("--dictate")
        .arg(model_dir.as_ref())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap()
}

fn first_line(child: &mut Child) -> String {
    let mut line = String::new();
    BufReader::new(child.stdout.as_mut().unwrap())
        .read_line(&mut line)
        .unwrap();
    line
}

fn wait_timeout(child: &mut Child, limit: Duration) -> Option<ExitStatus> {
    let start = Instant::now();
    while start.elapsed() < limit {
        if let Some(status) = child.try_wait().unwrap() {
            return Some(status);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = child.kill();
    None
}

#[test]
fn missing_model_emits_error_and_exits() {
    let mut child = spawn_child("/no/existe");
    assert!(first_line(&mut child).contains(r#""ev":"error""#));
    let status = wait_timeout(&mut child, Duration::from_secs(5)).expect("el hijo no terminó");
    assert!(!status.success());
}

#[test]
fn child_exits_on_stdin_eof() {
    let Some(dir) = model_dir_from_env() else {
        return;
    };
    let mut child = spawn_child(dir);
    assert!(first_line(&mut child).contains(r#""ev":"ready""#));
    drop(child.stdin.take());
    let status = wait_timeout(&mut child, Duration::from_secs(5))
        .expect("el hijo no terminó al cerrar stdin");
    assert!(status.success());
}

#[test]
fn spanish_wav_becomes_text_through_vad_and_engine() {
    let Some(dir) = model_dir_from_env() else {
        return;
    };
    let mut seg = Segmenter::load(&dir.join("silero_vad.onnx")).unwrap();
    let engine = ParakeetEngine::load(&dir, 2).unwrap();
    let wave = sherpa_onnx::Wave::read(dir.join("test_wavs/es.wav").to_str().unwrap()).unwrap();
    let resampler = sherpa_onnx::LinearResampler::create(wave.sample_rate(), 16000).unwrap();
    let samples = resampler.resample(wave.samples(), true);
    let mut text = String::new();
    for chunk in samples.chunks(1600) {
        for s in seg.push(chunk) {
            text += &engine.transcribe(&s);
        }
    }
    for s in seg.flush() {
        text += &engine.transcribe(&s);
    }
    assert!(text.split_whitespace().count() >= 3, "texto: {text}");
}

#[test]
fn start_without_device_emits_error() {
    let (tx, _rx) = std::sync::mpsc::channel();
    let err = gitdeck::dictation::audio::open_input(Some("dispositivo-que-no-existe"), tx)
        .err()
        .expect("un micrófono inexistente no puede abrirse");
    assert!(err.contains("dispositivo-que-no-existe"), "{err}");
}
