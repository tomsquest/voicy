# voicy

Say "kit terminal", switch to the terminal. Voicy listens all the time and does
what each command asks for: switch to an app, open a web page, run a shell
command, press keys; on KDE Plasma 6.

```
microphone (pw-record) -> earshot VAD -> segments -> filter -> Vosk, the config's phrases -> KWin
```

- **pw-record**: PipeWire's own recorder hands voicy the microphone, 16 kHz
  mono, through a pipe.
- **earshot**: voice activity detection in pure Rust, 16 ms frames.
- **Filter**: only speech of 0.2 to 2 s, after at least 0.5 s of silence
  or right after a command, is decoded. Conversation is longer, and is ignored,
  but for a command at its very start.
- **Streaming**: Vosk decodes while you speak. voicy obeys as soon as it hears
  the same command twice, often before its last word is over; or in the first
  48 ms of quiet; or, at the latest, after 0.3 s of silence.
- **Vosk** (French small model) can only answer one of the config's phrases,
  or `[unk]`. `libvosk` is loaded at run time; it and the model are downloaded
  into `~/.cache/voicy` on first run (curl, sha256sum and unzip).
- **Switching**: over D-Bus (zbus), voicy loads a one-shot KWin script that
  raises the app's most recent window, or cycles its windows when one is
  already active. With no window, the script calls voicy back, and voicy has
  Plasma launch the app (`kstart --application`), in a scope of its own.
- **Opening**: a command may open a URL instead, "kit wikipedia": voicy raises
  the default browser's most recent window, and `kde-open` opens the page.
- **Running**: a command may run a shell command, in a systemd scope of its own:
  it outlives voicy.
- **Keys**: a command may press keys in the window in front. voicy writes them to
  a virtual keyboard of its own (`/dev/uinput`), plugged in only when a command
  needs it.
- **Several actions**: one after the other, on a thread of their own. After a
  switch or an open, voicy waits for the app to be in front, 5 s at most; when an action
  fails, the rest is dropped, so that keys don't go to another app.
- **Notification**: what the command does, "Switch to Firefox", in Plasma's
  on-screen display or a desktop notification; a question when a command
  was almost heard.
- **Errors**: an action that fails, or a config or microphone that stops voicy
  from listening, always shows a desktop notification, with the reason.

