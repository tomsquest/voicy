//! Vosk (French small model) restricted to the config's phrases.
//!
//! libvosk is loaded at run time (dlopen): the build needs no C library, and
//! the library and the model are fetched into ~/.cache/voicy on first run.

use std::ffi::{CStr, CString, c_char, c_float, c_int, c_short, c_void};
use std::path::{Path, PathBuf};
use std::process::Command;

use libloading::Library;

use crate::config::starts_with_words;
use crate::segmenter::SAMPLE_RATE;
use crate::sys;

const LIB: &str = "vosk-linux-x86_64-0.3.45";
const LIB_URL: &str =
    "https://github.com/alphacep/vosk-api/releases/download/v0.3.45/vosk-linux-x86_64-0.3.45.zip";
const MODEL: &str = "vosk-model-small-fr-0.22";
const MODEL_URL: &str = "https://alphacephei.com/vosk/models/vosk-model-small-fr-0.22.zip";

pub struct Decision {
    /// Index of the command asked for, when Vosk heard exactly one of the phrases.
    pub command: Option<usize>,
    pub heard: String,
    /// The lowest word confidence; 1 when no word was heard.
    pub confidence: f64,
    /// Whether what was heard is the start of another command's phrase.
    pub unfinished: bool,
    /// Nothing yet, or the first word of a phrase: a command may follow.
    pub may_start: bool,
}

impl Decision {
    /// The command heard, when it is one whatever may be said next.
    pub fn sure(&self, min_confidence: impl Fn(usize) -> f64) -> Option<usize> {
        self.command
            .filter(|&i| self.confidence >= min_confidence(i) && !self.unfinished)
    }
}

type Model = *mut c_void;
type Recognizer = *mut c_void;

/// The loaded model and recognizer, freed on drop.
pub struct Vosk {
    model: Model,
    recognizer: Recognizer,
    accept: unsafe extern "C" fn(Recognizer, *const c_short, c_int) -> c_int,
    final_result: unsafe extern "C" fn(Recognizer) -> *const c_char,
    recognizer_free: unsafe extern "C" fn(Recognizer),
    model_free: unsafe extern "C" fn(Model),
    /// Each phrase, and the index of its command.
    phrases: Vec<(String, usize)>,
    /// What each sample is multiplied by.
    gain: f32,
    /// Samples of the current segment the recognizer already has.
    fed: usize,
    /// Keeps the functions above loaded; dropped last.
    _lib: Library,
}

impl Vosk {
    /// Loads libvosk and the model, downloading them on first run, to listen
    /// for `phrases` in a sound made `gain` times louder. Also returns why some
    /// phrases were left out: a word missing from the model's vocabulary.
    pub fn load(phrases: Vec<(String, usize)>, gain: f32) -> Result<(Self, Vec<String>), String> {
        let cache = sys::xdg_dir("XDG_CACHE_HOME", ".cache").join("voicy");
        let lib_path = fetched(&cache, LIB, LIB_URL)?.join("libvosk.so");
        let model_path = fetched(&cache, MODEL, MODEL_URL)?;
        let model_path = model_path.to_str().ok_or("the cache path isn't UTF-8")?;
        let model_path = CString::new(model_path).map_err(|e| e.to_string())?;
        #[expect(clippy::cast_precision_loss, reason = "16000 is exact in f32")]
        let sample_rate = SAMPLE_RATE as c_float;

        // SAFETY: libvosk is the pinned release, whose vosk_api.h declares these
        // functions with these signatures; the pointers passed are valid C
        // strings, and the model and recognizer are checked before use.
        unsafe {
            let lib = Library::new(&lib_path)
                .map_err(|e| format!("loading {}: {e}", lib_path.display()))?;
            let set_log_level: unsafe extern "C" fn(c_int) = sym(&lib, b"vosk_set_log_level")?;
            let model_new: unsafe extern "C" fn(*const c_char) -> Model =
                sym(&lib, b"vosk_model_new")?;
            let find_word: unsafe extern "C" fn(Model, *const c_char) -> c_int =
                sym(&lib, b"vosk_model_find_word")?;
            let recognizer_new: unsafe extern "C" fn(Model, c_float, *const c_char) -> Recognizer =
                sym(&lib, b"vosk_recognizer_new_grm")?;
            let set_words: unsafe extern "C" fn(Recognizer, c_int) =
                sym(&lib, b"vosk_recognizer_set_words")?;
            let accept = sym(&lib, b"vosk_recognizer_accept_waveform_s")?;
            let final_result = sym(&lib, b"vosk_recognizer_final_result")?;
            let recognizer_free = sym(&lib, b"vosk_recognizer_free")?;
            let model_free: unsafe extern "C" fn(Model) = sym(&lib, b"vosk_model_free")?;

            set_log_level(-1);
            let model = model_new(model_path.as_ptr());
            if model.is_null() {
                return Err("vosk couldn't load the model".into());
            }
            let known = |word: &str| {
                CString::new(word).is_ok_and(|word| find_word(model, word.as_ptr()) != -1)
            };
            let (phrases, left_out) = vocabulary_check(phrases, known);
            if phrases.is_empty() {
                model_free(model);
                return Err(format!("no phrase can be heard: {}", left_out.join("; ")));
            }
            let grammar = grammar(&phrases);
            let recognizer = recognizer_new(model, sample_rate, grammar.as_ptr());
            if recognizer.is_null() {
                model_free(model);
                return Err("vosk couldn't create the recognizer".into());
            }
            set_words(recognizer, 1);
            let vosk = Self {
                model,
                recognizer,
                accept,
                final_result,
                recognizer_free,
                model_free,
                phrases,
                gain,
                fed: 0,
                _lib: lib,
            };
            Ok((vosk, left_out))
        }
    }

