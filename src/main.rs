//! voicy: listens all the time, and does what each command asks for.

mod actions;
mod add;
mod audio;
mod cli;
mod config;
mod doctor;
mod eager;
mod edit;
mod jsonc;
mod keyboard;
mod kwin;
mod learn;
mod notify;
mod open;
mod paused;
mod record;
mod replay;
mod segmenter;
mod service;
mod switch;
mod sys;
mod tray;
mod voice;
mod vosk;

use std::io::IsTerminal as _;
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};

use actions::Actor;
use cli::Mode;
use config::Config;
use eager::{Eager, Look};
use notify::{Alerts, Notifier};
use paused::Paused;
use record::Recorder;
use segmenter::{Frame, Moment, Segment, Segmenter};
use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
use signal_hook::iterator::Signals;
use tray::Request;
use voice::Voices;
use zbus::Connection;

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

fn main() {
    let mode = cli::parse(std::env::args().skip(1)).unwrap_or_else(|message| {
        eprintln!("{message}");
        std::process::exit(2);
    });
    let config = Config::default_path();
    let result = match mode {
        Mode::Help(topic) => sys::print(&topic.help()),
        Mode::Version => {
            println!("voicy {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        Mode::Run => {
            single_heap();
            run(&config)
        }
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
        Mode::List => Config::load(&config).and_then(|config| sys::print(&config.list())),
        Mode::Add(phrase) => add::run(&config, phrase.as_deref()),
        Mode::Learn(dir) => learn::run(&config, dir),
        Mode::Replay(dir) => replay::run(&config, &dir),
    };
    if let Err(message) = result {
        eprintln!("voicy: {message}");
        std::process::exit(1);
    }
}

/// The file as it is, even wrong.
fn show_config(path: &Path) -> Result<(), String> {
    Config::create(path)?;
    let text = std::fs::read_to_string(path).map_err(sys::at(path))?;
    sys::print(&text)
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
    // First: another voicy may be running, and this one must then do nothing.
    let bus = switch::session_bus()?;
    let alerts = Alerts::new(bus.clone());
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
    let tray = tray::spawn(requests.clone(), config.to_path_buf(), alerts.clone())
        .inspect_err(|message| eprintln!("warning: {message}"))
        .ok();
    let show = |listening: bool| {
        switch::set_listening(&bus, listening);
        if let Some(tray) = &tray {
            tray.update(|tray| tray.listening = listening);
        }
    };

    // What Resume and Pause asked for last. A session that ends on its own (a
    // wrong config) leaves it, so that Reload starts it again.
    let mut listening = starts_listening(tray.is_some(), Paused::file().get());
    if !listening {
        eprintln!("starting paused, as it was left: Resume, in the tray, has it listen");
    }
    loop {
        // Requests sent before the session would end it at once.
        let Some(still) = after(listening, requests.take()) else {
            return Ok(());
        };
        listening = still;
        if listening {
            show(true);
            let listened = listen(config, &bus, &alerts, &requests);
            release_memory();
            show(false);
            if tray.is_none() && !requests.interrupting() {
                // An error, for systemd to restart voicy. Not notified: it
                // would be again at each restart, every 5 s.
                return listened;
            }
            match listened {
                // Asked to pause meanwhile: the user knows.
                Err(message) if requests.interrupting() => eprintln!("voicy: {message}"),
                Err(message) => alerts.stopped(&message),
                Ok(()) => {}
            }
            eprintln!("not listening");
        }
        let Some(next) = after(listening, requests.wait()) else {
            return Ok(());
        };
        listening = next;
    }
}

/// Without the tray, nothing could start it later: voicy listens anyway.
fn starts_listening(tray: bool, paused: Result<bool, String>) -> bool {
    let paused = paused.unwrap_or_else(|message| {
        eprintln!("warning: was voicy paused? {message}");
        false
    });
    if paused && !tray {
        eprintln!("warning: voicy was left paused, but listens: no tray to resume it from");
    }
    !tray || !paused
}

/// Whether voicy listens after `requests`, given whether it did before them;
/// None to quit.
fn after(listening: bool, requests: impl IntoIterator<Item = Request>) -> Option<bool> {
    requests
        .into_iter()
        .try_fold(listening, |listening, request| match request {
            Request::Quit => None,
            Request::Pause => Some(false),
            Request::Resume => Some(true),
            Request::Reload => Some(listening),
        })
}

/// One listening session, on the microphone until a request interrupts it:
/// loads the config and Vosk, and frees them when done.
fn listen(
    config: &Path,
    bus: &Connection,
    alerts: &Alerts,
    requests: &tray::Requests,
) -> Result<(), String> {
    let config = Config::load(config)?;
    let opener = open::Opener::new(&config);
    let kwin = kwin::Kwin::new(bus.clone())?;
    let respond = Respond {
        config: &config,
        notifier: Notifier::new(&config, &kwin, opener.browser.as_deref()),
        actor: Some(Actor::new(
            &config,
            switch::Switcher::new(kwin),
            opener,
            alerts.clone(),
        )),
    };
    let started = Instant::now();
    let (mut ears, left_out) = Ears::new(respond)?;
    warn(&left_out);
    // Rather any voice than none: voicy must listen.
    match Voices::to_obey(&config).and_then(|voices| ears.obey_only(voices)) {
        Ok(()) if ears.voices.is_empty() => {}
        Ok(()) => eprintln!(
            "obeys only the {} learnt",
            sys::plural(ears.voices.len(), "voice")
        ),
        Err(message) => alerts.any_voice(&message),
    }
    eprintln!(
        "vosk loaded in {:.1}s; {} phrases",
        started.elapsed().as_secs_f32(),
        ears.vosk.phrases().len()
    );
    ears.recorder = config.debug.record_dir.clone().and_then(|dir| {
        Recorder::new(dir.clone())
            .inspect(|_| eprintln!("recording each decoded segment into {}", dir.display()))
            .inspect_err(|message| eprintln!("warning: not recording: {message}"))
            .ok()
    });
    let audio::Microphone {
        source, mut frames, ..
    } = audio::microphone(
        config.listen.microphone.as_deref(),
        || requests.interrupting(),
        config.listen.buffer,
    )?;
    eprintln!("listening on {}", audio::describe(source.as_ref()));
    if let Some(source) = &source
        && !ears.voices.is_empty()
        && !ears.voices.on(source)
    {
        warn(&[
            "your voice isn't learnt on this microphone: some commands may be \
             ignored as another's. Run `voicy learn` on it"
                .into(),
        ]);
    }

    let (listening, cpu_at_start) = (Instant::now(), cpu_time());
    let ended = frames.try_for_each(|frame| {
        if let Some(heard) = ears.hear(&frame?) {
            println!("{:7.1}s  {}", listening.elapsed().as_secs_f32(), heard.line);
        }
        Ok(())
    });
    eprintln!("{}", ears.stats.report(listening, cpu_at_start));
    ended
}

fn warn(messages: &[String]) {
    for message in messages {
        eprintln!("warning: {message}");
    }
}

/// What voicy did at the end of a speech, or before it.
struct Heard {
    /// For the log.
    line: String,
    /// The command obeyed, by its index in the config.
    obeyed: Option<usize>,
    /// Whether the speech was decoded, not dropped by the filter.
    decoded: bool,
}

/// Frames to commands: speech detection, segments, filter, Vosk, response. Vosk
/// follows the speech as it comes, to answer before its end.
struct Ears<'a> {
    respond: Respond<'a>,
    recorder: Option<Recorder>,
    /// Empty to obey any voice.
    voices: Voices,
    vosk: vosk::Vosk,
    detector: earshot::Detector,
    segmenter: Segmenter,
    eager: Eager,
    /// The speech in the current segment when its command was obeyed: the rest
    /// of it is ignored.
    obeyed: Option<Duration>,
    stats: Stats,
}

