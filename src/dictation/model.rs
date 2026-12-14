//! The speech model on disk: what to fetch, where it lives, and proof it arrived whole.
//!
//! Fetching uses the system's `curl`, `tar` and `sha256sum`, as GitDeck already uses the
//! system's `git` and `docker`, so the binary carries no HTTP client.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::Duration;

pub struct ModelFile {
    pub name: &'static str,
    pub sha256: &'static str,
}

pub struct ModelSpec {
    pub id: &'static str,
    pub archive_url: &'static str,
    /// The folder the archive unpacks into.
    pub archive_root: &'static str,
    pub archive_bytes: u64,
    /// A download that makes no progress for this long is abandoned.
    pub stall_seconds: u64,
    /// Files inside the archive that must match their hash.
    pub files: &'static [ModelFile],
    /// Loose files fetched on their own, by URL.
    pub extra: &'static [(&'static str, ModelFile)],
}

pub const PARAKEET_V3: ModelSpec = ModelSpec {
    id: "parakeet-tdt-0.6b-v3-int8",
    archive_url: "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8.tar.bz2",
    archive_root: "sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8",
    archive_bytes: 488_251_891,
    stall_seconds: 30,
    files: &[
        ModelFile {
            name: "encoder.int8.onnx",
            sha256: "269c3819b33395c9a85b68afa6378d76cb52ccb2f38cb9e657285c23e0a1ebe8",
        },
        ModelFile {
            name: "decoder.int8.onnx",
            sha256: "0222a86147299d4dee90edf95b6d13827edb42ad8b7c9cf0b2582f030937c0b5",
        },
        ModelFile {
            name: "joiner.int8.onnx",
            sha256: "cbd02f3696e9944970111fb439d9c3fd365a80374565f13f2b9c7007d253fc98",
        },
        ModelFile {
            name: "tokens.txt",
            sha256: "d58544679ea4bc6ac563d1f545eb7d474bd6cfa467f0a6e2c1dc1c7d37e3c35d",
        },
    ],
    extra: &[(
        "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/silero_vad.onnx",
        ModelFile {
            name: "silero_vad.onnx",
            sha256: "9e2449e1087496d8d4caba907f23e0bd3f78d91fa552479bb9c23ac09cbb1fd6",
        },
    )],
};

const VERIFIED_MARK: &str = ".verified";

pub fn models_root() -> Option<PathBuf> {
    dirs::data_dir().map(|d| d.join("gitdeck").join("models"))
}

/// The model's folder, only once a download finished and every hash matched.
pub fn installed_dir(spec: &ModelSpec, root: &Path) -> Option<PathBuf> {
    let dir = root.join(spec.id);
    dir.join(VERIFIED_MARK).is_file().then_some(dir)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DownloadProgress {
    Bytes { done: u64, total: u64 },
    Verifying,
    Done(PathBuf),
    Failed(String),
}

/// Fetches into `<root>/<id>.partial` and only moves it to `<root>/<id>` once verified,
/// so an interrupted or tampered download never counts as installed.
pub fn download(
    spec: &ModelSpec,
    root: &Path,
    progress: &dyn Fn(DownloadProgress),
) -> Result<PathBuf, String> {
    let partial = root.join(format!("{}.partial", spec.id));
    let result = fetch_into(spec, root, &partial, progress);
    let _ = fs::remove_dir_all(&partial);
    match &result {
        Ok(dir) => progress(DownloadProgress::Done(dir.clone())),
        Err(e) => progress(DownloadProgress::Failed(e.clone())),
    }
    result
}

fn fetch_into(
    spec: &ModelSpec,
    root: &Path,
    partial: &Path,
    progress: &dyn Fn(DownloadProgress),
) -> Result<PathBuf, String> {
    let _ = fs::remove_dir_all(partial);
    fs::create_dir_all(partial).map_err(|e| format!("cannot create {}: {e}", partial.display()))?;

    let archive = partial.join("archive.tar.bz2");
    curl(spec.archive_url, &archive, spec.stall_seconds, |done| {
        progress(DownloadProgress::Bytes {
            done,
            total: spec.archive_bytes,
        })
    })?;
    run(
        Command::new("tar")
            .arg("xjf")
            .arg(&archive)
            .arg("-C")
            .arg(partial),
        "tar",
    )?;
    let _ = fs::remove_file(&archive);

    let unpacked = partial.join(spec.archive_root);
    for (url, file) in spec.extra {
        curl(url, &unpacked.join(file.name), spec.stall_seconds, |_| {})?;
    }

    progress(DownloadProgress::Verifying);
    let all_files = spec.files.iter().chain(spec.extra.iter().map(|(_, f)| f));
    for file in all_files {
        let actual = sha256(&unpacked.join(file.name))?;
        if actual != file.sha256 {
            return Err(format!(
                "{} does not match its expected checksum",
                file.name
            ));
        }
    }

    let installed = root.join(spec.id);
    let _ = fs::remove_dir_all(&installed);
    fs::rename(&unpacked, &installed).map_err(|e| format!("cannot install the model: {e}"))?;
    fs::write(installed.join(VERIFIED_MARK), b"")
        .map_err(|e| format!("cannot mark the model as verified: {e}"))?;
    Ok(installed)
}

/// Runs `curl` and reports the bytes written so far every 250 ms. It gives up when
/// under 1 KB/s arrives for `stall_seconds`, so a dead connection never hangs.
fn curl(url: &str, dest: &Path, stall_seconds: u64, on_bytes: impl Fn(u64)) -> Result<(), String> {
    let stall = stall_seconds.to_string();
    let mut child = Command::new("curl")
        .args(["-fsSL", "--connect-timeout", &stall])
        .args(["--speed-limit", "1024", "--speed-time", &stall, "-o"])
        .arg(dest)
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("curl is needed to download the model: {e}"))?;
    loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            if status.success() {
                return Ok(());
            }
            let mut err = String::new();
            if let Some(mut stderr) = child.stderr.take() {
                use std::io::Read;
                let _ = stderr.read_to_string(&mut err);
            }
            return Err(format!("downloading {url} failed: {}", err.trim()));
        }
        on_bytes(fs::metadata(dest).map(|m| m.len()).unwrap_or(0));
        thread::sleep(Duration::from_millis(250));
    }
}

