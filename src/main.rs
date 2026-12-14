//! voicy: listens all the time, and switches to the app each command asks for.

mod audio;
mod config;
mod edit;
mod notify;
mod open;
mod record;
mod segmenter;
mod setup;
mod switch;
mod sys;
mod tray;
mod vosk;

use std::io::IsTerminal as _;
use std::path::Path;
use std::time::{Duration, Instant};

use config::{Action, Config};
use notify::Notifier;
use record::Recorder;
use segmenter::{Frame, Segment, Segmenter};
use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
use signal_hook::iterator::Signals;
use tray::Request;
use zbus::Connection;

const USAGE: &str = "\
usage: voicy
       voicy config
       voicy setup [--remove] [--yes]
       voicy --version

Listens to the microphone, and switches to the app each command asks for, on
KDE Plasma 6: say the prefix, then a name, e.g. \"go firefox\". The commands are
in ~/.config/voicy/config.toml, written on first run.

voicy            listen, with a tray icon to stop, listen again, or quit
config           edit the config in $VISUAL or $EDITOR, then check it
setup            copy voicy to ~/.local/bin, and run it with each desktop
                 session (systemd user service); --remove undoes it";

/// What the command line asks for.
#[derive(Debug, PartialEq)]
enum Mode {
    Help,
    Version,
    Setup(setup::Options),
    Config,
    Listen,
}

/// Why this segment is dropped, if it is: only isolated, short utterances are
/// kept, commands, not conversation.
fn rejection(listen: &config::Listen, segment: &Segment) -> Option<String> {
    let secs = |d: Duration| d.as_secs_f32();
    if segment.speech < listen.min_speech {
        return Some(format!("too short (< {}s)", secs(listen.min_speech)));
    }
    if segment.speech > listen.max_speech {
        return Some(format!("too long (> {}s)", secs(listen.max_speech)));
    }
    let gap = segment.gap_before.filter(|&gap| gap < listen.min_gap)?;
    Some(format!(
        "follows other speech ({:.1}s gap < {}s)",
        secs(gap),
        secs(listen.min_gap)
    ))
}

fn parse_args(args: impl Iterator<Item = String>) -> Result<Mode, String> {
    let args: Vec<String> = args.collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    if args.iter().any(|&arg| arg == "-h" || arg == "--help") {
        return Ok(Mode::Help);
    }
    match args.as_slice() {
        [] => Ok(Mode::Listen),
        ["-V" | "--version"] => Ok(Mode::Version),
        ["config"] => Ok(Mode::Config),
        ["setup", options @ ..] => {
            setup::Options::parse(options.iter().map(|&option| option.to_owned())).map(Mode::Setup)
        }
        _ => Err(format!("unknown argument: {}\n\n{USAGE}", args.join(" "))),
    }
}