See [Read the log](#read-the-log) for why voicy did something, or didn't.

Live, it uses 2 to 3% of one core while people talk around it, and 140 MB of RAM.

**Tray icon**: a microphone cut out of a disc; a ring, barred in red, when
voicy isn't listening. Left click pauses or resumes listening; the menu has
Pause/Resume, Open config and Quit. A pause frees the microphone and the model:
about 20 MB remain. Each resume reads the config again. Left paused, voicy
starts paused the next time (`~/.local/state/voicy/stopped`), as a muted sound
stays muted.

## Install

From the [releases](https://github.com/tomsquest/voicy/releases), download one of:

- **The Debian package**, `voicy_<version>_amd64.deb`, for Ubuntu and Debian:

  ```bash
  sudo apt install ./voicy_*_amd64.deb
  ```

  It starts voicy, now and with each desktop session, of every user; and lets
  the user in front of the screen write to `/dev/uinput`, for `keys`. If you had
  installed the binary, it goes on hiding the package's voicy until you run
  `/usr/bin/voicy install`.

- **The binary**, `voicy-x86_64-linux`, for any distribution, without root:

  ```bash
  chmod +x voicy-x86_64-linux
  ./voicy-x86_64-linux install  # copies it to ~/.local/bin/voicy, runs it with each desktop session
  ```

To update, do the same with the new version. Then:

```bash
voicy                         # help: all the commands
voicy status                  # does it run?
voicy doctor                  # what's wrong, and how to fix it
voicy logs                    # follow its log
voicy stop                    # or start, restart: the service
voicy command list            # what you can say
voicy uninstall               # undo; the package: sudo apt remove voicy
```

Needs KDE Plasma 6 on Linux x86_64 (glibc 2.35 or later).

The first run downloads libvosk and the French model (about 50 MB) into
`~/.cache/voicy`, and writes the default config.

## Models backup

The [models-2026-12](https://github.com/tomsquest/voicy/releases/tag/models-2026-12)
release keeps copies of libvosk and of four models, the two voicy uses included:
voicy downloads from it when their site fails. While this repository is private,
that needs [gh](https://cli.github.com), logged in.

## Run

```bash
cargo run --release -- run    # microphone and tray icon; Ctrl+C quits
cargo run --release -- help
```

Only one voicy runs at a time, the service included: stop it first
(`voicy stop`, or Quit in the tray), or the new one exits with
an error. A refused service keeps trying, and takes over once the other quits.

## Config

`~/.config/voicy/config.jsonc`, JSON with comments, written on first run from
[src/config.jsonc](src/config.jsonc): the confidence threshold, how voicy listens
(which microphone, its buffer, silences, filter), the notification, and the
commands: the phrases that trigger each, and its actions.

```jsonc
{
  "trigger": ["kit write"],
  "notification": { "text": "Dictate to Claude" },
  "actions": [
    { "switch": "com.anthropic.Claude" },
    { "run": "murmure --transcription" }
  ]
},
{
  "trigger": ["kit close the window"],
  // Harmful by mistake: voicy must be sure, and hear the whole phrase.
  "min_confidence": 0.95,
  "listen": { "while_speaking": false },
  "actions": [{ "keys": "alt+f4" }]
}
```

An action is one of `switch` (an app), `open` (a URL), `run` (a shell command),
`keys` and `wait_ms`. A command may have its own `min_confidence`,
`listen.while_speaking`, and `notification` (`enabled`, `text`, `type`,
`duration_ms`); the general ones apply otherwise.

voicy writes `schema.json` next to the config: with it, an editor completes the
options, describes them, and checks them. IntelliJ and VS Code need nothing
else; Vim needs a JSON language server (`jsonls`).

`keys` needs write access to `/dev/uinput`, which the Debian package gives. If
voicy warns that it has none, `voicy doctor` prints the commands to run.

voicy warns about phrases it can't hear: the model doesn't know their words. It
doesn't know "KITT", for one, but "kit" sounds the same. Any other first word
will do: "go terminal".

`voicy command add` asks what you will say and what it does, and writes the
command into the config, whose comments stay. `voicy command add kit dictate`
gives the phrase at once. When the model doesn't know a word, "dictate", you say
the phrase three times: voicy has the model write down what it hears in words it
knows, tries these spellings on the recordings, and offers those it would have
obeyed. Its service is stopped while you speak, then started again; the
recordings aren't kept.

`voicy config edit` opens the config in `$VISUAL` or `$EDITOR`, then checks it: a
mistake, or a word the model doesn't know, and it offers to edit it again.
Then it has voicy's service read it again (SIGHUP; a voicy run from a terminal
quits on SIGHUP, as usual).

`voicy config path` prints the config's path, `voicy config show` its content,
and `voicy config check` checks it without opening it.

## Learn your voice and microphone

On a new machine, a new microphone, or when voicy misses commands or fires by
mistake:

```bash
voicy stop
voicy learn
voicy start
```

It has you say each phrase three times, then talk for a minute, yourself: no
video. From these recordings it learns your voice on this microphone, then
voicy obeys only voices near the ones it learnt: most streams and videos
saying "kit claude" are ignored (`other voice` in the log, with how near the
voice was to yours, from -1 to 1; under 0.3, ignored). It isn't a lock: a
command is too short to tell every voice from yours, and someone close to the
microphone may be obeyed. Run it once per microphone: a voice sounds different
on each. Without it, or with `"only_my_voice": false` in the config's `listen`,
voicy obeys any voice. If it can't read the voices it
learnt, or load the speaker model, it obeys any voice too, and a notification
says so. The voices are kept in `~/.local/share/voicy/voices.json`: delete it
to forget them. The first `learn` downloads Vosk's speaker model, 13 MB.

It then replays the recordings with other `min_confidence`, `gain` and
`while_speaking_confidence` (a command's own `min_confidence` stays), shows
the settings that make the fewest mistakes, and writes them into the config
if you agree (those it doesn't spell out, it lists for you to add); and the
phrases that stay hard to hear.

It doesn't tell your voice from someone talking over it, nor your own
conversation from your commands.

The recordings stay on your machine, in `/tmp/voicy-learn-<time>`: move them to
keep them. `voicy learn <folder>` suggests settings from them again (it doesn't
learn the voice in them: it can't tell which microphone heard it), and
`voicy replay <folder>` plays them with the config as it is, with no action,
and prints each mistake: after a change of phrase, say.

Both read what a recording holds from its name: `<time>_said_kit-claude.wav`,
or `<time>_action_kit-claude_...wav`, holds "kit claude"; any other, no command.

## Read the log

`voicy logs` follows it. Each speech makes one line: what became of it; the
command it said, if any; why, naming the setting. After the last ` | `, the
measures, as `name=value`.

```
ok          kit claude: switch to com.anthropic.Claude | confidence=1.00 voice=0.42 speech=496ms level=-19dB response=52ms decode=52ms
done        kit claude: switch to com.anthropic.Claude | took=5ms switch=5ms
no match    heard nothing | speech=448ms level=-31dB noises=2 longest_noise=48ms
dropped     kit claude: too close, 416 ms after other speech, under min_gap_ms (500) | confidence=1.00 voice=0.47 speech=640ms level=-18dB
```

| Line | The speech | If you did say a command |
| --- | --- | --- |
| `ok` | said a command | |
| `unsure` | said one, but not surely enough: voicy only asks | lower `min_confidence`, or raise `gain` |
| `other voice` | said one, in a voice too far from yours | `voicy learn`, on this microphone |
| `dropped` | seems to say one, but too close to other speech, or too long | lower `min_gap_ms`, or raise `max_speech_ms` |
| `no match` | says no whole command, or nothing voicy knows | see what it heard; try another phrase, or `gain` |
| `too close`, `too long` | was in a conversation, and said no command | |

- `confidence`: of the word heard the least surely, from 0 to 1.
- `voice`: how near the voice was to yours, from -1 to 1.
- `speech`: how long it was. `level`: how loud its loudest moment, 0 being the
  most a microphone gives. Far under your usual commands, it came from far away,
  or the microphone's volume is low.
- `response`: what obeying took after you stopped speaking, then each step of it.
  No `silence` among them: voicy obeyed while you spoke. `done`, `failed` and
  `stopped` then say how the actions went.
- `noises`: the sounds just before, shorter than `min_speech_ms`, counted rather
  than logged one by one.
- `saved`: the recording's name, with `record_dir`.

To list your commands ignored for their voice, say:
`journalctl --user -u voicy | grep "other voice"`.

When voicy starts to listen, the log says the settings in effect; when it stops,
how many speeches ended each way, and what each step took in all.

## Replay a false positive

To find out why a command fired by mistake, record what voicy decodes: in the
config, set `record_dir` in `debug`, e.g. `"~/Dev/voicy/data/segments"`.
Each speech voicy decodes, and each command it drops as too close to other
speech, is then saved as a WAV, with about 1 s before and
after it, named after what voicy did:
`20261213-163659.042_action_kit-firefox_0.98.wav`. The log line ends with `saved=` and the name. It
records your speech: turn it off once done.

For `voicy replay` and `voicy learn`, rename the recordings voicy got wrong:
`action` to `none` for a command nobody said; `none_...`, `unsure_...`,
`other-voice_...` or `dropped_...` to `said_kit-claude` for one it missed.

To make a regression test of a false positive, or of a command missed, copy its
WAV into `tests/e2e/recordings/`, named as for `voicy replay`.

## Develop

Needs [rustup](https://rustup.rs), which installs the Rust version set in
`rust-toolchain.toml`,
`dbus-daemon` (a test starts a private bus),
[just](https://github.com/casey/just) and
[lefthook](https://github.com/evilmartians/lefthook) (`lefthook install`
once: formats, lints and tests before each commit; the first one downloads
the model, so it needs the network; `LEFTHOOK=0 git commit` skips the hook).

```bash
just check    # what CI runs: format check, lint, test
just e2e      # the end-to-end test alone, from the voice to the action
just record   # adds recordings of your voice to it (5 minutes)
just profile  # what each step takes: time, CPU, RAM, IO (a minute)
```

The end-to-end test (`tests/e2e.rs`) runs the real `voicy run` on recordings of
the user's voice, as its microphone, and checks what it asks of the desktop:
their commands, `talk.txt` read aloud, full of sentences that sound like
commands, and commands in another voice. It needs no microphone, and no KDE: the
microphone, KWin and Plasma are fake. So it doesn't tell whether KWin then raises
the window. The recordings, the config and the voice learnt are in `tests/e2e`:
it doesn't read yours.

`just profile` plays some of them at the speed of speech, with and without
`only_my_voice`.

CI runs `just check` on each push. To release, set the version in Cargo.toml,
then push a matching tag (`git tag v1.0.0 && git push origin v1.0.0`): the
Release workflow checks, builds and publishes the binary.
