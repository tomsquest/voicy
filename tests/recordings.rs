//! The whole pipeline, VAD to Vosk, on real recordings and the default config.
//!
//! Needs libvosk and the French model: the first run downloads them into
//! ~/.cache/voicy, as voicy itself does.

use std::process::Command;

/// Each recording, and the end of the line voicy prints for it.
const EXPECTED: [(&str, &str); 6] = [
    ("go-code", "-> ACTION code"),
    ("go-claude", "-> ACTION claude"),
    ("go-firefox", "-> ACTION firefox"),
    ("go-terminal", "-> ACTION terminal"),
    // A name alone, and a word heard as "j": no prefix, no action.
    ("code-alone", "-> no action"),
    ("zizi", "-> no action"),
];

#[test]
fn recordings_ask_for_the_right_commands() {
    let dir = env!("CARGO_MANIFEST_DIR");
    let files: Vec<String> = EXPECTED
        .iter()
        .map(|(name, _)| format!("{dir}/tests/recordings/{name}.wav"))
        .collect();
    let output = Command::new(env!("CARGO_BIN_EXE_voicy"))
        .args(["--config", &format!("{dir}/src/config.toml")])
        .args(&files)
        .output()
        .expect("voicy runs");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "{stdout}{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(
        lines.len(),
        EXPECTED.len(),
        "one segment a recording:\n{stdout}"
    );
    for ((name, expected), (file, line)) in EXPECTED.iter().zip(files.iter().zip(lines)) {
        assert!(line.starts_with(file.as_str()), "{name}: {line}");
        assert!(line.contains(&format!("{expected} ")), "{name}: {line}");
    }
}
