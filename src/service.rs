//! voicy's systemd user service, started with the graphical session: installs
//! it, from a downloaded binary, and controls it. Nothing needs root.

use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
use signal_hook::flag;

use crate::paused::Paused;
use crate::{switch, sys};

const SERVICE: &str = "voicy.service";
const NOT_INSTALLED: &str = "its service isn't installed: run `voicy install` first";

fn unit(bin: &Path) -> String {
    format!(
        "[Unit]
Description=voicy: switch apps by voice
PartOf=graphical-session.target
After=graphical-session.target

[Service]
ExecStart={} run
ExecReload=kill -HUP $MAINPID
Restart=on-failure
RestartSec=5

[Install]
WantedBy=graphical-session.target
",
        bin.display()
    )
}

struct Paths {
    bin: PathBuf,
    unit: PathBuf,
}

impl Paths {
    fn installed(&self) -> bool {
        self.unit.exists()
    }
}

fn paths() -> Result<Paths, String> {
    let home = PathBuf::from(std::env::var_os("HOME").ok_or("HOME isn't set")?);
    Ok(Paths {
        bin: home.join(".local/bin/voicy"),
        unit: sys::xdg_dir("XDG_CONFIG_HOME", ".config")
            .join("systemd/user")
            .join(SERVICE),
    })
}

/// Copies voicy into place and installs its service, once confirmed (or with
/// `yes`).
pub fn install(yes: bool) -> Result<(), String> {
    let paths = paths()?;
    let current = std::env::current_exe().map_err(|e| format!("this binary's path: {e}"))?;
    let copy = !same_file(&current, &paths.bin);
    let copied = if copy {
        format!("- copy {} to {}\n", current.display(), paths.bin.display())
    } else {
        String::new()
    };
    println!(
        "voicy install will:\n{copied}\
         - write {}, a systemd user service started with your desktop session\n\
         - enable it, and start voicy now",
        paths.unit.display()
    );
    if !confirmed(yes, true)? {
        return Ok(());
    }
    if copy {
        copy_binary(&current, &paths.bin)?;
    }
    sys::write(&paths.unit, &unit(&paths.bin))?;
    systemctl(&["daemon-reload"])?;
    systemctl(&["enable", SERVICE])?;
    systemctl(&["restart", SERVICE])?;
    println!(
        "voicy is running: look for its icon in the tray.\n\
         If another voicy was already running, quit it: this one then takes over.\n\
         Logs: voicy logs\n\
         Undo: voicy uninstall"
    );
    Ok(())
}

/// Removes the service, once confirmed (or with `yes`).
pub fn uninstall(yes: bool) -> Result<(), String> {
    let paths = paths()?;
    if !paths.installed() {
        println!(
            "voicy's service isn't installed: {} is missing.",
            paths.unit.display()
        );
        return Ok(());
    }
    println!(
        "voicy uninstall will:\n\
         - stop voicy and disable its service ({})\n\
         It keeps {} and the config.",
        paths.unit.display(),
        paths.bin.display()
    );
    if !confirmed(yes, false)? {
        return Ok(());
    }
    systemctl(&["disable", "--now", SERVICE])?;
    std::fs::remove_file(&paths.unit).map_err(sys::at(&paths.unit))?;
    systemctl(&["daemon-reload"])?;
    println!(
        "Removed. Delete {} too if you want it gone.",
        paths.bin.display()
    );
    Ok(())
}

/// `default` is what Enter answers.
fn confirmed(yes: bool, default: bool) -> Result<bool, String> {
    let confirmed = yes || sys::ask("Go on?", default)?;
    if !confirmed {
        println!("Nothing done.");
    }
    Ok(confirmed)
}

pub fn start() -> Result<(), String> {
    launch("start", "started")
}

pub fn restart() -> Result<(), String> {
    launch("restart", "restarted")
}

fn launch(verb: &str, done: &str) -> Result<(), String> {
    control(verb)?;
    println!("voicy's service is {done}.");
    if Paused::file().get() == Ok(true) {
        println!("It was left paused: Resume, in the tray, has it listen again.");
    }
    Ok(())
}

pub fn stop() -> Result<(), String> {
    control("stop")?;
    println!("voicy's service is stopped, until `voicy start` or your next session.");
    Ok(())
}

fn control(verb: &str) -> Result<(), String> {
    let text = installed_unit()?.ok_or(NOT_INSTALLED)?;
    if verb != "stop" && binary(&text).is_none() {
        return Err("its service is an older voicy's: run `voicy install` to update it".into());
    }
    systemctl(&[verb, SERVICE])
}

fn check_installed() -> Result<(), String> {
    if paths()?.installed() {
        Ok(())
    } else {
        Err(NOT_INSTALLED.into())
    }
}

/// Whether voicy runs, as the service or not, and with which config.
pub fn status(config: &Path) -> Result<(), String> {
    let (_, voicy) = voicy()?;
    let service = if paths()?.installed() {
        state()?
    } else {
        "not installed: see `voicy install`".into()
    };
    println!(
        "voicy:   {voicy}\nservice: {service}\nconfig:  {}\nversion: {}",
        config.display(),
        env!("CARGO_PKG_VERSION")
    );
    Ok(())
}

/// Whether voicy runs, as the service or not, and listens; and what it does,
/// in words.
pub fn voicy() -> Result<(Option<bool>, &'static str), String> {
    let listening = switch::listening()?;
    let words = match listening {
        None => "not running",
        Some(true) => "listening",
        Some(false) if Paused::file().get()? => "paused: Resume, in the tray, has it listen again",
        Some(false) => "not listening: `voicy learn` or `command add` records, or see `voicy logs`",
    };
    Ok((listening, words))
}

