//! `voicy doctor`: checks what voicy needs, and says how to fix what is wrong.
//! It changes nothing: no download, no config written.

use std::cell::Cell;
use std::collections::BTreeSet;
use std::ffi::CString;
use std::io::IsTerminal as _;
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;
use std::process::Command;
use std::rc::Rc;
use std::time::{Duration, Instant};

use zbus::Connection;

use crate::config::{self, Action, Config, NotificationKind};
use crate::kwin::Kwin;
use crate::notify::{self, has_owner};
use crate::service::Installed;
use crate::{audio, open, service, switch, sys, vosk};

/// How long the microphone is listened to.
const LISTEN: Duration = Duration::from_secs(1);

/// The package's rule, for who installed the binary.
fn uinput_fix() -> String {
    let rule = include_str!("../packaging/60-voicy-uinput.rules")
        .lines()
        .find(|line| !line.starts_with('#'))
        .unwrap_or_default();
    let write = if Path::new("/usr/lib/udev/rules.d/60-voicy-uinput.rules").exists() {
        String::new()
    } else {
        format!("echo '{rule}' | sudo tee /etc/udev/rules.d/60-voicy-uinput.rules\n")
    };
    format!(
        "{write}\
         sudo udevadm control --reload-rules\n\
         sudo udevadm trigger --property-match=DEVNAME=/dev/uinput\n\
         then restart voicy: voicy restart"
    )
}

pub fn run(path: &Path) -> Result<(), String> {
    let mut report = Report::new();
    println!("Desktop");
    let bus = desktop(&mut report);
    println!("Vosk");
    let model = model(&mut report);
    println!("Config");
    let config = config(&mut report, path, model.as_ref(), bus.as_ref());
    println!("Microphone");
    microphone(&mut report, config.as_ref());
    println!("Service");
    service(&mut report, bus.is_some());
    report.end()
}

struct Report {
    problems: usize,
    warnings: usize,
    color: bool,
}

impl Report {
    fn new() -> Self {
        Self {
            problems: 0,
            warnings: 0,
            color: std::io::stdout().is_terminal(),
        }
    }

    fn ok(&mut self, what: &str) {
        self.line(("✓", "32"), what, "");
    }

    fn warn(&mut self, what: &str, fix: &str) {
        self.warnings += 1;
        self.line(("!", "33"), what, fix);
    }

    fn problem(&mut self, what: &str, fix: &str) {
        self.problems += 1;
        self.line(("✗", "31"), what, fix);
    }

    /// `mark`, in its terminal color.
    fn line(&self, (mark, color): (&str, &str), what: &str, fix: &str) {
        let mark = if self.color {
            format!("\x1b[{color}m{mark}\x1b[0m")
        } else {
            mark.into()
        };
        let mut what = what.lines();
        println!("  {mark} {}", what.next().unwrap_or_default());
        for line in what {
            println!("    {}", line.trim_start());
        }
        for line in fix.lines() {
            println!("      {line}");
        }
    }

    /// An error when something is wrong: voicy exits with 1.
    fn end(self) -> Result<(), String> {
        println!();
        let warnings = sys::plural(self.warnings, "warning");
        match self.problems {
            0 if self.warnings == 0 => {
                println!("All good.");
                Ok(())
            }
            0 => {
                println!("Nothing wrong, {warnings}.");
                Ok(())
            }
            n => Err(format!("{}, {warnings}", sys::plural(n, "problem"))),
        }
    }
}

