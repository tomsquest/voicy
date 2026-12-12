//! Vosk (French small model) restricted to "go <app>" phrases.
//!
//! libvosk is loaded at run time (dlopen): the build needs no C library, and
//! the library and the model are fetched into ~/.cache/voicy on first run.

use std::ffi::{CStr, CString, c_char, c_float, c_int, c_short, c_void};
use std::path::{Path, PathBuf};
use std::process::Command;

use libloading::Library;

const LIB: &str = "vosk-linux-x86_64-0.3.45";
const LIB_URL: &str =
    "https://github.com/alphacep/vosk-api/releases/download/v0.3.45/vosk-linux-x86_64-0.3.45.zip";
const MODEL: &str = "vosk-model-small-fr-0.22";
const MODEL_URL: &str = "https://alphacephei.com/vosk/models/vosk-model-small-fr-0.22.zip";

/// Required before every name: names alone fired on noise ("code", "zizi" -> "idea")
/// and on French phrases ("sur claude" -> "copilote").
const PREFIX: &str = "go";
/// App, and how it is said in words the model knows (it lacks "copilot").
pub const APPS: [(&str, &str); 5] = [
    ("Claude", "claude"),
    ("Copilot", "copilote"),
    ("Firefox", "firefox"),
    ("Terminal", "terminal"),
    ("IntelliJ", "code"),
];

pub struct Decision {
    pub app: Option<&'static str>,
    pub heard: String,
    /// Lowest word confidence, when a phrase matched.
    pub confidence: f32,
}

pub struct Vosk {
    _lib: Library, // keeps the function pointers below valid
    recognizer: *mut c_void,
    accept: unsafe extern "C" fn(*mut c_void, *const c_short, c_int) -> c_int,
    final_result: unsafe extern "C" fn(*mut c_void) -> *const c_char,
    phrases: Vec<(String, &'static str)>,
}

impl Vosk {
    pub fn load() -> Result<Self, String> {
        let cache = cache_dir();
        let lib_path = fetched(&cache, LIB, LIB_URL)?.join("libvosk.so");
        let model_path = fetched(&cache, MODEL, MODEL_URL)?;
        let phrases: Vec<_> = APPS
            .iter()
            .map(|&(app, name)| (format!("{PREFIX} {name}"), app))
            .collect();
        let mut grammar: Vec<&str> = phrases.iter().map(|(p, _)| p.as_str()).collect();
        grammar.push("[unk]");
        let grammar = CString::new(serde_json::to_string(&grammar).unwrap()).unwrap();
        let model_path =
            CString::new(model_path.to_str().ok_or("cache path isn't UTF-8")?).unwrap();

        // SAFETY: the signatures match vosk_api.h of the pinned release.
        unsafe {
            let lib = Library::new(&lib_path)
                .map_err(|e| format!("loading {}: {e}", lib_path.display()))?;
            let symbol = |name: &str| format!("{name} missing from libvosk");
            let set_log_level = *lib
                .get::<unsafe extern "C" fn(c_int)>(b"vosk_set_log_level")
                .map_err(|_| symbol("vosk_set_log_level"))?;
            let model_new = *lib
                .get::<unsafe extern "C" fn(*const c_char) -> *mut c_void>(b"vosk_model_new")
                .map_err(|_| symbol("vosk_model_new"))?;
            let recognizer_new = *lib
                .get::<unsafe extern "C" fn(*mut c_void, c_float, *const c_char) -> *mut c_void>(
                    b"vosk_recognizer_new_grm",
                )
                .map_err(|_| symbol("vosk_recognizer_new_grm"))?;
            let set_words = *lib
                .get::<unsafe extern "C" fn(*mut c_void, c_int)>(b"vosk_recognizer_set_words")
                .map_err(|_| symbol("vosk_recognizer_set_words"))?;
            let accept = *lib
                .get(b"vosk_recognizer_accept_waveform_s")
                .map_err(|_| symbol("accept_waveform_s"))?;
            let final_result = *lib
                .get(b"vosk_recognizer_final_result")
                .map_err(|_| symbol("final_result"))?;

            set_log_level(-1);
            let model = model_new(model_path.as_ptr());
            if model.is_null() {
                return Err("vosk couldn't load the model".into());
            }
            let recognizer = recognizer_new(
                model,
                crate::segmenter::SAMPLE_RATE as c_float,
                grammar.as_ptr(),
            );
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

    pub fn decide(&mut self, samples: &[i16]) -> Decision {
        // SAFETY: the recognizer lives as long as self; final_result's string
        // stays valid until the next call on the recognizer, and is copied here.
        let json = unsafe {
            (self.accept)(self.recognizer, samples.as_ptr(), samples.len() as c_int);
            CStr::from_ptr((self.final_result)(self.recognizer))
                .to_string_lossy()
                .into_owned()
        };
        let result: serde_json::Value = serde_json::from_str(&json).unwrap_or_default();
        let heard = result["text"].as_str().unwrap_or_default().to_string();
        // Only an exact phrase counts: "go [unk]" or "code" alone are no action.
        let app = self
            .phrases
            .iter()
            .find(|(p, _)| *p == heard)
            .map(|&(_, app)| app);
        let confidence = result["result"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|w| w["conf"].as_f64())
            .fold(1.0f64, f64::min) as f32;
        Decision {
            app,
            heard,
            confidence,
        }
    }
}

fn cache_dir() -> PathBuf {
    std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".cache")
        })
        .join("voicy")
}

/// `cache/name`, downloaded and unzipped from `url` if missing.
fn fetched(cache: &Path, name: &str, url: &str) -> Result<PathBuf, String> {
    let dir = cache.join(name);
    if dir.exists() {
        return Ok(dir);
    }
    std::fs::create_dir_all(cache).map_err(|e| e.to_string())?;
    let zip = cache.join(format!("{name}.zip"));
    eprintln!("downloading {url}");
    let run = |cmd: &mut Command| match cmd.status() {
        Ok(s) if s.success() => Ok(()),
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
