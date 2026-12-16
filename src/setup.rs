//! `voicy setup`: run voicy with each desktop session, from a downloaded binary.
//!
//! Copies the binary to ~/.local/bin, and installs a systemd user service
//! started with the graphical session. Nothing needs root.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::sys;

const SERVICE: &str = "voicy.service";

/// The unit; `{bin}` is the binary's path.
fn unit(bin: &Path) -> String {
    format!(
        "[Unit]
Description=voicy: switch apps by voice
PartOf=graphical-session.target
After=graphical-session.target

[Service]
ExecStart={}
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

fn paths() -> Result<Paths, String> {
    let home = PathBuf::from(std::env::var_os("HOME").ok_or("HOME isn't set")?);
    Ok(Paths {
        bin: home.join(".local/bin/voicy"),
        unit: sys::xdg_dir("XDG_CONFIG_HOME", ".config")
            .join("systemd/user")
            .join(SERVICE),
    })
}

/// `voicy setup [--remove] [--yes]`.
#[derive(Debug, Default, PartialEq)]
pub struct Options {
    /// Uninstall instead.
    remove: bool,
    /// Don't ask for confirmation.
    yes: bool,
}

impl Options {
    /// From the arguments after `setup`.
    pub fn parse(args: impl Iterator<Item = String>) -> Result<Self, String> {
        let mut options = Self::default();
        for arg in args {
            match arg.as_str() {
                "--remove" => options.remove = true,
                "--yes" => options.yes = true,
                _ => return Err("usage: voicy setup [--remove] [--yes]".into()),
            }
        }
        Ok(options)
    }
}

/// Installs the service, or removes it, once confirmed (or with `--yes`).
pub fn run(&Options { remove, yes }: &Options) -> Result<(), String> {
    let paths = paths()?;
    if remove && !paths.unit.exists() {
        println!(
            "voicy's service isn't installed: {} is missing.",
            paths.unit.display()
        );
        return Ok(());
    }
    let current = std::env::current_exe().map_err(|e| format!("this binary's path: {e}"))?;
    let copy = !same_file(&current, &paths.bin);
    let plan = if remove {
        format!(
            "voicy setup --remove will:\n\
             - stop voicy and disable its service ({})\n\
             It keeps {} and the config.",
            paths.unit.display(),
            paths.bin.display()
        )
    } else {
        let copied = if copy {
            format!("- copy {} to {}\n", current.display(), paths.bin.display())
        } else {
            String::new()
        };
        format!(
            "voicy setup will:\n{copied}\
             - write {}, a systemd user service started with your desktop session\n\
             - enable it, and start voicy now",
            paths.unit.display()
        )
    };
    println!("{plan}");
    if !yes && !sys::ask("Go on?", false)? {
        println!("Nothing done.");
        return Ok(());
    }

    if remove {
        systemctl(&["disable", "--now", SERVICE])?;
        std::fs::remove_file(&paths.unit).map_err(sys::at(&paths.unit))?;
        systemctl(&["daemon-reload"])?;
        println!(
            "Removed. Delete {} too if you want it gone.",
            paths.bin.display()
        );
        return Ok(());
    }
    if copy {
        install(&current, &paths.bin)?;
    }
    sys::write(&paths.unit, &unit(&paths.bin))?;
    systemctl(&["daemon-reload"])?;
    systemctl(&["enable", SERVICE])?;
    systemctl(&["restart", SERVICE])?;
    println!(
        "voicy is running: look for its icon in the tray.\n\
         If another voicy was already running, quit it: this one then takes over.\n\
         Logs: journalctl --user -u voicy -f\n\
         Undo: voicy setup --remove"
    );
    Ok(())
}

/// Has the service, if it runs, read the config again; returns whether it
/// runs. A unit without `ExecReload` (older voicy) restarts instead.
pub fn reload() -> Result<bool, String> {
    let active = systemctl(&["--quiet", "is-active", SERVICE]).is_ok();
    if active {
        systemctl(&["try-reload-or-restart", SERVICE])?;
    }
    Ok(active)
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// Copies the binary into place, through a temporary file: the old one may
/// be running.
fn install(from: &Path, to: &Path) -> Result<(), String> {
    sys::create_parent(to)?;
    let temp = to.with_extension("new");
    std::fs::copy(from, &temp).map_err(sys::at(to))?;
    std::fs::rename(&temp, to).map_err(sys::at(to))
}

fn systemctl(args: &[&str]) -> Result<(), String> {
    sys::run(Command::new("systemctl").arg("--user").args(args))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_unit_starts_the_binary_with_the_session() {
        let unit = unit(Path::new("/home/me/.local/bin/voicy"));
        assert!(unit.contains("\nExecStart=/home/me/.local/bin/voicy\n"));
        assert!(unit.contains("\nExecReload=kill -HUP $MAINPID\n"));
        assert!(unit.contains("\nWantedBy=graphical-session.target\n"));
        assert!(unit.contains("\nPartOf=graphical-session.target\n"));
    }

    #[test]
    fn options() {
        let parse = |line: &str| Options::parse(line.split_whitespace().map(String::from));
        assert_eq!(parse(""), Ok(Options::default()));
        assert_eq!(
            parse("--yes --remove"),
            Ok(Options {
                remove: true,
                yes: true
            })
        );
        assert!(parse("--force").is_err());
    }

    #[test]
    fn same_file_follows_links() {
        let exe = std::env::current_exe().unwrap();
        assert!(same_file(&exe, &exe));
        assert!(!same_file(&exe, Path::new("/nonexistent/voicy")));
    }
}