/// The session bus, if there is one.
fn desktop(report: &mut Report) -> Option<Connection> {
    let bus = match zbus::block_on(Connection::session()) {
        Ok(bus) => bus,
        Err(e) => {
            report.problem(
                &format!("no session D-Bus: {e}"),
                "voicy runs in a desktop session: run voicy doctor from a terminal there",
            );
            return None;
        }
    };
    report.ok("session D-Bus");
    if has_owner(&bus, "org.kde.KWin").unwrap_or(false) {
        match Kwin::new(bus.clone()).and_then(|kwin| kwin.ask("true")) {
            Ok(_) => report.ok("KWin runs voicy's scripts"),
            Err(message) => report.problem(&message, "switching apps needs KWin's scripts"),
        }
    } else {
        report.problem(
            "KWin isn't on D-Bus",
            "voicy needs KDE Plasma 6, to switch apps",
        );
    }
    if has_owner(&bus, "org.kde.StatusNotifierWatcher").unwrap_or(false) {
        report.ok("system tray");
    } else {
        report.warn(
            "no system tray: no icon to pause voicy, or to open its config",
            "add the System Tray widget to a Plasma panel",
        );
    }
    Some(bus)
}

/// libvosk and the model, if they are downloaded and load.
fn model(report: &mut Report) -> Option<Rc<vosk::Model>> {
    let missing = vosk::missing();
    if missing.is_empty() {
        let started = Instant::now();
        return match vosk::Model::load() {
            Ok(model) => {
                let secs = started.elapsed().as_secs_f32();
                report.ok(&format!(
                    "libvosk and {}, loaded in {secs:.1}s",
                    vosk::MODEL.name
                ));
                Some(model)
            }
            Err(message) => {
                let cache = vosk::cache();
                report.problem(
                    &message,
                    &format!(
                        "delete {}: voicy downloads them again on its next run",
                        cache.display()
                    ),
                );
                None
            }
        };
    }
    let mut downloads = false;
    for (name, zip) in missing {
        match zip {
            Some(Ok(())) => report.warn(
                &format!("{name}: downloaded, not unzipped yet"),
                "voicy unzips it on its next run",
            ),
            Some(Err(message)) => {
                downloads = true;
                report.problem(&message, "");
            }
            None => {
                downloads = true;
                report.warn(
                    &format!("{name}: not downloaded yet"),
                    "voicy downloads it on its first run",
                );
            }
        }
    }
    if downloads {
        tool(report, "curl", "voicy downloads them with it: install curl");
    }
    tool(
        report,
        "sha256sum",
        "voicy checks them with it: install coreutils",
    );
    tool(report, "unzip", "voicy unzips them with it: install unzip");
    None
}

/// The config, or the default one if there is none yet; None if it is wrong.
fn config(
    report: &mut Report,
    path: &Path,
    model: Option<&Rc<vosk::Model>>,
    bus: Option<&Connection>,
) -> Option<Config> {
    let (shown, text) = if path.exists() {
        let text = std::fs::read_to_string(path).map_err(|e| e.to_string());
        (tilde(path), text)
    } else {
        report.warn(
            &format!("{}: none yet", tilde(path)),
            "voicy writes the default one on its first run, or voicy config edit",
        );
        ("the default config".into(), Ok(config::DEFAULT.to_owned()))
    };
    let config = match text.and_then(|text| Config::parse(&text)) {
        Ok(config) => config,
        Err(message) => {
            report.problem(&format!("{shown}: {message}"), "fix it: voicy config edit");
            return None;
        }
    };
    report.ok(&format!(
        "{shown}: {}",
        sys::plural(config.commands.len(), "command")
    ));
    if let Some(model) = model {
        phrases(report, &config, model);
    }
    if let Some(bus) = bus {
        notifications(report, &config, bus);
    }
    actions(report, &config);
    Some(config)
}

/// `path`, with `~` for the home directory.
fn tilde(path: &Path) -> String {
    match path.strip_prefix(sys::home()) {
        Ok(rest) if !sys::home().as_os_str().is_empty() => format!("~/{}", rest.display()),
        _ => path.display().to_string(),
    }
}

fn phrases(report: &mut Report, config: &Config, model: &Rc<vosk::Model>) {
    let fix = "voicy command add finds words the model knows";
    match vosk::Vosk::new(model, config.phrases(), config.listen.gain) {
        Ok((_, left_out)) => {
            for message in &left_out {
                report.warn(message, fix);
            }
        }
        Err(message) => report.problem(&message, fix),
    }
}

