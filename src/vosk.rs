//! Vosk (French small model) restricted to the config's phrases.
//!
//! libvosk is loaded at run time (dlopen): the build needs no C library, and
//! the library and the model are fetched into ~/.cache/voicy on first run.

use std::ffi::{CStr, CString, c_char, c_float, c_int, c_short, c_void};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::rc::Rc;

use libloading::Library;
use serde::Deserialize as _;

use crate::config::starts_with_words;
use crate::segmenter::SAMPLE_RATE;
use crate::sys;

/// `name.zip`, which holds a directory of the same name.
pub struct Download {
    pub name: &'static str,
    /// The zip's URL, less its name.
    site: &'static str,
    /// The sites publish none: these are of the zips as first downloaded.
    sha256: &'static str,
}

const LIB: Download = Download {
    name: "vosk-linux-x86_64-0.3.45",
    site: "https://github.com/alphacep/vosk-api/releases/download/v0.3.45",
    sha256: "bbdc8ed85c43979f6443142889770ea95cbfbc56cffb5c5dcd73afa875c5fbb2",
};
pub const MODEL: Download = Download {
    name: "vosk-model-small-fr-0.22",
    site: "https://alphacephei.com/vosk/models",
    sha256: "cabf6180e177eb9b3a9a9d43a437bd5e549f3a7d09525e5d69a3fed787be12ad",
};
const SPEAKER: Download = Download {
    name: "vosk-model-spk-0.4",
    site: "https://alphacephei.com/vosk/models",
    sha256: "a74d8f51144484813e16af689bb0f916b7a111e2347f467c4933c1166097b5a7",
};
/// voicy's release that keeps a copy of each, for when a site fails.
const BACKUP: &str = "models-2026-12";
/// Vosk prints no voice from a short speech: one is repeated up to this, a
/// second. Half of it is too short for some.
const PRINTED: usize = SAMPLE_RATE as usize;
/// Vosk counts only the speech, not the silence around it: a speech still too
/// short is repeated more, up to less than this. More takes voicy, deaf
/// meanwhile, up to 2 s, and hears no more commands.
const MOST_PRINTED: usize = 8 * PRINTED;

#[expect(clippy::cast_precision_loss, reason = "16000 is exact in f32")]
const RATE: c_float = SAMPLE_RATE as c_float;
/// How many transcripts of a speech to ask for.
const ALTERNATIVES: c_int = 10;

/// The grammar's word for any that is in no phrase.
pub const OTHER_WORD: &str = "[unk]";

#[cfg_attr(test, derive(Default))]
pub struct Decision {
    /// Index of the command asked for, when Vosk heard exactly one of the phrases.
    pub command: Option<usize>,
    /// The command of the longest phrase that starts what was heard, or is it.
    pub starts_with: Option<usize>,
    pub heard: String,
    /// The lowest word confidence; None when no word was heard.
    pub confidence: Option<f64>,
    /// Whether what was heard is the start of another command's phrase.
    pub unfinished: bool,
    /// Nothing yet, or the first word of a phrase: a command may follow.
    pub may_start: bool,
    /// The voice's, when the speaker model listens and Vosk heard enough.
    pub print: Option<Vec<f32>>,
}

impl Decision {
    /// The command heard, when it is one whatever may be said next.
    pub fn sure(&self, min_confidence: impl Fn(usize) -> f64) -> Option<usize> {
        self.confident(min_confidence).filter(|_| !self.unfinished)
    }

    /// The command heard, with at least its `min_confidence`.
    pub fn confident(&self, min_confidence: impl Fn(usize) -> f64) -> Option<usize> {
        (self.command).filter(|&i| self.confidence.is_some_and(|c| c >= min_confidence(i)))
    }

    /// Whether a word of some phrase was heard.
    pub fn any_word(&self) -> bool {
        self.heard.split_whitespace().any(|word| word != OTHER_WORD)
    }
}

type RawModel = *mut c_void;
type RawRecognizer = *mut c_void;

