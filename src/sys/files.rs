//! Files: where the desktop keeps each kind, and errors that name them.

use std::fmt::Display;
use std::path::{Path, PathBuf};

/// `$HOME`.
pub fn home() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
}

/// `$var`, or `~/fallback` when it isn't set: an XDG base directory.
pub fn xdg_dir(var: &str, fallback: &str) -> PathBuf {
    std::env::var_os(var)
        .filter(|dir| !dir.is_empty())
        .map_or_else(|| home().join(fallback), PathBuf::from)
}

/// `$XDG_RUNTIME_DIR/voicy`, created if needed.
pub fn runtime_dir() -> Result<PathBuf, String> {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").ok_or("XDG_RUNTIME_DIR isn't set")?;
    let dir = PathBuf::from(runtime).join("voicy");
    std::fs::create_dir_all(&dir).map_err(at(&dir))?;
    Ok(dir)
}

/// An error about `path`, for `map_err`.
pub fn at<E: Display>(path: &Path) -> impl Fn(E) -> String + '_ {
    move |e| format!("{}: {e}", path.display())
}

pub fn create_parent(path: &Path) -> Result<(), String> {
    match path.parent() {
        Some(dir) => std::fs::create_dir_all(dir).map_err(at(path)),
        None => Ok(()),
    }
}

pub fn read(path: &Path) -> Result<String, String> {
    std::fs::read_to_string(path).map_err(at(path))
}

pub fn read_bytes(path: &Path) -> Result<Vec<u8>, String> {
    std::fs::read(path).map_err(at(path))
}

/// Writes `text` to `path`, creating its directory if needed.
pub fn write(path: &Path, text: &str) -> Result<(), String> {
    create_parent(path)?;
    std::fs::write(path, text).map_err(at(path))
}
