use std::process::Command;

/// Embeds the commit the binary was built from, so two machines can tell whether
/// they run the same build.
fn main() {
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

fn git(args: &[&str]) -> Option<String> {
    let output = Command::new("git").args(args).output().ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
}