/// libvosk and the model, loaded; freed on drop.
pub struct Model {
    raw: RawModel,
    find_word: unsafe extern "C" fn(RawModel, *const c_char) -> c_int,
    free: unsafe extern "C" fn(RawModel),
    accept: unsafe extern "C" fn(RawRecognizer, *const c_short, c_int) -> c_int,
    final_result: unsafe extern "C" fn(RawRecognizer) -> *const c_char,
    recognizer_free: unsafe extern "C" fn(RawRecognizer),
    /// Keeps the functions above loaded; dropped last.
    lib: Library,
}

impl Model {
    /// Loads them, downloading them on first run.
    pub fn load() -> Result<Rc<Self>, String> {
        let cache = cache();
        let lib_path = fetched(&cache, &LIB)?.join("libvosk.so");
        let model_path = fetched(&cache, &MODEL)?;
        let model_path = c_path(&model_path)?;

        // SAFETY: libvosk is the pinned release, whose vosk_api.h declares these
        // functions with these signatures; the path is a valid C string, and
        // the model is checked before use.
        unsafe {
            let lib = Library::new(&lib_path)
                .map_err(|e| format!("loading {}: {e}", lib_path.display()))?;
            let set_log_level: unsafe extern "C" fn(c_int) = sym(&lib, b"vosk_set_log_level")?;
            let model_new: unsafe extern "C" fn(*const c_char) -> RawModel =
                sym(&lib, b"vosk_model_new")?;
            let find_word = sym(&lib, b"vosk_model_find_word")?;
            let free = sym(&lib, b"vosk_model_free")?;
            let accept = sym(&lib, b"vosk_recognizer_accept_waveform_s")?;
            let final_result = sym(&lib, b"vosk_recognizer_final_result")?;
            let recognizer_free = sym(&lib, b"vosk_recognizer_free")?;

            // Errors only: the speaker model warns of each layer unused for
            // prints. Set once, as it holds for all threads.
            set_log_level(-2);
            let raw = model_new(model_path.as_ptr());
            if raw.is_null() {
                return Err("vosk couldn't load the model".into());
            }
            Ok(Rc::new(Self {
                raw,
                find_word,
                free,
                accept,
                final_result,
                recognizer_free,
                lib,
            }))
        }
    }

    /// Whether `word` is in the model's vocabulary.
    pub fn knows(&self, word: &str) -> bool {
        // SAFETY: the model is valid as long as self; the word is a C string.
        CString::new(word)
            .is_ok_and(|word| unsafe { (self.find_word)(self.raw, word.as_ptr()) } != -1)
    }

    /// What a speech, 16 kHz mono, may say, in any words of the vocabulary:
    /// the likeliest first.
    pub fn transcripts(self: &Rc<Self>, samples: &[i16], gain: f32) -> Result<Vec<String>, String> {
        let mut recognizer = Recognizer::any_words(self)?;
        recognizer.feed(samples, gain);
        Ok(alternatives(&recognizer.result()))
    }
}

impl Drop for Model {
    fn drop(&mut self) {
        // SAFETY: created by libvosk, freed once, and the library is still
        // loaded (`lib` drops after this).
        unsafe { (self.free)(self.raw) }
    }
}

/// Decodes one speech at a time.
struct Recognizer {
    raw: RawRecognizer,
    model: Rc<Model>,
}

impl Recognizer {
    /// Hears any words of the vocabulary, and gives several transcripts.
    fn any_words(model: &Rc<Model>) -> Result<Self, String> {
        // SAFETY: vosk_api.h declares these functions with these signatures;
        // the model is valid, and the recognizer is checked before use.
        unsafe {
            let new: unsafe extern "C" fn(RawModel, c_float) -> RawRecognizer =
                sym(&model.lib, b"vosk_recognizer_new")?;
            let set_alternatives: unsafe extern "C" fn(RawRecognizer, c_int) =
                sym(&model.lib, b"vosk_recognizer_set_max_alternatives")?;
            let recognizer = Self::owning(new(model.raw, RATE), model)?;
            set_alternatives(recognizer.raw, ALTERNATIVES);
            Ok(recognizer)
        }
    }

