# voicy: idea box

Open ideas, not a plan: the most important first. Delete an item once done or dropped.

1. [ ] Run a shell command, as a new action
2. [ ] `voicy command add`: check the words are in the model's vocabulary, find the app's desktop id, write the command into the config
3. [ ] `voicy doctor`: check the microphone, libvosk and the model, curl and unzip, the config and its words, KWin, kstart, the notifications, the service
4. [ ] Notify errors: launch failed, no desktop file, the microphone or the config stops voicy
5. [ ] Missing tests: Microphone: frames from a fake input device, and Stop frees it
6. [ ] Rewrite the README, and choose a licence 
7. [ ] Check the sha256 of libvosk and the model once downloaded
8. [ ] Download from the models release when Vosk's site fails

## Maybe one day

- [ ] Go to a page already open ("go github", "go chat"), rather than open it again: raise its window, and its tab in the browser. KWin sees windows, not tabs: needs a browser extension, or a web app installed in a window of its own
- [ ] At login, voicy left stopped listens all the same when the tray isn't ready yet: try the tray again for a few seconds

## Waiting for others

- [ ] zbus 6, once ksni uses it
- [ ] A named `microphone` shows as `cpal-pulseaudio-<pid>` in the volume mixers, and its volume isn't restored: name it "voicy", once cpal can (RustAudio/cpal#1409)
