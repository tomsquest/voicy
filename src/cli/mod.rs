//! What the user runs from a terminal.

mod add;
mod args;
mod doctor;
mod edit;
mod learn;
mod replay;
mod service;
mod terminal;

use std::path::Path;

use crate::config::Config;
use crate::daemon;
use crate::sys::files;
pub use args::{Mode, parse};

/// What `voicy version` prints.
const VERSION: &str = concat!("voicy ", env!("CARGO_PKG_VERSION"));

/// Does what the command line asks for.
pub fn run(mode: Mode) -> Result<(), String> {
    let config = Config::default_path();
    match mode {
        Mode::Help(topic) => terminal::print(&topic.help()),
        Mode::Version => {
            println!("{VERSION}");
            Ok(())
        }
        Mode::Run => daemon::run(&config),
        Mode::Install { yes } => service::install(yes),
        Mode::Uninstall { yes } => service::uninstall(yes),
        Mode::Start => service::start(),
        Mode::Stop => service::stop(),
        Mode::Restart => service::restart(),
        Mode::Status => service::status(&config),
        Mode::Doctor => doctor::run(&config),
        Mode::Logs => service::logs(),
        Mode::ConfigPath => {
            println!("{}", config.display());
            Ok(())
        }
        Mode::ConfigShow => show_config(&config),
        Mode::ConfigEdit => edit::edit(&config),
        Mode::ConfigCheck => edit::check(&config),
        Mode::List => Config::load(&config).and_then(|config| terminal::print(&config.list())),
        Mode::Add(phrase) => add::run(&config, phrase.as_deref()),
        Mode::Learn(dir) => learn::run(&config, dir),
        Mode::Replay(dir) => replay::run(&config, &dir),
    }
}

/// The file as it is, even wrong.
fn show_config(path: &Path) -> Result<(), String> {
    Config::create(path)?;
    terminal::print(&files::read(path)?)
}
