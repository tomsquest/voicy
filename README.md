# voicy

Say "go claude", switch to Claude. Voicy listens all the time and switches to
the app each command asks for, on KDE Plasma 6.

```
microphone (cpal) -> earshot VAD -> segments -> filter -> Vosk, the config's phrases -> KWin
```

- **earshot**: voice activity detection in pure Rust, 16 ms frames.
- **Filter**: only speech of 0.2 to 2 s, after at least 0.5 s of silence,
  is decoded. Conversation is longer, and is ignored. A command ends after
  0.3 s of silence.
- **Vosk** (French small model) can only answer one of the config's phrases,
  or `[unk]`. `libvosk` is loaded at run time; it and the model are downloaded
  into `~/.cache/voicy` on first run (curl and unzip).
- **Switching**: over D-Bus (zbus), voicy loads a one-shot KWin script that
  raises the app's most recent window, or cycles its windows when one is
  already active. With no window, the script calls voicy back, and voicy has
  Plasma launch the app (`kstart --application`), in a scope of its own.
- **Notification**: what the command does, "Switch to Firefox", in Plasma's
  on-screen display or a desktop notification; a question when a command
  was almost heard.

Each line of the log ends with what each step took after the end of speech,
e.g. `mic 45 + silence 300 + decode 50 + notify 0 + switch 5 = 400 ms`.

Live, it uses about 0.2% of one core and 140 MB of RAM.

**Tray icon**: a microphone cut out of a disc; a ring, barred in red, when
voicy isn't listening. Left click starts or stops listening; the menu has
Listen/Stop, Open config and Quit. Stopping frees the microphone and the model: about 25 MB remain. Each
start reads the config again.

## Install

Download `voicy-x86_64-linux` from the
[releases](https://github.com/tomsquest/voicy/releases), then:

```bash
chmod +x voicy-x86_64-linux
./voicy-x86_64-linux setup     # copies it to ~/.local/bin/voicy, runs it with each desktop session
voicy setup --remove           # undo
journalctl --user -u voicy -f  # logs
```

Needs KDE Plasma 6 on Linux x86_64 (glibc 2.35 or later).

The first run downloads libvosk and the French model (about 50 MB) into
`~/.cache/voicy`, and writes the default config.

## Run

```bash
cargo run --release                          # microphone and tray icon; Ctrl+C quits
cargo run --release -- --no-tray             # no tray icon
cargo run --release -- --no-switch           # only print the app asked for: no switch, no notification
cargo run --release -- --switch firefox      # switch once, as if "go firefox" was said
cargo run --release -- --save segments       # keep each segment as a WAV
cargo run --release -- --no-filter           # decode every segment, even long ones
cargo run --release -- segments/*.wav        # 16 kHz mono WAVs, same pipeline
cargo run --release -- --help
```

## Config

`~/.config/voicy/config.toml`, written on first run from
[src/config.toml](src/config.toml), which documents it: the prefix, the
confidence threshold, how voicy listens (microphone buffer, end silence,
filter), the notification, and each command, with the names it
answers to and the app it switches to. Names must be words of the model's vocabulary: voicy warns
about the others, which it can't hear.

## Develop

Needs [rustup](https://rustup.rs), which installs the Rust version set in
`rust-toolchain.toml`, the ALSA headers (`libasound2-dev`),
[just](https://github.com/casey/just) and
[lefthook](https://github.com/evilmartians/lefthook) (`lefthook install`
once: formats, lints and tests before each commit; the first one downloads
the model, so it needs the network; `LEFTHOOK=0 git commit` skips the hook).

```bash
just check    # what CI runs: format check, lint, test
```

CI runs `just check` on each push. To release, set the version in Cargo.toml,
then push a matching tag (`git tag v1.0.0 && git push origin v1.0.0`): the
Release workflow checks, builds and publishes the binary.