fn main() {
    let mode = parse_args(std::env::args().skip(1)).unwrap_or_else(|message| {
        eprintln!("{message}");
        std::process::exit(2);
    });
    let result = match mode {
        Mode::Help => {
            println!("{USAGE}");
            Ok(())
        }
        Mode::Version => {
            println!("voicy {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        Mode::Setup(options) => setup::run(&options).map_err(|e| format!("setup: {e}")),
        Mode::Config => edit::run(&Config::default_path()),
        Mode::Listen => run(&Config::default_path()),
    };
    if let Err(message) = result {
        eprintln!("voicy: {message}");
        std::process::exit(1);
    }
}

#[derive(Default)]
struct Stats {
    segments: u32,
    decisions: u32,
    actions: u32,
    deciding: Duration,
}

impl Stats {
    /// The session's summary, from when listening started, and the CPU time
    /// used then.
    fn report(&self, listening: Instant, cpu_at_start: Duration) -> String {
        let wall = listening.elapsed().as_secs_f32();
        let cpu = cpu_time().saturating_sub(cpu_at_start).as_secs_f32();
        // CPU time counts in 10 ms ticks: no share of a session too short.
        let share = if wall >= 1.0 {
            format!(" = {:.1}% of one core", 100.0 * cpu / wall)
        } else {
            String::new()
        };
        format!(
            "{wall:.0}s listened, CPU {cpu:.1}s{share} | \
             {} segments, {} decisions ({} ms avg), {} actions | peak RAM {} MB",
            self.segments,
            self.decisions,
            (self.deciding / self.decisions.max(1)).as_millis(),
            self.actions,
            peak_memory_kb() / 1024
        )
    }
}

/// Listens until Quit, Ctrl+C or SIGTERM. SIGHUP reads the config again.
/// Without the tray, voicy exits when listening ends on its own.
fn run(config: &Path) -> Result<(), String> {
    let requests = tray::Requests::default();
    // SIGTERM, systemd's stop, quits as Quit does: the session ends cleanly,
    // and the recordings it holds are written.
    let mut signals = vec![SIGINT, SIGTERM];
    // From a terminal, SIGHUP means the terminal closed: voicy quits with it.
    if !std::io::stdin().is_terminal() {
        signals.push(SIGHUP);
    }
    let mut signals = Signals::new(signals).map_err(|e| format!("signals: {e}"))?;
    let on_signal = requests.clone();
    std::thread::spawn(move || {
        for signal in signals.forever() {
            if signal == SIGHUP {
                eprintln!("SIGHUP: reading the config again");
                on_signal.send(Request::Reload);
            } else {
                on_signal.send(Request::Quit);
            }
        }
    });
    let tray = tray::spawn(requests.clone(), config.to_path_buf())
        .inspect_err(|message| eprintln!("warning: {message}"))
        .ok();
    let show = |listening: bool| {
        if let Some(tray) = &tray {
            tray.update(|tray| tray.listening = listening);
        }
    };
    let bus = switch::session_bus()?;

    // What Listen and Stop asked for last. A session that ends on its own (a
    // wrong config) leaves it, so that Reload starts it again.
    let mut listening = true;
    loop {
        // Requests sent before the session would end it at once.
        let Some(still) = after(listening, requests.take()) else {
            return Ok(());
        };
        listening = still;
        if listening {
            show(true);
            let listened = listen(config, &bus, &requests);
            release_memory();
            show(false);
            if tray.is_none() && !requests.interrupting() {
                // An error, for systemd to restart voicy.
                return listened.and(Err("the microphone stopped".into()));
            }
            if let Err(message) = listened {
                eprintln!("voicy: {message}");
            }
            eprintln!("stopped");
        }
        let Some(next) = after(listening, requests.wait()) else {
            return Ok(());
        };
        listening = next;
    }
}

/// Whether voicy listens after `requests`, given whether it did before them;
/// None to quit.
fn after(listening: bool, requests: impl IntoIterator<Item = Request>) -> Option<bool> {
    requests
        .into_iter()
        .try_fold(listening, |listening, request| match request {
            Request::Quit => None,
            Request::Stop => Some(false),
            Request::Listen => Some(true),
            Request::Reload => Some(listening),
        })
}

/// One listening session, on the microphone until a request interrupts it:
/// loads the config and Vosk, and frees them when done.
fn listen(config: &Path, bus: &Connection, requests: &tray::Requests) -> Result<(), String> {
    let config = Config::load(config)?;
    let opener = open::Opener::new(&config);
    let respond = Respond {
        config: &config,
        switcher: Some(switch::Switcher::new(bus.clone())?),
        notifier: Notifier::new(&config, bus, opener.browser.as_deref()),
        opener,
    };
    let mut ears = Ears::new(respond)?;
    let (_stream, name, lag, frames) = audio::microphone(
        config.listen.microphone.as_deref(),
        || requests.interrupting(),
        config.listen.buffer,
    )?;
    eprintln!("listening on {name}");

    let (listening, cpu_at_start) = (Instant::now(), cpu_time());
    for frame in frames {
        if let Some(line) = ears.hear(&frame, lag.get()) {
            println!("{:7.1}s  {line}", listening.elapsed().as_secs_f32());
        }
    }
    eprintln!("{}", ears.stats.report(listening, cpu_at_start));
    Ok(())
}

/// Frames to commands: speech detection, segments, filter, Vosk, response.
struct Ears<'a> {
    respond: Respond<'a>,
    recorder: Option<Recorder>,
    vosk: vosk::Vosk,
    detector: earshot::Detector,
    segmenter: Segmenter,
    stats: Stats,
}

impl<'a> Ears<'a> {
    fn new(respond: Respond<'a>) -> Result<Self, String> {
        let config = respond.config;
        let started = Instant::now();
        let (vosk, left_out) = vosk::Vosk::load(config.phrases())?;
        for message in left_out {
            eprintln!("warning: {message}");
        }
        eprintln!(
            "vosk loaded in {:.1}s; {} phrases",
            started.elapsed().as_secs_f32(),
            vosk.phrase_count()
        );
        let recorder = config.debug.record_dir.clone().and_then(|dir| {
            Recorder::new(dir.clone())
                .inspect(|_| eprintln!("recording each decoded segment into {}", dir.display()))
                .inspect_err(|message| eprintln!("warning: not recording: {message}"))
                .ok()
        });
        Ok(Self {
            respond,
            recorder,
            vosk,
            detector: earshot::Detector::default(),
            segmenter: Segmenter::new(config.listen.end_silence),
            stats: Stats::default(),
        })
    }

    /// Takes the next frame, which came `lag` late from the microphone. At the
    /// end of a segment, responds to it, and returns what it did, for the log.
    fn hear(&mut self, frame: &Frame, lag: Duration) -> Option<String> {
        if let Some(recorder) = &mut self.recorder {
            recorder.push(frame);
        }
        let speech_prob = self.detector.predict(&frame[..]).as_f32();
        let segment = self.segmenter.push(frame, speech_prob)?;
        let stats = &mut self.stats;
        stats.segments += 1;
        let head = format!("{:4.2}s speech", segment.speech.as_secs_f32());
        if let Some(reason) = rejection(&self.respond.config.listen, &segment) {
            return Some(format!("{head}  -> ignored: {reason}"));
        }
        // What each step took, after the end of speech.
        let mut steps = Steps::default();
        steps.add("mic", lag);
        steps.add("silence", self.segmenter.end_silence());
        let deciding = Instant::now();
        let decision = self.vosk.decide(&segment.samples);
        let decode = deciding.elapsed();
        steps.add("decode", decode);
        stats.decisions += 1;
        stats.deciding += decode;
        let outcome = self.respond.to(&decision, &mut steps);
        if let Outcome::Action(_, Err(message)) = &outcome {
            eprintln!("{message}");
        }
        stats.actions += u32::from(matches!(outcome, Outcome::Action(..)));
        // After the response: recording never delays it.
        let saving = self.recorder.as_mut().map_or_else(String::new, |recorder| {
            let name = recorder.record(
                &segment.samples,
                outcome.label(),
                &decision.heard,
                decision.confidence,
            );
            format!("  saving {name}")
        });
        Some(format!(
            "{head}  -> {outcome}  (heard \"{}\", conf {:.2}){steps}{saving}",
            decision.heard, decision.confidence
        ))
    }
}

/// What voicy does with what it heard.
struct Respond<'a> {
    config: &'a Config,
    /// None in tests: only says what it would do.
    switcher: Option<switch::Switcher>,
    notifier: Option<Notifier>,
    opener: open::Opener,
}