/// The installed service's unit; None if it isn't installed.
pub fn installed_unit() -> Result<Option<String>, String> {
    let unit = paths()?.unit;
    if !unit.exists() {
        return Ok(None);
    }
    std::fs::read_to_string(&unit)
        .map(Some)
        .map_err(sys::at(&unit))
}

/// The voicy a unit runs; None for an older voicy's unit: until 1.5, it called
/// voicy without `run`, which now prints the help.
pub fn binary(unit: &str) -> Option<PathBuf> {
    unit.lines()
        .find_map(|line| line.strip_prefix("ExecStart="))
        .and_then(|line| line.trim_end().strip_suffix(" run"))
        .map(PathBuf::from)
}

pub fn enabled() -> bool {
    systemctl(&["--quiet", "is-enabled", SERVICE]).is_ok()
}

/// The service's state, in systemd's words: active, inactive, failed...
pub fn state() -> Result<String, String> {
    let output = systemctl_command(&["is-active", SERVICE])
        .output()
        .map_err(|e| format!("systemctl: {e}"))?;
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

/// Follows the service's log, in place of this process: only returns an error.
pub fn logs() -> Result<(), String> {
    check_installed()?;
    let error = Command::new("journalctl")
        .args(["--user", "--unit", SERVICE, "--lines=50", "--follow"])
        .exec();
    Err(format!("journalctl: {error}"))
}

/// Has the service, if it runs, read the config again, and says so. A unit
/// without `ExecReload` (older voicy) restarts instead.
pub fn reload() -> Result<(), String> {
    if active() {
        systemctl(&["try-reload-or-restart", SERVICE])?;
        println!("voicy's service reads it again now.");
    } else {
        println!(
            "voicy's service isn't running: voicy reads the config when it \
             starts, and at each Resume from the tray icon."
        );
    }
    Ok(())
}

fn active() -> bool {
    systemctl(&["--quiet", "is-active", SERVICE]).is_ok()
}

/// voicy's service, stopped until this is dropped. Meanwhile, a signal doesn't
/// end this process, which must start it again: see [`Suspended::interrupted`].
pub struct Suspended {
    was_active: bool,
    interrupted: Arc<AtomicBool>,
    over: Arc<AtomicBool>,
}

/// Stops the service, if it runs.
pub fn suspend() -> Result<Suspended, String> {
    let interrupted = Arc::new(AtomicBool::new(false));
    let over = Arc::new(AtomicBool::new(false));
    // Built first: dropped on an error below, it gives the signals back.
    let mut suspended = Suspended {
        was_active: false,
        interrupted: Arc::clone(&interrupted),
        over: Arc::clone(&over),
    };
    for signal in [SIGINT, SIGTERM, SIGHUP] {
        flag::register_conditional_default(signal, Arc::clone(&over))
            .and_then(|_| flag::register(signal, Arc::clone(&interrupted)))
            .map_err(|e| e.to_string())?;
    }
    suspended.was_active = active();
    if suspended.was_active {
        systemctl(&["stop", SERVICE])?;
    }
    Ok(suspended)
}

impl Suspended {
    /// Whether a signal asked this process to end.
    pub fn interrupted(&self) -> bool {
        self.interrupted.load(Ordering::SeqCst)
    }
}

impl Drop for Suspended {
    fn drop(&mut self) {
        if self.was_active
            && let Err(message) = systemctl(&["start", SERVICE])
        {
            eprintln!("warning: voicy's service isn't started again: {message}");
        }
        self.over.store(true, Ordering::SeqCst);
    }
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// Copies the binary into place, through a temporary file: the old one may
/// be running.
fn copy_binary(from: &Path, to: &Path) -> Result<(), String> {
    sys::create_parent(to)?;
    let temp = to.with_extension("new");
    std::fs::copy(from, &temp).map_err(sys::at(to))?;
    std::fs::rename(&temp, to).map_err(sys::at(to))
}

fn systemctl(args: &[&str]) -> Result<(), String> {
    sys::run(&mut systemctl_command(args))
}

fn systemctl_command(args: &[&str]) -> Command {
    let mut command = Command::new("systemctl");
    command.arg("--user").args(args);
    command
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_unit_starts_the_binary_with_the_session() {
        let unit = unit(Path::new("/home/me/.local/bin/voicy"));
        assert!(unit.contains("\nExecStart=/home/me/.local/bin/voicy run\n"));
        assert!(unit.contains("\nExecReload=kill -HUP $MAINPID\n"));
        assert!(unit.contains("\nWantedBy=graphical-session.target\n"));
        assert!(unit.contains("\nPartOf=graphical-session.target\n"));
    }

    #[test]
    fn the_binary_is_read_from_the_unit() {
        let unit = unit(Path::new("/home/me/.local/bin/voicy"));
        assert_eq!(binary(&unit), Some("/home/me/.local/bin/voicy".into()));
        assert_eq!(binary("[Service]\n"), None);
        let older = "[Service]\nExecStart=/home/me/.local/bin/voicy\n";
        assert_eq!(binary(older), None);
    }

    #[test]
    fn same_file_follows_links() {
        let exe = std::env::current_exe().unwrap();
        assert!(same_file(&exe, &exe));
        assert!(!same_file(&exe, Path::new("/nonexistent/voicy")));
    }
}