impl<'a> Ears<'a> {
    /// Also returns why some phrases can't be heard.
    fn new(respond: Respond<'a>) -> Result<(Self, Vec<String>), String> {
        Self::with_model(&vosk::Model::load()?, respond)
    }

    /// [`Ears::new`], with a model already loaded.
    fn with_model(
        model: &Rc<vosk::Model>,
        respond: Respond<'a>,
    ) -> Result<(Self, Vec<String>), String> {
        let config = respond.config;
        let (vosk, left_out) = vosk::Vosk::new(model, config.phrases(), config.listen.gain)?;
        let ears = Self {
            respond,
            recorder: None,
            voices: Voices::default(),
            vosk,
            detector: earshot::Detector::default(),
            segmenter: segmenter(&config.listen),
            eager: Eager::default(),
            obeyed: None,
            stats: Stats::default(),
        };
        Ok((ears, left_out))
    }

    /// Obeys only `voices` from now on, or any voice if there are none.
    fn obey_only(&mut self, voices: Voices) -> Result<(), String> {
        if !voices.is_empty() {
            self.vosk.print_voices()?;
        }
        self.voices = voices;
        Ok(())
    }

    /// Forgets all it heard, as if new, but keeps the loaded model.
    fn forget(&mut self) {
        self.vosk.forget();
        self.detector.reset();
        self.segmenter = segmenter(&self.respond.config.listen);
        self.eager = Eager::default();
        self.obeyed = None;
    }