impl Respond<'_> {
    /// Notifies what was heard, and acts if it was a command. Adds the time
    /// each took to `steps`.
    fn to(&self, decision: &vosk::Decision, steps: &mut Steps) -> Outcome<'_> {
        let config = self.config;
        let Some(i) = decision.command else {
            if config.has_prefix(&decision.heard) {
                self.notify(steps, |notifier| notifier.unsure(None));
            }
            return Outcome::Nothing;
        };
        let command = &config.commands[i];
        if decision.confidence < config.min_confidence {
            self.notify(steps, |notifier| notifier.unsure(Some(i)));
            return Outcome::Unsure(command.name());
        }
        self.notify(steps, |notifier| notifier.done(i));
        let done = match (&self.switcher, &command.action) {
            (Some(switcher), Action::Switch { app, class }) => {
                steps.time("switch", || switcher.switch(app, class.as_deref()))
            }
            (Some(switcher), Action::Open(url)) => {
                steps.time("open", || self.opener.open(url, switcher))
            }
            (None, _) => Ok(()),
        };
        let done = done.map_err(|message| format!("{}: {message}", command.action));
        Outcome::Action(command, done)
    }

    fn notify(&self, steps: &mut Steps, show: impl FnOnce(&Notifier)) {
        if let Some(notifier) = &self.notifier {
            steps.time("notify", || show(notifier));
        }
    }
}

