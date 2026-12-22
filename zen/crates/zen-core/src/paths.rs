use std::env;
use std::path::{Component, Path, PathBuf};

/// `$HOME`, or `/` when unset.
pub fn home() -> PathBuf {
    env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map_or_else(|| PathBuf::from("/"), PathBuf::from)
}

/// The dotfiles checkout: `$ZEN_REPO`, else the checkout this binary was built from.
pub fn repo() -> PathBuf {
    match env::var_os("ZEN_REPO").filter(|r| !r.is_empty()) {
        Some(r) => PathBuf::from(r),
        None => PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../..")),
    }
}

/// `$XDG_CONFIG_HOME`, else `~/.config`.
pub fn config_home() -> PathBuf {
    match env::var_os("XDG_CONFIG_HOME").filter(|x| !x.is_empty()) {
        Some(x) => PathBuf::from(x),
        None => home().join(".config"),
    }
}

/// `command -v name` for a bare name: the first executable file on `$PATH`.
pub fn which(name: &str) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let path = env::var_os("PATH")?;
    env::split_paths(&path).map(|d| d.join(name)).find(|p| {
        std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    })
}

/// `Path.resolve()`: symlinks followed, `..` applied to the resolved path,
/// missing parts kept.
pub fn resolve(path: &Path) -> PathBuf {
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let mut out = PathBuf::new();
    for part in absolute.components() {
        match part {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => {
                out.push(other);
                if let Ok(real) = std::fs::canonicalize(&out) {
                    out = real;
                }
            }
        }
    }
    out
}
