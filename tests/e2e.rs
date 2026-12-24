//! From the user's voice to the desktop: the real `voicy run`, with their
//! config and the voice it learnt, hears their recordings as its microphone.
//! Only the edges are fake: `pw-record`, and `KWin` and Plasma, on a D-Bus of
//! the test's own, which tell what voicy asked them for.
//!
//! All it needs is in `tests/e2e`: nothing of the machine's own voicy matters.
//! `just profile` shows where the time goes.

#![allow(
    clippy::used_underscore_binding,
    reason = "zbus uses the arguments of the methods it serves"
)]

use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::{BufRead as _, BufReader, ErrorKind, Read, Write as _};
use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::Value;

/// The microphone's blocks, in samples: 16 ms of 16 kHz mono.
const BLOCK: usize = 256;
const BLOCK_TIME: Duration = Duration::from_millis(16);
/// Blocks of silence after a recording: they end its last speech. A second.
const SILENCE: usize = 63;
/// How long voicy sleeps once it is done with what it heard, its actions
/// included.
const DONE: Duration = Duration::from_millis(50);

/// How fast a sound plays.
#[derive(Clone, Copy, PartialEq)]
enum Pace {
    /// As fast as voicy takes it: it counts its time in samples.
    Fast,
    /// As it was recorded.
    Live,
}

/// Of the 36 commands said, some softly or fast, how many voicy misses, and
/// takes for another: "go code" for "go claude". No more is allowed; if fewer,
/// lower them. Nothing else may have it act. Two of the missed are the user's
/// voice, taken for another's.
const MISSED: usize = 3;
const TAKEN_FOR_ANOTHER: usize = 1;
/// But the talk, once each: its "Gros code" and "Quitte à fermer la fenêtre"
/// sound just like these.
const SOUND_ALIKE: [&str; 2] = ["go-code", "kit-ferme-la-fenêtre"];

#[test]
fn the_desktop_does_what_the_user_says_and_nothing_else() {
    let setup = Setup::new();
    let mut recordings = setup.recordings();
    // One take of each phrase, by someone else.
    let others: Vec<_> = (recordings.iter())
        .filter_map(Recording::by_another)
        .take(12)
        .collect();
    recordings.extend(others);
    recordings.sort_by_key(|recording| Reverse(recording.samples.len()));
    // A few voicys at once, each as long as the others.
    let mut shares: [Vec<Recording>; 6] = Default::default();
    for recording in recordings {
        let length = |share: &Vec<Recording>| share.iter().map(|r| r.samples.len()).sum::<usize>();
        let shortest = shares.iter_mut().min_by_key(|share| length(share));
        shortest.unwrap().push(recording);
    }
    let mistakes: Vec<Mistake> = thread::scope(|scope| {
        let plays: Vec<_> = (shares.iter().enumerate())
            .map(|(i, share)| {
                let setup = &setup;
                scope.spawn(move || {
                    let mut voicy = Voicy::start(&format!("test-{i}"), setup);
                    let mistakes: Vec<_> = (share.iter())
                        .filter_map(|recording| {
                            let log = voicy.hear(&recording.samples, Pace::Fast);
                            let did = voicy.did(&recording.expected, &log);
                            Mistake::new(setup, recording, did, &log)
                        })
                        .collect();
                    voicy.stop();
                    mistakes
                })
            })
            .collect();
        (plays.into_iter())
            .flat_map(|play| play.join().unwrap())
            .collect()
    });
    let count = |kind| {
        mistakes
            .iter()
            .filter(|mistake| mistake.kind == kind)
            .count()
    };
    let (missed, another, unasked) = (
        count(Kind::Missed),
        count(Kind::Another),
        count(Kind::Unasked),
    );
    let what: Vec<_> = mistakes.iter().map(|mistake| &mistake.what[..]).collect();
    let what = format!(
        "{missed} missed, {another} taken for another, {unasked} unasked:\n{}",
        what.join("\n")
    );
    println!("{what}");
    assert!(
        missed <= MISSED && another <= TAKEN_FOR_ANOTHER && unasked == 0,
        "{what}"
    );
}

