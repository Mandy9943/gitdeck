use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

const SOCKET: &str = "herdr-core/default.sock";

/// Client endpoint rules from herdr-core/docs/security.md ("State and endpoints"),
/// for the default session. The `socket` override in hc's config.toml is not read.
pub fn resolve_socket(
    env: &dyn Fn(&str) -> Option<String>,
    uid: u32,
    home: &Path,
    exists: &dyn Fn(&Path) -> bool,
) -> Option<PathBuf> {
    if let Some(explicit) = env("HC_SOCKET").filter(|s| !s.is_empty()) {
        return Some(PathBuf::from(explicit));
    }
    let mut candidates = Vec::new();
    if let Some(runtime) = env("XDG_RUNTIME_DIR").filter(|s| !s.is_empty()) {
        candidates.push(Path::new(&runtime).join(SOCKET));
    }
    candidates.push(PathBuf::from(format!("/run/user/{uid}")).join(SOCKET));
    candidates.push(home.join(".local/state/herdr-core/default/default.sock"));
    candidates.into_iter().find(|p| exists(p))
}

pub fn current_uid() -> u32 {
    std::fs::metadata("/proc/self")
        .map(|m| m.uid())
        .unwrap_or(0)
}

pub fn default_socket() -> Option<PathBuf> {
    let home = dirs::home_dir().unwrap_or_default();
    resolve_socket(&|k| std::env::var(k).ok(), current_uid(), &home, &|p| {
        p.exists()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    fn resolve(vars: &[(&str, &str)], existing: &[&str]) -> Option<PathBuf> {
        let env = |k: &str| {
            vars.iter()
                .find(|(n, _)| *n == k)
                .map(|(_, v)| v.to_string())
        };
        let exists = |p: &Path| existing.iter().any(|e| Path::new(e) == p);
        resolve_socket(&env, 1000, Path::new("/home/u"), &exists)
    }

    #[test]
    fn resolve_order() {
        assert_eq!(
            resolve(&[("HC_SOCKET", "/x.sock")], &[]),
            Some(PathBuf::from("/x.sock"))
        );
        assert_eq!(
            resolve(
                &[("XDG_RUNTIME_DIR", "/r")],
                &["/r/herdr-core/default.sock"]
            ),
            Some(PathBuf::from("/r/herdr-core/default.sock"))
        );
        assert_eq!(
            resolve(&[], &["/run/user/1000/herdr-core/default.sock"]),
            Some(PathBuf::from("/run/user/1000/herdr-core/default.sock"))
        );
        assert_eq!(
            resolve(
                &[],
                &["/home/u/.local/state/herdr-core/default/default.sock"]
            ),
            Some(PathBuf::from(
                "/home/u/.local/state/herdr-core/default/default.sock"
            ))
        );
        assert_eq!(resolve(&[("XDG_RUNTIME_DIR", "/r")], &[]), None);
    }
}