/// Errors are always desktop notifications; Plasma's display only if a command
/// shows it.
fn notifications(report: &mut Report, config: &Config, bus: &Connection) {
    for kind in [NotificationKind::Kde, NotificationKind::Freedesktop] {
        if kind == NotificationKind::Kde && !config.shows(kind) {
            continue;
        }
        let name = match kind {
            NotificationKind::Kde => "Plasma's on-screen display",
            NotificationKind::Freedesktop => "desktop notifications",
        };
        let service = notify::service(kind);
        if has_owner(bus, service).unwrap_or(false) {
            report.ok(&format!("notifications: {name}"));
        } else {
            report.warn(
                &format!("notifications: {service} isn't on D-Bus"),
                &format!("{name} won't show: they need KDE Plasma"),
            );
        }
    }
}

/// What the config's actions need: apps, tools, a browser, a keyboard.
fn actions(report: &mut Report, config: &Config) {
    if config.any_action(|action| matches!(action, Action::Switch { .. })) {
        apps(report, config);
        tool(
            report,
            "kstart",
            "switch launches apps with it: install kde-cli-tools",
        );
    }
    if config.any_action(|action| matches!(action, Action::Open(_))) {
        if !on_path("kde-open") && !on_path("xdg-open") {
            report.problem(
                "open: neither kde-open nor xdg-open is installed",
                "install kde-cli-tools",
            );
        }
        match open::default_browser() {
            Some(browser) => report.ok(&format!("open: default browser {browser}")),
            None => report.warn(
                "open: no default browser",
                "a URL opens behind the window in front: set one in System Settings, \
                 Default Applications",
            ),
        }
    }
    if config.any_action(|action| matches!(action, Action::Run(_))) {
        tool(
            report,
            "systemd-run",
            "run starts commands with it: voicy needs systemd",
        );
    }
    if config.any_action(|action| matches!(action, Action::Keys(_))) {
        match std::fs::OpenOptions::new().write(true).open("/dev/uinput") {
            Ok(_) => report.ok("keys: /dev/uinput"),
            Err(e) => report.problem(&format!("keys: /dev/uinput: {e}"), &uinput_fix()),
        }
    }
}

/// Each app a command switches to has a desktop file, for voicy to launch it.
fn apps(report: &mut Report, config: &Config) {
    let wanted: BTreeSet<&str> = config
        .commands
        .iter()
        .flat_map(|command| &command.actions)
        .filter_map(|action| match action {
            Action::Switch { app, .. } => Some(app.as_str()),
            _ => None,
        })
        .collect();
    let mut found = 0;
    let mut installed = None;
    for app in wanted {
        if switch::desktop_entry(app).is_some() {
            found += 1;
            continue;
        }
        let near = near(app, installed.get_or_insert_with(switch::apps));
        let fix = if near.is_empty() {
            "voicy command add lists the apps installed".to_owned()
        } else {
            format!("is it one of: {}?", near.join(", "))
        };
        report.problem(&format!("switch: no app {app} ({app}.desktop)"), &fix);
    }
    if found > 0 {
        report.ok(&format!("switch: {}, installed", sys::plural(found, "app")));
    }
}

/// The ids of the apps whose id or name holds the last part of `app`'s id:
/// "org.mozilla.firefox" for "firefox".
fn near<'a>(app: &str, installed: &'a [(String, String)]) -> Vec<&'a str> {
    let part = app.rsplit('.').next().unwrap_or(app);
    switch::matching(installed, part)
        .into_iter()
        .map(|(id, _)| id.as_str())
        .take(5)
        .collect()
}

fn tool(report: &mut Report, name: &str, fix: &str) -> bool {
    let installed = on_path(name);
    if !installed {
        report.problem(&format!("{name} isn't installed"), fix);
    }
    installed
}