#[test]
fn another_desktop_than_plasma_gets_a_notification() {
    let mut setup = Setup::new();
    setup.plasma = false;
    let recordings = setup.recordings();
    let said = (recordings.iter())
        .find(|recording| recording.name.ends_with("_said_kit-terminal"))
        .unwrap();
    let mut expected: Vec<_> = (said.expected.iter())
        .map(|did| match did.strip_prefix("show ") {
            Some(text) => format!("notify {text}: "),
            None => did.clone(),
        })
        .collect();
    expected.sort();
    let mut voicy = Voicy::start("another-desktop", &setup);
    let log = voicy.hear(&said.samples, Pace::Fast);
    assert_eq!(voicy.did(&expected, &log), expected, "{log:?}");
    voicy.stop();
}

#[test]
fn the_voice_learnt_on_the_microphone_in_use_counts() {
    let mut setup = Setup::new();
    // On the earbuds, the opposite of the user's: nobody's.
    let mut nobody = setup.voices[0].clone();
    nobody["microphone"] = "earbuds".into();
    for value in nobody["print"].as_array_mut().unwrap() {
        *value = (-value.as_f64().unwrap()).into();
    }
    setup.voices.as_array_mut().unwrap().push(nobody);
    let recordings = setup.recordings();
    let said = (recordings.iter())
        .find(|recording| recording.name.ends_with("_said_kit-terminal"))
        .unwrap();
    let mut voicy = Voicy::start("microphones", &setup);
    let log = voicy.hear(&said.samples, Pace::Fast);
    assert!(log.iter().any(|line| obeyed(line)), "{log:?}");

    fs::write(voicy.dir.join("microphone"), "earbuds").unwrap();
    // It looks every 3 s, and hears it at the next sound.
    let late = Instant::now() + Duration::from_secs(20);
    let changed = |line: &String| line.contains("the microphone changed");
    while !voicy.hear(&[], Pace::Live).iter().any(changed) {
        assert!(Instant::now() < late);
    }
    let log = voicy.hear(&said.samples, Pace::Fast);
    let ignored = |line: &String| line.contains(" other voice ");
    assert!(log.iter().any(ignored), "{log:?}");
    voicy.stop();
}

#[derive(PartialEq)]
enum Kind {
    Missed,
    /// Another command than the one said, and only it.
    Another,
    /// Something, but no command was said, or not by the user.
    Unasked,
}

struct Mistake {
    kind: Kind,
    what: String,
}

impl Mistake {
    fn new(
        setup: &Setup,
        recording: &Recording,
        mut did: Vec<String>,
        log: &[String],
    ) -> Option<Self> {
        let expected = &recording.expected;
        for known in &recording.tolerated {
            if let Some(i) = did.iter().position(|what| what == known) {
                did.remove(i);
            }
        }
        let kind = match (&did[..], &expected[..]) {
            _ if did == *expected => return None,
            ([], _) => Kind::Missed,
            (_, []) => Kind::Unasked,
            _ if setup.commands().iter().any(|c| actions(c) == did) => Kind::Another,
            _ => Kind::Unasked,
        };
        let log = log.join("\n    ");
        let what = format!("{}: {did:?}, not {expected:?}\n    {log}", recording.name);
        Some(Self { kind, what })
    }
}

