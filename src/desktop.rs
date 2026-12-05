use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

/// How long to wait for `xdg-open` to report a failure before assuming the
/// application launched. Some handlers keep `xdg-open` alive until they exit.
const OPEN_FAILURE_WINDOW: Duration = Duration::from_secs(2);

/// Opens the system file manager with `path` selected. Uses the freedesktop
/// `FileManager1.ShowItems` D-Bus call (Nautilus, Dolphin, Nemo, Thunar...) and
/// falls back to opening the containing folder when no file manager answers it.
pub fn reveal_in_file_manager(path: &Path) -> Result<(), String> {
    let items = format!("['{}']", file_uri(path));
    let shown = Command::new("gdbus")
        .args([
            "call",
            "--session",
            "--timeout",
            "5",
            "--dest",
            "org.freedesktop.FileManager1",
            "--object-path",
            "/org/freedesktop/FileManager1",
            "--method",
            "org.freedesktop.FileManager1.ShowItems",
            &items,
            "",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    if shown {
        return Ok(());
    }

    let folder = if path.is_dir() {
        path
    } else {
        path.parent().unwrap_or(path)
    };
    open_with_default_app(folder)
}

pub fn open_with_default_app(path: &Path) -> Result<(), String> {
    let mut child = Command::new("xdg-open")
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Could not run xdg-open: {e}"))?;

    let deadline = Instant::now() + OPEN_FAILURE_WINDOW;
    while Instant::now() < deadline {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(status)) => {
                return Err(format!(
                    "xdg-open could not open {} ({status}). Is there an application for this file type?",
                    path.display()
                ));
            }
            Ok(None) => thread::sleep(Duration::from_millis(50)),
            Err(e) => return Err(format!("Failed waiting for xdg-open: {e}")),
        }
    }

    // Still running: the application took over. Reap it in the background.
    thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

fn file_uri(path: &Path) -> String {
    let mut uri = String::from("file://");
    for &byte in path.as_os_str().as_bytes() {
        let keep = byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'-' | b'_' | b'.' | b'~');
        if keep {
            uri.push(byte as char);
        } else {
            uri.push_str(&format!("%{byte:02X}"));
        }
    }
    uri
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_uri_escapes_characters_that_break_the_gvariant_literal() {
        assert_eq!(
            file_uri(Path::new("/home/u/it's a ñ.png")),
            "file:///home/u/it%27s%20a%20%C3%B1.png"
        );
    }
}
