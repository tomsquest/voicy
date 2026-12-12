//! voicy: listen all the time, print the app each "go <app>" command asks for.

mod audio;
mod segmenter;
mod vosk;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use segmenter::{Segment, Segmenter};

const USAGE: &str = "usage: voicy [--save DIR] [--min-speech S] [--max-speech S] [--min-gap S] \
[--min-confidence C] [--no-filter] [FILE.wav ...]

Listens to the microphone, or runs 16 kHz mono WAV files through the same pipeline.
Say \"go claude\", \"go copilote\", \"go firefox\", \"go terminal\" or \"go code\".";

struct Args {
    files: Vec<String>,
    save: Option<String>,
    min_speech: f32,
    max_speech: f32,
    min_gap: f32,
    min_confidence: f32,
    no_filter: bool,
}

fn parse_args() -> Result<Args, String> {
    let mut args = Args {
        files: vec![],
        save: None,
        min_speech: 0.2,
        max_speech: 2.0,
        min_gap: 0.5,
        min_confidence: 0.6,
        no_filter: false,
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        let mut value = |name: &str| it.next().ok_or(format!("{name} needs a value"));
        let mut number = |name: &str| -> Result<f32, String> {
            value(name)?
                .parse()
                .map_err(|_| format!("{name}: not a number"))
        };
        match arg.as_str() {
            "-h" | "--help" => return Err(USAGE.into()),
            "--save" => args.save = Some(value("--save")?),
            "--min-speech" => args.min_speech = number("--min-speech")?,
            "--max-speech" => args.max_speech = number("--max-speech")?,
            "--min-gap" => args.min_gap = number("--min-gap")?,
            "--min-confidence" => args.min_confidence = number("--min-confidence")?,
            "--no-filter" => args.no_filter = true,
            s if s.starts_with('-') => return Err(format!("unknown option {s}\n\n{USAGE}")),
            _ => args.files.push(arg),
        }
    }
    Ok(args)
}

/// Why the isolated-utterance filter drops this segment, if it does.
fn rejection(segment: &Segment, args: &Args) -> Option<String> {
    if args.no_filter {
        None
    } else if segment.speech_secs < args.min_speech {
        Some(format!("too short (< {}s)", args.min_speech))
    } else if segment.speech_secs > args.max_speech {
        Some(format!("too long (> {}s)", args.max_speech))
    } else if segment.gap_before < args.min_gap {
        Some(format!(
            "follows other speech ({:.1}s gap < {}s)",
            segment.gap_before, args.min_gap
        ))
    } else {
        None
    }
}

#[derive(Default)]
struct Stats {
    segments: usize,
    decisions: usize,
    actions: usize,
    decide_secs: f32,
}

/// CPU seconds this process used, from /proc (Linux, 100 ticks a second).
fn cpu_secs() -> f32 {
    let stat = std::fs::read_to_string("/proc/self/stat").unwrap_or_default();
    let fields: Vec<&str> = stat
        .rsplit_once(')')
        .map(|(_, rest)| rest)
        .unwrap_or("")
        .split_whitespace()
        .collect();
    let ticks = |i: usize| {
        fields
            .get(i)
            .and_then(|f| f.parse::<f32>().ok())
            .unwrap_or(0.0)
    };
    (ticks(11) + ticks(12)) / 100.0
}

fn peak_rss_mb() -> f32 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    status
        .lines()
        .find_map(|l| l.strip_prefix("VmHWM:"))
        .and_then(|v| v.trim().trim_end_matches("kB").trim().parse::<f32>().ok())
        .map_or(0.0, |kb| kb / 1024.0)
}

fn main() {
    let args = match parse_args() {
        Ok(args) => args,
        Err(message) => {
            eprintln!("{message}");
            std::process::exit(2);
        }
    };
    if let Err(message) = run(&args) {
        eprintln!("voicy: {message}");
        std::process::exit(1);
    }
}

fn run(args: &Args) -> Result<(), String> {
    let started = Instant::now();
    let mut vosk = vosk::Vosk::load()?;
    let mut detector = earshot::Detector::default();
    eprintln!(
        "vosk loaded in {:.1}s; {} phrases",
        started.elapsed().as_secs_f32(),
        vosk.phrase_count()
    );

    let stop = Arc::new(AtomicBool::new(false));
    let handler_stop = stop.clone();
    ctrlc::set_handler(move || handler_stop.store(true, Ordering::Relaxed))
        .map_err(|e| e.to_string())?;

    let live = args.files.is_empty();
    // Frames, with the index of the file they come from (0 from the microphone).
    let (_stream, frames): (
        Option<cpal::Stream>,
        Box<dyn Iterator<Item = (usize, audio::Frame)>>,
    ) = if live {
        let (stream, name, frames) = audio::microphone(stop.clone())?;
        eprintln!("listening on {name} (Ctrl+C to stop)");
        (Some(stream), Box::new(frames.map(|f| (0, f))))
    } else {
        let files = args
            .files
            .iter()
            .map(|f| audio::file(f))
            .collect::<Result<Vec<_>, _>>()?;
        (
            None,
            Box::new(
                files
                    .into_iter()
                    .enumerate()
                    .flat_map(|(i, f)| f.map(move |frame| (i, frame))),
            ),
        )
    };

    let (start_wall, start_cpu) = (Instant::now(), cpu_secs());
    let mut segmenter = Segmenter::new();
    let mut stats = Stats::default();
    for (file, frame) in frames {
        let prob = detector.predict(&frame[..]).as_f32();
        let Some(segment) = segmenter.push(&frame, prob) else {
            continue;
        };
        stats.segments += 1;
        let mut head = match live {
            true => format!("{:7.1}s", start_wall.elapsed().as_secs_f32()),
            false => args.files[file].clone(),
        };
        head += &format!("  {:4.2}s speech", segment.speech_secs);
        if let Some(dir) = &args.save {
            head += &format!(" [{}]", audio::save(dir, &segment.samples)?);
        }
        if let Some(reason) = rejection(&segment, args) {
            println!("{head}  -> ignored: {reason}");
            continue;
        }
        let t = Instant::now();
        let decision = vosk.decide(&segment.samples);
        let secs = t.elapsed().as_secs_f32();
        stats.decisions += 1;
        stats.decide_secs += secs;
        let detail = format!(
            "heard \"{}\", conf {:.2}, {:.0} ms",
            decision.heard,
            decision.confidence,
            secs * 1000.0
        );
        match decision.app {
            None => println!("{head}  -> no action ({detail})"),
            Some(app) if decision.confidence < args.min_confidence => {
                println!("{head}  -> {app}?  ignored: low confidence ({detail})")
            }
            Some(app) => {
                stats.actions += 1;
                println!("{head}  -> ACTION {app}  ({detail})");
            }
        }
    }

    let wall = start_wall.elapsed().as_secs_f32();
    let cpu = cpu_secs() - start_cpu;
    let usage = if live {
        format!(
            "{wall:.0}s listened, CPU {cpu:.1}s = {:.1}% of one core | ",
            100.0 * cpu / wall
        )
    } else {
        String::new()
    };
    eprintln!(
        "{usage}{} segments, {} decisions ({:.0} ms avg), {} actions | peak RAM {:.0} MB",
        stats.segments,
        stats.decisions,
        1000.0 * stats.decide_secs / stats.decisions.max(1) as f32,
        stats.actions,
        peak_rss_mb()
    );
    Ok(())
}
