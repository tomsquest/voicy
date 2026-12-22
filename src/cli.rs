//! The command line: what it asks for, and its help.

use std::path::PathBuf;

use crate::config::Config;

const CONFIG_USAGE: &str = "  config path           print its path
  config show           print it
  config edit           edit it in $VISUAL or $EDITOR, check it, and have the
                        service read it again
  config check          check it";

const COMMAND_USAGE: &str = "  command list          list your phrases, and what they do
  command add [phrase]  ask for a new command, find words the model knows for
                        its phrase, and write it into the config";

fn all() -> String {
    format!(
        "\
usage: voicy <command>

Listens to the microphone, and does what each command asks for, on KDE Plasma 6:
\"kit terminal\" switches to Konsole. A command may also open a web page, run a
shell command, or press keys.

  run                   listen from this terminal, until Ctrl+C

The service, which listens in the background:
  install [--yes]       copy voicy to ~/.local/bin, and have the service run it
                        with each desktop session; voicy's Debian package
                        needs it only to replace such a copy
  uninstall [--yes]     remove the service
  start, stop, restart  control the service; to only pause voicy, use its tray
                        icon
  status                say whether voicy runs
  doctor                check what voicy needs, and say how to fix what's wrong
  logs                  follow the service's log

The config, written on first run:
{CONFIG_USAGE}

The commands you can say:
{COMMAND_USAGE}

Your voice and microphone:
  learn [folder]        record you saying each phrase, then talking: learn your
                        voice on this microphone, the only one voicy then
                        obeys, and suggest the min_confidence that hears you
                        best; on a folder of recordings, only suggest
  replay <folder>       play a folder of recordings to voicy, with no action,
                        and count its mistakes

  version               print voicy's version
  help                  print this help
"
    )
}

/// What a help is about: all, or one group of commands.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Topic {
    All,
    Config,
    Command,
}

impl Topic {
    fn of(word: &str) -> Self {
        match word {
            "config" => Self::Config,
            "command" => Self::Command,
            _ => Self::All,
        }
    }

    pub fn help(self) -> String {
        match self {
            Self::All => all(),
            Self::Config => format!(
                "usage: voicy config <command>\n\n{CONFIG_USAGE}\n\nThe config is {}\n",
                Config::default_path().display()
            ),
            Self::Command => format!("usage: voicy command <command>\n\n{COMMAND_USAGE}\n"),
        }
    }
}

/// What the command line asks for.
#[derive(Debug, PartialEq)]
pub enum Mode {
    Help(Topic),
    Version,
    Run,
    Install { yes: bool },
    Uninstall { yes: bool },
    Start,
    Stop,
    Restart,
    Status,
    Doctor,
    Logs,
    ConfigPath,
    ConfigShow,
    ConfigEdit,
    ConfigCheck,
    List,
    Add(Option<String>),
    Learn(Option<PathBuf>),
    Replay(PathBuf),
}

pub fn parse(args: impl Iterator<Item = String>) -> Result<Mode, String> {
    let args: Vec<String> = args.collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let topic = Topic::of(args.first().copied().unwrap_or_default());
    if args.iter().any(|&arg| arg == "-h" || arg == "--help") {
        return Ok(Mode::Help(topic));
    }
    match args.as_slice() {
        [] | ["help" | "config" | "command"] => Ok(Mode::Help(topic)),
        ["help", group] if Topic::of(group) != Topic::All => Ok(Mode::Help(Topic::of(group))),
        ["version" | "-V" | "--version"] => Ok(Mode::Version),
        ["run"] => Ok(Mode::Run),
        ["install"] | ["install", "--yes"] => Ok(Mode::Install {
            yes: args.len() == 2,
        }),
        ["uninstall"] | ["uninstall", "--yes"] => Ok(Mode::Uninstall {
            yes: args.len() == 2,
        }),
        ["start"] => Ok(Mode::Start),
        ["stop"] => Ok(Mode::Stop),
        ["restart"] => Ok(Mode::Restart),
        ["status"] => Ok(Mode::Status),
        ["doctor"] => Ok(Mode::Doctor),
        ["logs"] => Ok(Mode::Logs),
        ["config", "path"] => Ok(Mode::ConfigPath),
        ["config", "show"] => Ok(Mode::ConfigShow),
        ["config", "edit"] => Ok(Mode::ConfigEdit),
        ["config", "check"] => Ok(Mode::ConfigCheck),
        ["command", "list"] => Ok(Mode::List),
        ["command", "add", phrase @ ..] if phrase.iter().all(|word| !word.starts_with('-')) => {
            let phrase = (!phrase.is_empty()).then(|| phrase.join(" "));
            Ok(Mode::Add(phrase))
        }
        ["learn"] => Ok(Mode::Learn(None)),
        ["learn", dir] if !dir.starts_with('-') => Ok(Mode::Learn(Some(dir.into()))),
        ["replay", dir] if !dir.starts_with('-') => Ok(Mode::Replay(dir.into())),
        ["replay"] => Err("usage: voicy replay <folder>".into()),
        _ => {
            let help = match topic {
                Topic::All => "voicy help",
                Topic::Config => "voicy config",
                Topic::Command => "voicy command",
            };
            let line = args.join(" ");
            Err(format!("voicy: unknown command: {line}\nSee `{help}`."))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mode(line: &str) -> Result<Mode, String> {
        parse(line.split_whitespace().map(String::from))
    }

    #[test]
    fn modes() {
        assert_eq!(mode(""), Ok(Mode::Help(Topic::All)));
        assert_eq!(mode("help"), Ok(Mode::Help(Topic::All)));
        assert_eq!(mode("-h"), Ok(Mode::Help(Topic::All)));
        assert_eq!(mode("install --help"), Ok(Mode::Help(Topic::All)));
        assert_eq!(mode("help config"), Ok(Mode::Help(Topic::Config)));
        assert_eq!(mode("version"), Ok(Mode::Version));
        assert_eq!(mode("--version"), Ok(Mode::Version));
        assert_eq!(mode("run"), Ok(Mode::Run));
        assert_eq!(mode("install"), Ok(Mode::Install { yes: false }));
        assert_eq!(mode("uninstall --yes"), Ok(Mode::Uninstall { yes: true }));
        assert_eq!(mode("doctor"), Ok(Mode::Doctor));
        assert_eq!(mode("config"), Ok(Mode::Help(Topic::Config)));
        assert_eq!(mode("config edit --help"), Ok(Mode::Help(Topic::Config)));
        assert_eq!(mode("config path"), Ok(Mode::ConfigPath));
        assert_eq!(mode("command"), Ok(Mode::Help(Topic::Command)));
        assert_eq!(mode("config edit"), Ok(Mode::ConfigEdit));
        assert_eq!(mode("command list"), Ok(Mode::List));
        assert_eq!(mode("command add"), Ok(Mode::Add(None)));
        let phrase = Some("go dictate".into());
        assert_eq!(mode("command add go dictate"), Ok(Mode::Add(phrase)));
        assert_eq!(mode("learn"), Ok(Mode::Learn(None)));
        assert_eq!(mode("learn a"), Ok(Mode::Learn(Some("a".into()))));
        assert_eq!(mode("replay a"), Ok(Mode::Replay("a".into())));
    }

    #[test]
    fn bad_arguments_are_refused() {
        for line in [
            "--loud",
            "a.wav",
            "install --loud",
            "config loud",
            "help loud",
            "start now",
            "command loud",
            "command add --loud",
            "learn --loud",
            "replay",
            "--version x",
            "--no-tray",
        ] {
            assert!(mode(line).is_err(), "{line}");
        }
    }
}
