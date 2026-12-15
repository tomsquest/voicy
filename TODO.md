# voicy: idea box

Open ideas, not a plan. Delete an item once done or dropped.

## TODO

- [ ] Remove prefix --> each command has its own prefixes ("go copilote" is 1 command, not a prefix and a command)
- [ ] Keep Voicy shut when it was shut previously, like sound (muted --> muted at next boot)
- [ ] Single instance mode: when running `voicy` again, what we should do?
- [ ] Bundle the Vosk model (vendoring) to not lose it? Can it be inlined in the binary? Or as a github release, a file in the repository?

## Speed

- [ ] Streaming decode: feed Vosk frame by frame while the user speaks, instead of after the end of speech
  - Fire as soon as the partial result is exactly one phrase and ~150 ms of silence passed (400 ms otherwise); stop feeding past `max_speech_ms`
  - Target ~200 ms after speech (now ~410 ms); profile CPU and memory.
- [ ] `buffer_ms`: 16 or 32? 16 ms reacts sooner but costs ~1% of a core more

## Feedback

- [ ] Notify what was actually done: "Launching Firefox" when the app had no window
- [ ] Notify errors: launch failed, no desktop file
- [ ] Tray: an "About" item that shows the version and opens its release notes on GitHub
- [ ] Our own overlay (Wayland layer-shell) to choose its duration and look, like Wox's; Plasma's OSD is fixed at 1.8 s
- [ ] Sound feedback: a real sound file rather than a beep; measure the latency it adds
  - The sound card sleeps after 1 s (snd_hda_intel power_save) and eats the start of a short sound: keep it awake (power) or wake it when speech starts (speaker pop)

## Setup and CLI

- [ ] A named `microphone` shows as `cpal-pulseaudio-<pid>` in the volume mixers, and its volume isn't restored: name it "voicy", with its icon, once cpal can (RustAudio/cpal#1409, `PulseAudioHost::with_application`)
- [ ] A named `microphone` that goes away (unplugged) has PipeWire move voicy to the default one, a Bluetooth headset's too, which then leaves A2DP: stop listening instead (cpal reports no move: watch the sources?)
- [ ] `voicy doctor`: check the microphone (present, allowed), libvosk and the model (curl, unzip), the config (valid, names in the model's vocabulary), KWin scripting and kstart, the notification server or plasmashell OSD, the systemd service (installed, running)

## Vocabulary

- [ ] Help add a command (`voicy learn`? name to choose): listen with the full vocabulary, show the words heard and whether each is in the model's vocabulary, maybe write the command into the config
- [ ] Try "go intel li j" / "go intel i j" for IntelliJ
- [ ] Names the model doesn't know (Gchat: "g tchat", "tchat", "g chatte", "chatte" in the default config?): try phonetic spellings first
  - Multilingual models, custom vocabulary or training: probably overkill
- [ ] Relax "go" for names that never fire by mistake
- [ ] Several prefixes, e.g. "go" / "va", "ouvre" / "ouvrir" / "open": a list in the config
  - One confidence for all, or per prefix? Check each is in the model's vocabulary and doesn't fire by mistake
- [ ] Tune the 0.6 confidence threshold on more recordings
- [ ] VAD thresholds in the config

## Models (research)

- [ ] `vosk-model-small-fr-0.22` is old: look for newer or better French models (Vosk, or other small offline engines), compare accuracy, latency and memory on the recordings in `data/segments/`
- [ ] Our own model: train or adapt one on a few commands and my voice; worth it only if the off-the-shelf ones fall short

## Actions

- [ ] Open a URL: switch to its tab when the browser already has it open, rather than open another
- [ ] `layout <name>`: arrange windows
- [ ] Run a command

## Release and quality

- [ ] Profile CPU and memory over a long run. Known: ~2.5 MB more after each Stop/Listen (libvosk reloading the model?)
- [ ] Homebrew (Linuxbrew) formula

## Missing tests

Only a live run checks these today: nothing catches a regression in them before the microphone does.

- [ ] Switching: on a private session bus (`dbus-run-session`), a fake KWin (`org.kde.KWin`, `/Scripting`) that records the script loaded and runs its callback, to check the switch to an open window and the launch through `org.voicy.Launcher` (`kstart` faked on `PATH`)
- [ ] Notifications: the same bus, with fake `org.kde.osdService` and `org.freedesktop.Notifications`, to check the text, the icon, the expiry, and what happens when neither runs
- [ ] `voicy setup`: a temporary `HOME` and a fake `systemctl` on `PATH`, to check the unit written, the binary copied, the commands run, and `--remove`
- [ ] Microphone: the frames from a fake input device (cpal has none; PipeWire's null sink in CI?), and that Stop frees the device
- [ ] Tray: Listen, Stop and Quit reach the main loop (`tray::Request`), without a tray host