    /// Takes the next frame from the microphone. Responds to a command as soon
    /// as it is sure of it, to anything else at the end of its segment, and
    /// returns what it did.
    fn hear(&mut self, frame: &Frame) -> Option<Heard> {
        if let Some(recorder) = &mut self.recorder {
            recorder.push(frame);
        }
        let speech_prob = self.detector.predict(&frame[..]).as_f32();
        let (early_silence, end_silence) =
            (self.segmenter.early_silence(), self.segmenter.end_silence());
        let (moment, segment) = self.segmenter.push(frame, speech_prob)?;
        let ended = moment == Moment::End;
        if ended {
            self.stats.segments += 1;
            self.eager = Eager::default();
        }
        if let Some(obeyed) = self.obeyed {
            if ended {
                self.obeyed = None;
                // Another command may follow closely, unless the user went on
                // talking.
                if segment.speech.saturating_sub(obeyed) <= self.respond.config.listen.max_speech {
                    self.segmenter.forget_speech();
                }
            }
            return None;
        }
        let head = || format!("{:4.2}s speech", segment.speech.as_secs_f32());
        let listen = &self.respond.config.listen;
        if let Some(reason) = rejection(listen, segment) {
            if !ended {
                return None;
            }
            self.vosk.forget();
            return Some(Heard {
                line: format!("{}  -> ignored: {reason}", head()),
                obeyed: None,
                decoded: false,
            });
        }
        let silence = match moment {
            Moment::Speech
                if self.respond.config.any_while_speaking()
                    && self.eager.is_due(segment.speech) =>
            {
                Duration::ZERO
            }
            Moment::Speech | Moment::Quiet => {
                self.vosk.follow(&segment.samples);
                return None;
            }
            Moment::Pause => early_silence,
            Moment::End => end_silence,
        };
        // What each step took, after the end of speech.
        let mut steps = Steps::default();
        steps.add("silence", silence);
        let deciding = Instant::now();
        let decision = self.vosk.decide(&segment.samples);
        let decode = deciding.elapsed();
        steps.add("decode", decode);
        self.stats.decisions += 1;
        self.stats.deciding += decode;
        if !(self.respond).answers(moment, segment.speech, &decision, &mut self.eager) {
            return None;
        }
        let similarity =
            (!self.voices.is_empty() && self.respond.heard(&decision).is_some()).then(|| {
                steps.time("print", || {
                    (self.voices).nearest(&decision, &segment.samples, &mut self.vosk)
                })
            });
        if !ended && !voice::obeyed(similarity) {
            // Not yet: the more speech, the surer whose voice it is.
            return None;
        }
        let outcome = self.respond.to(&decision, similarity, &mut steps);
        let acted = matches!(outcome, Outcome::Action(..));
        self.obeyed = (!ended && acted).then_some(segment.speech);
        self.stats.actions += u32::from(acted);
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
        let voice = similarity.map_or_else(String::new, |s| format!(", voice {s:.2}"));
        let line = format!(
            "{}  -> {outcome}  (heard \"{}\", conf {:.2}{voice}){steps}{saving}",
            head(),
            decision.heard,
            decision.confidence
        );
        if ended && acted {
            self.segmenter.forget_speech();
        }
        Some(Heard {
            line,
            obeyed: decision.command.filter(|_| acted),
            decoded: true,
        })
    }
}