/// Whether this user can run `name`, from the PATH.
fn on_path(name: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|path| std::env::split_paths(&path).any(|dir| runnable(&dir.join(name))))
}

/// Whether this user, as the kernel sees it, may run `file`: its own bits and
/// ACLs, not anyone's execute bit.
fn runnable(file: &Path) -> bool {
    file.is_file()
        && CString::new(file.as_os_str().as_bytes()).is_ok_and(|file| {
            // SAFETY: faccessat only reads the path, a valid C string.
            unsafe {
                libc::faccessat(libc::AT_FDCWD, file.as_ptr(), libc::X_OK, libc::AT_EACCESS) == 0
            }
        })
}

/// The microphone opens, and gives audio.
fn microphone(report: &mut Report, config: Option<&Config>) {
    let pipewire = "voicy listens with it: install PipeWire's tools";
    let installed = [
        tool(report, "pw-record", pipewire),
        tool(report, "pw-dump", pipewire),
        tool(
            report,
            "stdbuf",
            "voicy listens through it: install coreutils",
        ),
    ];
    if installed.contains(&false) {
        return;
    }
    let Some(config) = config else {
        report.warn("not checked: the config is wrong", "");
        return;
    };
    let source = config.listen.microphone.as_deref();
    let settings = "check it in the sound settings";
    // Stopped until opened: a missing one isn't waited for.
    let opened = Cell::new(None::<Instant>);
    let stop = || opened.get().is_none_or(|at| at.elapsed() >= LISTEN);
    let microphone = match audio::microphone(source, stop, config.listen.buffer) {
        Ok(microphone) => microphone,
        Err(message) => {
            let fix = if source.is_some() {
                "set listen.microphone to one of them, or remove it for the default: \
                 voicy config edit"
            } else {
                settings
            };
            report.problem(&message, fix);
            return;
        }
    };
    opened.set(Some(Instant::now()));
    let name = audio::describe(microphone.source.as_ref());
    let (mut frames, mut sound) = (0, false);
    for frame in microphone.frames {
        match frame {
            Ok(frame) => {
                frames += 1;
                sound |= frame.iter().any(|&sample| sample != 0);
            }
            Err(message) => {
                report.problem(&format!("{name}: {message}"), settings);
                return;
            }
        }
    }
    if frames == 0 {
        report.problem(
            &format!("{name}: no audio in {}s", LISTEN.as_secs()),
            settings,
        );
    } else if !sound {
        report.warn(
            &format!("{name}: only silence"),
            "is it muted? Check it in the sound settings",
        );
    } else {
        report.ok(&format!("{name}: audio comes"));
    }
}

