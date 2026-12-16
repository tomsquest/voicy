# voicy: idea box

Open ideas, not a plan: the most important first. Delete an item once done or dropped.

1. Notify errors: launch failed, no desktop file, the microphone or the config stops voicy
2. Missing tests: Microphone: frames from a fake input device, and Stop frees it
3. `voicy logs` displays systemd journal logs for voicy aka `journalctl --user -u voicy` + `-f` to follow
4. `voicy doctor`: check the microphone, libvosk and the model, curl and unzip, the config and its words, KWin, kstart, the notifications, the service
5. `voicy command add`: check the words are in the model's vocabulary, find the app's desktop id, write the command into the config, keeping its comments
6. Check the sha256 of libvosk and the model once downloaded
7. Add a license 
8. Rewrite the README

## Maybe one day

- Download from the models release when Vosk's site fails
- `only_in`: a command obeyed only when a given app is in front ("layout split" in the terminal)
- Go to a page already open ("go github", "go chat"), rather than open it again: raise its window, and its tab in the browser. KWin sees windows, not tabs: needs a browser extension, or a web app installed in a window of its own

## Waiting for others

- zbus 6, once ksni uses it
- A named `microphone` shows as `cpal-pulseaudio-<pid>` in the volume mixers, and its volume isn't restored: name it "voicy", once cpal can (RustAudio/cpal#1409)
