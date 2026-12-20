//! 16 kHz mono frames, from the microphone: `PipeWire`'s pw-record captures it.

use std::fmt::Write as _;
use std::io::{BufRead as _, BufReader, Read};
use std::os::unix::process::CommandExt as _;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::Duration;

use crate::segmenter::{FRAME, Frame, SAMPLE_RATE};

/// An open microphone.
pub struct Microphone<F> {
    /// The device's.
    pub name: String,
    /// It records until they are dropped.
    pub frames: F,
}

/// Opens `microphone`, a `PipeWire` source name, or the default one, asking
/// for blocks of `buffer`. Its frames end once `stop` says so, or with an error
/// if the microphone stops.
pub fn microphone(
    microphone: Option<&str>,
    stop: impl Fn() -> bool,
    buffer: Duration,
) -> Result<Microphone<impl Iterator<Item = Result<Frame, String>>>, String> {
    let name = match microphone {
        None => "default".into(),
        Some(source) => named_soon(source, &stop)?,
    };
    // Unbuffered: pw-record's stdio would hand the audio over in 128 ms bursts.
    let mut command = Command::new("stdbuf");
    command
        .args(["-o0", "pw-record", "--raw", "--format", "s16", "--channels", "1"])
        .args(["--rate", &SAMPLE_RATE.to_string()])
        .args(["--latency", &format!("{}ms", buffer.as_millis())])
        // As the sound settings show it, and remember its microphone.
        .args(["-P", "{ application.name = voicy node.name = voicy media.name = voicy }"]);
    if let Some(source) = microphone {
        command.args(["--target", source]);
    }
    command.arg("-");
    let frames = capture(command, stop).map_err(|e| format!("stdbuf: {e}"))?;
    Ok(Microphone { name, frames })
}

/// The frames of a command that writes 16 kHz mono s16 samples, until `stop`
/// says so, or an error with its last line of stderr once it ends. It runs
/// until they are dropped.
struct Frames<S> {
    child: Child,
    rx: Receiver<Result<Frame, String>>,
    stop: S,
}

impl<S: Fn() -> bool> Iterator for Frames<S> {
    type Item = Result<Frame, String>;