/// Not a test: prints what each step takes, at the speed of speech, with and
/// without the check of the voice.
#[test]
#[ignore = "a profile, for `just profile`"]
fn profile() {
    let setup = Setup::new();
    let recordings = setup.recordings();
    let (commands, talks): (Vec<_>, Vec<_>) = recordings
        .iter()
        .partition(|recording| !recording.expected.is_empty());
    let talk = talks.iter().max_by_key(|talk| talk.samples.len()).unwrap();
    // A sample of each: about 60 s in all. Sessions have 12 phrases: a step of 5
    // takes different ones.
    let sounds: Vec<&[i16]> = (commands.iter().step_by(5))
        .map(|command| &command.samples[..])
        .chain([&talk.samples[..20 * 16_000]])
        .collect();
    let profiles = thread::scope(|scope| {
        [("only my voice", true), ("any voice", false)]
            .map(|(name, only_mine)| {
                let (mut setup, sounds) = (setup.clone(), &sounds);
                if !only_mine {
                    setup.voices = Value::Array(vec![]);
                }
                scope.spawn(move || Profile::new(name, &setup, sounds))
            })
            .map(|profile| profile.join().unwrap())
    });
    let mut table = format!("\n{:32}", "");
    for profile in &profiles {
        let _ = write!(table, "{:>16}", profile.name);
    }
    for (i, (what, _)) in profiles[0].rows.iter().enumerate() {
        let _ = write!(table, "\n{what:32}");
        for profile in &profiles {
            let _ = write!(table, "{:>16}", profile.rows[i].1);
        }
    }
    println!("{table}\n");
}

struct Profile {
    name: &'static str,
    /// What is measured, and its value.
    rows: Vec<(String, String)>,
}

impl Profile {
    fn new(name: &'static str, setup: &Setup, sounds: &[&[i16]]) -> Self {
        let starting = Instant::now();
        let mut voicy = Voicy::start(&format!("profile-{}", name.replace(' ', "-")), setup);
        let start = starting.elapsed();
        let at_start = voicy.usage();
        let listening = Instant::now();
        // Each step's times, of the commands obeyed.
        let mut steps =
            ["response", "silence", "decode", "voiceprint", "notify"].map(|step| (step, vec![]));
        for sound in sounds {
            let log = voicy.hear(sound, Pace::Live);
            for line in log.iter().filter(|line| obeyed(line)) {
                let took = parse_steps(line);
                for (step, all) in &mut steps {
                    // Those of 0 ms aren't logged.
                    all.push(took.get(step).copied().unwrap_or_default());
                }
            }
        }
        let wall = listening.elapsed().as_secs_f64();
        let at_end = voicy.usage();
        let report = voicy.stop();

        let used = |key: &str| at_end[key] - at_start[key];
        let kb = |key| format!("{:.0} kB", used(key) / 1024.0);
        let mb = |kb: f64| format!("{:.0} MB", kb / 1024.0);
        let percent = |seconds: f64| format!("{:.2} %", 100.0 * seconds / wall);
        let mut rows = vec![];
        let mut row = |what: &str, value| rows.push((what.to_owned(), value));
        row(
            "start, until it listens",
            format!("{} ms", start.as_millis()),
        );
        row("commands obeyed", steps[0].1.len().to_string());
        for (step, took) in &mut steps {
            let name = match *step {
                "response" => "end of speech -> action".into(),
                step => format!("  {step}"),
            };
            row(&name, spread(took));
        }
        // In clock ticks, of 10 ms.
        row("CPU, of one core", percent(used("cpu") / 100.0));
        let totals = parse_steps(&report);
        for step in ["detect", "follow", "decode", "voiceprint"] {
            let ms = totals.get(step).copied().unwrap_or_default();
            row(&format!("  {step}"), percent(ms / 1000.0));
        }
        row("RAM", mb(at_end["VmRSS"]));
        row("  at most", mb(at_end["VmHWM"]));
        row("read, start included", mb(at_end["rchar"] / 1024.0));
        row("  while listening", kb("rchar"));
        row("  from the disk", kb("read_bytes"));
        row("written, while listening", kb("wchar"));
        row("  to the disk", kb("write_bytes"));
        Self { name, rows }
    }
}

/// The median and the worst.
fn spread(ms: &mut [f64]) -> String {
    ms.sort_by(f64::total_cmp);
    ms.last().map_or("-".into(), |most| {
        format!("{:.0} ({most:.0}) ms", ms[ms.len() / 2])
    })
}

/// Whether it is the log of a command obeyed.
fn obeyed(line: &str) -> bool {
    line.contains(" response=")
}

/// `... response=54ms silence=48ms decode=6ms ...`, as voicy logs it.
fn parse_steps(line: &str) -> BTreeMap<&str, f64> {
    (line.split(' '))
        .filter_map(|measure| {
            let (name, ms) = measure.strip_suffix("ms")?.split_once('=')?;
            Some((name, ms.parse().ok()?))
        })
        .collect()
}

