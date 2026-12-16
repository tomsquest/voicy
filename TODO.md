# voicy: idea box

Open ideas, not a plan: the most important first. Delete an item once done or
dropped.

1. [ ] **Tune voicy on a new machine** ("on my laptop, it fires by mistake: what do I do?"). Two commands, no AI in voicy:
   - `voicy replay <folder>`: run recordings through voicy with every action off, and count the commands missed, wrong, and fired by mistake. The tests already do it (`hear_all` in `src/main.rs`)
   - `voicy tune`: ask for each phrase a few times (slow, normal, fast), then for a few minutes of ordinary talk or video; replay it all with other `min_confidence`, `gain` and `while_speaking_confidence`, and suggest the best
   - Plain text output, and a short how-to: an agent can then drive it, and go further (spellings, command names)
   - Where do a machine's settings go, when several share the config?
2. [ ] Check the sha256 of libvosk and the model once downloaded
3. [ ] `voicy doctor`: check the microphone, libvosk and the model, curl and unzip, the config and its words, KWin, kstart, the notifications, the service
4. [ ] Notify errors: launch failed, no desktop file, the microphone or the config stops voicy
5. [ ] At login, voicy left stopped listens all the same when the tray isn't ready yet: try the tray again for a few seconds
6. [ ] A named `microphone` that goes away (unplugged) has PipeWire move voicy to the default one, a Bluetooth headset's too, which then leaves A2DP: stop listening instead (cpal reports no move: watch the sources?)
7. [ ] Missing tests: only a live run checks these today
   - Switching and launching: a private bus, as the single instance test, with a fake KWin that runs the script's callback, and a fake `kstart`
   - Notifications: the same bus, with fake `org.kde.osdService` and `org.freedesktop.Notifications`
   - `voicy setup`: a temporary `HOME` and a fake `systemctl`
   - Tray: Listen, Stop and Quit reach the main loop
   - Microphone: frames from a fake input device, and Stop frees it
8. [ ] Before going public
   - Rewrite the README, and choose a licence
   - Licence of `vosk-model-fr-0.22-lgraph`, in the models release: stated nowhere
   - Download from the models release when Vosk's site fails
9. [ ] `voicy command add`: check the words are in the model's vocabulary, find the app's desktop id, write the command into the config

## Maybe one day

- [ ] Go to a page already open ("go github", "go chat"), rather than open it again: raise its window, and its tab in the browser. KWin sees windows, not tabs: needs a browser extension, or a web app installed in a window of its own
- [ ] Run a shell command, as a new action

## Waiting for others

- [ ] zbus 6, once ksni uses it
- [ ] A named `microphone` shows as `cpal-pulseaudio-<pid>` in the volume mixers, and its volume isn't restored: name it "voicy", once cpal can (RustAudio/cpal#1409)
