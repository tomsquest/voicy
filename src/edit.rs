//! `voicy config`: opens the config in the user's editor, then checks it.

use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use signal_hook::consts::{SIGINT, SIGQUIT};

use crate::config::Config;
use crate::{setup, sys, vosk};

/// Edits the config, writing the default one first if there is none, until
/// it is right or the user gives up.
pub fn run(path: &Path) -> Result<(), String> {
    Config::create(path)?;
    let Some(editor) = editor() else {
        // xdg-open doesn't wait for the editor: nothing to check yet.
        sys::run(Command::new("xdg-open").arg(path))?;
        println!(
            "Opened {} (set $EDITOR to have it checked once edited).\n\
             voicy reads it when it next listens.",
            path.display()
        );
        return Ok(());
    };
    // Ctrl+C belongs to the editor while it runs, as with git.
    let interruptible = Arc::new(AtomicBool::new(true));
    for signal in [SIGINT, SIGQUIT] {
        signal_hook::flag::register_conditional_default(signal, Arc::clone(&interruptible))
            .map_err(|e| e.to_string())?;
    }
    loop {
        interruptible.store(false, Ordering::SeqCst);
        // $EDITOR may hold arguments: "code --wait".
        let edited = sys::run(
            Command::new("sh")
                .arg("-c")
                .arg(format!("{editor} \"$@\""))
                .arg("sh")
                .arg(path),
        );
        interruptible.store(true, Ordering::SeqCst);
        edited?;
        let Check { problems, broken } = check(path);
        if problems.is_empty() {
            println!("The config is right.");
            break;
        }
        for problem in &problems {
            println!("- {problem}");
        }
        if !sys::ask("Edit it again?", true)? {
            if broken {
                return Err("the config isn't fixed: listening needs it".into());
            }
            break;
        }
    }
    if setup::reload()? {
        println!("voicy's service reads it again now.");
    } else {
        println!(
            "voicy's service isn't running: voicy reads the config when it \
             starts, and at each Listen from the tray icon."
        );
    }
    Ok(())
}

fn editor() -> Option<String> {
    ["VISUAL", "EDITOR"]
        .into_iter()
        .filter_map(std::env::var_os)
        .map(|editor| editor.to_string_lossy().trim().to_owned())
        .find(|editor| !editor.is_empty())
}

struct Check {
    problems: Vec<String>,
    /// voicy won't listen with this config.
    broken: bool,
}

fn check(path: &Path) -> Check {
    let config = match Config::load(path) {
        Ok(config) => config,
        Err(message) => {
            return Check {
                problems: vec![message],
                broken: true,
            };
        }
    };
    // Vosk failing to load (offline, say) isn't the config's fault.
    let problems = match vosk::Vosk::load(config.phrases(), config.listen.gain) {
        Ok((_vosk, left_out)) => left_out,
        Err(message) => vec![format!("phrases not checked: {message}")],
    };
    Check {
        problems,
        broken: false,
    }
}