/// A config, and the voice it obeys.
#[derive(Clone)]
struct Setup {
    config: Value,
    voices: Value,
    /// Whether the desktop is Plasma, or another.
    plasma: bool,
}

impl Setup {
    /// Those kept with the recordings.
    fn new() -> Self {
        let read = |name| -> Value {
            json5::from_str(&fs::read_to_string(dir().join(name)).unwrap()).unwrap()
        };
        Self {
            config: read("config.jsonc"),
            voices: read("voiceprints.json"),
            plasma: true,
        }
    }

    fn recordings(&self) -> Vec<Recording> {
        let mut paths: Vec<_> = (fs::read_dir(dir().join("recordings")).unwrap())
            .map(|entry| entry.unwrap().path())
            .collect();
        paths.sort();
        paths
            .into_iter()
            .map(|path| {
                let name = path.file_stem().unwrap().to_str().unwrap().to_owned();
                // As voicy names them: `<time>_said_go-claude`.
                let expected = match name.split('_').collect::<Vec<_>>()[1..] {
                    ["said" | "action", phrase, ..] => self.actions(phrase),
                    _ => vec![],
                };
                let samples = hound::WavReader::open(&path).unwrap().into_samples();
                let samples = samples.map(Result::unwrap).collect();
                let tolerated = if name.ends_with("_talk") {
                    (SOUND_ALIKE.iter().flat_map(|phrase| self.actions(phrase))).collect()
                } else {
                    vec![]
                };
                Recording {
                    name,
                    expected,
                    tolerated,
                    samples,
                }
            })
            .collect()
    }

    /// What the desktop does for a phrase.
    fn actions(&self, phrase: &str) -> Vec<String> {
        let says = |trigger: &Value| trigger.as_str().unwrap().replace(' ', "-") == phrase;
        let command = (self.commands().iter())
            .find(|command| command["trigger"].as_array().unwrap().iter().any(says))
            .unwrap_or_else(|| panic!("no command says {phrase}"));
        actions(command)
    }

    fn commands(&self) -> &[Value] {
        self.config["commands"].as_array().unwrap()
    }
}

/// What the desktop does for a command, as [`Did`] tells it.
fn actions(command: &Value) -> Vec<String> {
    let action = &command["actions"][0];
    let mut did = if let Some(app) = action["switch"].as_str() {
        vec![format!("show Switch to {app}"), format!("switch to {app}")]
    } else {
        let url = action["open"].as_str().unwrap();
        let site = url.split('/').nth(2).unwrap();
        vec![
            format!("show Open {site}"),
            "raise firefox".into(),
            format!("open {url}"),
        ]
    };
    did.sort();
    did
}

fn dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/e2e")
}

struct Recording {
    name: String,
    /// What the desktop must do, sorted.
    expected: Vec<String>,
    /// What it may do besides.
    tolerated: Vec<String>,
    samples: Vec<i16>,
}

impl Recording {
    /// The command as another voice would say it, a fourth higher and faster:
    /// not to obey.
    fn by_another(&self) -> Option<Self> {
        let samples = (self.samples.chunks(4))
            .flat_map(|four| four.iter().copied().take(3))
            .collect();
        self.name.contains("_said_").then(|| Self {
            name: format!("{} by another", self.name),
            expected: vec![],
            tolerated: vec![],
            samples,
        })
    }
}

/// A running `voicy run`, and its fake surroundings.
struct Voicy {
    process: Killed,
    _bus: Killed,
    /// Its microphone.
    sound: File,
    did: Receiver<String>,
    log: Receiver<String>,
    _desktop: zbus::Connection,
    dir: PathBuf,
}

