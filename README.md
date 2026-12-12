# voicy

Say "go claude", switch to Claude. Voicy listens all the time and switches to
the app each "go <app>" command asks for, on KDE Plasma 6.

```
microphone (cpal) -> earshot VAD -> segments -> filter -> Vosk, 5 fixed phrases -> KWin
```

- **earshot**: voice activity detection in pure Rust, 16 ms frames.
- **Filter**: only speech of 0.2 to 2 s, after at least 0.5 s of silence,
  is decoded. Conversation is longer, and is ignored.
- **Vosk** (French small model) can only answer one of "go claude",
  "go copilote", "go firefox", "go terminal", "go code" (IntelliJ), or
  `[unk]`. `libvosk` is loaded at run time; it and the model are downloaded
  into `~/.cache/voicy` on first run (curl and unzip).
- **Switching**: over D-Bus (zbus), voicy loads a one-shot KWin script that
  raises the app's most recent window, or cycles its windows when one is
  already active. With no window, the script calls voicy back, and voicy
  launches the app from its desktop file.

Live, it uses about 0.4% of one core and 140 MB of RAM.

## Run

```bash
cargo run --release                          # microphone; Ctrl+C prints CPU and RAM
cargo run --release -- --no-switch           # only print the app asked for
cargo run --release -- --switch firefox      # switch once, as if "go firefox" was said
cargo run --release -- --save segments       # keep each segment as a WAV
cargo run --release -- segments/*.wav        # 16 kHz mono WAVs, same pipeline
cargo run --release -- --help
```

Apps, what is said for each, and their desktop file ids are in `src/apps.rs`.

## Develop

Needs Rust 1.88+ and the ALSA headers (`libasound2-dev`).

```bash
cargo fmt
cargo clippy --all-targets    # pedantic lints, set in Cargo.toml
cargo test
```