fn run(cmd: &mut Command, name: &str) -> Result<(), String> {
    let out = cmd
        .output()
        .map_err(|e| format!("{name} is needed to install the model: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!(
            "{name} failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

fn sha256(path: &Path) -> Result<String, String> {
    let out = Command::new("sha256sum")
        .arg(path)
        .output()
        .map_err(|e| format!("sha256sum is needed to verify the model: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "{} is missing or unreadable",
            path.file_name().unwrap_or_default().to_string_lossy()
        ));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    Ok(text
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn leak(s: String) -> &'static str {
        Box::leak(s.into_boxed_str())
    }

    fn sha(path: &Path) -> String {
        let out = Command::new("sha256sum").arg(path).output().unwrap();
        String::from_utf8(out.stdout).unwrap()[..64].to_owned()
    }

    /// A tiny model: `fixture-root/{a,b}.txt` in a tar.bz2, plus a loose `vad.onnx`.
    fn fixture_spec(
        name: &str,
        corrupt_a: bool,
        archive_url: Option<&str>,
    ) -> (ModelSpec, PathBuf) {
        let base =
            std::env::temp_dir().join(format!("gitdeck-model-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let src = base.join("src/fixture-root");
        fs::create_dir_all(&src).unwrap();
        fs::write(src.join("a.txt"), "alpha").unwrap();
        fs::write(src.join("b.txt"), "beta").unwrap();
        fs::write(base.join("vad.onnx"), "vad").unwrap();
        let archive = base.join("model.tar.bz2");
        let ok = Command::new("tar")
            .arg("cjf")
            .arg(&archive)
            .arg("-C")
            .arg(base.join("src"))
            .arg("fixture-root")
            .status()
            .unwrap();
        assert!(ok.success());
        let a_hash = if corrupt_a {
            "0".repeat(64)
        } else {
            sha(&src.join("a.txt"))
        };
        let files: &'static [ModelFile] = Box::leak(Box::new([
            ModelFile {
                name: "a.txt",
                sha256: leak(a_hash),
            },
            ModelFile {
                name: "b.txt",
                sha256: leak(sha(&src.join("b.txt"))),
            },
        ]));
        let vad_url = leak(format!("file://{}", base.join("vad.onnx").display()));
        let extra: &'static [(&'static str, ModelFile)] = Box::leak(Box::new([(
            vad_url,
            ModelFile {
                name: "vad.onnx",
                sha256: leak(sha(&base.join("vad.onnx"))),
            },
        )]));
        let url = archive_url
            .map(str::to_owned)
            .unwrap_or_else(|| format!("file://{}", archive.display()));
        let spec = ModelSpec {
            id: "fixture-model",
            archive_url: leak(url),
            archive_root: "fixture-root",
            archive_bytes: fs::metadata(&archive).unwrap().len(),
            stall_seconds: 30,
            files,
            extra,
        };
        let root = base.join("models");
        (spec, root)
    }

    #[test]
    fn download_installs_and_marks_verified() {
        let (spec, root) = fixture_spec("ok", false, None);
        assert_eq!(installed_dir(&spec, &root), None);
        let dir = download(&spec, &root, &|_| {}).unwrap();
        assert_eq!(installed_dir(&spec, &root), Some(dir.clone()));
        assert_eq!(fs::read_to_string(dir.join("a.txt")).unwrap(), "alpha");
        assert!(dir.join("vad.onnx").exists());
    }

    #[test]
    fn stalled_download_gives_up() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            let _held: Vec<_> = listener.incoming().take(1).collect();
            std::thread::sleep(std::time::Duration::from_secs(60));
        });
        let url = format!("http://{addr}/model.tar.bz2");
        let (mut spec, root) = fixture_spec("stall", false, Some(&url));
        spec.stall_seconds = 2;
        let started = std::time::Instant::now();
        assert!(download(&spec, &root, &|_| {}).is_err());
        assert!(started.elapsed() < std::time::Duration::from_secs(15));
    }

    #[test]
    fn hash_mismatch_is_rejected() {
        let (spec, root) = fixture_spec("bad-hash", true, None);
        let err = download(&spec, &root, &|_| {}).unwrap_err();
        assert!(err.contains("a.txt"), "{err}");
        assert_eq!(installed_dir(&spec, &root), None);
    }

    #[test]
    fn failed_download_leaves_no_model() {
        let (spec, root) = fixture_spec("missing", false, Some("file:///no/existe.tar.bz2"));
        assert!(download(&spec, &root, &|_| {}).is_err());
        assert_eq!(installed_dir(&spec, &root), None);
        assert!(!root.join(format!("{}.partial", spec.id)).exists());
    }
}
