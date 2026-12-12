//! Small helpers over the system: XDG directories, files, child processes.

use std::fmt::Display;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// `$var`, or `~/fallback` when it isn't set: an XDG base directory.
pub fn xdg_dir(var: &str, fallback: &str) -> PathBuf {
    std::env::var_os(var)
        .filter(|dir| !dir.is_empty())
        .map_or_else(
            || PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(fallback),
            PathBuf::from,
        )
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

/// Writes `text` to `path`, creating its directory if needed.
pub fn write(path: &Path, text: &str) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(at(path))?;
    }
    std::fs::write(path, text).map_err(at(path))
}

/// Runs a command to its end; an error unless it succeeds.
pub fn run(command: &mut Command) -> Result<(), String> {
    match command.status() {
        Ok(status) if status.success() => Ok(()),
        Ok(status) => Err(format!("{command:?} failed: {status}")),
        Err(e) => Err(format!("{command:?}: {e}")),
    }
}

/// Starts a command without waiting for it, in its own process group so that
/// Ctrl+C on voicy spares it. Its output is dropped (kstart's is Qt noise);
/// a failure is reported when it exits.
pub fn spawn(command: &mut Command) -> Result<(), String> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .map_err(|e| format!("{command:?}: {e}"))?;
    let name = format!("{command:?}");
    // Reaps it, whenever it exits.
    std::thread::spawn(move || match child.wait() {
        Ok(status) if !status.success() => eprintln!("{name} failed: {status}"),
        _ => {}
    });
    Ok(())
}
