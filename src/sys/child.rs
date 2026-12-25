use std::os::unix::process::CommandExt as _;
use std::process::{Command, ExitStatus, Stdio};

pub fn run(command: &mut Command) -> Result<(), String> {
    wait(command).map_err(|e| format!("{command:?}: {e}"))
}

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

/// In its own process group: Ctrl+C on voicy spares it.
pub fn detach(command: &mut Command) -> &mut Command {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .process_group(0)
}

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

/// Without its errors: the Qt tools make noise there.
pub fn spawn_quiet(
    command: &mut Command,
    failed: impl FnOnce(&str) + Send + 'static,
) -> Result<(), String> {
    spawn(detach(command).stderr(Stdio::null()), failed)
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::*;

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