    /// The phrases it can hear, and the index of each one's command.
    pub fn phrases(&self) -> &[(String, usize)] {
        &self.phrases
    }

    /// Decodes ahead the segment being spoken, 16 kHz mono, from its start to
    /// now: only what came since the last call is decoded.
    pub fn follow(&mut self, samples: &[i16]) {
        let new = samples.get(self.fed..).unwrap_or_default();
        let new: Vec<i16> = new.iter().map(|&x| louder(x, self.gain)).collect();
        // Segments are at most 30 s: their length fits.
        let len = c_int::try_from(new.len()).unwrap_or(c_int::MAX);
        // SAFETY: the recognizer is valid as long as self, and `len` samples
        // are readable.
        unsafe { (self.accept)(self.recognizer, new.as_ptr(), len) };
        self.fed = samples.len();
    }

    /// What the segment says, if it ends here. Vosk can't go on from there: if
    /// the segment does, the next call decodes it from its start again.
    pub fn decide(&mut self, samples: &[i16]) -> Decision {
        self.follow(samples);
        self.fed = 0;
        // SAFETY: the recognizer is valid as long as self; the string stays
        // valid until the next call on it, and is copied before then.
        let json = unsafe {
            CStr::from_ptr((self.final_result)(self.recognizer))
                .to_string_lossy()
                .into_owned()
        };
        decision(&json, &self.phrases)
    }

    /// Drops the segment being followed.
    pub fn forget(&mut self) {
        if self.fed > 0 {
            // Not vosk_recognizer_reset: it keeps its adaptation to the voice
            // just dropped.
            self.decide(&[]);
        }
    }
}

impl Drop for Vosk {
    fn drop(&mut self) {
        // SAFETY: both were created by libvosk, are freed once, recognizer
        // first, and the library is still loaded (`_lib` drops after this).
        unsafe {
            (self.recognizer_free)(self.recognizer);
            (self.model_free)(self.model);
        }
    }
}

/// The sample `gain` times louder, clipped to what 16 bits hold.
#[expect(clippy::cast_possible_truncation, reason = "`as` clips")]
fn louder(sample: i16, gain: f32) -> i16 {
    (f32::from(sample) * gain) as i16
}

/// Splits the phrases whose every word is `known` from the others, which are
/// described.
fn vocabulary_check(
    phrases: Vec<(String, usize)>,
    known: impl Fn(&str) -> bool,
) -> (Vec<(String, usize)>, Vec<String>) {
    let mut left_out = vec![];
    let kept = phrases
        .into_iter()
        .filter(|(phrase, _)| {
            let unknown: Vec<&str> = phrase.split(' ').filter(|word| !known(word)).collect();
            if !unknown.is_empty() {
                left_out.push(format!(
                    "\"{phrase}\" can't be heard: \"{}\" isn't in the model's vocabulary",
                    unknown.join("\", \"")
                ));
            }
            unknown.is_empty()
        })
        .collect();
    (kept, left_out)
}

/// The phrases, and "[unk]" for anything else, as Vosk's JSON grammar.
fn grammar(phrases: &[(String, usize)]) -> CString {
    let grammar: Vec<&str> = phrases
        .iter()
        .map(|(phrase, _)| phrase.as_str())
        .chain(["[unk]"])
        .collect();
    // JSON escapes control characters: no NUL byte.
    CString::new(serde_json::Value::from(grammar).to_string()).unwrap_or_default()
}

/// Reads Vosk's final result. Only an exact phrase counts: "go [unk]", or
/// "code" alone, ask for nothing.
fn decision(json: &str, phrases: &[(String, usize)]) -> Decision {
    let result: serde_json::Value = serde_json::from_str(json).unwrap_or_default();
    let heard = result["text"].as_str().unwrap_or_default().to_string();
    let command = phrases
        .iter()
        .find(|(phrase, _)| *phrase == heard)
        .map(|&(_, command)| command);
    let unfinished = phrases
        .iter()
        .any(|(phrase, other)| Some(*other) != command && starts_with_words(phrase, &heard));
    let first = heard.split(' ').next().unwrap_or_default();
    let may_start = heard.is_empty()
        || phrases
            .iter()
            .any(|(phrase, _)| starts_with_words(phrase, first));
    let confidence = result["result"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|word| word["conf"].as_f64())
        .fold(1.0, f64::min);
    Decision {
        command,
        heard,
        confidence,
        unfinished,
        may_start,
    }
}

