use std::process::Command;

/// Embeds the commit the binary was built from, so two machines can tell whether
/// they run the same build, and a version that grows with every commit.
fn main() {
    let count = git(&["rev-list", "--count", "HEAD"]).filter(|_| !is_shallow());
    println!(
        "cargo:rustc-env=GITDECK_VERSION={}",
        version(count.as_deref())
    );

    let hash = git(&["rev-parse", "--short", "HEAD"]).unwrap_or_else(|| "unknown".to_owned());
    let dirty =
        git(&["status", "--porcelain", "--untracked-files=no"]).is_some_and(|out| !out.is_empty());
    let date = git(&["log", "-1", "--format=%cs"]).unwrap_or_default();

    let hash = if dirty { format!("{hash}+dirty") } else { hash };
    println!("cargo:rustc-env=GITDECK_BUILD_COMMIT={hash}");
    println!("cargo:rustc-env=GITDECK_BUILD_DATE={date}");

    if let Some(git_dir) = git(&["rev-parse", "--git-dir"]) {
        for path in ["HEAD", "index", "packed-refs", "refs/heads"] {
            println!("cargo:rerun-if-changed={git_dir}/{path}");
        }
    }
}

/// `major.minor` from Cargo.toml with the commit count as the patch number, so each
/// commit on main reads as a newer version. Without history (a tarball or a shallow
/// clone, where the count would be wrong) it is Cargo.toml's version as is.
fn version(commit_count: Option<&str>) -> String {
    let pkg = std::env::var("CARGO_PKG_VERSION").unwrap_or_default();
    let mut parts = pkg.splitn(3, '.');
    match (parts.next(), parts.next(), commit_count) {
        (Some(major), Some(minor), Some(count)) if count.parse::<u64>().is_ok() => {
            format!("{major}.{minor}.{count}")
        }
        _ => pkg,
    }
}

fn is_shallow() -> bool {
    git(&["rev-parse", "--is-shallow-repository"]).is_some_and(|out| out == "true")
}

fn git(args: &[&str]) -> Option<String> {
    let output = Command::new("git").args(args).output().ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
}
