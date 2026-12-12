# voicy: todo

Working list; delete this file once done.

## Now: switch for real

- [x] Native switch on KDE Plasma, no `ww`: load a one-shot KWin script over D-Bus (zbus), as `ww` does
- [x] Raise the app's most recent window; when already in the app, cycle its windows
- [x] No window: launch the app from its desktop file
- [x] `--no-switch` to only print, as before; files mode never switches
- [x] `--switch NAME`: switch once from the command line (also any desktop id)
- [x] Test live with the 5 apps (yours to do), launching included

## Next

- [x] Config file (`~/.config/voicy/config.toml`): prefix, then each command: what is said, and the action (`switch = "firefox"`)
- [x] Several names a command ("code", IntelliJ spelled "intel li j"); warn about words outside the model's vocabulary
- [x] End-to-end tests on a few recordings (tests/recordings)
- [x] Sync the config: ~/.config/voicy linked from ~/Sync/dotenv (link-dotenv)
- [ ] Try saying "go intel li j" / "go intel i j" for IntelliJ
- [x] Tray icon (`ksni`, on zbus 5 until ksni moves to zbus 6): mic / muted mic; left click starts or stops; menu: Listen/Stop, Open config, Quit. Stop frees the mic and the model
- [x] `voicy setup`: install a systemd user service, from the downloaded binary
- [ ] Run `voicy setup` for real (yours), then log out and in
- [ ] CI: fmt, clippy, tests on every push
- [ ] Release workflow: push a tag, get the Linux binary on GitHub releases
- [ ] Profile CPU and memory over a long run (leaks?). Known: ~2.5 MB more after each Stop/Listen (libvosk reloading the model?)
- [x] Try the tray: left click, menu, Open config

## Later

- [ ] Several prefixes? One confidence for all, or per prefix?
- [ ] Homebrew (Linuxbrew) formula
- [ ] More actions: `layout <name>` arranges windows, run a command...
- [ ] Relax "go" for names that never fire by mistake
- [ ] Tune the 0.6 confidence threshold on more recordings