fn segmenter(listen: &config::Listen) -> Segmenter {
    Segmenter::new(listen.early_silence, listen.end_silence, listen.min_speech)
}

/// What voicy does with what it heard.
struct Respond<'a> {
    config: &'a Config,
    /// None to only say what it would do: tests, `voicy replay`.
    actor: Option<Actor>,
    notifier: Option<Notifier>,
}

impl<'a> Respond<'a> {
    /// Does nothing, and shows nothing.
    fn nothing(config: &'a Config) -> Self {
        Self {
            config,
            actor: None,
            notifier: None,
        }
    }
}

impl Respond<'_> {
    /// Whether to respond to what was heard now, not later.
    fn answers(
        &self,
        moment: Moment,
        speech: Duration,
        decision: &vosk::Decision,
        eager: &mut Eager,
    ) -> bool {
        match moment {
            Moment::Speech | Moment::Quiet => eager.confirms(speech, self.look(decision)),
            Moment::Pause => decision.sure(|i| self.config.min_confidence(i)).is_some(),
            Moment::End => true,
        }
    }

    /// What was heard, while the user still speaks.
    fn look(&self, decision: &vosk::Decision) -> Look {
        let config = self.config;
        let min_confidence = |i| {
            config
                .min_confidence(i)
                .max(config.listen.while_speaking_confidence)
        };
        match decision.sure(min_confidence) {
            Some(command) if config.while_speaking(command) => Look::Command(command),
            // Obeyed in the pause that follows it.
            Some(_) => Look::Maybe,
            None if decision.may_start => Look::Maybe,
            None => Look::Other,
        }
    }

    /// The command heard, if confidently enough.
    fn heard(&self, decision: &vosk::Decision) -> Option<usize> {
        (decision.command).filter(|&i| decision.confidence >= self.config.min_confidence(i))
    }

    /// Notifies the command heard, if any, and starts its actions if it is sure,
    /// and its voice near enough to the user's. Adds the time that took to
    /// `steps`.
    fn to(
        &self,
        decision: &vosk::Decision,
        similarity: Option<f32>,
        steps: &mut Steps,
    ) -> Outcome<'_> {
        let Some(i) = decision.command else {
            return Outcome::Nothing;
        };
        let command = &self.config.commands[i];
        if self.heard(decision).is_none() {
            self.notify(steps, |notifier| notifier.unsure(i));
            return Outcome::Unsure(command.first_phrase());
        }
        if !voice::obeyed(similarity) {
            return Outcome::Stranger(command.first_phrase());
        }
        self.notify(steps, |notifier| notifier.done(i));
        if let Some(actor) = &self.actor {
            actor.start(i);
        }
        Outcome::Action(command)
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
    /// A command's first phrase, heard too unsure.
    Unsure(&'a str),
    /// A command's first phrase, in another voice than the user's.
    Stranger(&'a str),
    /// A command, obeyed.
    Action(&'a config::Command),
}

impl Outcome<'_> {
    /// For file names.
    fn label(&self) -> &'static str {
        match self {
            Self::Nothing => "none",
            Self::Unsure(_) => "unsure",
            Self::Stranger(_) => "stranger",
            Self::Action(..) => "action",
        }
    }
}