impl Drop for Voicy {
    fn drop(&mut self) {
        // Kept, to look into a failure.
        if !thread::panicking() {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }
}

impl Voicy {
    fn start(name: &str, setup: &Setup) -> Self {
        // Another run of the test may be using this one's name.
        let name = format!("{name}-{}", std::process::id());
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
        let _ = fs::remove_dir_all(&dir);
        let write = |path: &str, text: &str| {
            let path = dir.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        };
        write("config/voicy/config.jsonc", &setup.config.to_string());
        write("data/voicy/voiceprints.json", &setup.voices.to_string());
        fs::create_dir(dir.join("run")).unwrap();
        // Where the voice was learnt; no matter which, for any voice.
        write(
            "microphone",
            setup.voices[0]["microphone"].as_str().unwrap_or("any"),
        );
        for (tool, script) in [
            ("pw-record", PW_RECORD),
            ("pw-dump", PW_DUMP),
            ("kde-open", "echo \"open $1\" > \"$E2E/did\""),
            ("xdg-settings", "echo firefox.desktop"),
        ] {
            let path = format!("bin/{tool}");
            write(&path, &format!("#!/bin/sh\n{script}\n"));
            fs::set_permissions(dir.join(path), fs::Permissions::from_mode(0o755)).unwrap();
        }
        // Read and write: opening them waits for nobody, and they never end.
        // Writing a sound that nobody takes fails, rather than waits.
        let [sound, opened] = [("sound", libc::O_NONBLOCK), ("did", 0)].map(|(pipe, flags)| {
            let path = dir.join(pipe);
            assert!(
                Command::new("mkfifo")
                    .arg(&path)
                    .status()
                    .unwrap()
                    .success()
            );
            (File::options().read(true).write(true).custom_flags(flags))
                .open(path)
                .unwrap()
        });

        let mut bus = Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--print-address"])
            .stdout(Stdio::piped())
            .spawn()
            .map(Killed)
            .expect("dbus-daemon");
        let address = lines(bus.0.stdout.take().unwrap()).next().unwrap();
        let (tx, did) = mpsc::channel();
        let desktop = desktop(&address, &Did(tx.clone()), setup.plasma);
        thread::spawn(move || {
            for line in lines(opened) {
                let _ = tx.send(line);
            }
        });

        let path = format!(
            "{}:{}",
            dir.join("bin").display(),
            std::env::var("PATH").unwrap()
        );
        let (output, writer) = std::io::pipe().unwrap();
        let process = Command::new(env!("CARGO_BIN_EXE_voicy"))
            .arg("run")
            .env("PATH", path)
            .env("E2E", &dir)
            .env("DBUS_SESSION_BUS_ADDRESS", address)
            .env("XDG_CONFIG_HOME", dir.join("config"))
            .env("XDG_DATA_HOME", dir.join("data"))
            .env("XDG_DATA_DIRS", dir.join("data"))
            .env("XDG_STATE_HOME", dir.join("state"))
            .env("XDG_RUNTIME_DIR", dir.join("run"))
            .stdin(Stdio::null())
            .stdout(writer.try_clone().unwrap())
            .stderr(writer)
            .spawn()
            .map(Killed)
            .unwrap();
        let (tx, log) = mpsc::channel();
        thread::spawn(move || lines(output).try_for_each(|line| tx.send(line)));
        let voicy = Self {
            process,
            _bus: bus,
            sound,
            did,
            log,
            _desktop: desktop,
            dir,
        };
        // The first run downloads the models.
        voicy.wait_for("listening on", Duration::from_secs(300));
        voicy
    }

    /// The log, up to the line that holds `text`.
    fn wait_for(&self, text: &str, time: Duration) -> Vec<String> {
        let mut log = vec![];
        while !log.last().is_some_and(|line: &String| line.contains(text)) {
            match self.log.recv_timeout(time) {
                Ok(line) => log.push(line),
                Err(e) => panic!("no \"{text}\" ({e}) in voicy's log:\n{}", log.join("\n")),
            }
        }
        log
    }

