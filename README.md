# voicy

Say "go claude", switch to Claude. Voicy listens all the time and prints the
app each "go <app>" command asks for. It doesn't switch anything yet.

```
microphone (cpal) -> earshot VAD -> segments -> filter -> Vosk, 5 fixed phrases -> printed app
```

- **earshot**: voice activity detection in pure Rust, 16 ms frames.
- **Filter**: only speech of 0.2 to 2 s, after at least 0.5 s of silence,
  is decoded. Conversation is longer, and is ignored.
- **Vosk** (French small model) can only answer one of "go claude",
  "go copilote", "go firefox", "go terminal", "go code" (IntelliJ), or
  `[unk]`. `libvosk` is loaded at run time; it and the model are downloaded
  into `~/.cache/voicy` on first run (curl and unzip).

Live, it uses about 0.4% of one core and 140 MB of RAM.

## Run

```bash
cargo run --release                          # microphone; Ctrl+C prints CPU and RAM
cargo run --release -- --save segments       # keep each segment as a WAV
cargo run --release -- segments/*.wav        # 16 kHz mono WAVs, same pipeline
cargo run --release -- --help
```

Apps and phrases are in `src/vosk.rs` (`APPS`).

## Develop

Needs Rust 1.88+ and the ALSA headers (`libasound2-dev`).

```bash
cargo fmt
cargo clippy --all-targets    # pedantic lints, set in Cargo.toml
cargo test
```