    /// Hears only what `grammar` lists, and gives each word's confidence.
    fn only(grammar: &CStr, model: &Rc<Model>) -> Result<Self, String> {
        // SAFETY: as in `any_words`; the grammar is a valid C string.
        unsafe {
            let new: unsafe extern "C" fn(RawModel, c_float, *const c_char) -> RawRecognizer =
                sym(&model.lib, b"vosk_recognizer_new_grm")?;
            let set_words: unsafe extern "C" fn(RawRecognizer, c_int) =
                sym(&model.lib, b"vosk_recognizer_set_words")?;
            let recognizer = Self::owning(new(model.raw, RATE, grammar.as_ptr()), model)?;
            set_words(recognizer.raw, 1);
            Ok(recognizer)
        }
    }

    fn owning(raw: RawRecognizer, model: &Rc<Model>) -> Result<Self, String> {
        if raw.is_null() {
            return Err("vosk couldn't create the recognizer".into());
        }
        Ok(Self {
            raw,
            model: Rc::clone(model),
        })
    }

    fn feed(&mut self, samples: &[i16], gain: f32) {
        let samples: Vec<i16> = samples.iter().map(|&x| louder(x, gain)).collect();
        // Segments are at most 30 s: their length fits.
        let len = c_int::try_from(samples.len()).unwrap_or(c_int::MAX);
        // SAFETY: the recognizer is valid as long as self, and `len` samples
        // are readable.
        unsafe { (self.model.accept)(self.raw, samples.as_ptr(), len) };
    }

    /// Ends the speech, and gives what it says, as Vosk's JSON.
    fn result(&mut self) -> String {
        // SAFETY: the recognizer is valid as long as self; the string stays
        // valid until the next call on it, and is copied before then.
        unsafe { CStr::from_ptr((self.model.final_result)(self.raw)) }
            .to_string_lossy()
            .into_owned()
    }
}

impl Drop for Recognizer {
    fn drop(&mut self) {
        // SAFETY: created by libvosk, freed once, and before the model, which
        // self still holds.
        unsafe { (self.model.recognizer_free)(self.raw) }
    }
}

/// The model, listening only for the config's phrases.
pub struct Vosk {
    recognizer: Recognizer,
    /// Each phrase, and the index of its command.
    phrases: Vec<(String, usize)>,
    /// What each sample is multiplied by.
    gain: f32,
    /// Samples of the current segment the recognizer already has.
    fed: usize,
}

impl Vosk {
    /// Listens for `phrases` in a sound made `gain` times louder. Also returns
    /// why some phrases were left out: a word missing from the model's
    /// vocabulary.
    pub fn new(
        model: &Rc<Model>,
        phrases: Vec<(String, usize)>,
        gain: f32,
    ) -> Result<(Self, Vec<String>), String> {
        let (phrases, left_out) = vocabulary_check(phrases, |word| model.knows(word));
        if phrases.is_empty() {
            return Err(format!("no phrase can be heard: {}", left_out.join("; ")));
        }
        let vosk = Self {
            recognizer: Recognizer::only(&grammar(&phrases), model)?,
            phrases,
            gain,
            fed: 0,
        };
        Ok((vosk, left_out))
    }

    /// Prints the voice of each speech decided from now on: on the words
    /// decoded, the frames a command was heard in. Fetches the speaker model on
    /// first use.
    pub fn print_voices(&mut self) -> Result<(), String> {
        SpeakerModel::load(&self.recognizer.model)?.listen(&self.recognizer);
        Ok(())
    }

    /// The phrases it can hear, and the index of each one's command.
    pub fn phrases(&self) -> &[(String, usize)] {
        &self.phrases
    }

    /// Decodes ahead the segment being spoken, 16 kHz mono, from its start to
    /// now: only what came since the last call is decoded.
    pub fn follow(&mut self, samples: &[i16]) {
        let new = samples.get(self.fed..).unwrap_or_default();
        self.recognizer.feed(new, self.gain);
        self.fed = samples.len();
    }

    /// What the segment says, if it ends here. Vosk can't go on from there: if
    /// the segment does, the next call decodes it from its start again.
    pub fn decide(&mut self, samples: &[i16]) -> Decision {
        self.follow(samples);
        self.fed = 0;
        decision(&self.recognizer.result(), &self.phrases)
    }

