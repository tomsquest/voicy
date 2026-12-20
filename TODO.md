# voicy: idea box

Open ideas, not a plan: the most important first. Delete an item once done or dropped.

1. Missing tests: Microphone: frames from a fake input device, and Pause frees it
2. False positives: data/false-positives.md
3. See if some Rust dependencies can be replaced with system one (cf we already use curl, unzip, sha256...)
4. Rewrite the README

## Maybe one day

- Download from the models release when Vosk's site fails
- `only_in`: a command obeyed only when a given app is in front ("layout split" in the terminal)
- Go to a page already open ("go github", "go chat"), rather than open it again: raise its window, and its tab in the browser. KWin sees windows, not tabs: needs a browser extension, or a web app installed in a window of its own

## Waiting for others

- zbus 6, once a ksni release uses it: ported on ksni's master (iovxw/ksni#48, merged 2026-12-09), but 0.3.9 on crates.io is still on zbus 5. Then move both together, ksni's `async-io` feature included (replaced by zruntime, iovxw/ksni#51)
- A named `microphone` shows as `cpal-pulseaudio-<pid>` in the volume mixers, and its volume isn't restored: name it "voicy", once cpal can (RustAudio/cpal#1409)
