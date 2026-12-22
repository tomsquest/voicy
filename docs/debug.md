# Debug

Why voicy did something, or didn't.

## Read the log

`voicy logs` follows it. Each speech makes one line: what became of it; the
command it said, if any; why, naming the setting. After the last ` | `, the
measures, as `name=value`.

```
ok          kit claude: switch to com.anthropic.Claude | confidence=1.00 voice=0.42 speech=496ms level=-19dB response=52ms decode=52ms
done        kit claude: switch to com.anthropic.Claude | took=5ms switch=5ms
no match    heard nothing | speech=448ms level=-31dB noises=2 longest_noise=48ms
dropped     kit claude: too close, 416 ms after other speech, under min_gap_ms (500) | confidence=1.00 voice=0.47 speech=640ms level=-18dB
```

| Line | The speech | If you did say a command |
| --- | --- | --- |
| `ok` | said a command | |
| `unsure` | said one, but not surely enough: voicy only asks | lower `min_confidence`, or raise `gain` |
| `other voice` | said one, in a voice too far from yours | `voicy learn`, on this microphone |
| `dropped` | seems to say one, but too close to other speech, or too long | lower `min_gap_ms`, or raise `max_speech_ms` |
| `no match` | says no whole command, or nothing voicy knows | see what it heard; try another phrase, or `gain` |
| `too close`, `too long` | was in a conversation, and said no command | |

- `confidence`: of the word heard the least surely, from 0 to 1.
- `voice`: how near the voice was to yours, from -1 to 1.
- `speech`: how long it was. `level`: how loud its loudest moment, 0 being the
  most a microphone gives. Far under your usual commands, it came from far away,
  or the microphone's volume is low.
- `response`: what obeying took after you stopped speaking, then each step of it.
  No `silence` among them: voicy obeyed while you spoke. `done`, `failed` and
  `stopped` then say how the actions went.
- `noises`: the sounds just before, shorter than `min_speech_ms`, counted rather
  than logged one by one.
- `saved`: the recording's name, with `record_dir`.

To list your commands ignored for their voice, say:
`journalctl --user -u voicy | grep "other voice"`.

When voicy starts to listen, the log says the settings in effect; when it stops,
how many speeches ended each way, and what each step took in all.

## Replay a mistake

Set `record_dir` in the config's `debug`, e.g. `"~/Dev/voicy/data/segments"`.
Voicy then saves each speech it decodes, and each command it drops as too close
to other speech, as a WAV with about 1 s before and after, named after what it
did: `20261213-163659.042_action_kit-firefox_0.98.wav`. It records your speech:
turn it off once done.

`voicy replay` and `voicy learn` read what a recording holds from its name:
`<time>_action_kit-claude...` or `<time>_said_kit-claude...` holds "kit claude";
any other, no command. So rename those voicy got wrong: `action` to `none` for a
command nobody said, `none`, `unsure`, `other-voice` or `dropped` to
`said_kit-claude` for one it missed. Then:

- `voicy replay <folder>` plays them with the config as it is, with no action,
  and prints each mistake: after a change of phrase, say.
- `voicy learn <folder>` suggests settings from them. It doesn't learn the voice
  in them: it can't tell which microphone heard it.

`voicy learn` leaves its own recordings in `/tmp/voicy-learn-<time>`: move them
to keep them.

To make a regression test of a mistake, copy its recording, renamed as above, into
`tests/e2e/recordings/`. The phrase it holds must be in `tests/e2e/config.jsonc`;
and a command still missed counts in the `MISSED` of `tests/e2e.rs`.
