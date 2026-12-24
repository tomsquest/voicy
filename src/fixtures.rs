//! What several modules' tests need: the recordings, and a directory and a D-Bus of
//! their own.

use std::io::{BufRead as _, BufReader};
use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use zbus::Connection;
use zbus::connection::Builder;

use crate::config::Config;
use crate::sound::{Frame, recordings};
use crate::sys::unique_name;

/// The config of the phrases said in tests/recordings.
pub fn recordings_config() -> Config {
    Config::parse(include_str!("../tests/recordings/config.jsonc")).unwrap()
}

/// One of tests/recordings.
pub fn samples(name: &str) -> Vec<i16> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/recordings");
    recordings::read(&dir.join(format!("{name}.wav"))).unwrap()
}

/// The same, as the microphone would give it.
pub fn recording(name: &str) -> Vec<Frame> {
    recordings::between_silences(&samples(name))
}

/// An empty directory, removed when this is dropped.
pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new() -> Self {
        let dir = std::env::temp_dir().join(unique_name());
        std::fs::create_dir(&dir).unwrap();
        Self(dir)
    }
}

impl Deref for TempDir {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Never the session's.
pub struct PrivateBus {
    daemon: Child,
    address: String,
}

impl PrivateBus {
    pub fn start() -> Self {
        let mut daemon = Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--print-address"])
            .stdout(Stdio::piped())
            .spawn()
            .expect("dbus-daemon");
        let mut address = String::new();
        BufReader::new(daemon.stdout.take().unwrap())
            .read_line(&mut address)
            .unwrap();
        Self {
            daemon,
            address: address.trim().into(),
        }
    }

    pub fn address(&self) -> &str {
        &self.address
    }

    /// Connects a client, which owns `name` if there is one.
    pub fn connect(&self, name: Option<&str>) -> Connection {
        let client = Builder::address(self.address()).unwrap();
        let client = match name {
            Some(name) => client.name(name).unwrap(),
            None => client,
        };
        zbus::block_on(client.build()).unwrap()
    }
}

impl Drop for PrivateBus {
    fn drop(&mut self) {
        let _ = self.daemon.kill();
        let _ = self.daemon.wait();
    }
}
