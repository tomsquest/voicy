//! 16 kHz mono frames, from the microphone: `PipeWire`'s pw-record captures it.

use std::fmt::Write as _;
use std::io::{BufRead as _, BufReader, Read};
use std::os::unix::process::CommandExt as _;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::Duration;

use crate::segmenter::{FRAME, FRAME_DURATION, Frame, SAMPLE_RATE};

/// An open microphone.
pub struct Microphone<F> {
    /// None if `PipeWire` didn't link it in time.
    pub source: Option<Source>,
    pub stream: Stream,
    /// It records until they are dropped.
    pub frames: F,
}

/// A `PipeWire` source.
pub struct Source {
    /// Unique: two microphones may share a description.
    pub name: String,
    pub description: String,
}

/// voicy's stream in `PipeWire`, by the name [`microphone`] gives it.
pub struct Stream(String);

impl Stream {
    /// The source it records from now, None if `PipeWire` doesn't link it in
    /// time: not the default one, if the sound settings chose another for voicy.
    pub fn source(&self) -> Option<Source> {
        for _ in 0..40 {
            let source = pw_dump().ok().and_then(|objects| linked(&objects, &self.0));
            if source.is_some() {
                return source;
            }
            thread::sleep(Duration::from_millis(50));
        }
        None
    }

    /// An error if it no longer records from `source`: `PipeWire` moves it when
    /// a microphone comes or goes.
    pub fn still_on(&self, source: &Source) -> Result<(), String> {
        let now = self.source();
        if now.as_ref().is_some_and(|now| now.name == source.name) {
            return Ok(());
        }
        Err(format!(
            "the microphone changed from {} to {}",
            source.description,
            describe(now.as_ref())
        ))
    }
}

/// What to call `source`, for the user.
pub fn describe(source: Option<&Source>) -> &str {
    source.map_or("an unknown microphone", |source| &source.description)
}

/// Opens `microphone`, a `PipeWire` source name, or the default one, asking
/// for blocks of `buffer`. Its frames end once `stop` says so, or with an error
/// if the microphone stops.
pub fn microphone(
    microphone: Option<&str>,
    stop: impl Fn() -> bool,
    buffer: Duration,
) -> Result<Microphone<impl Iterator<Item = Result<Frame, String>>>, String> {
    // Tells this stream from another voicy's, a doctor's next to the service.
    static STREAMS: AtomicU32 = AtomicU32::new(0);
    if let Some(source) = microphone {
        named_soon(source, &stop)?;
    }
    let stream = Stream(format!(
        "voicy-{}-{}",
        std::process::id(),
        STREAMS.fetch_add(1, Ordering::Relaxed)
    ));
    // As the sound settings show it, and remember its microphone.
    let props = format!(
        "{{ application.name = voicy node.name = voicy media.name = voicy \
         voicy.stream = \"{}\" }}",
        stream.0
    );
    // Unbuffered: pw-record's stdio would hand the audio over in 128 ms bursts.
    let mut command = Command::new("stdbuf");
    command
        .args([
            "-o0",
            "pw-record",
            "--raw",
            "--format",
            "s16",
            "--channels",
            "1",
        ])
        .args(["--rate", &SAMPLE_RATE.to_string()])
        .args(["--latency", &format!("{}ms", buffer.as_millis())])
        .args(["-P", &props]);
    if let Some(source) = microphone {
        command.args(["--target", source]);
    }
    command.arg("-");
    let frames = capture(command, stop).map_err(|e| format!("stdbuf: {e}"))?;
    Ok(Microphone {
        source: stream.source(),
        stream,
        frames,
    })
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
        let mut lost = 0;
        while stdout.read_exact(&mut bytes).is_ok() {
            let mut frame = [0; FRAME];
            for (sample, pair) in frame.iter_mut().zip(bytes.as_chunks().0) {
                *sample = i16::from_ne_bytes(*pair);
            }
            // Lost if the reader stalls.
            if tx.try_send(Ok(frame)).is_err() {
                lost += 1;
            } else if lost > 0 {
                let ms = (FRAME_DURATION * lost).as_millis();
                eprintln!("warning: too slow: lost {ms} ms of sound");
                lost = 0;
            }
        }
        let why = last_line.join().ok().flatten();
        let why = why.map_or_default(|why| format!(": {why}"));
        let _ = tx.send(Err(format!("the microphone stopped{why}")));
    });
    Ok(Frames { child, rx, stop })
}

