//! Does what a command asks for, away from the listening thread: an action may
//! take long, and voicy goes on listening.

use std::process;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::config::{Action, Command, Config};
use crate::desktop::alerts::Alerts;
use crate::desktop::browser::Browser;
use crate::desktop::keyboard::Keyboard;
use crate::desktop::switcher::Switcher;
use crate::log;
use crate::sys::time::Steps;
use crate::sys::{child, warn};

/// When dropped, the actions not started yet are.
pub struct Actor(Arc<Tools>);

struct Tools {
    commands: Vec<Command>,
    switcher: Switcher,
    browser: Browser,
    /// Plugged in only when a command presses keys.
    keyboard: Option<Keyboard>,
    /// voicy no longer listens.
    stopped: AtomicBool,
    alerts: Alerts,
}

/// Why a command's actions aren't all done.
enum Unfinished<'a> {
    /// voicy stopped listening before this one.
    Stopped(&'a Action),
    Failed(&'a Action, String),
}

impl Drop for Actor {
    fn drop(&mut self) {
        self.0.stopped.store(true, Ordering::Relaxed);
    }
}

impl Actor {
    pub fn new(config: &Config, switcher: Switcher, browser: Browser, alerts: Alerts) -> Self {
        let presses = config.any_action(|action| matches!(action, Action::Keys(_)));
        let keyboard = presses
            .then(Keyboard::new)
            .and_then(|keyboard| keyboard.inspect_err(|message| warn(message)).ok());
        Self(Arc::new(Tools {
            commands: config.commands.clone(),
            switcher,
            browser,
            keyboard,
            stopped: AtomicBool::new(false),
            alerts,
        }))
    }

    /// Starts command `i`'s actions, on a thread of their own: one that never
    /// ends doesn't hold back the next command. Logs what they took.
    pub fn start(&self, i: usize) {
        let tools = Arc::clone(&self.0);
        std::thread::spawn(move || {
            let command = &tools.commands[i];
            let mut steps = Steps::default();
            let done = tools.act(&command.actions, &mut steps);
            match done {
                Ok(()) => {
                    let text = format!("{} | {}", command.what_it_does(), steps.measures("took"));
                    log::say(&log::about("done", command, text));
                }
                Err(Unfinished::Stopped(action)) => {
                    log::say(&log::about(
                        "stopped",
                        command,
                        format_args!("before: {action}"),
                    ));
                }
                Err(Unfinished::Failed(action, why)) => {
                    log::say(&log::about("failed", command, format_args!("at: {action}")));
                    tools.alerts.failed(&action.to_string(), &why);
                }
            }
        });
    }
}

impl Tools {
    fn act<'a>(&self, actions: &'a [Action], steps: &mut Steps) -> Result<(), Unfinished<'a>> {
        for (n, action) in actions.iter().enumerate() {
            if self.stopped.load(Ordering::Relaxed) {
                return Err(Unfinished::Stopped(action));
            }
            let last = n + 1 == actions.len();
            steps
                .time(action.name(), || self.one(action, last))
                .map_err(|why| Unfinished::Failed(action, why))?;
        }
        Ok(())
    }

    /// Does one action; waits for its end, unless it is the last.
    fn one(&self, action: &Action, last: bool) -> Result<(), String> {
        match action {
            Action::Switch(app) => {
                self.switcher.switch(app)?;
                if last {
                    return Ok(());
                }
                self.switcher.wait_for_front(app)
            }
            Action::Open(url) => {
                self.browser.open(url, &self.switcher, &self.alerts)?;
                match &self.browser.id {
                    Some(browser) if !last => self.switcher.wait_for_front(browser),
                    _ => Ok(()),
                }
            }
            Action::Run(command) if last => child::spawn(
                &mut shell(command),
                self.alerts.on_failure(action.to_string()),
            ),
            Action::Run(command) => child::wait(&mut shell(command)),
            Action::Keys(chord) => {
                let keyboard = self.keyboard.as_ref().ok_or("no virtual keyboard")?;
                keyboard.press(chord)
            }
        }
    }
}

/// In a systemd scope of its own: what it starts outlives voicy's service.
fn shell(command: &str) -> process::Command {
    let mut shell = process::Command::new("systemd-run");
    shell
        .args(["--user", "--scope", "--quiet", "--collect"])
        // sh's $ are its own.
        .args(["--expand-environment=no", "--"])
        .args(["sh", "-c", command]);
    child::detach(&mut shell);
    shell
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shell_command_keeps_its_dollars() {
        let shell = shell("x=5; echo ${x}a $$");
        let args: Vec<_> = shell.get_args().collect();
        assert!(args.contains(&"--expand-environment=no".as_ref()));
        assert_eq!(args.last(), Some(&"x=5; echo ${x}a $$".as_ref()));
    }
}
