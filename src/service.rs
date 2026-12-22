//! voicy's systemd user service, started with the graphical session: installs
//! it, from a downloaded binary, and controls it. Nothing needs root.
//!
//! The Debian package brings a service of its own, for all users. One that
//! `voicy install` wrote, in the home directory, takes its place.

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
const MASKED: &str = "masked: `voicy install` enables it again";
const NOT_INSTALLED: &str = "its service isn't installed: run `voicy install` first";

/// The package's service, and the voicy it runs.
const PACKAGED_UNIT: &str = "/usr/lib/systemd/user/voicy.service";
const PACKAGED_BIN: &str = "/usr/bin/voicy";

const LOGIN_SCREEN: &str = "\
# The login screen has a session too: never listen there.
ConditionUser=!@system
";

fn unit(bin: &Path) -> String {
    include_str!("../packaging/voicy.service")
        .replace(PACKAGED_BIN, &bin.display().to_string())
        // For the login screen, which only starts the package's; a user's own
        // UID may be in the system range.
        .replace(LOGIN_SCREEN, "")
}

/// What `voicy install` writes, in the home directory.
struct Paths {
    bin: PathBuf,
    unit: PathBuf,
}

impl Paths {
    /// Those that exist, and hide the package's.
    fn files(self) -> Vec<PathBuf> {
        [self.unit, self.bin]
            .into_iter()
            // Not `exists`, which follows a link: a broken one counts.
            .filter(|path| path.symlink_metadata().is_ok())
            .filter(|path| !same_file(path, Path::new(PACKAGED_BIN)))
            .collect()
    }
}

/// The service systemd finds, the home directory's first.
#[derive(Debug, PartialEq)]
pub enum Installed {
    Missing,
    /// Disabled by `systemctl --user mask`.
    Masked,
    /// Written by `voicy install`: its unit.
    Home(String),
    /// The package's, for all users: its unit.
    Packaged(String),
}

pub fn installed() -> Result<Installed, String> {
    find(&paths()?.unit, Path::new(PACKAGED_UNIT))
}

fn find(home: &Path, packaged: &Path) -> Result<Installed, String> {
    let read = |unit: &Path| std::fs::read_to_string(unit).map_err(sys::at(unit));
    if masked(home) {
        Ok(Installed::Masked)
    } else if home.exists() {
        read(home).map(Installed::Home)
    } else if packaged.exists() {
        read(packaged).map(Installed::Packaged)
    } else {
        Ok(Installed::Missing)
    }
}

fn packaged() -> bool {
    Path::new(PACKAGED_UNIT).exists()
}

fn masked(unit: &Path) -> bool {
    std::fs::read_link(unit).is_ok_and(|target| target == Path::new("/dev/null"))
}

