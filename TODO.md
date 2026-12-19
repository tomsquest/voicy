# voicy: idea box

Open ideas, not a plan: the most important first. Delete an item once done or dropped.

1. Missing tests: Microphone: frames from a fake input device, and Pause frees it
2. `voicy doctor`: check the microphone, libvosk and the model, curl, sha256sum and unzip, the config and its words, KWin, kstart, the notifications, the service
3. See if some Rust dependencies can be replaced with system one (cf we already use curl, unzip, sha256...)
4. Rewrite the README

## Maybe one day

- Download from the models release when Vosk's site fails
- `only_in`: a command obeyed only when a given app is in front ("layout split" in the terminal)
- Go to a page already open ("go github", "go chat"), rather than open it again: raise its window, and its tab in the browser. KWin sees windows, not tabs: needs a browser extension, or a web app installed in a window of its own

## Waiting for others

- zbus 6, once ksni uses it
- A named `microphone` shows as `cpal-pulseaudio-<pid>` in the volume mixers, and its volume isn't restored: name it "voicy", once cpal can (RustAudio/cpal#1409)