    fn next(&mut self) -> Option<Self::Item> {
        while !(self.stop)() {
            match self.rx.recv_timeout(Duration::from_millis(100)) {
                Ok(frame) => return Some(frame),
                Err(RecvTimeoutError::Disconnected) => return None,
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
        None
    }
}

impl<S> Drop for Frames<S> {
    fn drop(&mut self) {
        match libc::pid_t::try_from(self.child.id()) {
            // SAFETY: killpg only sends a signal, to the group capture made.
            Ok(group) => unsafe {
                libc::killpg(group, libc::SIGKILL);
            },
            Err(_) => {
                let _ = self.child.kill();
            }
        }
        let _ = self.child.wait();
    }
}

fn capture<S: Fn() -> bool>(mut command: Command, stop: S) -> std::io::Result<Frames<S>> {
    let mut child = command
        // A group of its own, killed whole: a stdbuf may fork pw-record.
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let mut stdout = child.stdout.take().expect("piped");
    let stderr = child.stderr.take().expect("piped");
    let (tx, rx) = mpsc::sync_channel(256);
    let last_line = thread::spawn(move || {
        let mut last = None;
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            eprintln!("pw-record: {line}");
            last = Some(line);
        }
        last
    });
    thread::spawn(move || {
        let mut bytes = [0; 2 * FRAME];
        while stdout.read_exact(&mut bytes).is_ok() {
            let mut frame = [0; FRAME];
            for (sample, pair) in frame.iter_mut().zip(bytes.as_chunks().0) {
                *sample = i16::from_ne_bytes(*pair);
            }
            let _ = tx.try_send(Ok(frame)); // drop frames if the reader stalls
        }
        let why = last_line.join().ok().flatten();
        let why = why.map_or_default(|why| format!(": {why}"));
        let _ = tx.send(Err(format!("the microphone stopped{why}")));
    });
    Ok(Frames { child, rx, stop })
}

/// [`named`], tried for a few seconds: at login, a source may show up after voicy.
fn named_soon(source: &str, stop: impl Fn() -> bool) -> Result<String, String> {
    let mut tries = 10;
    loop {
        match named(source) {
            Err(_) if tries > 0 && !stop() => {
                tries -= 1;
                thread::sleep(Duration::from_secs(1));
            }
            found => return found,
        }
    }
}

/// The description of the `PipeWire` source called `source`; the error lists
/// the others. pw-record would wait for a missing one without a word.
fn named(source: &str) -> Result<String, String> {
    let mut sources = sources().map_err(|e| format!("microphone {source}: {e}"))?;
    if let Some(i) = sources.iter().position(|(name, _)| name == source) {
        return Ok(sources.swap_remove(i).1);
    }
    let mut others = String::new();
    for (name, description) in &sources {
        let _ = write!(others, "\n  {name} ({description})");
    }
    if others.is_empty() {
        others = " none".into();
    }
    Err(format!("no microphone {source}; there are:{others}"))
}

/// The `PipeWire` sources, as their names and descriptions.
fn sources() -> Result<Vec<(String, String)>, String> {
    let out = Command::new("pw-dump")
        .stderr(Stdio::inherit())
        .output()
        .map_err(|e| format!("pw-dump: {e}"))?;
    if !out.status.success() {
        return Err(format!("pw-dump: {}", out.status));
    }
    let objects: serde_json::Value =
        serde_json::from_slice(&out.stdout).map_err(|e| format!("pw-dump: {e}"))?;
    Ok(objects
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|object| {
            let props = &object["info"]["props"];
            // Audio/Source/Virtual too: a noise or echo canceller.
            if !props["media.class"].as_str()?.starts_with("Audio/Source") {
                return None;
            }
            let description = props["node.description"].as_str().unwrap_or_default();
            Some((props["node.name"].as_str()?.into(), description.into()))
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sh(script: &str) -> Command {
        let mut command = Command::new("sh");
        command.args(["-c", script]);
        command
    }

    #[test]
    fn frames_come_until_the_microphone_stops() {
        // Two frames and a half, then an error.
        let script = "printf '\\001\\000%.0s' $(seq 640); echo 'no such source' >&2; exit 1";
        let frames: Vec<_> = capture(sh(script), || false).unwrap().collect();
        assert_eq!(frames.len(), 3);
        assert_eq!(frames[0], Ok([1; FRAME]));
        assert_eq!(frames[1], Ok([1; FRAME]));
        assert_eq!(
            frames[2],
            Err("the microphone stopped: no such source".into())
        );
    }

    /// Whether `done` comes true within 2 s.
    fn soon(done: impl Fn() -> bool) -> bool {
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while !done() && std::time::Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        done()
    }

    #[test]
    fn dropping_the_frames_stops_the_recording() {
        let file = std::env::temp_dir().join(format!("voicy-recorder-{}", std::process::id()));
        // A child of its own, as a stdbuf that forks would make.
        let script = format!("cat /dev/zero & echo $! > '{}'; wait", file.display());
        let mut frames = capture(sh(&script), || false).unwrap();
        assert_eq!(frames.next(), Some(Ok([0; FRAME])));
        let pid = || std::fs::read_to_string(&file).unwrap_or_default();
        assert!(soon(|| pid().ends_with('\n')));
        let proc = format!("/proc/{}", pid().trim());
        std::fs::remove_file(&file).unwrap();
        drop(frames);
        // Reaped by init, not by voicy: soon after, not at once.
        assert!(soon(|| !std::path::Path::new(&proc).exists()));
    }

    #[test]
    fn frames_end_once_stopped() {
        let mut frames = capture(sh("exec sleep 60"), || true).unwrap();
        assert_eq!(frames.next(), None);
    }
}
