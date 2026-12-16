# voicy

Say "go claude", switch to Claude. Voicy listens all the time and switches to
the app each command asks for, or opens a web page, on KDE Plasma 6.

```
microphone (cpal) -> earshot VAD -> segments -> filter -> Vosk, the config's phrases -> KWin
```

- **earshot**: voice activity detection in pure Rust, 16 ms frames.
- **Filter**: only speech of 0.2 to 2 s, after at least 0.5 s of silence
  or right after a command, is decoded. Conversation is longer, and is ignored,
  but for a command at its very start.
- **Streaming**: Vosk decodes while you speak. voicy obeys as soon as it hears
  the same command twice, often before its last word is over; or in the first
  48 ms of quiet; or, at the latest, after 0.3 s of silence.
- **Vosk** (French small model) can only answer one of the config's phrases,
  or `[unk]`. `libvosk` is loaded at run time; it and the model are downloaded
  into `~/.cache/voicy` on first run (curl and unzip).
- **Switching**: over D-Bus (zbus), voicy loads a one-shot KWin script that
  raises the app's most recent window, or cycles its windows when one is
  already active. With no window, the script calls voicy back, and voicy has
  Plasma launch the app (`kstart --application`), in a scope of its own.
- **Opening**: a command may open a URL instead, "go github": voicy raises
  the default browser's most recent window, and `kde-open` opens the page.
- **Notification**: what the command does, "Switch to Firefox", in Plasma's
  on-screen display or a desktop notification; a question when a command
  was almost heard.

Each line of the log ends with what each step took after the end of speech,
e.g. `mic 43 + silence 48 + decode 6 + notify 0 + switch 4 = 101 ms`,
with `silence 0` when it was obeyed while you spoke.

Live, it uses 2 to 3% of one core while people talk around it, and 140 MB of RAM.

**Tray icon**: a microphone cut out of a disc; a ring, barred in red, when
voicy isn't listening. Left click starts or stops listening; the menu has
Listen/Stop, Open config and Quit. Stopping frees the microphone and the model:
about 20 MB remain. Each start reads the config again. Left stopped, voicy
starts stopped the next time (`~/.local/state/voicy/stopped`), as a muted sound
stays muted.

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

## Models backup

The [models-2026-12](https://github.com/tomsquest/voicy/releases/tag/models-2026-12)
release keeps copies of libvosk and of four models, the one voicy uses included,
in case Vosk's site goes away; voicy doesn't download from it.

## Run

```bash
cargo run --release              # microphone and tray icon; Ctrl+C quits
cargo run --release -- --help
```

Only one voicy runs at a time, the service included: stop it first
(`systemctl --user stop voicy`, or Quit in the tray), or the new one exits with
an error. A refused service keeps trying, and takes over once the other quits.

## Config

`~/.config/voicy/config.toml`, written on first run from
[src/config.toml](src/config.toml), which documents it: the
confidence threshold, how voicy listens (which microphone, its buffer, silences,
filter), the notification, and each command: the phrases you say for it, and
the app it switches to, or the URL it opens.

```toml
[[command]]
say = ["go github", "ouvre github"]
open = "https://github.com"
```

voicy warns about phrases it can't hear: the model doesn't know their words.

`voicy config` opens the config in `$VISUAL` or `$EDITOR`, then checks it: a
mistake, or a word the model doesn't know, and it offers to edit it again.
Then it has voicy's service read it again, as `systemctl --user reload
voicy` does (SIGHUP; a voicy run from a terminal quits on SIGHUP, as usual).

## Tune voicy to your voice and microphone

On a new machine, or when voicy misses commands or fires by mistake:

```bash
systemctl --user stop voicy
voicy tune
systemctl --user start voicy
```

It has you say each phrase three times, then talk for two minutes. It then
replays the recordings with other `min_confidence`, `gain` and
`while_speaking_confidence`, and prints the settings that make the fewest
mistakes, for you to put in the config, and the phrases that stay hard to hear.

The recordings stay on your machine, in `/tmp/voicy-tune-<time>`: move them to
keep them. `voicy tune <folder>` tries again on them, and
`voicy replay <folder>` plays them with the config as it is, with no action,
and prints each mistake: after a change of phrase, say.

Both read what a recording holds from its name: `<time>_said_go-claude.wav`,
or `<time>_action_go-claude_...wav`, holds "go claude"; any other, no command.

## Replay a false positive

To find out why a command fired by mistake, record what voicy decodes: in the
config, set `record_dir` in `[debug]`, e.g. `"~/Dev/voicy/data/segments"`.
Each segment voicy decodes is then saved as a WAV, with about 1 s before and
after it, named after what voicy did:
`20261213-163659.042_action_go-firefox_0.98.wav`. The log line gives the name. It
records your speech: turn it off once done.

For `voicy replay` and `voicy tune`, rename the recordings voicy got wrong:
`action` to `none` for a command nobody said, `none_...` to `said_go-claude` for
one it missed.

To make a false positive a regression test, copy its WAV into
`tests/recordings/`, and add it to `RECORDINGS` in `src/main.rs`, with
`"-> no action"`. The test expects one segment per file: cut the context if
it holds other speech.

## Develop

Needs [rustup](https://rustup.rs), which installs the Rust version set in
`rust-toolchain.toml`, the ALSA headers (`libasound2-dev`),
`dbus-daemon` (a test starts a private bus),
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