    /// Plays a sound, then silence. Returns the log.
    fn hear(&mut self, samples: &[i16], pace: Pace) -> Vec<String> {
        let blocks = samples.as_chunks::<BLOCK>().0;
        let started = Instant::now();
        for (i, block) in (0_u32..).zip(blocks.iter().chain([&[0; BLOCK]; SILENCE])) {
            match pace {
                // A block is there once it is whole.
                Pace::Live => {
                    let time = started + BLOCK_TIME * (i + 1);
                    thread::sleep(time.saturating_duration_since(Instant::now()));
                }
                // voicy loses what is 4 s late: it never is more than 1.
                Pace::Fast if i % 64 == 0 => self.wait_asleep(Duration::from_millis(2)),
                Pace::Fast => {}
            }
            let bytes: Vec<u8> = block.iter().flat_map(|s| s.to_ne_bytes()).collect();
            self.play(&bytes);
        }
        self.wait_asleep(DONE);
        let log: Vec<_> = self.log.try_iter().collect();
        assert!(
            !log.iter().any(|line| line.contains("ms of sound")),
            "{log:?}"
        );
        log
    }

    /// Writes a block, at once or not at all as it is under `PIPE_BUF`. The pipe
    /// may be full for a while, but not for long.
    fn play(&mut self, block: &[u8]) {
        let late = Instant::now() + Duration::from_secs(10);
        while let Err(e) = self.sound.write_all(block) {
            assert!(
                e.kind() == ErrorKind::WouldBlock && Instant::now() < late,
                "voicy takes no more sound: {e}"
            );
            thread::sleep(Duration::from_millis(1));
        }
    }

    /// What voicy had the desktop do since the last time, sorted. Its actions
    /// run aside: if it obeyed, they have a second to come as `expected`, or at
    /// all.
    fn did(&self, expected: &[String], log: &[String]) -> Vec<String> {
        let late = Instant::now() + Duration::from_secs(1);
        let obeyed = log.iter().any(|line| obeyed(line));
        let mut did = vec![];
        loop {
            did.extend(self.did.try_iter());
            did.sort();
            let all = !expected.is_empty() && did == expected;
            if all || !obeyed || Instant::now() > late {
                return did;
            }
            thread::sleep(Duration::from_millis(5));
        }
    }

    /// Waits until voicy has slept for `time`: it waits for more sound.
    fn wait_asleep(&self, time: Duration) {
        let started = Instant::now();
        let mut awake = started;
        while awake.elapsed() < time {
            thread::sleep(Duration::from_millis(1));
            let stat = fs::read_to_string(format!("/proc/{}/stat", self.process.0.id())).unwrap();
            if !stat.contains(") S ") {
                awake = Instant::now();
            }
            assert!(
                !stat.contains(") Z ") && started.elapsed() < Duration::from_secs(60),
                "voicy died, or is stuck:\n{}",
                self.log.try_iter().collect::<Vec<_>>().join("\n")
            );
        }
    }

    /// CPU ticks, and the counters of /proc's `status` and `io`.
    fn usage(&self) -> BTreeMap<String, f64> {
        let proc =
            |file| fs::read_to_string(format!("/proc/{}/{file}", self.process.0.id())).unwrap();
        let mut usage: BTreeMap<String, f64> = (proc("status") + &proc("io"))
            .lines()
            .filter_map(|line| {
                let (key, value) = line.split_once(':')?;
                let value = value.trim().trim_end_matches(" kB").parse().ok()?;
                Some((key.into(), value))
            })
            .collect();
        let stat = proc("stat");
        let fields = stat.rsplit_once(')').unwrap().1.split_whitespace();
        let ticks = fields.skip(11).take(2).map(|n| n.parse::<f64>().unwrap());
        usage.insert("cpu".into(), ticks.sum());
        usage
    }

