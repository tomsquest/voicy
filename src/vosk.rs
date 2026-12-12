//! Vosk (French small model) restricted to "go <app>" phrases.
//!
//! libvosk is loaded at run time (dlopen): the build needs no C library, and
//! the library and the model are fetched into ~/.cache/voicy on first run.

use std::ffi::{CStr, CString, c_char, c_float, c_int, c_short, c_void};
use std::path::{Path, PathBuf};
use std::process::Command;

use libloading::Library;

use crate::segmenter::SAMPLE_RATE;

const LIB: &str = "vosk-linux-x86_64-0.3.45";
const LIB_URL: &str =
    "https://github.com/alphacep/vosk-api/releases/download/v0.3.45/vosk-linux-x86_64-0.3.45.zip";
const MODEL: &str = "vosk-model-small-fr-0.22";
const MODEL_URL: &str = "https://alphacephei.com/vosk/models/vosk-model-small-fr-0.22.zip";

/// Required before every name: names alone fired on noise ("code", "zizi" -> "idea")
/// and on French phrases ("sur claude" -> "copilote").
const PREFIX: &str = "go";
/// Each app, and how it is said, in words the model knows (it lacks "copilot").
const APPS: [(&str, &str); 5] = [
    ("Claude", "claude"),
    ("Copilot", "copilote"),
    ("Firefox", "firefox"),
    ("Terminal", "terminal"),
    ("IntelliJ", "code"),
];

pub struct Decision {
    /// The app asked for, when Vosk heard exactly one of the phrases.
    pub app: Option<&'static str>,
    pub heard: String,
    /// The lowest word confidence; 1 when no word was heard.
    pub confidence: f64,
}

type Recognizer = *mut c_void;

pub struct Vosk {
    /// Keeps the functions below loaded.
    _lib: Library,
    recognizer: Recognizer,
    accept: unsafe extern "C" fn(Recognizer, *const c_short, c_int) -> c_int,
    final_result: unsafe extern "C" fn(Recognizer) -> *const c_char,
    phrases: Vec<(String, &'static str)>,
}

impl Vosk {
    /// Loads libvosk and the model, downloading them on first run.
    pub fn load() -> Result<Self, String> {
        let cache = cache_dir();
        let lib_path = fetched(&cache, LIB, LIB_URL)?.join("libvosk.so");
        let model_path = fetched(&cache, MODEL, MODEL_URL)?;
        let model_path = model_path.to_str().ok_or("the cache path isn't UTF-8")?;
        let model_path = CString::new(model_path).map_err(|e| e.to_string())?;
        let phrases = phrases();
        let grammar: Vec<&str> = phrases
            .iter()
            .map(|(phrase, _)| phrase.as_str())
            .chain(["[unk]"])
            .collect();
        let grammar = CString::new(serde_json::Value::from(grammar).to_string())
            .map_err(|e| e.to_string())?;
        #[expect(clippy::cast_precision_loss, reason = "16000 is exact in f32")]
        let sample_rate = SAMPLE_RATE as c_float;

        // SAFETY: libvosk is the pinned release, whose vosk_api.h declares these
        // functions with these signatures; the pointers passed are valid C
        // strings, and the model and recognizer are checked before use.
        unsafe {
            let lib = Library::new(&lib_path)
                .map_err(|e| format!("loading {}: {e}", lib_path.display()))?;
            let missing = |e| format!("libvosk: {e}");
            let set_log_level = *lib
                .get::<unsafe extern "C" fn(c_int)>(b"vosk_set_log_level")
                .map_err(missing)?;
            let model_new = *lib
                .get::<unsafe extern "C" fn(*const c_char) -> *mut c_void>(b"vosk_model_new")
                .map_err(missing)?;
            let recognizer_new = *lib
                .get::<unsafe extern "C" fn(*mut c_void, c_float, *const c_char) -> Recognizer>(
                    b"vosk_recognizer_new_grm",
                )
                .map_err(missing)?;
            let set_words = *lib
                .get::<unsafe extern "C" fn(Recognizer, c_int)>(b"vosk_recognizer_set_words")
                .map_err(missing)?;
            let accept = *lib
                .get(b"vosk_recognizer_accept_waveform_s")
                .map_err(missing)?;
            let final_result = *lib.get(b"vosk_recognizer_final_result").map_err(missing)?;

            set_log_level(-1);
            let model = model_new(model_path.as_ptr());
            if model.is_null() {
                return Err("vosk couldn't load the model".into());
            }
            let recognizer = recognizer_new(model, sample_rate, grammar.as_ptr());
            if recognizer.is_null() {
                return Err("vosk couldn't create the recognizer".into());
            }
            set_words(recognizer, 1);
            Ok(Self {
                _lib: lib,
                recognizer,
                accept,
                final_result,
                phrases,
            })
        }
    }

