//! The networks voicy listens with, fetched into ~/.cache/voicy on first use. Each is
//! a [`Download`], described by the module that runs it.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::sys::check::{self, Finding};
use crate::sys::{child, files};

/// A zip, which holds a directory called `name`.
pub struct Download {
    pub name: &'static str,
    /// The zip's name: `name`, then this.
    pub extension: &'static str,
    /// The zip's URL, less its name.
    pub site: &'static str,
    /// The sites publish none: these are of the zips as first downloaded.
    pub sha256: &'static str,
}

/// voicy's release that keeps a copy of each, for when a site fails.
const BACKUP: &str = "models-2026-12";

pub fn cache() -> PathBuf {
    files::xdg_dir("XDG_CACHE_HOME", ".cache").join("voicy")
}

/// What the cache holds of a download.
pub enum Cached {
    Ready,
    /// Only the zip, right or not.
    Zipped(Result<(), String>),
    Missing,
}

impl Cached {
    /// The tools that aren't installed, of those that making it ready takes.
    pub fn missing_tools(&self) -> Vec<Finding> {
        let tools = [
            ("curl", "voicy downloads it with it: install curl"),
            ("sha256sum", "voicy checks it with it: install coreutils"),
            ("unzip", "voicy unzips it with it: install unzip"),
        ];
        check::missing(match self {
            Self::Ready => &[],
            Self::Zipped(Ok(())) => &tools[1..],
            Self::Zipped(Err(_)) | Self::Missing => &tools,
        })
    }
}

impl Download {
    /// What the cache holds of it.
    pub fn cached(&self) -> Cached {
        let zip = cache().join(self.zip());
        if cache().join(self.name).exists() {
            Cached::Ready
        } else if zip.exists() {
            Cached::Zipped(check_sha256(&zip, self.sha256).flatten())
        } else {
            Cached::Missing
        }
    }

    /// Its directory in the cache: downloaded, checked and unzipped, if missing. It
    /// appears whole or not at all: an interrupted unzip is redone on the next
    /// run. A zip that fails the check stays, so that the next run doesn't download
    /// it again from the same site: the service restarts on failure.
    pub fn fetched(&self) -> Result<PathBuf, String> {
        let cache = &cache();
        let name = self.name;
        let dir = cache.join(name);
        if dir.exists() {
            return Ok(dir);
        }
        std::fs::create_dir_all(cache).map_err(files::at(cache))?;
        // Threads and processes loading at once (`voicy learn`, the tests) fetch it once.
        let lock = cache.join(format!("{name}.lock"));
        let lock = std::fs::File::create(&lock)
            .and_then(|file| file.lock().map(|()| file))
            .map_err(files::at(&lock))?;
        if dir.exists() {
            return Ok(dir);
        }
        let zip = cache.join(self.zip());
        if !zip.exists() {
            fetch(&zip, self.sha256, self.sources())?;
        } else if let Err(wrong) = check_sha256(&zip, self.sha256)? {
            let backups = self.sources().into_iter().skip(1);
            fetch(&zip, self.sha256, backups).map_err(|e| format!("{wrong}; {e}"))?;
        }
        let unzipped = cache.join(format!("{name}.unzipped"));
        let _ = std::fs::remove_dir_all(&unzipped);
        child::run(
            Command::new("unzip")
                .arg("-qo")
                .arg(&zip)
                .arg("-d")
                .arg(&unzipped),
        )?;
        std::fs::rename(unzipped.join(name), &dir).map_err(files::at(&dir))?;
        let _ = std::fs::remove_dir_all(&unzipped);
        let _ = std::fs::remove_file(&zip);
        drop(lock);
        Ok(dir)
    }

    fn zip(&self) -> String {
        format!("{}.{}", self.name, self.extension)
    }

