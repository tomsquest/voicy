//! `voicy doctor` changes nothing: no download, no config written.

use std::cell::OnceCell;
use std::io::IsTerminal as _;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

use zbus::Connection;

use super::service::{self, Installed};
use crate::config::{self, Config, Language};
use crate::daemon::instance::{self, State};
use crate::desktop::checks;
use crate::download::{self, Cached};
use crate::sound::microphone::{self, Microphone};
use crate::speech::{Model, Recognizer};
use crate::sys::check::{self, Finding, Level};
use crate::sys::{files, plural};

const LISTEN_DURATION: Duration = Duration::from_secs(1);

pub fn run(path: &Path) -> Result<(), String> {
    let mut report = Report::new();
    println!("Desktop");
    let bus = desktop(&mut report);
    println!("Config");
    if let Some(config) = config(&mut report, path) {
        if let Some(bus) = &bus {
            report.all(checks::notifications(&config, bus));
        }
        report.all(checks::actions(&config));
        println!("Model");
        if let Some(model) = model(&mut report, config.language) {
            phrases(&mut report, &config, &model);
        }
    }
    println!("Microphone");
    microphone(&mut report);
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

    fn all(&mut self, findings: Vec<Finding>) {
        for Finding { level, what, fix } in findings {
            match level {
                Level::Ok => self.ok(&what),
                Level::Warning => self.warn(&what, &fix),
                Level::Problem => self.problem(&what, &fix),
            }
        }
    }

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

    fn end(self) -> Result<(), String> {
        println!();
        let warnings = plural(self.warnings, "warning");
        match self.problems {
            0 if self.warnings == 0 => {
                println!("All good.");
                Ok(())
            }
            0 => {
                println!("Nothing wrong, {warnings}.");
                Ok(())
            }
            n => Err(format!("{}, {warnings}", plural(n, "problem"))),
        }
    }
}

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
    report.all(checks::session(&bus));
    Some(bus)
}

fn model(report: &mut Report, language: Language) -> Option<Arc<Model>> {
    let download = Model::download(language);
    let (name, cached) = (download.name, download.cached());
    match &cached {
        Cached::Ready => return loaded(report, language),
        Cached::Zipped(Ok(())) => report.warn(
            &format!("{name}: downloaded, not unzipped yet"),
            "voicy unzips it on its next run",
        ),
        Cached::Missing => report.warn(
            &format!("{name}: not downloaded yet"),
            "voicy downloads it on its first run",
        ),
        Cached::Zipped(Err(message)) => report.problem(message, ""),
    }
    report.all(cached.missing_tools());
    None
}

fn loaded(report: &mut Report, language: Language) -> Option<Arc<Model>> {
    let started = Instant::now();
    match Model::load(language) {
        Ok(model) => {
            let ms = started.elapsed().as_millis();
            report.ok(&format!(
                "{}, loaded in {ms} ms",
                Model::download(language).name
            ));
            Some(model)
        }
        Err(message) => {
            let cache = download::cache();
            report.problem(
                &message,
                &format!(
                    "delete {}: voicy downloads it again on its next run",
                    cache.display()
                ),
            );
            None
        }
    }
}

fn config(report: &mut Report, path: &Path) -> Option<Config> {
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
        plural(config.commands.len(), "command")
    ));
    Some(config)
}

fn tilde(path: &Path) -> String {
    match path.strip_prefix(files::home()) {
        Ok(rest) if !files::home().as_os_str().is_empty() => format!("~/{}", rest.display()),
        _ => path.display().to_string(),
    }
}

fn phrases(report: &mut Report, config: &Config, model: &Arc<Model>) {
    match Recognizer::new(model, &config.phrases()) {
        Ok((_, problems)) => {
            for message in &problems {
                report.warn(message, "");
            }
        }
        Err(message) => report.problem(&message, ""),
    }
}

fn microphone(report: &mut Report) {
    let missing = check::missing(&microphone::TOOLS);
    if !missing.is_empty() {
        report.all(missing);
        return;
    }
    let settings = "check it in the sound settings";
    // From the first frame awaited: opening it takes a while.
    let began = OnceCell::new();
    let stop = || began.get_or_init(Instant::now).elapsed() >= LISTEN_DURATION;
    let mut microphone = match Microphone::open(stop) {
        Ok(microphone) => microphone,
        Err(message) => {
            report.problem(&message, settings);
            return;
        }
    };
    let (mut frames, mut sound) = (0, false);
    let name = microphone.description().to_owned();
    for frame in &mut microphone {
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
            &format!("{name}: no audio in {}s", LISTEN_DURATION.as_secs()),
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
                let mine = super::VERSION;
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
    let voicy = match instance::state() {
        Ok(voicy) => voicy,
        Err(message) => {
            report.problem(&message, "");
            return;
        }
    };
    let runs = voicy != State::NotRunning;
    match service::state() {
        Ok(state) if state == "active" => {}
        Ok(state) if state == "failed" => {
            report.problem("failed", "see why: voicy logs; then voicy restart");
        }
        // A refused service keeps trying, and takes over once the other quits.
        Ok(state) if state == "activating" && runs => report.warn(
            "waiting: another voicy runs",
            "the service takes over once it quits",
        ),
        // Restart=on-failure: a voicy that keeps failing waits here.
        Ok(state) if state == "activating" => {
            report.problem("restarting, after a failure", "see why: voicy logs");
        }
        // A voicy run from a terminal holds its place.
        Ok(state) if runs => report.warn(
            &format!("{state}: another voicy runs"),
            "quit it, then voicy start",
        ),
        Ok(state) => report.warn(&state, "voicy start"),
        Err(message) => report.problem(&message, ""),
    }
    match voicy {
        State::NotRunning => {}
        State::Listening => report.ok(&format!("voicy: {voicy}")),
        State::Paused | State::NotListening => report.warn(&format!("voicy: {voicy}"), ""),
    }
}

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
    fn the_home_directory_is_a_tilde() {
        let config = files::home().join(".config/voicy/config.jsonc");
        assert_eq!(tilde(&config), "~/.config/voicy/config.jsonc");
        assert_eq!(tilde(Path::new("/etc/voicy.jsonc")), "/etc/voicy.jsonc");
    }
}