    pub fn phrase_count(&self) -> usize {
        self.phrases.len()
    }

    /// Decodes one segment of 16 kHz mono samples.
    pub fn decide(&mut self, samples: &[i16]) -> Decision {
        // Segments are at most 30 s: their length fits.
        let len = c_int::try_from(samples.len()).unwrap_or(c_int::MAX);
        // SAFETY: the recognizer is valid as long as self; `len` samples are
        // readable; final_result's string stays valid until the next call on
        // the recognizer, and is copied before then.
        let json = unsafe {
            (self.accept)(self.recognizer, samples.as_ptr(), len);
            CStr::from_ptr((self.final_result)(self.recognizer))
                .to_string_lossy()
                .into_owned()
        };
        decision(&json, &self.phrases)
    }
}

/// Every phrase the recognizer may answer, and the app it asks for.
fn phrases() -> Vec<(String, &'static str)> {
    APPS.iter()
        .map(|&(app, name)| (format!("{PREFIX} {name}"), app))
        .collect()
}

/// Reads Vosk's final result. Only an exact phrase counts: "go [unk]", or
/// "code" alone, ask for nothing.
fn decision(json: &str, phrases: &[(String, &'static str)]) -> Decision {
    let result: serde_json::Value = serde_json::from_str(json).unwrap_or_default();
    let heard = result["text"].as_str().unwrap_or_default().to_string();
    let app = phrases
        .iter()
        .find(|(phrase, _)| *phrase == heard)
        .map(|&(_, app)| app);
    let confidence = result["result"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|word| word["conf"].as_f64())
        .fold(1.0, f64::min);
    Decision {
        app,
        heard,
        confidence,
    }
}

fn cache_dir() -> PathBuf {
    std::env::var_os("XDG_CACHE_HOME")
        .map_or_else(
            || PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".cache"),
            PathBuf::from,
        )
        .join("voicy")
}

/// `cache/name`, downloaded and unzipped from `url` if missing.
fn fetched(cache: &Path, name: &str, url: &str) -> Result<PathBuf, String> {
    let dir = cache.join(name);
    if dir.exists() {
        return Ok(dir);
    }
    std::fs::create_dir_all(cache).map_err(|e| format!("{}: {e}", cache.display()))?;
    let zip = cache.join(format!("{name}.zip"));
    eprintln!("downloading {url}");
    let run = |cmd: &mut Command| match cmd.status() {
        Ok(status) if status.success() => Ok(()),
        _ => Err(format!("failed: {cmd:?}")),
    };
    run(Command::new("curl")
        .args(["-fsSL", "-o"])
        .arg(&zip)
        .arg(url))?;
    run(Command::new("unzip")
        .arg("-qo")
        .arg(&zip)
        .arg("-d")
        .arg(cache))?;
    let _ = std::fs::remove_file(&zip);
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decide(json: &str) -> Decision {
        decision(json, &phrases())
    }

    #[test]
    fn every_phrase_starts_with_go() {
        let phrases = phrases();
        assert_eq!(phrases.len(), APPS.len());
        assert!(phrases.iter().all(|(phrase, _)| phrase.starts_with("go ")));
    }

    #[test]
    fn an_exact_phrase_asks_for_its_app() {
        let d = decide(
            r#"{"result": [{"conf": 0.9, "word": "go"}, {"conf": 0.7, "word": "code"}],
                "text": "go code"}"#,
        );
        assert_eq!(d.app, Some("IntelliJ"));
        assert!((d.confidence - 0.7).abs() < 1e-9);
    }

    #[test]
    fn anything_else_asks_for_nothing() {
        for text in ["code", "go", "go [unk]", "go claude code", ""] {
            let d = decide(&format!(r#"{{"text": "{text}"}}"#));
            assert_eq!(d.app, None, "{text:?}");
            assert_eq!(d.heard, text);
        }
    }

    #[test]
    fn garbage_asks_for_nothing() {
        let d = decide("not json");
        assert_eq!(d.app, None);
        assert!((d.confidence - 1.0).abs() < 1e-9);
    }
}
