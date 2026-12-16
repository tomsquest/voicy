//! Whether the user stopped voicy, kept from one run to the next.

use std::io::ErrorKind;
use std::path::PathBuf;

use crate::sys;

/// A file that exists while voicy is stopped.
pub struct Stopped(PathBuf);

impl Stopped {
    pub fn file() -> Self {
        Self(sys::xdg_dir("XDG_STATE_HOME", ".local/state").join("voicy/stopped"))
    }

    pub fn get(&self) -> Result<bool, String> {
        self.0.try_exists().map_err(sys::at(&self.0))
    }

    pub fn set(&self, stopped: bool) -> Result<(), String> {
        if stopped {
            return sys::write(&self.0, "");
        }
        match std::fs::remove_file(&self.0) {
            Err(e) if e.kind() != ErrorKind::NotFound => Err(sys::at(&self.0)(e)),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remembers_the_last_choice() {
        let dir = std::env::temp_dir().join(format!("voicy-stopped-{}", std::process::id()));
        let stopped = || Stopped(dir.join("voicy/stopped"));
        assert_eq!(stopped().get(), Ok(false));
        assert_eq!(stopped().set(false), Ok(()));
        for choice in [true, true, false, false] {
            assert_eq!(stopped().set(choice), Ok(()));
            assert_eq!(stopped().get(), Ok(choice));
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn failures_are_errors() {
        // A file where a directory should be.
        let stopped = Stopped("/dev/null/stopped".into());
        assert!(stopped.get().is_err());
        assert!(stopped.set(true).is_err());
        assert!(stopped.set(false).is_err());
    }
}
