//! voicy: listens all the time, and does what each command asks for.
//!
//! The way of a command, from the microphone to the desktop. Each module only uses
//! those under it, which a test here checks:
//!
//! ```text
//! cli                  what the user runs from a terminal
//! daemon               `voicy run`: listens and obeys, until told to stop
//! hearing | desktop    from sound to commands | does them, and shows them
//! speech | voice       which phrase it is | whose voice it is
//! sound                the microphone, and recordings
//! config, log          the user's commands and settings, what voicy tells them
//! download, math, sys  what any program could use
//! ```

mod cli;
mod config;
mod daemon;
mod desktop;
mod download;
#[cfg(test)]
mod fixtures;
mod hearing;
mod log;
mod math;
mod sound;
mod speech;
mod sys;
mod voice;

fn main() {
    let mode = cli::parse(std::env::args().skip(1)).unwrap_or_else(|message| {
        eprintln!("{message}");
        std::process::exit(2);
    });
    if let Err(message) = cli::run(mode) {
        eprintln!("voicy: {message}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    /// Each module, and those it may use.
    const LAYERS: [(&str, &[&str]); 12] = [
        ("sys", &[]),
        ("math", &[]),
        ("download", &["sys"]),
        ("config", &["sys"]),
        ("log", &["config", "sys"]),
        ("sound", &["sys"]),
        ("speech", &["download", "math", "sys"]),
        ("voice", &["download", "math", "sound", "sys"]),
        (
            "hearing",
            &["config", "math", "sound", "speech", "sys", "voice"],
        ),
        ("desktop", &["config", "log", "sys"]),
        (
            "daemon",
            &[
                "config", "desktop", "hearing", "log", "sound", "speech", "sys", "voice",
            ],
        ),
        (
            "cli",
            &[
                "config", "daemon", "desktop", "download", "hearing", "sound", "speech", "sys",
                "voice",
            ],
        ),
    ];

    /// The files of a module: `<module>.rs`, or its directory's.
    fn files(module: &str) -> Vec<PathBuf> {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        match std::fs::read_dir(src.join(module)) {
            Ok(dir) => dir.map(|entry| entry.unwrap().path()).collect(),
            Err(_) => vec![src.join(format!("{module}.rs"))],
        }
    }

    #[test]
    fn modules_only_use_those_under_them() {
        for (module, allowed) in LAYERS {
            for file in files(module) {
                let Some("rs") = file.extension().and_then(|extension| extension.to_str()) else {
                    continue;
                };
                let text = std::fs::read_to_string(&file).unwrap();
                let code = text.split("#[cfg(test)]\nmod tests").next().unwrap();
                for used in code.split("crate::").skip(1) {
                    let end = used.find(|c: char| !c.is_alphanumeric() && c != '_');
                    let used = &used[..end.unwrap_or(used.len())];
                    assert!(
                        used == module || allowed.contains(&used),
                        "{} uses {used}",
                        file.display()
                    );
                }
            }
        }
    }
}