/// [`named`], tried for a few seconds: at login, a source may show up after voicy.
fn named_soon(source: &str, stop: impl Fn() -> bool) -> Result<(), String> {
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

/// Whether there is a `PipeWire` source called `source`; the error lists the
/// others. pw-record would wait for a missing one without a word.
fn named(source: &str) -> Result<(), String> {
    let objects = pw_dump().map_err(|e| format!("microphone {source}: {e}"))?;
    let sources = sources(&objects);
    if sources.iter().any(|other| other.name == source) {
        return Ok(());
    }
    let mut others = String::new();
    for Source { name, description } in &sources {
        let _ = write!(others, "\n  {name} ({description})");
    }
    if others.is_empty() {
        others = " none".into();
    }
    Err(format!("no microphone {source}; there are:{others}"))
}

/// The `PipeWire` sources.
fn sources(objects: &[serde_json::Value]) -> Vec<Source> {
    objects
        .iter()
        // Audio/Source/Virtual too: a noise or echo canceller.
        .filter(|object| {
            object["info"]["props"]["media.class"]
                .as_str()
                .is_some_and(|class| class.starts_with("Audio/Source"))
        })
        .filter_map(source)
        .collect()
}

/// The node `object`, as a source.
fn source(object: &serde_json::Value) -> Option<Source> {
    let props = &object["info"]["props"];
    Some(Source {
        name: props["node.name"].as_str()?.into(),
        description: props["node.description"]
            .as_str()
            .unwrap_or_default()
            .into(),
    })
}

/// The source `stream`, as pw-record's `-P` tagged it, records from.
fn linked(objects: &[serde_json::Value], stream: &str) -> Option<Source> {
    let stream = objects
        .iter()
        .find(|object| object["info"]["props"]["voicy.stream"] == stream)?;
    let link = objects.iter().find(|object| {
        object["type"] == "PipeWire:Interface:Link"
            && object["info"]["input-node-id"] == stream["id"]
    })?;
    let id = &link["info"]["output-node-id"];
    objects
        .iter()
        .find(|object| &object["id"] == id)
        .and_then(source)
}

/// `PipeWire`'s objects.
fn pw_dump() -> Result<Vec<serde_json::Value>, String> {
    let out = Command::new("pw-dump")
        .stderr(Stdio::inherit())
        .output()
        .map_err(|e| format!("pw-dump: {e}"))?;
    if !out.status.success() {
        return Err(format!("pw-dump: {}", out.status));
    }
    serde_json::from_slice(&out.stdout).map_err(|e| format!("pw-dump: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_source_is_the_one_linked_to_the_stream() {
        let node = |id: u32, props: serde_json::Value| serde_json::json!({"id": id, "type": "PipeWire:Interface:Node", "info": {"props": props}});
        let link = |from: u32, to: u32| {
            serde_json::json!({"id": 90 + from, "type": "PipeWire:Interface:Link",
                "info": {"output-node-id": from, "input-node-id": to}})
        };
        let nodes = [
            node(
                1,
                serde_json::json!({"node.name": "laptop", "node.description": "Laptop"}),
            ),
            node(
                2,
                serde_json::json!({"node.name": "earbuds", "node.description": "Earbuds"}),
            ),
            node(
                3,
                serde_json::json!({"node.name": "voicy", "voicy.stream": "voicy-7-0"}),
            ),
            node(
                4,
                serde_json::json!({"node.name": "voicy", "voicy.stream": "voicy-8-0"}),
            ),
        ];
        let source = |links: &[serde_json::Value]| {
            linked(&[&nodes[..], links].concat(), "voicy-7-0").map(|source| source.name)
        };
        assert_eq!(source(&[]), None);
        assert_eq!(source(&[link(1, 4)]), None, "another voicy's");
        assert_eq!(source(&[link(1, 4), link(2, 3)]), Some("earbuds".into()));
    }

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
