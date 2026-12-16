//! Small helpers over the system: XDG directories, files, child processes.

use std::fmt::Display;
use std::io::{BufRead as _, Write as _};
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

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

/// Writes `text` to `path`, creating its directory if needed.
pub fn write(path: &Path, text: &str) -> Result<(), String> {
    create_parent(path)?;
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

/// Puts a command in its own process group, so that Ctrl+C on voicy spares it.
/// Only its errors show.
pub fn detach(command: &mut Command) -> &mut Command {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .process_group(0)
}

/// Starts a command without waiting for it; a failure is reported when it
/// exits.
pub fn spawn(command: &mut Command) -> Result<(), String> {
    let mut child = command.spawn().map_err(|e| format!("{command:?}: {e}"))?;
    let name = format!("{command:?}");
    // Reaps it, whenever it exits.
    std::thread::spawn(move || match child.wait() {
        Ok(status) if !status.success() => eprintln!("{name} failed: {status}"),
        _ => {}
    });
    Ok(())
}

/// [`spawn`], detached, and without its errors: for the Qt tools, which make
/// noise there.
pub fn spawn_quiet(command: &mut Command) -> Result<(), String> {
    spawn(detach(command).stderr(Stdio::null()))
}

/// Asks a yes or no question on the terminal; Enter answers `default`, and
/// no terminal (end of input) answers no.
pub fn ask(question: &str, default: bool) -> Result<bool, String> {
    print!("{question} {} ", if default { "[Y/n]" } else { "[y/N]" });
    std::io::stdout().flush().map_err(|e| e.to_string())?;
    let mut answer = String::new();
    let read = std::io::stdin()
        .lock()
        .read_line(&mut answer)
        .map_err(|e| e.to_string())?;
    if read == 0 {
        println!();
        return Ok(false);
    }
    Ok(match answer.trim() {
        "" => default,
        answer => matches!(answer.to_lowercase().as_str(), "y" | "yes"),
    })
}
