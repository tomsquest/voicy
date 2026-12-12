//! voicy: listens all the time, and switches to the app each command asks for.

mod audio;
mod config;
mod segmenter;
mod setup;
mod switch;
mod tray;
mod vosk;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use config::Config;
use segmenter::{Frame, Segment, Segmenter};
use tray::Request;

const USAGE: &str = "\
usage: voicy [--config FILE] [--no-tray] [--no-switch] [--save DIR] [--min-speech S] [--max-speech S]
             [--min-gap S] [--no-filter] [FILE.wav ...]
       voicy [--config FILE] --switch NAME
       voicy setup [--remove] [--yes]
       voicy --version

Listens to the microphone, and switches to the app each command asks for, on
KDE Plasma 6: say the prefix, then a name, e.g. \"go firefox\". The commands are
in ~/.config/voicy/config.toml, written on first run.

--no-tray        no tray icon: listen until Ctrl+C
--no-switch      only print the command heard
--save DIR       save each speech segment as a WAV in DIR
--min-speech, --max-speech, --min-gap, --no-filter
                 which segments are decoded: commands are short, after silence
FILE.wav ...     run 16 kHz mono WAVs through the same pipeline; only prints
--switch NAME    switch once, as if the prefix then NAME had been said, and
                 exit; NAME may also be a desktop file id
setup            copy voicy to ~/.local/bin, and run it with each desktop
                 session (systemd user service); --remove undoes it";

struct Args {
    config: PathBuf,
    files: Vec<String>,
    save: Option<String>,
    tray: bool,
    switch: bool,
    switch_once: Option<String>,
    filter: Filter,
}

/// Keeps isolated, short utterances: commands, not conversation.
struct Filter {
    enabled: bool,
    min_speech: Duration,
    max_speech: Duration,
    min_gap: Duration,
}

impl Filter {
    /// Why this segment is dropped, if it is.
    fn rejection(&self, segment: &Segment) -> Option<String> {
        let secs = |d: Duration| d.as_secs_f32();
        if !self.enabled {
            return None;
        }
        if segment.speech < self.min_speech {
            return Some(format!("too short (< {}s)", secs(self.min_speech)));
        }
        if segment.speech > self.max_speech {
            return Some(format!("too long (> {}s)", secs(self.max_speech)));
        }
        let gap = segment.gap_before.filter(|&gap| gap < self.min_gap)?;
        Some(format!(
            "follows other speech ({:.1}s gap < {}s)",
            secs(gap),
            secs(self.min_gap)
        ))
    }
}

fn parse_args(mut args: impl Iterator<Item = String>) -> Result<Args, String> {
    let mut parsed = Args {
        config: Config::default_path(),
        files: vec![],
        save: None,
        tray: true,
        switch: true,
        switch_once: None,
        filter: Filter {
            enabled: true,
            min_speech: Duration::from_millis(200),
            max_speech: Duration::from_secs(2),
            min_gap: Duration::from_millis(500),
        },
    };
    while let Some(arg) = args.next() {
        let mut value = |name: &str| args.next().ok_or(format!("{name} needs a value"));
        let mut seconds = |name: &str| {
            value(name)?
                .parse()
                .ok()
                .and_then(|s| Duration::try_from_secs_f64(s).ok())
                .ok_or(format!("{name}: not a number of seconds"))
        };
        match arg.as_str() {
            "--config" => parsed.config = value("--config")?.into(),
            "--switch" => parsed.switch_once = Some(value("--switch")?),
            "--save" => parsed.save = Some(value("--save")?),
            "--min-speech" => parsed.filter.min_speech = seconds("--min-speech")?,
            "--max-speech" => parsed.filter.max_speech = seconds("--max-speech")?,
            "--min-gap" => parsed.filter.min_gap = seconds("--min-gap")?,
            "--no-filter" => parsed.filter.enabled = false,
            "--no-switch" => parsed.switch = false,
            "--no-tray" => parsed.tray = false,
            option if option.starts_with('-') => {
                return Err(format!("unknown option {option}\n\n{USAGE}"));
            }
            _ => parsed.files.push(arg),
        }
    }
    Ok(parsed)
}

