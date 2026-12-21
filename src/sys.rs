//! Small helpers over the system: XDG directories, files, child processes.

use std::fmt::Display;
use std::io::{BufRead as _, ErrorKind, Write as _};
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};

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

/// Prints `text`, perhaps into a pipe closed early (`| head`).
pub fn print(text: &str) -> Result<(), String> {
    let mut out = std::io::stdout().lock();
    match out.write_all(text.as_bytes()).and_then(|()| out.flush()) {
        Err(e) if e.kind() != ErrorKind::BrokenPipe => Err(e.to_string()),
        _ => Ok(()),
    }
}

/// Runs a command to its end; an error, which names it, unless it succeeds.
pub fn run(command: &mut Command) -> Result<(), String> {
    wait(command).map_err(|e| format!("{command:?}: {e}"))
}

/// [`run`], but the error doesn't name the command.
pub fn wait(command: &mut Command) -> Result<(), String> {
    match command.status() {
        Ok(status) if status.success() => Ok(()),
        Ok(status) => Err(reason(status)),
        Err(e) => Err(e.to_string()),
    }
}

fn reason(status: ExitStatus) -> String {
    match status.code() {
        // The shell's.
        Some(127) => "command not found".into(),
        _ => status.to_string(),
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

/// Starts a command without waiting for it; `failed` is told why if it exits
/// with an error.
pub fn spawn(
    command: &mut Command,
    failed: impl FnOnce(&str) + Send + 'static,
) -> Result<(), String> {
    let mut child = command.spawn().map_err(|e| format!("{command:?}: {e}"))?;
    let name = format!("{command:?}");
    // Reaps it, whenever it exits.
    std::thread::spawn(move || match child.wait() {
        // Ended by a signal: closed, by the user or the end of the session.
        Ok(status) if status.code().is_none() => eprintln!("{name}: {status}"),
        Ok(status) if !status.success() => failed(&reason(status)),
        _ => {}
    });
    Ok(())
}

/// [`spawn`], detached, and without its errors: for the Qt tools, which make
/// noise there.
pub fn spawn_quiet(
    command: &mut Command,
    failed: impl FnOnce(&str) + Send + 'static,
) -> Result<(), String> {
    spawn(detach(command).stderr(Stdio::null()), failed)
}

/// `1 app`, `2 apps`.
pub fn plural(n: usize, word: &str) -> String {
    if n == 1 {
        format!("1 {word}")
    } else {
        format!("{n} {word}s")
    }
}

/// Asks a yes or no question on the terminal; Enter answers `default`, and
/// no terminal (end of input) answers no.
pub fn ask(question: &str, default: bool) -> Result<bool, String> {
    let choices = if default { "[Y/n]" } else { "[y/N]" };
    let answer = read_answer(&format!("{question} {choices} "))?;
    Ok(match answer.as_deref() {
        None => false,
        Some("") => default,
        Some(answer) => matches!(answer.to_lowercase().as_str(), "y" | "yes"),
    })
}

/// Asks for a line on the terminal, trimmed; None at the end of input.
pub fn prompt(question: &str) -> Result<Option<String>, String> {
    read_answer(&format!("{question}\n> "))
}

fn read_answer(question: &str) -> Result<Option<String>, String> {
    print!("{question}");
    std::io::stdout().flush().map_err(|e| e.to_string())?;
    let mut answer = String::new();
    let read = std::io::stdin()
        .lock()
        .read_line(&mut answer)
        .map_err(|e| e.to_string())?;
    if read == 0 {
        println!();
        return Ok(None);
    }
    Ok(Some(answer.trim().to_owned()))
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::*;

    #[test]
    fn counts_are_plural_but_one() {
        assert_eq!(plural(1, "problem"), "1 problem");
        assert_eq!(plural(0, "warning"), "0 warnings");
        assert_eq!(plural(3, "command"), "3 commands");
    }

    #[test]
    fn only_an_error_exit_is_a_failure() {
        // Err once the command ended without calling `failed`.
        let failure = |script: &str| {
            let (tx, told) = mpsc::channel();
            let failed = move |why: &str| tx.send(why.to_string()).unwrap();
            spawn(Command::new("sh").args(["-c", script]), failed).unwrap();
            told.recv()
        };
        assert_eq!(failure("exit 3").unwrap(), "exit status: 3");
        assert_eq!(failure("exit 127").unwrap(), "command not found");
        assert!(failure("exit 0").is_err());
        assert!(failure("kill $$").is_err());
    }
}