    /// Commands that print the zip: from its site, then from the backups.
    fn sources(&self) -> [Command; 3] {
        let zip = self.zip();
        let curl = |site: &str| {
            let mut curl = Command::new("curl");
            curl.args(["-fsSL", "--connect-timeout", "10", "--speed-time", "30"]);
            curl.arg(format!("{site}/{zip}"));
            curl
        };
        // While the repository is private, only an authenticated gh reads its
        // releases. Not by `gh release`: it needs GraphQL, which Claude Code's
        // cloud sessions refuse. To delete once the repository is public.
        let mut gh = Command::new("sh");
        gh.arg("-c").arg(format!(
            "releases=repos/tomsquest/voicy/releases
            id=$(gh api $releases/tags/{BACKUP} --jq '.assets[] | select(.name == \"{zip}\").id') &&
            gh api $releases/assets/$id -H 'Accept: application/octet-stream'"
        ));
        [
            curl(self.site),
            curl(&format!(
                "https://github.com/tomsquest/voicy/releases/download/{BACKUP}"
            )),
            gh,
        ]
    }
}

/// Writes to `zip` what the first of `sources` with the right zip prints.
fn fetch(
    zip: &Path,
    sha256: &str,
    sources: impl IntoIterator<Item = Command>,
) -> Result<(), String> {
    // Whole downloads only: a partial one would fail every run.
    let part = zip.with_extension("zip.part");
    let mut errors = vec![];
    for mut source in sources {
        // Shown to the user: the log has the whole command.
        let program = source.get_program().display().to_string();
        eprintln!("downloading {}: {source:?}", zip.display());
        let printed = std::fs::File::create(&part)
            .map_err(files::at(&part))
            .and_then(|file| child::wait(source.stdout(file)))
            .and_then(|()| std::fs::rename(&part, zip).map_err(files::at(zip)));
        let checked = match printed {
            Ok(()) => check_sha256(zip, sha256)?,
            failed => failed,
        };
        match checked {
            Ok(()) => return Ok(()),
            Err(e) => errors.push(format!("{program}: {e}")),
        }
    }
    Err(format!("no download worked: {}", errors.join("; ")))
}

/// Whether the file is the one expected; the outer error when it can't be told:
/// downloading it again wouldn't help.
fn check_sha256(file: &Path, expected: &str) -> Result<Result<(), String>, String> {
    // On stdin: given a path with a \ or a newline, sha256sum escapes its line.
    let out = Command::new("sha256sum")
        .stdin(std::fs::File::open(file).map_err(files::at(file))?)
        .stderr(Stdio::inherit())
        .output()
        .map_err(|e| format!("sha256sum: {e}"))?;
    if !out.status.success() {
        return Err(files::at(file)(format!("sha256sum: {}", out.status)));
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let actual = stdout.split_whitespace().next().unwrap_or_default();
    Ok(if actual == expected {
        Ok(())
    } else {
        Err(files::at(file)(format!(
            "sha256 {actual}, expected {expected}: delete it to download it again"
        )))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::TempDir;

    /// The sha256 of "abc".
    const ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

    #[test]
    fn a_zip_comes_from_the_first_source_that_has_it() {
        let dir = TempDir::new();
        let zip = dir.join("model.zip");
        let fetch = |scripts: &[&str]| {
            let sources = scripts.iter().map(|script| {
                let mut sh = Command::new("sh");
                sh.args(["-c", script]);
                sh
            });
            fetch(&zip, ABC, sources)
        };
        let (fails, wrong, right) = ("printf ab; exit 1", "printf parked", "printf abc");

        assert!(fetch(&[fails]).is_err());
        assert!(!zip.exists(), "no partial zip");
        assert_eq!(fetch(&[fails, wrong, right, wrong]), Ok(()));
        assert_eq!(std::fs::read_to_string(&zip).unwrap(), "abc");
        let error = fetch(&[wrong, fails]).unwrap_err();
        assert!(error.contains("expected"), "{error}");
        assert!(error.contains("exit status: 1"), "{error}");
    }

    #[test]
    fn a_download_is_checked_against_its_sha256() {
        let dir = TempDir::new();
        let file = dir.join("model.zip");
        std::fs::write(&file, "abc").unwrap();
        assert_eq!(check_sha256(&file, ABC), Ok(Ok(())));
        assert!(check_sha256(&file, &"0".repeat(64)).unwrap().is_err());
        std::fs::remove_file(&file).unwrap();
        assert!(check_sha256(&file, ABC).is_err(), "it can't be told");
    }
}
