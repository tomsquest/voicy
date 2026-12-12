# voicy: todo

Working list; delete this file once done.

## Now: switch for real

- [x] Native switch on KDE Plasma, no `ww`: load a one-shot KWin script over D-Bus (zbus), as `ww` does
- [x] Raise the app's most recent window; when already in the app, cycle its windows
- [x] No window: launch the app from its desktop file
- [x] `--no-switch` to only print, as before; files mode never switches
- [x] `--switch NAME`: switch once from the command line (also any desktop id)
- [ ] Test live with the 5 apps (yours to do), launching included

## Next

- [ ] Config file (`~/.config/voicy/config.toml`): prefix, then each command: what is said, and the action (`switch = "firefox"`)
- [ ] Tray icon (KDE StatusNotifierItem, `ksni` crate): listening / paused, quit
- [ ] Start with the session (systemd user service or autostart)

## Later

- [ ] More actions: `layout <name>` arranges windows, run a command...
- [ ] Relax "go" for names that never fire by mistake
- [ ] Tune the 0.6 confidence threshold on more recordings
