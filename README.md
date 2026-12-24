<p align="center">
  <img src="docs/hero.jpg" alt="Michael had KITT. You have Voicy." width="800">
</p>

# VOICY

> *"Kit, terminal."* And your PC obeys.

> [!NOTE]
> Voicy listens all the time and does what you say: switch to an app, open a page,
> run a command, press keys. No turbo boost yet.

> [!TIP]
> 100% local: your voice never leaves your PC.

<p align="center">
  <img src="docs/demo.svg" alt="'Kit, terminal' brings the terminal up; a conversation is ignored; 'Kit, turbo boost' gets 'Wrong car, Michael'" width="800">
</p>

## Install

> [!WARNING]
> KDE Plasma 6 only.   
> French speech only for now.   
> See [Limits](#limits).  

Ubuntu, Debian:

```bash
curl -fL https://github.com/tomsquest/voicy/releases/latest/download/voicy_amd64.deb -o /tmp/voicy.deb && sudo apt install /tmp/voicy.deb
```

Same, with [uv](https://docs.astral.sh/uv/):

```bash
uvx install-release get https://github.com/tomsquest/voicy --pkg
```

Other distributions, without root:

```bash
curl -fL https://github.com/tomsquest/voicy/releases/latest/download/voicy-x86_64-linux -o /tmp/voicy && chmod +x /tmp/voicy && /tmp/voicy install
```

It needs `pw-record`, `curl` and `unzip`, and `~/.local/bin` in your `PATH`.

- **Update**: the same again.
- **From the binary to the package**: `/usr/bin/voicy install`, once.
- **Remove**: `sudo apt remove voicy`, or `voicy uninstall` without the package.

## First run

1. Voicy downloads its two models, about 50 MB.
2. Three bars show up in the tray, like KITT's voice box. Click them to pause or resume.

   <img src="docs/tray.svg" alt="The tray icon: three bars when listening, crossed out in red when paused" width="300">

3. Say **"kit terminal"**: Konsole comes up.
4. Add your own commands: `voicy command add`, or `voicy config edit`.
5. Teach it your voice: [`voicy learn`](#teach-it-your-voice).

Doesn't work? `voicy doctor` says why, and how to fix it.
It obeyed by mistake, or missed a command? See [Debug](docs/debug.md).

## Config

`~/.config/voicy/config.jsonc`. Mine, more or less:

```jsonc
{
  // How sure voicy must be of a command, from 0 to 1. `voicy learn` finds yours
  "min_confidence": 0.6,

  // Show what a command does, e.g. "Switch to Firefox". Errors always show
  "notifications": true,

  "commands": [
    // Switch to an app, by its desktop file id
    { "trigger": ["kit claude"], "actions": [{ "switch": "com.anthropic.Claude" }] },
    { "trigger": ["kit firefox"], "actions": [{ "switch": "firefox" }] },
    // Its second tab. Voicy shows "Second tab", in place of "Switch to Firefox"
    {
      "trigger": ["kit onglet deux"],
      "notification_text": "Second tab",
      "actions": [{ "switch": "firefox" }, { "keys": "alt+2" }]
    },
    { "trigger": ["kit terminal"], "actions": [{ "switch": "com.mitchellh.ghostty" }] },
    { "trigger": ["kit code"], "actions": [{ "switch": "jetbrains-idea" }] },

    // Open a page. Any word will do, made up or not
    { "trigger": ["kit gchat"], "actions": [{ "open": "https://chat.google.com" }] },

    // Several actions: go to Claude, then dictate
    {
      "trigger": ["kit write"],
      "actions": [{ "switch": "com.anthropic.Claude" }, { "run": "murmure --transcription" }]
    },

    // Press keys. Harmful by mistake: voicy must be surer
    { "trigger": ["kit bye bye"], "min_confidence": 0.7, "actions": [{ "keys": "alt+f4" }] }
  ]
}
```

One more setting, `record_dir`, is there to [debug](docs/debug.md#replay-a-mistake).

To choose the microphone, use the desktop's sound settings, while voicy listens.
Not a Bluetooth headset's: music would sound like a phone call.

Your editor completes and explains every option, thanks to the `schema.json` next to it.

Voicy reads a new word as French or English would. If it hears yours badly, `voicy command add`
listens to you say it, and writes it as it sounds: `"kit /ʒitʃat/"`.

## Pick your prefix

Every command starts with the same word. Pick one you never say in a conversation:
in French, an English word or a name does well.

| Prefix | Why |
| --- | --- |
| **`kit`** | The default. Sounds like "KITT", and like little else |
| `jarvis` | Wrong movie, good prefix |
| `copilote` | For the co-driver's seat |
| `go` | Short and quick, but missed three times as often as `kit` |

Then pick names that sound different: "claude" and "close" are one sound apart, and get mixed up.

## Teach it your voice

```bash
voicy stop
voicy learn
voicy start
```

Say each phrase three times, then talk for a minute. Voicy then:

- ignores most other voices: videos, colleagues, kids;
- suggests the `min_confidence` that makes the fewest mistakes with your microphone.

Once per microphone. It's a filter, not a lock.
To obey any voice again, delete `~/.local/share/voicy/voiceprints.json`, then
`voicy restart`.

## CLI

```
voicy install         run it with each desktop session (the package does it)
voicy uninstall       undo

voicy start           or stop, restart
voicy status          does it run?

voicy doctor          what's wrong, and how to fix it
voicy logs            what it heard, and why it obeyed or not

voicy config edit     or show, check, path
voicy command list    what you can say
voicy command add     add a command
voicy learn           learn your voice, tune min_confidence
```

`voicy help` has the rest.

## Limits

- **KDE Plasma 6**, on Linux x86_64 (glibc 2.35 or later).
- **French**: it knows the sounds of French. A word in another language is heard with a French accent.
- **Your microphone**: a laptop's, in a noisy room, hears badly. No magic here.
- **Speech without a pause** behind you, people or a video: Voicy misses 4 commands of 5.

## How it works

```
 microphone ──▶ VAD ────────▶ filter ───────▶ sounds ───────▶ action
 PipeWire       earshot       0.2 to 3 s      "k i t k l ɔ d" app, page,
                "speech?"     "a command?"    a phrase?       command, keys
```

Voicy turns speech into sounds, not words, and looks for your phrases among them: so any word
works. The sounds come from the network of Vosk's small French model, the best of ten candidates
in [the bench](docs/models-bench.md). Your voice is told from others by
[ReDimNet2](https://github.com/PalabraAI/redimnet2) B0, by Palabra.ai. Voicy runs both itself, in Rust.

It downloads them from [Vosk's site](https://alphacephei.com/vosk/models) and Palabra.ai's, or from
[our copy](https://github.com/tomsquest/voicy/releases/tag/models-2026-12) if one is down.

## Performance

| Response, once you stop speaking | CPU | RAM |
| --- | --- | --- |
| 10 ms (median), 60 ms (95th percentile) | 3% of one core | 30 MB, less when paused |

Measured in real use, on an Intel Core Ultra 9 275HX.

## Development

Needs [rustup](https://rustup.rs), [just](https://github.com/casey/just),
[lefthook](https://github.com/evilmartians/lefthook) and `dbus-daemon`.

```bash
lefthook install         # once: checks before each commit
just check               # format, lint, test: what CI runs
just record              # add your voice to the end-to-end test
just profile             # what each step takes: time, CPU, RAM
voicy stop               # only one voicy at a time
cargo run --release -- run
```

**Release**: set the version in `Cargo.toml`, commit, then push the matching tag.
CI builds and publishes the package and the binary.

```bash
git tag vX.Y.Z && git push origin main vX.Y.Z
```

## License

[MIT](LICENSE).  
Not affiliated with Knight Industries.

<p align="center">
  <img src="docs/scanner.svg" alt="Voicy, with KITT's red scanner sweeping behind" width="800">
</p>
