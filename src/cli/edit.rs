//! `voicy config edit` and `check`: opens the config in the user's editor, and
//! checks it.

use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use signal_hook::consts::{SIGINT, SIGQUIT};

use super::{service, terminal};
use crate::config::Config;
use crate::speech::{Model, Recognizer};
use crate::sys::child;

/// Edits the config, writing the default one first if there is none, until
/// it is right or the user gives up.
pub fn edit(path: &Path) -> Result<(), String> {
    Config::create(path)?;
    let Some(editor) = editor() else {
        // xdg-open doesn't wait for the editor: nothing to check yet.
        child::run(Command::new("xdg-open").arg(path))?;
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
        let edited = child::run(
            Command::new("sh")
                .arg("-c")
                .arg(format!("{editor} \"$@\""))
                .arg("sh")
                .arg(path),
        );
        interruptible.store(true, Ordering::SeqCst);
        edited?;
        let Check { problems, broken } = Check::of(path);
        if problems.is_empty() {
            println!("The config is right.");
            break;
        }
        for problem in &problems {
            println!("- {problem}");
        }
        if !terminal::ask("Edit it again?", true)? {
            if broken {
                return Err("the config isn't fixed: listening needs it".into());
            }
            break;
        }
    }
    service::reload()
}

/// Checks the config, without the editor.
pub fn check(path: &Path) -> Result<(), String> {
    let problems = Check::of(path).problems;
    if problems.is_empty() {
        println!("The config is right.");
        return Ok(());
    }
    Err(format!("checking the config:\n- {}", problems.join("\n- ")))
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

impl Check {
    fn of(path: &Path) -> Self {
        let config = match Config::load(path) {
            Ok(config) => config,
            Err(message) => {
                return Self {
                    problems: vec![message],
                    broken: true,
                };
            }
        };
        // The model failing to load (offline, say) isn't the config's fault.
        let loaded = Model::load().and_then(|model| Recognizer::new(&model, &config.phrases()));
        let problems = match loaded {
            Ok((_, problems)) => problems,
            Err(message) => vec![format!("phrases not checked: {message}")],
        };
        Self {
            problems,
            broken: false,
        }
    }
}