/// What `voicy install` wrote in the home directory, which hides the package's
/// voicy; nothing without the package.
pub fn hiding_package() -> Result<Vec<PathBuf>, String> {
    Ok(if packaged() {
        paths()?.files()
    } else {
        Vec::new()
    })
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
/// `yes`). The package's voicy has its own take over instead.
pub fn install(yes: bool) -> Result<(), String> {
    let paths = paths()?;
    let current = std::env::current_exe().map_err(|e| format!("this binary's path: {e}"))?;
    if packaged() && same_file(&current, Path::new(PACKAGED_BIN)) {
        return use_package(yes, paths);
    }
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
    if packaged() {
        println!(
            "It takes the place of the package's voicy, {PACKAGED_BIN}, and apt won't update it."
        );
    }
    if !confirmed(yes, true)? {
        return Ok(());
    }
    if copy {
        copy_binary(&current, &paths.bin)?;
    }
    // Written through, a mask would leave /dev/null as the unit.
    if masked(&paths.unit) {
        remove(&paths.unit)?;
    }
    sys::write(&paths.unit, &unit(&paths.bin))?;
    systemctl(&["daemon-reload"])?;
    systemctl(&["enable", SERVICE])?;
    systemctl(&["restart", SERVICE])?;
    println!("{RUNNING}\nUndo: voicy uninstall");
    Ok(())
}

const RUNNING: &str = "voicy is running: look for its icon in the tray.
If another voicy was already running, quit it: this one then takes over.
Logs: voicy logs";

/// Removes what hides the package's voicy, and starts its service.
fn use_package(yes: bool, paths: Paths) -> Result<(), String> {
    let replaced = matches!(installed()?, Installed::Home(_));
    let hiding = paths.files();
    println!(
        "This voicy comes from its package: apt installs and updates it.\nvoicy install will:"
    );
    for path in &hiding {
        println!("- delete {}, which hides it", path.display());
    }
    println!("- start its service now, and with your desktop session");
    if !confirmed(yes, true)? {
        return Ok(());
    }
    if replaced {
        // It would warn that the package's is still enabled: that's the point.
        systemctl(&["disable", "--no-warn", SERVICE])?;
    }
    for path in &hiding {
        remove(path)?;
    }
    systemctl(&["daemon-reload"])?;
    if !enabled() {
        systemctl(&["enable", SERVICE])?;
    }
    systemctl(&["restart", SERVICE])?;
    println!("{RUNNING}");
    Ok(())
}

/// Removes the service, once confirmed (or with `yes`).
pub fn uninstall(yes: bool) -> Result<(), String> {
    let paths = paths()?;
    let packaged = packaged();
    if !matches!(installed()?, Installed::Home(_)) {
        if packaged {
            println!(
                "This service comes from voicy's package, for all users.\n\
                 To remove it:          sudo apt remove voicy\n\
                 To disable it for you: systemctl --user mask --now {SERVICE}\n\
                 (voicy install enables it again)"
            );
        } else {
            println!("voicy's service isn't installed.");
        }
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
    remove(&paths.unit)?;
    systemctl(&["daemon-reload"])?;
    println!(
        "Removed. Delete {} too if you want it gone.",
        paths.bin.display()
    );
    if packaged {
        println!("The package's voicy starts with your next session, or now: voicy start");
    }
    Ok(())
}

fn remove(path: &Path) -> Result<(), String> {
    std::fs::remove_file(path).map_err(sys::at(path))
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
    let unit = match installed()? {
        Installed::Missing => return Err(NOT_INSTALLED.into()),
        // Masked while it ran, it still runs.
        Installed::Masked if verb == "stop" => return systemctl(&[verb, SERVICE]),
        Installed::Masked => return Err(format!("its service is {MASKED}")),
        Installed::Home(unit) | Installed::Packaged(unit) => unit,
    };
    if verb != "stop" && binary(&unit).is_none() {
        return Err("its service is an older voicy's: run `voicy install` to update it".into());
    }
    systemctl(&[verb, SERVICE])
}

fn check_installed() -> Result<(), String> {
    match installed()? {
        Installed::Missing => Err(NOT_INSTALLED.into()),
        _ => Ok(()),
    }
}

/// Whether voicy runs, as the service or not, and with which config.
pub fn status(config: &Path) -> Result<(), String> {
    let (_, voicy) = voicy()?;
    let service = match installed()? {
        Installed::Missing => "not installed: see `voicy install`".into(),
        Installed::Masked => MASKED.into(),
        Installed::Home(_) | Installed::Packaged(_) => state()?,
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
        assert!(!unit.contains(PACKAGED_BIN));
        assert!(!unit.contains("ConditionUser"));
    }

    #[test]
    fn the_package_s_unit_runs_its_binary() {
        let unit = include_str!("../packaging/voicy.service");
        assert_eq!(binary(unit), Some(PACKAGED_BIN.into()));
        assert!(unit.contains(LOGIN_SCREEN));
    }

    #[test]
    fn a_mask_then_the_home_unit_hide_the_package_s() {
        let dir = std::env::temp_dir().join(format!("voicy-units-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (home, package) = (dir.join("home"), dir.join("package"));
        let found = || find(&home, &package).unwrap();
        assert_eq!(found(), Installed::Missing);
        std::fs::write(&package, "theirs").unwrap();
        assert_eq!(found(), Installed::Packaged("theirs".into()));
        std::fs::write(&home, "mine").unwrap();
        assert_eq!(found(), Installed::Home("mine".into()));
        std::fs::remove_file(&home).unwrap();
        std::os::unix::fs::symlink("/dev/null", &home).unwrap();
        assert_eq!(found(), Installed::Masked);
        std::fs::remove_dir_all(&dir).unwrap();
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