    /// The voice's print in a speech, 16 kHz mono, that [`Self::decide`] found
    /// too short to print; None if Vosk heard no words in it.
    pub fn print_repeated(&mut self, samples: &[i16]) -> Option<Vec<f32>> {
        if samples.is_empty() {
            return None;
        }
        let mut times = PRINTED.div_ceil(samples.len()).max(2);
        while samples.len() * times < MOST_PRINTED {
            let print = self.decide(&samples.repeat(times)).print;
            if print.is_some() {
                return print;
            }
            times *= 2;
        }
        None
    }

    /// Drops the segment being followed. Returns what it said so far.
    pub fn forget(&mut self) -> Option<Decision> {
        // Not vosk_recognizer_reset: it keeps its adaptation to the voice just
        // dropped.
        (self.fed > 0).then(|| self.decide(&[]))
    }
}

/// Prints voices: near prints, the same voice.
struct SpeakerModel {
    raw: *mut c_void,
    free: unsafe extern "C" fn(*mut c_void),
    set: unsafe extern "C" fn(RawRecognizer, *mut c_void),
    /// Keeps libvosk loaded.
    _lib: Rc<Model>,
}

impl SpeakerModel {
    fn load(model: &Rc<Model>) -> Result<Self, String> {
        let path = c_path(&fetched(&cache(), &SPEAKER)?)?;
        // SAFETY: vosk_api.h declares these functions with these signatures;
        // the path is a C string, and the speaker model is checked before use.
        unsafe {
            let new: unsafe extern "C" fn(*const c_char) -> *mut c_void =
                sym(&model.lib, b"vosk_spk_model_new")?;
            let raw = new(path.as_ptr());
            if raw.is_null() {
                return Err("vosk couldn't load the speaker model".into());
            }
            Ok(Self {
                raw,
                free: sym(&model.lib, b"vosk_spk_model_free")?,
                set: sym(&model.lib, b"vosk_recognizer_set_spk_model")?,
                _lib: Rc::clone(model),
            })
        }
    }

    /// Has `recognizer` print the voices it hears: it keeps the speaker model.
    fn listen(&self, recognizer: &Recognizer) {
        // SAFETY: both are valid, and libvosk counts the recognizer's
        // reference to the speaker model.
        unsafe { (self.set)(recognizer.raw, self.raw) }
    }
}