/// `bus`: whether there is a session bus, to ask voicy what it does.
fn service(report: &mut Report, bus: bool) {
    let mut put_back = "voicy install puts voicy back";
    let unit = match service::installed() {
        Ok(Installed::Home(unit)) => unit,
        Ok(Installed::Packaged(unit)) => {
            put_back = "sudo apt install --reinstall voicy puts voicy back";
            unit
        }
        Ok(Installed::Masked) => {
            report.warn("masked", "voicy install enables it again");
            return;
        }
        Ok(Installed::Missing) => {
            report.warn(
                "not installed",
                "voicy install runs voicy with each desktop session",
            );
            return;
        }
        Err(message) => {
            report.problem(&message, "");
            return;
        }
    };
    let hiding = service::hiding_package().unwrap_or_default();
    let hiding: Vec<String> = hiding.iter().map(|path| tilde(path)).collect();
    if !hiding.is_empty() {
        report.warn(
            &format!("the package's voicy is hidden by {}", hiding.join(" and ")),
            "to use the package's, which apt updates: /usr/bin/voicy install",
        );
    }
    match service::binary(&unit) {
        None => report.problem("installed, for an older voicy", "voicy install updates it"),
        Some(binary) => match version(&binary) {
            Ok(theirs) => {
                let mine = format!("voicy {}", env!("CARGO_PKG_VERSION"));
                if theirs == mine {
                    report.ok(&format!("installed, {theirs}"));
                } else {
                    report.warn(
                        &format!("installed, {theirs}: this is {mine}"),
                        "voicy install, with this voicy, updates it",
                    );
                }
            }
            Err(why) => report.problem(&format!("{}: {why}", binary.display()), put_back),
        },
    }
    if !service::enabled() {
        report.warn(
            "not enabled: it won't start with your session",
            "voicy install enables it",
        );
    }
    if !bus {
        return;
    }
    let (running, voicy) = match service::voicy() {
        Ok(voicy) => voicy,
        Err(message) => {
            report.problem(&message, "");
            return;
        }
    };
    match service::state() {
        Ok(state) if state == "active" => {}
        Ok(state) if state == "failed" => {
            report.problem("failed", "see why: voicy logs; then voicy restart");
        }
        // A refused service keeps trying, and takes over once the other quits.
        Ok(state) if state == "activating" && running.is_some() => report.warn(
            "waiting: another voicy runs",
            "the service takes over once it quits",
        ),
        // Restart=on-failure: a voicy that keeps failing waits here, 5 s each time.
        Ok(state) if state == "activating" => {
            report.problem("restarting, after a failure", "see why: voicy logs");
        }
        // A voicy run from a terminal holds its place.
        Ok(state) if running.is_some() => report.warn(
            &format!("{state}: another voicy runs"),
            "quit it, then voicy start",
        ),
        Ok(state) => report.warn(&state, "voicy start"),
        Err(message) => report.problem(&message, ""),
    }
    match running {
        Some(true) => report.ok(&format!("voicy: {voicy}")),
        Some(false) => report.warn(&format!("voicy: {voicy}"), ""),
        None => {}
    }
}

/// What `binary version` prints: "voicy 1.6.0".
fn version(binary: &Path) -> Result<String, String> {
    let out = Command::new(binary)
        .arg("version")
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(out.status.to_string());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn near_apps_share_the_end_of_the_id() {
        let installed = [
            ("org.mozilla.firefox".to_owned(), "Firefox".to_owned()),
            ("org.kde.konsole".to_owned(), "Konsole".to_owned()),
        ];
        assert_eq!(near("firefox", &installed), ["org.mozilla.firefox"]);
        assert_eq!(near("com.example.Konsole", &installed), ["org.kde.konsole"]);
        assert_eq!(near("gimp", &installed), [] as [&str; 0]);
    }

    #[test]
    fn the_home_directory_is_a_tilde() {
        let config = sys::home().join(".config/voicy/config.jsonc");
        assert_eq!(tilde(&config), "~/.config/voicy/config.jsonc");
        assert_eq!(tilde(Path::new("/etc/voicy.jsonc")), "/etc/voicy.jsonc");
    }

    #[test]
    fn sh_is_on_the_path() {
        assert!(on_path("sh"));
        assert!(!on_path("voicy-no-such-tool"));
    }

    #[test]
    fn only_what_this_user_may_run_is_runnable() {
        use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
        let file = std::env::temp_dir().join(format!("voicy-runnable-{}", std::process::id()));
        std::fs::write(&file, "#!/bin/sh\n").unwrap();
        let mode = |mode| std::fs::set_permissions(&file, std::fs::Permissions::from_mode(mode));
        mode(0o755).unwrap();
        assert!(runnable(&file));
        // Others may run it, not its owner; but root, as in a cloud session, may.
        mode(0o655).unwrap();
        let root = file.metadata().unwrap().uid() == 0;
        assert_eq!(runnable(&file), root);
        std::fs::remove_file(&file).unwrap();
        assert!(!runnable(&std::env::temp_dir()), "a directory");
    }
}
