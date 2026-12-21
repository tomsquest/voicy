# voicy: idea box

Open ideas, not a plan: the most important first. Delete an item once done or dropped.

1. Rewrite the README
2. More useful logs: say what happened, not what Vosk returned. `(heard "", conf 1.00)` means that no word of any command was heard, and its confidence means nothing: `heard nothing` would do. Look at the other lines the same way (noises "too short", most of the log; the steps' times)
3. Review the end-to-end tests, from the voice to the action: are there any that go all the way, on the user's own voice, enough of them, and good enough? What do they leave uncovered? Passing should mean that voicy works well with this microphone and this config
4. The config's example is in French ("ferme la fenêtre"): put it in English, in words that the French model knows

## Maybe one day

- Support other languages than French
- Support other platform that KDE
- Download from the models release when Vosk's site fails
- `only_in`: a command obeyed only when a given app is in front ("layout split" in the terminal)
- Go to a page already open ("go github", "go chat"), rather than open it again: raise its window, and its tab in the browser. KWin sees windows, not tabs: needs a browser extension, or a web app installed in a window of its own

## Waiting for others

- zbus 6, once a ksni release uses it: ported on ksni's master (iovxw/ksni#48, merged 2026-12-09), but 0.3.9 on crates.io is still on zbus 5. Then move both together, ksni's `async-io` feature included (replaced by zruntime, iovxw/ksni#51)