    /// Has it quit, and returns its report.
    fn stop(self) -> String {
        let pid = self.process.0.id().to_string();
        assert!(Command::new("kill").arg(pid).status().unwrap().success());
        (self
            .wait_for("of RAM at most", Duration::from_secs(10))
            .pop())
        .unwrap()
    }
}

/// A process, killed when dropped.
struct Killed(Child);

impl Drop for Killed {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn lines(output: impl Read) -> impl Iterator<Item = String> {
    BufReader::new(output).lines().map_while(Result::ok)
}

/// Keeps its stream's name for `pw-dump`, then plays what the test writes.
const PW_RECORD: &str = r#"for arg; do
    case $arg in
        *voicy.stream*) echo "$arg" | sed 's/.*voicy.stream = "\([^"]*\)".*/\1/' > "$E2E/stream" ;;
    esac
done
exec cat "$E2E/sound""#;

/// The stream, linked to the microphone the test names.
const PW_DUMP: &str = r#"[ -f "$E2E/stream" ] || { echo "[]"; exit; }
cat <<END
[{"id": 1, "info": {"props": {"media.class": "Audio/Source", "node.name": "$(cat "$E2E/microphone")"}}},
 {"id": 2, "info": {"props": {"voicy.stream": "$(cat "$E2E/stream")"}}},
 {"id": 3, "type": "PipeWire:Interface:Link",
  "info": {"output-node-id": 1, "input-node-id": 2}}]
END"#;

/// `KWin`, Plasma's on-screen display and the notifications, which tell `did`
/// what they are asked for.
fn desktop(address: &str, did: &Did, plasma: bool) -> zbus::Connection {
    let scripting = Scripting {
        did: did.clone(),
        scripts: 0,
    };
    zbus::block_on(async {
        let mut desktop = zbus::connection::Builder::address(address)?
            .serve_at("/Scripting", scripting)?
            .serve_at("/org/kde/osdService", Osd(did.clone()))?
            .serve_at("/org/freedesktop/Notifications", Notifications(did.clone()))?
            .name("org.kde.KWin")?
            .name("org.freedesktop.Notifications")?;
        if plasma {
            desktop = desktop.name("org.kde.plasmashell")?;
        }
        desktop.build().await
    })
    .unwrap()
}

#[derive(Clone)]
struct Did(Sender<String>);

impl Did {
    fn tell(&self, what: String) {
        let _ = self.0.send(what);
    }
}

struct Scripting {
    did: Did,
    scripts: i32,
}

#[zbus::interface(name = "org.kde.kwin.Scripting")]
impl Scripting {
    #[zbus(name = "loadScript")]
    async fn load_script(
        &mut self,
        path: &str,
        _name: &str,
        #[zbus(object_server)] server: &zbus::ObjectServer,
    ) -> zbus::fdo::Result<i32> {
        self.scripts += 1;
        let script = Script {
            did: self.did.clone(),
            text: fs::read_to_string(path).unwrap(),
        };
        let path = format!("/Scripting/Script{}", self.scripts);
        server.at(path, script).await?;
        Ok(self.scripts)
    }
}

struct Script {
    did: Did,
    text: String,
}

#[zbus::interface(name = "org.kde.kwin.Script")]
impl Script {
    #[zbus(name = "run")]
    fn run(&self) {
        if let Some((_, rest)) = self.text.split_once("w.desktopFileName === \"") {
            let app = rest.split('"').next().unwrap();
            let what = if self.text.contains("const switching = true") {
                "switch to"
            } else {
                "raise"
            };
            self.did.tell(format!("{what} {app}"));
        } else if !self.text.contains("w.onScreenDisplay") {
            self.did
                .tell(format!("run an unknown script: {}", self.text));
        }
    }
}

struct Osd(Did);

#[zbus::interface(name = "org.kde.osdService")]
impl Osd {
    #[zbus(name = "showText")]
    fn show_text(&self, _icon: &str, text: &str) {
        // A question does nothing.
        if !text.ends_with('?') {
            self.0.tell(format!("show {text}"));
        }
    }
}

struct Notifications(Did);

#[zbus::interface(name = "org.freedesktop.Notifications")]
impl Notifications {
    #[expect(clippy::too_many_arguments, reason = "as the specification has them")]
    fn notify(
        &self,
        _app: &str,
        _replaces: u32,
        _icon: &str,
        summary: &str,
        body: &str,
        _actions: Vec<String>,
        _hints: BTreeMap<String, zbus::zvariant::OwnedValue>,
        _timeout: i32,
    ) -> u32 {
        self.0.tell(format!("notify {summary}: {body}"));
        1
    }
}