/// A function from libvosk, by name.
///
/// # Safety
/// `T` must be the function's type, as `vosk_api.h` declares it.
unsafe fn sym<T: Copy>(lib: &Library, name: &[u8]) -> Result<T, String> {
    // SAFETY: the caller gives the symbol's type.
    unsafe { lib.get::<T>(name) }
        .map(|symbol| *symbol)
        .map_err(|e| format!("libvosk: {e}"))
}

/// `cache/name`, downloaded and unzipped from `url` if missing. It appears
/// whole or not at all: an interrupted unzip is redone on the next run.
fn fetched(cache: &Path, name: &str, url: &str) -> Result<PathBuf, String> {
    let dir = cache.join(name);
    if dir.exists() {
        return Ok(dir);
    }
    std::fs::create_dir_all(cache).map_err(sys::at(cache))?;
    let zip = cache.join(format!("{name}.zip"));
    eprintln!("downloading {url}");
    sys::run(
        Command::new("curl")
            .args(["-fsSL", "-o"])
            .arg(&zip)
            .arg(url),
    )?;
    let unzipped = cache.join(format!("{name}.unzipped"));
    let _ = std::fs::remove_dir_all(&unzipped);
    sys::run(
        Command::new("unzip")
            .arg("-qo")
            .arg(&zip)
            .arg("-d")
            .arg(&unzipped),
    )?;
    std::fs::rename(unzipped.join(name), &dir).map_err(sys::at(&dir))?;
    let _ = std::fs::remove_dir_all(&unzipped);
    let _ = std::fs::remove_file(&zip);
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn phrases() -> Vec<(String, usize)> {
        vec![
            ("go claude".into(), 0),
            ("go code".into(), 1),
            ("go intellij".into(), 1),
        ]
    }

    #[test]
    fn an_exact_phrase_asks_for_its_command() {
        let d = decision(
            r#"{"result": [{"conf": 0.9, "word": "go"}, {"conf": 0.7, "word": "intellij"}],
                "text": "go intellij"}"#,
            &phrases(),
        );
        assert_eq!(d.command, Some(1));
        assert!((d.confidence - 0.7).abs() < 1e-9);
    }

    #[test]
    fn anything_else_asks_for_nothing() {
        for text in ["code", "go", "go [unk]", "go claude code", ""] {
            let d = decision(&format!(r#"{{"text": "{text}"}}"#), &phrases());
            assert!(d.command.is_none(), "{text:?}");
            assert_eq!(d.heard, text);
        }
    }

    #[test]
    fn the_start_of_another_commands_phrase_is_unfinished() {
        let mut phrases = phrases();
        phrases.push(("go code review".into(), 2));
        phrases.push(("go claude please".into(), 0));
        let unfinished =
            |heard| decision(&format!(r#"{{"text": "{heard}"}}"#), &phrases).unfinished;
        assert!(unfinished("go code"));
        assert!(!unfinished("go code review"));
        assert!(!unfinished("go claude"), "the same command");
        assert!(!unfinished("go intellij"));
    }

    #[test]
    fn a_command_may_start_with_any_phrases_first_word() {
        let mut phrases = phrases();
        phrases.push(("ouvre github".into(), 2));
        phrases.push(("zou".into(), 3));
        let may_start = |heard| decision(&format!(r#"{{"text": "{heard}"}}"#), &phrases).may_start;
        for heard in ["", "go", "go [unk]", "ouvre [unk]", "zou"] {
            assert!(may_start(heard), "{heard:?}");
        }
        for heard in ["gone", "claude", "[unk] go"] {
            assert!(!may_start(heard), "{heard:?}");
        }
    }

    #[test]
    fn a_loud_sample_is_clipped() {
        assert_eq!(louder(-300, 2.0), -600);
        assert_eq!(louder(20000, 2.0), i16::MAX);
        assert_eq!(louder(-20000, 2.0), i16::MIN);
    }

    #[test]
    fn garbage_asks_for_nothing() {
        let d = decision("not json", &phrases());
        assert!(d.command.is_none());
        assert!((d.confidence - 1.0).abs() < 1e-9);
    }

    #[test]
    fn phrases_with_unknown_words_are_left_out() {
        let (kept, left_out) = vocabulary_check(phrases(), |word| word != "intellij");
        assert_eq!(kept.len(), 2);
        assert_eq!(
            left_out,
            [r#""go intellij" can't be heard: "intellij" isn't in the model's vocabulary"#]
        );
    }

    #[test]
    fn the_grammar_ends_with_unk() {
        let grammar = grammar(&phrases()[..1]);
        assert_eq!(grammar.to_str().unwrap(), r#"["go claude","[unk]"]"#);
    }
}