impl std::fmt::Display for Outcome<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Nothing => write!(f, "no action"),
            Self::Unsure(name) => write!(f, "{name}?  ignored: low confidence"),
            Self::Stranger(name) => write!(f, "{name}?  ignored: not your voice"),
            Self::Action(command) => {
                write!(
                    f,
                    "ACTION {} ({})",
                    command.first_phrase(),
                    command.what_it_does()
                )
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
    /// ` | silence 400 + decode 54 = 454 ms`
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

/// One heap for all threads: in glibc's one per thread, each model loaded leaves
/// pieces that [`release_memory`] can't give back. Call before any thread starts.
fn single_heap() {
    // SAFETY: mallopt only sets a limit of malloc's.
    unsafe {
        libc::mallopt(libc::M_ARENA_MAX, 1);
    }
}

/// Hands the memory freed by the last session back to the system: glibc
/// keeps the heap the model used, about 110 MB, otherwise.
fn release_memory() {
    // SAFETY: malloc_trim only returns free heap pages to the system. glibc's:
    // Linux builds of voicy link glibc: libvosk needs it.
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

    fn segment(speech_ms: u64, gap_ms: Option<u64>) -> Segment {
        Segment {
            samples: vec![],
            speech: Duration::from_millis(speech_ms),
            gap_before: gap_ms.map(Duration::from_millis),
        }
    }

    const RECORDINGS: [(&str, &str); 6] = [
        ("go-code", "-> ACTION go code"),
        ("go-claude", "-> ACTION go claude"),
        ("go-firefox", "-> ACTION go firefox"),
        ("go-terminal", "-> ACTION go terminal"),
        // Talk, and a word heard as "j": no whole phrase, no action.
        ("quoi", "-> no action"),
        ("zizi", "-> no action"),
    ];

    fn recording(name: &str) -> Vec<Frame> {
        let dir = env!("CARGO_MANIFEST_DIR");
        replay::frames(Path::new(&format!("{dir}/tests/recordings/{name}.wav"))).unwrap()
    }

    /// Ears that only say what they would do.
    fn ears(config: &Config) -> Ears<'_> {
        Ears::new(Respond::nothing(config)).unwrap().0
    }

    /// What each speech gave, as the log says it.
    fn hear_all<'f>(
        ears: &mut Ears<'_>,
        frames: impl IntoIterator<Item = &'f Frame>,
    ) -> Vec<String> {
        frames
            .into_iter()
            .filter_map(|frame| ears.hear(frame))
            .map(|heard| heard.line)
            .collect()
    }

    /// Whether the frame is well into a recording's speech.
    fn loud(frame: &Frame) -> bool {
        frame.iter().any(|&s| s.abs() > 1000)
    }

    /// A recording without the silence before its speech.
    fn from_speech(recording: &[Frame]) -> &[Frame] {
        &recording[recording.iter().position(loud).unwrap() - 4..]
    }

    /// The whole pipeline, VAD to Vosk, on real recordings and their config.
    /// Needs libvosk and the French model: the first run downloads them into
    /// ~/.cache/voicy, as voicy itself does.
    #[test]
    fn recordings_ask_for_the_right_commands() {
        let mut config = replay::recordings_config();
        for while_speaking in [true, false] {
            config.listen.while_speaking = while_speaking;
            let mut ears = ears(&config);
            for (name, expected) in RECORDINGS {
                let lines = hear_all(&mut ears, &recording(name));
                assert_eq!(lines.len(), 1, "{name}: one segment: {lines:?}");
                assert!(
                    lines[0].contains(&format!("{expected} ")),
                    "{name}: {}",
                    lines[0]
                );
            }
        }
    }

    /// Speech right after a command makes one segment, too long for a command:
    /// it is obeyed before that, and only once.
    #[test]
    fn a_command_is_obeyed_before_the_speech_that_follows_it() {
        let config = replay::recordings_config();
        let mut ears = ears(&config);
        let (command, speech) = (recording("go-terminal"), recording("go-firefox"));
        let mut frames = command.iter();
        let line = frames.find_map(|frame| ears.hear(frame)).unwrap().line;
        assert!(line.contains("-> ACTION go terminal "), "{line}");
        assert!(frames.len() > 0, "before the end");
        // Straight to the speech, then its trailing silence: the segment ends.
        let start = speech.iter().position(loud).unwrap();
        let lines = hear_all(&mut ears, &speech[start..]);
        assert!(lines.is_empty(), "{lines:?}");
        assert_eq!(ears.stats.segments, 1);
    }

    #[test]
    fn a_command_may_follow_another_closely() {
        let mut config = replay::recordings_config();
        for while_speaking in [true, false] {
            config.listen.while_speaking = while_speaking;
            if !while_speaking {
                // Obeyed at the end of its segment.
                config.listen.early_silence = 2 * config.listen.end_silence;
            }
            let mut ears = ears(&config);
            let (first, second) = (recording("go-terminal"), recording("go-claude"));
            let first_end = first.iter().rposition(loud).unwrap();
            // The VAD measures 448 ms: between end_silence and min_gap.
            let frames = first[..first_end + 2].iter().chain(from_speech(&second));
            let lines = hear_all(&mut ears, frames);
            assert_eq!(lines.len(), 2, "{lines:?}");
            assert!(lines[0].contains("-> ACTION go terminal "), "{lines:?}");
            assert!(lines[1].contains("-> ACTION go claude "), "{lines:?}");
        }
    }

    #[test]
    fn a_command_may_not_follow_closely_the_talk_after_another() {
        let config = replay::recordings_config();
        let mut ears = ears(&config);
        let (talk, command) = (recording("go-firefox"), recording("go-claude"));
        let end = talk.iter().rposition(loud).unwrap();
        let start = talk.iter().position(loud).unwrap();
        let mut frames = talk[..=end].to_vec();
        for _ in 0..4 {
            frames.extend(&talk[start..=end]);
        }
        // The VAD measures 416 ms: between end_silence and min_gap.
        frames.extend(&talk[end + 1..end + 12]);
        frames.extend(from_speech(&command));
        let lines = hear_all(&mut ears, &frames);
        assert_eq!(ears.stats.segments, 2, "{lines:?}");
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(lines[0].contains("-> ACTION go firefox "), "{lines:?}");
        assert!(lines[1].contains("follows other speech"), "{lines:?}");
    }

    /// As another voice would say it: a fourth higher, and faster.
    fn by_another(recording: &[Frame]) -> Vec<Frame> {
        let samples: Vec<i16> = (recording.concat().chunks(4))
            .flat_map(|four| four.iter().copied().take(3))
            .collect();
        samples.as_chunks().0.to_vec()
    }

    #[test]
    fn only_the_voice_learnt_is_obeyed() {
        let mut config = replay::recordings_config();
        let speeches = ["go-code", "go-firefox"].map(|name| recording(name).concat());
        let mut vosk = ears(&config).vosk;
        vosk.print_voices().unwrap();
        let voices = Voices::of(&mut vosk, &speeches);
        for while_speaking in [true, false] {
            config.listen.while_speaking = while_speaking;
            let mut ears = ears(&config);
            ears.obey_only(voices.clone()).unwrap();

            let lines = hear_all(&mut ears, &recording("go-terminal"));
            assert_eq!(lines.len(), 1, "{lines:?}");
            assert!(lines[0].contains("-> ACTION go terminal "), "{lines:?}");

            ears.forget();
            // Said once, whatever the looks and pauses before the end.
            let lines = hear_all(&mut ears, &by_another(&recording("go-terminal")));
            assert_eq!(lines.len(), 1, "{lines:?}");
            assert!(
                lines[0].contains("go terminal?  ignored: not your voice"),
                "{lines:?}"
            );
        }
    }

    #[test]
    fn any_voice_is_obeyed_before_one_is_learnt() {
        let config = replay::recordings_config();
        let mut ears = ears(&config);
        ears.obey_only(Voices::default()).unwrap();
        let lines = hear_all(&mut ears, &by_another(&recording("go-terminal")));
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].contains("-> ACTION go terminal "), "{lines:?}");
    }

    #[test]
    fn starts_as_it_was_left() {
        assert!(starts_listening(true, Ok(false)));
        assert!(!starts_listening(true, Ok(true)));
        assert!(starts_listening(false, Ok(true)), "no tray");
        assert!(starts_listening(true, Err("unreadable".into())));
    }

    #[test]
    fn requests_fold_into_listening_or_not() {
        use Request::{Pause, Quit, Reload, Resume};
        assert_eq!(after(true, [Reload]), Some(true));
        assert_eq!(after(false, [Reload]), Some(false));
        assert_eq!(after(true, [Pause, Reload]), Some(false));
        assert_eq!(after(true, [Reload, Pause]), Some(false));
        assert_eq!(after(false, [Resume, Reload]), Some(true));
        assert_eq!(after(true, [Reload, Quit, Resume]), None);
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
