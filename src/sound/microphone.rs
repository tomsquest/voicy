//! The microphone, through `PipeWire`: its pw-record captures the sound, its pw-dump
//! tells which microphone that is.

use std::io::{BufRead as _, BufReader, Read};
use std::os::unix::process::CommandExt as _;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::Duration;

use crate::sound::{FRAME, FRAME_DURATION, Frame, SAMPLE_RATE};
use crate::sys::{unique_name, warn};

/// The audio comes in blocks this long: a block is only heard once it is whole.
/// 16 ms costs about 1% of one core more than 128 ms.
const LATENCY: &str = "16ms";
/// Between two looks at the microphone in use: each takes 20 ms of CPU.
const WATCH: Duration = Duration::from_secs(3);

/// What it runs, and what `voicy doctor` says when one is missing.
pub const TOOLS: [(&str, &str); 3] = [
    ("pw-record", PIPEWIRE),
    ("pw-dump", PIPEWIRE),
    ("stdbuf", "voicy listens through it: install coreutils"),
];
const PIPEWIRE: &str = "voicy listens with it: install PipeWire's tools";

/// A `PipeWire` source.
#[derive(Debug, Clone)]
pub struct Source {
    /// Unique: two microphones may share a description.
    pub name: String,
    pub description: String,
}

/// The microphone the sound settings give voicy, which records until this is
/// dropped. An iterator of its frames, which end once `stop` says so, or with an
/// error if it stops by itself.
pub struct Microphone<S> {
    frames: Frames<S>,
    /// Tells voicy's stream from another voicy's, a doctor's next to the service.
    stream: String,
    /// None if `PipeWire` didn't link it in time.
    source: Option<Source>,
    /// What the stream records from, every now and then.
    watch: Option<Receiver<Option<Source>>>,
}

impl<S: Fn() -> bool> Iterator for Microphone<S> {
    type Item = Result<Frame, String>;

    fn next(&mut self) -> Option<Self::Item> {
        self.frames.next()
    }
}

impl<S: Fn() -> bool> Microphone<S> {
    pub fn open(stop: S) -> Result<Self, String> {
        let stream = unique_name();
        let frames = capture(pw_record(&stream), stop).map_err(|e| format!("stdbuf: {e}"))?;
        Ok(Self {
            frames,
            source: soon_linked(&stream),
            stream,
            watch: None,
        })
    }

    pub fn source(&self) -> Option<&Source> {
        self.source.as_ref()
    }

    /// What to call it, for the user.
    pub fn description(&self) -> &str {
        describe(self.source())
    }

    /// Tells the user of another microphone, now the [`Self::source`], if there is
    /// one since the last call: `PipeWire` moves voicy's stream when the user puts
    /// earbuds on. From the first call on, it is watched.
    pub fn changed(&mut self) -> Option<String> {
        let watch = self.watch.get_or_insert_with(|| watch(self.stream.clone()));
        let now = watch.try_recv().ok()??;
        if (self.source()).is_some_and(|source| source.name == now.name) {
            return None;
        }
        let change = moved(self.source(), Some(&now));
        self.source = Some(now);
        Some(change)
    }

    /// An error if voicy's stream is on another microphone by now.
    pub fn check_unchanged(&self) -> Result<(), String> {
        let now = soon_linked(&self.stream);
        match (self.source(), &now) {
            (Some(source), Some(now)) if source.name == now.name => Ok(()),
            (source, now) => Err(moved(source, now.as_ref())),
        }
    }
}

fn moved(from: Option<&Source>, to: Option<&Source>) -> String {
    let [from, to] = [from, to].map(describe);
    format!("the microphone changed from {from} to {to}")
}

fn describe(source: Option<&Source>) -> &str {
    source.map_or("an unknown microphone", |source| &source.description)
}

/// Records from the microphone, as `stream`, onto its standard output.
fn pw_record(stream: &str) -> Command {
    // As the sound settings show it, and remember its microphone.
    let props = format!(
        "{{ application.name = voicy node.name = voicy media.name = voicy \
         voicy.stream = \"{stream}\" }}"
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
        .args(["--latency", LATENCY])
        .args(["-P", &props])
        .arg("-");
    command
}

/// The source `stream` records from, None if `PipeWire` doesn't link it in time: not
/// the default one, if the sound settings chose another for voicy.
fn soon_linked(stream: &str) -> Option<Source> {
    for _ in 0..40 {
        let source = linked_now(stream);
        if source.is_some() {
            return source;
        }
        thread::sleep(Duration::from_millis(50));
    }
    None
}

/// Tells the source `stream` records from every now and then, until nobody listens.
fn watch(stream: String) -> Receiver<Option<Source>> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        thread::sleep(WATCH);
        while tx.send(linked_now(&stream)).is_ok() {
            thread::sleep(WATCH);
        }
    });
    rx
}

fn linked_now(stream: &str) -> Option<Source> {
    linked(&pw_dump()?, stream)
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
                warn(format_args!("too slow: lost {ms} ms of sound"));
                lost = 0;
            }
        }
        let why = last_line.join().ok().flatten();
        let why = why.map_or_default(|why| format!(": {why}"));
        let _ = tx.send(Err(format!("the microphone stopped{why}")));
    });
    Ok(Frames { child, rx, stop })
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
fn pw_dump() -> Option<Vec<serde_json::Value>> {
    let out = Command::new("pw-dump")
        .stderr(Stdio::inherit())
        .output()
        .ok()?;
    serde_json::from_slice(&out.stdout).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::TempDir;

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
        let dir = TempDir::new();
        let file = dir.join("pid");
        // A child of its own, as a stdbuf that forks would make.
        let script = format!("cat /dev/zero & echo $! > '{}'; wait", file.display());
        let mut frames = capture(sh(&script), || false).unwrap();
        assert_eq!(frames.next(), Some(Ok([0; FRAME])));
        let pid = || std::fs::read_to_string(&file).unwrap_or_default();
        assert!(soon(|| pid().ends_with('\n')));
        let proc = format!("/proc/{}", pid().trim());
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
