//! What `voicy doctor` tells of a part of voicy: each one knows what it needs, and
//! checks it itself.

use std::ffi::CString;
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Ok,
    /// voicy works, but not all of it.
    Warning,
    Problem,
}

#[derive(Debug)]
pub struct Finding {
    pub level: Level,
    pub what: String,
    /// What to do about it; empty if nothing.
    pub fix: String,
}

pub fn ok(what: impl Into<String>) -> Finding {
    finding(Level::Ok, what, "")
}

pub fn warning(what: impl Into<String>, fix: impl Into<String>) -> Finding {
    finding(Level::Warning, what, fix)
}

pub fn problem(what: impl Into<String>, fix: impl Into<String>) -> Finding {
    finding(Level::Problem, what, fix)
}

fn finding(level: Level, what: impl Into<String>, fix: impl Into<String>) -> Finding {
    Finding {
        level,
        what: what.into(),
        fix: fix.into(),
    }
}

/// A problem for each of these tools that isn't installed, with its fix.
pub fn missing(tools: &[(&str, &str)]) -> Vec<Finding> {
    (tools.iter())
        .filter(|(name, _)| !on_path(name))
        .map(|(name, fix)| problem(format!("{name} isn't installed"), *fix))
        .collect()
}

/// Whether this user can run `name`, from the PATH.
pub fn on_path(name: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|path| std::env::split_paths(&path).any(|dir| runnable(&dir.join(name))))
}

/// Whether this user, as the kernel sees it, may run `file`: its own bits and
/// ACLs, not anyone's execute bit.
fn runnable(file: &Path) -> bool {
    file.is_file()
        && CString::new(file.as_os_str().as_bytes()).is_ok_and(|file| {
            // SAFETY: faccessat only reads the path, a valid C string.
            unsafe {
                libc::faccessat(libc::AT_FDCWD, file.as_ptr(), libc::X_OK, libc::AT_EACCESS) == 0
            }
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::TempDir;

    #[test]
    fn only_the_tools_missing_are_problems() {
        let found = missing(&[("sh", ""), ("voicy-no-such-tool", "install it")]);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].level, Level::Problem);
        assert_eq!(found[0].what, "voicy-no-such-tool isn't installed");
        assert_eq!(found[0].fix, "install it");
    }

    #[test]
    fn only_what_this_user_may_run_is_runnable() {
        use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
        let dir = TempDir::new();
        let file = dir.join("tool");
        std::fs::write(&file, "#!/bin/sh\n").unwrap();
        let mode = |mode| std::fs::set_permissions(&file, std::fs::Permissions::from_mode(mode));
        mode(0o755).unwrap();
        assert!(runnable(&file));
        // Others may run it, not its owner; but root, as in a cloud session, may.
        mode(0o655).unwrap();
        let root = file.metadata().unwrap().uid() == 0;
        assert_eq!(runnable(&file), root);
        assert!(!runnable(&dir), "a directory");
    }
}