impl Drop for SpeakerModel {
    fn drop(&mut self) {
        // SAFETY: created by libvosk, freed once, while the library is loaded.
        // libvosk keeps it for the recognizers that print with it.
        unsafe { (self.free)(self.raw) }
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

/// The phrases, and [`OTHER_WORD`] for anything else, as Vosk's JSON grammar.
fn grammar(phrases: &[(String, usize)]) -> CString {
    let grammar: Vec<&str> = phrases
        .iter()
        .map(|(phrase, _)| phrase.as_str())
        .chain([OTHER_WORD])
        .collect();
    // JSON escapes control characters: no NUL byte.
    CString::new(serde_json::Value::from(grammar).to_string()).unwrap_or_default()
}

/// Reads Vosk's final result, when it was asked for several.
fn alternatives(json: &str) -> Vec<String> {
    let result: serde_json::Value = serde_json::from_str(json).unwrap_or_default();
    result["alternatives"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|alternative| alternative["text"].as_str())
        .map(|text| text.trim().to_owned())
        .filter(|text| !text.is_empty())
        .collect()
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
    let starts_with = phrases
        .iter()
        .filter(|(phrase, _)| starts_with_words(&heard, phrase))
        .max_by_key(|(phrase, _)| phrase.len())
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
        .reduce(f64::min);
    Decision {
        command,
        starts_with,
        heard,
        confidence,
        unfinished,
        may_start,
        print: Vec::deserialize(&result["spk"]).ok(),
    }
}

fn c_path(path: &Path) -> Result<CString, String> {
    let path = path.to_str().ok_or("the cache path isn't UTF-8")?;
    CString::new(path).map_err(|e| e.to_string())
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

pub fn cache() -> PathBuf {
    sys::xdg_dir("XDG_CACHE_HOME", ".cache").join("voicy")
}

/// What isn't in the cache yet, for [`Model::load`] to fetch: libvosk, the
/// model, by name; with the zip left there, if any, checked.
pub fn missing() -> Vec<(&'static str, Option<Result<(), String>>)> {
    let cache = cache();
    [LIB, MODEL]
        .into_iter()
        .filter(|download| !cache.join(download.name).exists())
        .map(|Download { name, sha256, .. }| {
            let zip = cache.join(format!("{name}.zip"));
            (
                name,
                zip.exists().then(|| check_sha256(&zip, sha256).flatten()),
            )
        })
        .collect()
}

/// Its directory in `cache`: downloaded, checked and unzipped, if missing. It
/// appears whole or not at all: an interrupted unzip is redone on the next
/// run. A zip that fails the check stays, so that the next run doesn't download
/// it again from the same site: the service restarts on failure.
fn fetched(cache: &Path, download: &Download) -> Result<PathBuf, String> {
    let name = download.name;
    let dir = cache.join(name);
    if dir.exists() {
        return Ok(dir);
    }
    std::fs::create_dir_all(cache).map_err(sys::at(cache))?;
    // Threads and processes loading at once (`voicy learn`, the tests) fetch it once.
    let lock = cache.join(format!("{name}.lock"));
    let lock = std::fs::File::create(&lock)
        .and_then(|file| file.lock().map(|()| file))
        .map_err(sys::at(&lock))?;
    if dir.exists() {
        return Ok(dir);
    }
    let zip = cache.join(format!("{name}.zip"));
    if !zip.exists() {
        fetch(&zip, download.sha256, download.sources())?;
    } else if let Err(wrong) = check_sha256(&zip, download.sha256)? {
        let backups = download.sources().into_iter().skip(1);
        fetch(&zip, download.sha256, backups).map_err(|e| format!("{wrong}; {e}"))?;
    }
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
    drop(lock);
    Ok(dir)
}

impl Download {
    /// Commands that print the zip: from its site, then from the backups.
    fn sources(&self) -> [Command; 3] {
        let name = self.name;
        let curl = |site: &str| {
            let mut curl = Command::new("curl");
            curl.args(["-fsSL", "--connect-timeout", "10", "--speed-time", "30"]);
            curl.arg(format!("{site}/{name}.zip"));
            curl
        };
        // While the repository is private, only an authenticated gh reads its
        // releases. Not by `gh release`: it needs GraphQL, which Claude Code's
        // cloud sessions refuse. To delete once the repository is public.
        let mut gh = Command::new("sh");
        gh.arg("-c").arg(format!(
            "releases=repos/tomsquest/voicy/releases
            id=$(gh api $releases/tags/{BACKUP} --jq '.assets[] | select(.name == \"{name}.zip\").id') &&
            gh api $releases/assets/$id -H 'Accept: application/octet-stream'"
        ));
        [
            curl(self.site),
            curl(&format!(
                "https://github.com/tomsquest/voicy/releases/download/{BACKUP}"
            )),
            gh,
        ]
    }
}

/// Writes to `zip` what the first of `sources` with the right zip prints.
fn fetch(
    zip: &Path,
    sha256: &str,
    sources: impl IntoIterator<Item = Command>,
) -> Result<(), String> {
    // Whole downloads only: a partial one would fail every run.
    let part = zip.with_extension("zip.part");
    let mut errors = vec![];
    for mut source in sources {
        // Shown to the user: the log has the whole command.
        let program = source.get_program().display().to_string();
        eprintln!("downloading {}: {source:?}", zip.display());
        let printed = std::fs::File::create(&part)
            .map_err(sys::at(&part))
            .and_then(|file| sys::wait(source.stdout(file)))
            .and_then(|()| std::fs::rename(&part, zip).map_err(sys::at(zip)));
        let checked = match printed {
            Ok(()) => check_sha256(zip, sha256)?,
            failed => failed,
        };
        match checked {
            Ok(()) => return Ok(()),
            Err(e) => errors.push(format!("{program}: {e}")),
        }
    }
    Err(format!("no download worked: {}", errors.join("; ")))
}

/// Whether the file is the one expected; the outer error when it can't be told:
/// downloading it again wouldn't help.
fn check_sha256(file: &Path, expected: &str) -> Result<Result<(), String>, String> {
    // On stdin: given a path with a \ or a newline, sha256sum escapes its line.
    let out = Command::new("sha256sum")
        .stdin(std::fs::File::open(file).map_err(sys::at(file))?)
        .stderr(Stdio::inherit())
        .output()
        .map_err(|e| format!("sha256sum: {e}"))?;
    if !out.status.success() {
        return Err(sys::at(file)(format!("sha256sum: {}", out.status)));
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let actual = stdout.split_whitespace().next().unwrap_or_default();
    Ok(if actual == expected {
        Ok(())
    } else {
        Err(sys::at(file)(format!(
            "sha256 {actual}, expected {expected}: delete it to download it again"
        )))
    })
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
        assert_eq!(d.confidence, Some(0.7));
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
    fn a_speech_may_start_with_a_command() {
        let mut phrases = phrases();
        phrases.push(("go code review".into(), 2));
        let starts_with =
            |heard| decision(&format!(r#"{{"text": "{heard}"}}"#), &phrases).starts_with;
        assert_eq!(starts_with("go claude [unk]"), Some(0));
        assert_eq!(starts_with("go code"), Some(1));
        assert_eq!(starts_with("go code review"), Some(2), "the longest");
        for heard in ["", "go", "[unk] go claude"] {
            assert_eq!(starts_with(heard), None, "{heard:?}");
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
        assert_eq!(d.confidence, None);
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
    fn alternatives_are_read_in_order() {
        let json = r#"{"alternatives": [
            {"confidence": 230.1, "text": " ferions fox"}, {"confidence": 229.0, "text": ""},
            {"confidence": 228.0, "text": "faire fox"}]}"#;
        assert_eq!(alternatives(json), ["ferions fox", "faire fox"]);
        assert_eq!(alternatives("not json"), Vec::<String>::new());
    }

    #[test]
    fn the_grammar_ends_with_unk() {
        let grammar = grammar(&phrases()[..1]);
        assert_eq!(grammar.to_str().unwrap(), r#"["go claude","[unk]"]"#);
    }

    /// The sha256 of "abc".
    const ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

    #[test]
    fn a_zip_comes_from_the_first_source_that_has_it() {
        let zip = std::env::temp_dir().join(format!("voicy-fetch-{}.zip", std::process::id()));
        let fetch = |scripts: &[&str]| {
            let sources = scripts.iter().map(|script| {
                let mut sh = Command::new("sh");
                sh.args(["-c", script]);
                sh
            });
            fetch(&zip, ABC, sources)
        };
        let (fails, wrong, right) = ("printf ab; exit 1", "printf parked", "printf abc");

        assert!(fetch(&[fails]).is_err());
        assert!(!zip.exists(), "no partial zip");
        assert_eq!(fetch(&[fails, wrong, right, wrong]), Ok(()));
        assert_eq!(std::fs::read_to_string(&zip).unwrap(), "abc");
        let error = fetch(&[wrong, fails]).unwrap_err();
        assert!(error.contains("expected"), "{error}");
        assert!(error.contains("exit status: 1"), "{error}");

        std::fs::remove_file(&zip).unwrap();
        std::fs::remove_file(zip.with_extension("zip.part")).unwrap();
    }

    #[test]
    fn a_download_is_checked_against_its_sha256() {
        let file = std::env::temp_dir().join(format!("voicy-sha256-{}", std::process::id()));
        std::fs::write(&file, "abc").unwrap();
        assert_eq!(check_sha256(&file, ABC), Ok(Ok(())));
        assert!(check_sha256(&file, &"0".repeat(64)).unwrap().is_err());
        std::fs::remove_file(&file).unwrap();
        assert!(check_sha256(&file, ABC).is_err(), "it can't be told");
    }
}
