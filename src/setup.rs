//! `voicy setup`: run voicy with each desktop session, from a downloaded binary.
//!
//! Copies the binary to ~/.local/bin, and installs a systemd user service
//! started with the graphical session. Nothing needs root.

use std::io::{BufRead as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::Command;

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
    let config =
        std::env::var_os("XDG_CONFIG_HOME").map_or_else(|| home.join(".config"), PathBuf::from);
    Ok(Paths {
        bin: home.join(".local/bin/voicy"),
        unit: config.join("systemd/user").join(SERVICE),
    })
}

/// Installs the service, or removes it, once confirmed (or with `yes`).
pub fn run(remove: bool, yes: bool) -> Result<(), String> {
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
    if !yes && !confirmed()? {
        println!("Nothing done.");
        return Ok(());
    }

    if remove {
        systemctl(&["disable", "--now", SERVICE])?;
        std::fs::remove_file(&paths.unit).map_err(|e| format!("{}: {e}", paths.unit.display()))?;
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
    write(&paths.unit, &unit(&paths.bin))?;
    systemctl(&["daemon-reload"])?;
    systemctl(&["enable", SERVICE])?;
    systemctl(&["restart", SERVICE])?;
    println!(
        "voicy is running: look for the microphone in the tray.\n\
         Logs: journalctl --user -u voicy -f\n\
         Undo: voicy setup --remove"
    );
    Ok(())
}

fn confirmed() -> Result<bool, String> {
    print!("Go on? [y/N] ");
    std::io::stdout().flush().map_err(|e| e.to_string())?;
    let mut answer = String::new();
    std::io::stdin()
        .lock()
        .read_line(&mut answer)
        .map_err(|e| e.to_string())?;
    Ok(matches!(answer.trim(), "y" | "Y" | "yes"))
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
    let error = |e: std::io::Error| format!("{}: {e}", to.display());
    if let Some(dir) = to.parent() {
        std::fs::create_dir_all(dir).map_err(error)?;
    }
    let temp = to.with_extension("new");
    std::fs::copy(from, &temp).map_err(error)?;
    std::fs::rename(&temp, to).map_err(error)
}

fn write(path: &Path, text: &str) -> Result<(), String> {
    let error = |e: std::io::Error| format!("{}: {e}", path.display());
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(error)?;
    }
    std::fs::write(path, text).map_err(error)
}

fn systemctl(args: &[&str]) -> Result<(), String> {
    let status = Command::new("systemctl")
        .arg("--user")
        .args(args)
        .status()
        .map_err(|e| format!("systemctl: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("systemctl --user {} failed", args.join(" ")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_unit_starts_the_binary_with_the_session() {
        let unit = unit(Path::new("/home/me/.local/bin/voicy"));
        assert!(unit.contains("\nExecStart=/home/me/.local/bin/voicy\n"));
        assert!(unit.contains("\nWantedBy=graphical-session.target\n"));
        assert!(unit.contains("\nPartOf=graphical-session.target\n"));
    }

    #[test]
    fn same_file_follows_links() {
        let exe = std::env::current_exe().unwrap();
        assert!(same_file(&exe, &exe));
        assert!(!same_file(&exe, Path::new("/nonexistent/voicy")));
    }
}