/// What voicy did with what it heard.
enum Outcome<'a> {
    Nothing,
    /// A command's name, heard too unsure.
    Unsure(&'a str),
    /// A command, and whether its action worked.
    Action(&'a config::Command, Result<(), String>),
}

impl Outcome<'_> {
    /// For file names.
    fn label(&self) -> &'static str {
        match self {
            Self::Nothing => "none",
            Self::Unsure(_) => "unsure",
            Self::Action(..) => "action",
        }
    }
}

impl std::fmt::Display for Outcome<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Nothing => write!(f, "no action"),
            Self::Unsure(name) => write!(f, "{name}?  ignored: low confidence"),
            Self::Action(command, _) => {
                write!(f, "ACTION {} ({})", command.name(), command.action)
            }
        }
    }
}

/// What each step of hearing a command took, shown as a sum.
#[derive(Default)]
struct Steps(Vec<(&'static str, Duration)>);

impl Steps {
    fn add(&mut self, name: &'static str, took: Duration) {
        self.0.push((name, took));
    }

    /// Runs `step`, and adds what it took.
    fn time<T>(&mut self, name: &'static str, step: impl FnOnce() -> T) -> T {
        let started = Instant::now();
        let result = step();
        self.add(name, started.elapsed());
        result
    }
}

impl std::fmt::Display for Steps {
    /// ` | mic 16 + silence 400 + decode 54 = 470 ms`
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let ms = |d: Duration| d.as_secs_f64() * 1000.0;
        for (i, (name, took)) in self.0.iter().enumerate() {
            let sep = if i == 0 { " | " } else { " + " };
            write!(f, "{sep}{name} {:.0}", ms(*took))?;
        }
        let total: Duration = self.0.iter().map(|&(_, took)| took).sum();
        write!(f, " = {:.0} ms", ms(total))
    }
}

/// CPU time this process used, from /proc (Linux, 100 clock ticks a second).
fn cpu_time() -> Duration {
    let stat = std::fs::read_to_string("/proc/self/stat").unwrap_or_default();
    // utime and stime: fields 14 and 15, counted after the ")" ending field 2
    let ticks: u64 = stat
        .rsplit_once(')')
        .map_or("", |(_, rest)| rest)
        .split_whitespace()
        .skip(11)
        .take(2)
        .filter_map(|field| field.parse::<u64>().ok())
        .sum();
    Duration::from_millis(ticks * 10)
}

/// Hands the memory freed by the last session back to the system: glibc
/// keeps the heap the model used, about 110 MB, otherwise.
fn release_memory() {
    // SAFETY: malloc_trim only returns free heap pages to the system. glibc's:
    // Linux builds of voicy link glibc, as cpal needs ALSA.
    unsafe {
        libc::malloc_trim(0);
    }
}

/// This process's peak memory, `VmHWM` in /proc.
fn peak_memory_kb() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .unwrap_or_default()
        .lines()
        .find_map(|line| line.strip_prefix("VmHWM:"))
        .and_then(|value| value.trim().trim_end_matches("kB").trim().parse().ok())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mode(line: &str) -> Result<Mode, String> {
        parse_args(line.split_whitespace().map(String::from))
    }

    fn segment(speech_ms: u64, gap_ms: Option<u64>) -> Segment {
        Segment {
            samples: vec![],
            speech: Duration::from_millis(speech_ms),
            gap_before: gap_ms.map(Duration::from_millis),
        }
    }

    #[test]
    fn modes() {
        assert_eq!(mode(""), Ok(Mode::Listen));
        assert_eq!(mode("-h"), Ok(Mode::Help));
        assert_eq!(mode("--version"), Ok(Mode::Version));
        assert!(matches!(mode("setup --yes"), Ok(Mode::Setup(_))));
        assert_eq!(mode("setup --help"), Ok(Mode::Help));
        assert_eq!(mode("config"), Ok(Mode::Config));
    }

    #[test]
    fn bad_arguments_are_refused() {
        for line in [
            "--loud",
            "a.wav",
            "setup --loud",
            "--version x",
            "--no-tray",
        ] {
            assert!(mode(line).is_err(), "{line}");
        }
    }

    /// A WAV file's frames, with a second of silence on each side so that its
    /// speech starts and ends as a segment. 16 kHz mono 16-bit only.
    fn wav_frames(path: &str) -> Vec<Frame> {
        let reader = hound::WavReader::open(path).unwrap();
        let spec = reader.spec();
        assert_eq!(
            (spec.channels, spec.sample_rate, spec.bits_per_sample),
            (1, segmenter::SAMPLE_RATE, 16),
            "{path}"
        );
        let silence = vec![0; segmenter::SAMPLE_RATE as usize];
        let mut samples = silence.clone();
        samples.extend(reader.into_samples::<i16>().map(Result::unwrap));
        samples.extend(silence);
        samples.as_chunks::<{ segmenter::FRAME }>().0.to_vec()
    }

    const RECORDINGS: [(&str, &str); 6] = [
        ("go-code", "-> ACTION code"),
        ("go-claude", "-> ACTION claude"),
        ("go-firefox", "-> ACTION firefox"),
        ("go-terminal", "-> ACTION terminal"),
        // A name alone, and a word heard as "j": no prefix, no action.
        ("code-alone", "-> no action"),
        ("zizi", "-> no action"),
    ];

    /// The whole pipeline, VAD to Vosk, on real recordings and the default
    /// config. Needs libvosk and the French model: the first run downloads
    /// them into ~/.cache/voicy, as voicy itself does.
    #[test]
    fn recordings_ask_for_the_right_commands() {
        let dir = env!("CARGO_MANIFEST_DIR");
        let config = Config::load(Path::new(&format!("{dir}/src/config.toml"))).unwrap();
        let respond = Respond {
            config: &config,
            switcher: None,
            notifier: None,
            opener: open::Opener::default(),
        };
        let mut ears = Ears::new(respond).unwrap();
        for (name, expected) in RECORDINGS {
            let frames = wav_frames(&format!("{dir}/tests/recordings/{name}.wav"));
            let lines: Vec<String> = frames
                .iter()
                .filter_map(|frame| ears.hear(frame, Duration::ZERO))
                .collect();
            assert_eq!(lines.len(), 1, "{name}: one segment: {lines:?}");
            assert!(
                lines[0].contains(&format!("{expected} ")),
                "{name}: {}",
                lines[0]
            );
        }
    }

    #[test]
    fn requests_fold_into_listening_or_not() {
        use Request::{Listen, Quit, Reload, Stop};
        assert_eq!(after(true, [Reload]), Some(true));
        assert_eq!(after(false, [Reload]), Some(false));
        assert_eq!(after(true, [Stop, Reload]), Some(false));
        assert_eq!(after(true, [Reload, Stop]), Some(false));
        assert_eq!(after(false, [Listen, Reload]), Some(true));
        assert_eq!(after(true, [Reload, Quit, Listen]), None);
    }

    #[test]
    fn the_filter_keeps_isolated_short_speech() {
        let listen = config::Listen::default();
        assert!(rejection(&listen, &segment(800, None)).is_none());
        assert!(rejection(&listen, &segment(800, Some(3000))).is_none());
        assert!(rejection(&listen, &segment(100, None)).is_some());
        assert!(rejection(&listen, &segment(2500, None)).is_some());
        assert!(rejection(&listen, &segment(800, Some(300))).is_some());
    }

    #[test]
    fn steps_add_up() {
        let mut steps = Steps::default();
        steps.add("silence", Duration::from_millis(400));
        steps.add("decode", Duration::from_millis(54));
        assert_eq!(steps.to_string(), " | silence 400 + decode 54 = 454 ms");
    }
}
