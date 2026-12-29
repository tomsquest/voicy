# Debug

Why voicy did something, or didn't.

## Read the log

`voicy logs` follows it. Each speech makes one line: what became of it; the
command it said, if any; why. After the last ` | `, the
measures, as `name=value`.

```
ok          kit claude: switch to com.anthropic.Claude | confidence=1.00 voice=0.60 speech=496ms level=-19dB response=8ms decode=1ms voiceprint=7ms
done        kit claude: switch to com.anthropic.Claude | took=5ms switch=5ms
no match    heard nothing | speech=448ms level=-31dB noises=2 longest_noise=48ms
no match    heard i fo keu ji al | speech=1056ms level=-24dB
```

| Line | The speech | If you did say a command |
| --- | --- | --- |
| `ok` | said a command | |
| `unsure` | said one, but not surely enough: voicy only asks, or does nothing in the middle of a sentence | lower `min_confidence`; speak louder, or raise the microphone's volume |
| `unsure`: `another command or word fits as well` | sounds as much like another command, or a word that is none: "kit close", for "kit claude" | say it more clearly; or change its phrase |
| `other voice` | said one, in a voice too far from yours | `voicy learn`, on this microphone |
| `dropped` | starts with one, but goes on for too long | say it within 3 s |
| `no match` | says no command | see how it sounded: `klo`, for "claude" cut short. In English, in the phonetic alphabet. If voicy often hears your phrase that way, `voicy command add` finds how to write it |
| `too long` | was a conversation | |

- `confidence`: how much it sounded like the command, from 0 to 1.
- `voice`: how near the voice was to yours, from -1 to 1.
- `speech`: how long it was. `level`: how loud its loudest moment, 0 being the
  most a microphone gives. Far under your usual commands, it came from far away,
  or the microphone's volume is low.
- `response`: what obeying took after you stopped speaking, then each step of it.
  No `silence` among them: voicy obeyed while you spoke. `done`, `failed` and
  `stopped` then say how the actions went.
- `noises`: the sounds just before, shorter than 200 ms, counted rather
  than logged one by one.
- `saved`: the recording's name, with `record_dir`.

To list your commands ignored for their voice, say:
`journalctl --user -u voicy | grep "other voice"`.

When voicy stops listening, the log says how many speeches ended each way, and
what each step took in all.

## Replay a mistake

Set `record_dir` in the config, e.g. `"~/Dev/voicy/data/segments"`.
Voicy then saves each speech it decodes, as a WAV with about 1 s before and
after, named after what it did: `20261213-163659.042_action_kit-firefox_0.98.wav`. It records your speech:
turn it off once done.

`voicy replay` and `voicy learn` read what a recording holds from its name:
`<time>_action_kit-claude...` or `<time>_said_kit-claude...` holds "kit claude";
any other, no command. So rename those voicy got wrong: `action` to `none` for a
command nobody said, `none`, `unsure` or `other-voice` to
`said_kit-claude` for one it missed. Then:

- `voicy replay <folder>` plays them with the config as it is, with no action,
  and prints each mistake: after a change of phrase, say.
- `voicy learn <folder>` suggests a `min_confidence` from them. It doesn't learn the voice
  in them: it can't tell which microphone heard it.

`voicy learn` leaves its own recordings in `/tmp/voicy-learn-<time>`: move them
to keep them.

To make a regression test of a mistake, add its phrase to `tests/e2e/config.jsonc`, or
to `tests/e2e/talk.txt` if it is no command, then run `tests/voice.py` (it needs `uv`):
a synthetic voice says all the sounds of the tests. Never commit a recording of someone:
a voice tells who speaks.