fn main() {
    let asked = |flags: [&str; 2]| std::env::args().skip(1).any(|arg| flags.contains(&&*arg));
    if asked(["-h", "--help"]) {
        println!("{USAGE}");
        return;
    }
    if asked(["-V", "--version"]) {
        println!("voicy {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    let mut command_line = std::env::args().skip(1).peekable();
    if command_line.next_if(|arg| arg == "setup").is_some() {
        let (mut remove, mut yes) = (false, false);
        for arg in command_line {
            match arg.as_str() {
                "--remove" => remove = true,
                "--yes" => yes = true,
                _ => {
                    eprintln!("usage: voicy setup [--remove] [--yes]");
                    std::process::exit(2);
                }
            }
        }
        if let Err(message) = setup::run(remove, yes) {
            eprintln!("voicy setup: {message}");
            std::process::exit(1);
        }
        return;
    }
    let args = parse_args(command_line).unwrap_or_else(|message| {
        eprintln!("{message}");
        std::process::exit(2);
    });
    let result = match &args.switch_once {
        Some(name) => switch_once(&args.config, name),
        None => run(&args),
    };
    if let Err(message) = result {
        eprintln!("voicy: {message}");
        std::process::exit(1);
    }
}

/// `--switch NAME`: switches to the app, as if the prefix then NAME had been
/// said. NAME may also be any desktop file id.
fn switch_once(config: &Path, name: &str) -> Result<(), String> {
    let config = Config::load(config)?;
    let (desktop_id, class) = config.command_named(name).map_or((name, None), |command| {
        (command.switch.as_str(), command.class.as_deref())
    });
    switch::Switcher::connect()?.switch(desktop_id, class)?;
    // A launch happens when KWin calls back: give it time to.
    std::thread::sleep(Duration::from_millis(500));
    Ok(())
}

/// Frames, with the index of the file they come from (0 for the microphone),
/// and the microphone's stream, to keep alive while reading them.
type Frames = (
    Option<cpal::Stream>,
    Box<dyn Iterator<Item = (usize, Frame)>>,
);

/// The files' frames, or the microphone's when there is no file.
fn frames(files: &[String], stop: Arc<AtomicBool>) -> Result<Frames, String> {
    if files.is_empty() {
        let (stream, name, frames) = audio::microphone(stop)?;
        eprintln!("listening on {name}");
        return Ok((Some(stream), Box::new(frames.map(|frame| (0, frame)))));
    }
    let files = files
        .iter()
        .map(|path| audio::file(path))
        .collect::<Result<Vec<_>, _>>()?;
    let frames = files
        .into_iter()
        .enumerate()
        .flat_map(|(i, frames)| frames.map(move |frame| (i, frame)));
    Ok((None, Box::new(frames)))
}

#[derive(Default)]
struct Stats {
    segments: u32,
    decisions: u32,
    actions: u32,
    deciding: Duration,
}

fn run(args: &Args) -> Result<(), String> {
    if args.files.is_empty() {
        run_live(args)
    } else {
        listen(args, None, &Arc::new(AtomicBool::new(false)))
    }
}

/// Listens until Quit, or Ctrl+C. With the tray icon, Stop and Listen end and
/// start listening sessions; without it, voicy listens once.
fn run_live(args: &Args) -> Result<(), String> {
    let (requests, received) = mpsc::channel();
    let interrupt = Arc::new(AtomicBool::new(false));
    let (on_ctrl_c, quit) = (Arc::clone(&interrupt), requests.clone());
    ctrlc::set_handler(move || {
        on_ctrl_c.store(true, Ordering::Relaxed);
        let _ = quit.send(Request::Quit);
    })
    .map_err(|e| e.to_string())?;
    let tray = if args.tray {
        tray::spawn(requests, Arc::clone(&interrupt), args.config.clone())
            .inspect_err(|message| eprintln!("warning: {message}"))
            .ok()
    } else {
        None
    };
    let show = |listening: bool| {
        if let Some(tray) = &tray {
            tray.update(|tray| tray.listening = listening);
        }
    };
    let switcher = if args.switch {
        Some(switch::Switcher::connect()?)
    } else {
        None
    };

    let mut request = Request::Listen;
    loop {
        if matches!(request, Request::Listen) {
            interrupt.store(false, Ordering::Relaxed);
            show(true);
            let listened = listen(args, switcher.as_ref(), &interrupt);
            release_memory();
            show(false);
            match (listened, &tray) {
                (Err(message), Some(_)) => eprintln!("voicy: {message}"),
                (listened, None) => return listened,
                (Ok(()), Some(_)) => {}
            }
            eprintln!("stopped");
        }
        // The last request counts: Listen clicked twice, then Stop, is Stop.
        request = match received.try_iter().last() {
            Some(request) => request,
            None => received.recv().unwrap_or(Request::Quit),
        };
        if matches!(request, Request::Quit) {
            return Ok(());
        }
    }
}

/// One listening session, on the microphone until `interrupt` is set, or on
/// the files: loads the config and Vosk, and frees them when done.
fn listen(
    args: &Args,
    switcher: Option<&switch::Switcher>,
    interrupt: &Arc<AtomicBool>,
) -> Result<(), String> {
    let config = Config::load(&args.config)?;
    let started = Instant::now();
    let (mut vosk, left_out) = vosk::Vosk::load(config.phrases())?;
    for message in left_out {
        eprintln!("warning: {message}");
    }
    let mut detector = earshot::Detector::default();
    eprintln!(
        "vosk loaded in {:.1}s; {} phrases",
        started.elapsed().as_secs_f32(),
        vosk.phrase_count()
    );
    let live = args.files.is_empty();
    let (_stream, frames) = frames(&args.files, Arc::clone(interrupt))?;

    let (listening, cpu_at_start) = (Instant::now(), cpu_time());
    let mut segmenter = Segmenter::new();
    let mut stats = Stats::default();
    for (file, frame) in frames {
        let speech_prob = detector.predict(&frame[..]).as_f32();
        let Some(segment) = segmenter.push(&frame, speech_prob) else {
            continue;
        };
        stats.segments += 1;
        let source = if live {
            format!("{:7.1}s", listening.elapsed().as_secs_f32())
        } else {
            args.files[file].clone()
        };
        let saved = match &args.save {
            Some(dir) => format!(" [{}]", audio::save(dir, &segment.samples)?),
            None => String::new(),
        };
        let head = format!(
            "{source}  {:4.2}s speech{saved}",
            segment.speech.as_secs_f32()
        );
        if let Some(reason) = args.filter.rejection(&segment) {
            println!("{head}  -> ignored: {reason}");
            continue;
        }
        let deciding = Instant::now();
        let decision = vosk.decide(&segment.samples);
        stats.decisions += 1;
        stats.deciding += deciding.elapsed();
        let detail = format!(
            "heard \"{}\", conf {:.2}, {} ms",
            decision.heard,
            decision.confidence,
            deciding.elapsed().as_millis()
        );
        let Some(command) = decision.command.map(|i| &config.commands[i]) else {
            println!("{head}  -> no action ({detail})");
            continue;
        };
        if decision.confidence < config.min_confidence {
            println!(
                "{head}  -> {}?  ignored: low confidence ({detail})",
                command.name()
            );
            continue;
        }
        stats.actions += 1;
        println!("{head}  -> ACTION {}  ({detail})", command.name());
        if let Some(switcher) = switcher
            && let Err(message) = switcher.switch(&command.switch, command.class.as_deref())
        {
            eprintln!("switching to {}: {message}", command.switch);
        }
    }

    let usage = if live {
        let wall = listening.elapsed().as_secs_f32();
        let cpu = cpu_time().saturating_sub(cpu_at_start).as_secs_f32();
        format!(
            "{wall:.0}s listened, CPU {cpu:.1}s = {:.1}% of one core | ",
            100.0 * cpu / wall
        )
    } else {
        String::new()
    };
    eprintln!(
        "{usage}{} segments, {} decisions ({} ms avg), {} actions | peak RAM {} MB",
        stats.segments,
        stats.decisions,
        (stats.deciding / stats.decisions.max(1)).as_millis(),
        stats.actions,
        memory_kb("VmHWM") / 1024
    );
    Ok(())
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
    unsafe extern "C" {
        /// glibc's; Linux builds of voicy link glibc, as cpal needs ALSA.
        fn malloc_trim(pad: usize) -> std::ffi::c_int;
    }
    // SAFETY: malloc_trim only returns free heap pages to the system.
    unsafe {
        malloc_trim(0);
    }
}

/// This process's memory, from /proc: `VmRSS` now, `VmHWM` at its peak.
fn memory_kb(field: &str) -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .unwrap_or_default()
        .lines()
        .find_map(|line| line.strip_prefix(field)?.strip_prefix(':'))
        .and_then(|value| value.trim().trim_end_matches("kB").trim().parse().ok())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(line: &str) -> Result<Args, String> {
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
    fn defaults() {
        let a = args("").unwrap();
        assert!(a.files.is_empty() && a.save.is_none() && a.switch && a.filter.enabled);
        assert!(a.switch_once.is_none());
        assert!(a.config.ends_with("voicy/config.toml"));
        assert_eq!(a.filter.max_speech, Duration::from_secs(2));
    }

    #[test]
    fn options_and_files() {
        let a = args("--config c.toml --save segs --max-speech 1.5 --no-filter --no-switch a.wav")
            .unwrap();
        assert_eq!(a.config, PathBuf::from("c.toml"));
        assert!(!a.switch && a.tray && !args("--no-tray").unwrap().tray);
        assert_eq!(a.save.as_deref(), Some("segs"));
        assert_eq!(a.filter.max_speech, Duration::from_millis(1500));
        assert!(!a.filter.enabled);
        assert_eq!(a.files, ["a.wav"]);
        assert_eq!(
            args("--switch code").unwrap().switch_once.as_deref(),
            Some("code")
        );
    }

    #[test]
    fn bad_options_are_refused() {
        assert!(args("--max-speech").is_err());
        assert!(args("--max-speech soon").is_err());
        assert!(args("--min-gap -1").is_err());
        assert!(args("--switch").is_err());
        assert!(args("--loud").is_err());
    }

    #[test]
    fn the_filter_keeps_isolated_short_speech() {
        let filter = args("").unwrap().filter;
        assert!(filter.rejection(&segment(800, None)).is_none());
        assert!(filter.rejection(&segment(800, Some(3000))).is_none());
        assert!(filter.rejection(&segment(100, None)).is_some());
        assert!(filter.rejection(&segment(2500, None)).is_some());
        assert!(filter.rejection(&segment(800, Some(300))).is_some());
    }

    #[test]
    fn no_filter_keeps_everything() {
        let filter = args("--no-filter").unwrap().filter;
        assert!(filter.rejection(&segment(10_000, Some(0))).is_none());
    }
}
