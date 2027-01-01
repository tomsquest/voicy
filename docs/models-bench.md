# Models for voicy: the bench

December 2026. What voicy hears with, how well, and what we tried before. All of it runs
locally, on the CPU.

## What voicy runs

| | What was said? | Who said it? |
|---|---|---|
| Model | the acoustic network of Vosk's small French model (41 MB, Apache 2.0), or of [its English one](#english) | [ReDimNet2](https://github.com/PalabraAI/redimnet2) B0 (6 MB, MIT) |
| Run by | voicy, in Rust: `src/speech/` | voicy, in Rust: `src/voice/` |
| Takes | 1 to 12 ms | 8 ms |

A command is obeyed when all of this holds:

1. **It sounds like the phrase**: nearly as well as the likeliest chain of the language's sounds does.
   That is the confidence, and `min_confidence` its limit. It is 0.6 when the phrase falls
   short by 2 nats per sound, or its first word, if it has several, by 8.
2. **It isn't another command**: the second best is at least 2 nats behind.
3. **It isn't a neighbouring word**: no other word one sound away fits better, by 2 nats.
   Before the user stops speaking, one that only differs at its end must fit less well, by
   1 nat: "kit clo" may still become "kit close".
4. **It is the user's voice**, once learnt: a similarity of 0.43 at least, with the voice
   learnt on this microphone.

### How well

voicy, whole, against the last one with libvosk (1.8). One user's 469 commands and 53 near
words, over twelve days. Any voice obeyed, in both; `min_confidence` as used with each, 0.6
then 0.5. The noise is the laptop's own fans, or strangers on the radio, added to the recordings.

| Failed | libvosk | voicy 1.11 | |
|---|---|---|---|
| "kit" commands, as recorded, of 293 | 9 | 12 | may be chance |
| "kit", fans 14 dB below the voice, of 209 | 29 | 21 | may be chance, p = 0.08 |
| "kit", fans 9 dB below, of 209 | 59 | **43** | p = 0.003 |
| "kit", speech without a pause 15 dB below, of 209 | 182 | **171** | p = 0.007 |
| "go" commands, as recorded, of 176 | 18 | 19 | may be chance |
| "go", fans 9 dB below, of 176 | 69 | 71 | may be chance |
| Near words obeyed: "kit close", "kit cote", "kit clope", of 53 | 52 | **8** | p < 0.001 |
| The same, fans 9 dB below, of 39 | 37 | **19** | p < 0.001 |

The moment of the noise that falls on each command counts: with another draw, a version before
missed 18 and 49 of 207 in the fans instead of 21 and 42 of 209, and libvosk 28 and 61.

False triggers with "kit", any voice, in 15.9 hours of public French speech cut into
fragments: 4 at 0.5, 1 at 0.6. libvosk makes 24 in the first 2.4 hours.

### What it does badly

- **Speech without a pause behind the user**: the speech never ends, so voicy takes it for a
  conversation. It is the largest failure left.
- **"kit clope" for "kit claude"**: 6 of 10 in the quiet. Two sounds apart, so not a neighbour.
- **"kit close" in noise**: 11 of 25, against 2 of 33 in the quiet. Only its last consonant
  tells it from "claude", and the fans cover it.
- **Someone else in the room** is nearer to the user's voice than strangers are. Hardly measured.
- **One user, one laptop, one headset**: nothing says it holds for another voice.

## The question

voicy listens all the time and decodes short French commands, "go firefox",
cut by a VAD into segments of 1 to 2 s. What matters, in order:

1. **Missed commands** (false negatives): a command said, nothing happens.
   The failure that would make voicy unusable.
2. **Wrong commands**: another app than the one asked for.
3. **False triggers** (false positives): an action on speech that wasn't a
   command, conversation, a game, a video.

More RAM and CPU are acceptable if they lower these errors. Latency must stay
under about 500 ms after the end of speech. Everything runs locally, on CPU.

## Sounds instead of words

A grammar only knows the model's words: "gchat" had to be
spelled "g tchat". voicy now runs Vosk small's acoustic network itself, and
compares how well the sound fits each phrase's phones with how well it fits any
other sounds, chained as French words chain them.

The first version of it, before it listened for neighbouring words, on the recordings of ten
days: 294 commands, with ordinary speech between them, and 4.8 hours without any. The media are
[MediaSpeech](https://www.openslr.org/108)'s, as they are, then cut every 0.5 to 1.8 s.

| | libvosk + grammar | Sounds |
|---|---|---|
| "kit" commands failed, of 32 | 0 | 1 |
| "go" commands failed, of 189 labelled by a script | 22 | 25 |
| "go" commands failed, of 73 labelled by libvosk | 5 | 8 |
| False triggers in 4.8 h of ours, "kit", "go" | 10, 19 | **1, 9** |
| False triggers in 9.8 h of French media, "kit", "go" | 6, 14 | **0, 0** |
| False triggers in 4,800 fragments of it, "kit", "go" | 24, 48 | **0, 3** |
| End of speech to action, median | 30 ms | **7 ms** |
| CPU while it hears speech, of one core | 12.9 % | **2.2 %** |
| RAM | 150 MB | **38 MB** |
| New words | no | **yes** |

The limits of that version were chosen on these recordings. Chosen on half of the days,
others did no better on the other half. On 33 scripted "go" commands that no choice was made on,
libvosk misses 3, the sounds 2, and neither takes one for another. On 96 scripted "kit",
recorded once all was chosen, libvosk fails 4 and the sounds 7: 3 of these were "gchat",
said in ways voicy didn't know. Once told, it fails 4, but these takes prove nothing more.

So in the quiet, the sounds hear commands about as well as libvosk, not better: of the 189,
8 fail with libvosk only, and 11 with the sounds only. They fire less by mistake, sooner, for less.
[In noise](#how-well), they hear better.

What we learnt:

- **Tune the ear on commands only.** The network hears better once it knows the
  voice and the microphone (its i-vector). Tuned on any speech, it
  drifts to the last voice heard, a video's say: 63 "go" failed of 262, not 34.
  Commands replayed in a row hide it: put other speech between them.
- **Don't ask for a silence first.** 12 of the 294 commands come less than 500 ms after
  another sound, often a first try that failed: voicy dropped them. Neither column
  does for the commands; libvosk's false triggers are with it, so fewer than without.
- **Allow 3 s, not 2.** A noise behind the user lengthens the speech: 4 fewer "go" are
  missed. More than 3 s saves no other.
- **Look where voicy doesn't record.** It keeps no speech too long, nor, before, too close
  to other: only a corpus of continuous speech could show that both are safe.
- **Know how names are said: from the user's voice, not from a list.** "gchat" is "ʒetʃat",
  but also "ʒeʃat" or "ʒetʃɛt": each way left out is a command missed. voicy had a list, of 30
  names: any other was heard worse, and nobody could tell why. Without it, of the "kit"
  commands at `min_confidence` 0.6, 14 of 381 are missed in the quiet, as before, and 29 of
  294 with fans 14 dB below, not 24. Of the "go", 38 of 173, not 30: Vosk reads "github" as
  "ʒityb", and "dev" as "dəv".
- **Choose a spelling by its confidence, not by the takes it hears.** `voicy command add`
  listens to 3 takes. "kit dev", in letters, hears all 3 at 0.74 or more, then misses 2 of 4: "kit
  /dɛv/" is at 0.96. So it keeps the spelling whose worst take is the surest, with the letters. Of
  14 new names, taught 5 times from 3 of their 7 takes and judged on the others, the letters miss
  28 of 280 in the quiet and 67 with the fans, the spelling that hears the most takes 6 and 44,
  this one 2 and 31. All the spellings together miss 1 and 17, but they are 3 or 4 a command, and
  some are scraps: "kit /k/" obeys "ne me quitte pas". 5 takes, or checking them in a made-up
  noise, do no better.
- **Leave the letters alone when they are sure.** Sounds bring a command closer to another: with
  "kit /klɔd/" beside "kit claude", which gains nothing, "kit code" misses 13 of 42, not 5. So
  `voicy command add` adds none when the letters hear each take well enough to obey at once, at
  0.9, or when no sounds hear them better.
- **Listen for the words nobody asked for.** "kit close" opened Claude: one sound apart.
  voicy now also listens for the French words one sound away from the last of a one or
  two-word command, and doesn't obey when one fits better, by 2 nats. Of 16 "kit close" said
  on purpose, libvosk obeys 16, voicy none; of 24 "kit claude" and "kit code" said along,
  neither misses any. It costs 1 "kit" of 120, and 8 "go" of 150, all of them labelled by
  libvosk alone. "kit cote" still passes for "kit code" (4 of 4), and "kit clope" for "kit
  claude" (2 of 4). With voices 15 dB below, 2 "kit close" of 16 pass; 10 dB below, 5.
  At 4 nats, 3 pass in the quiet. A limit on each sound, or a higher `min_confidence`, does
  less, and costs more commands.
  Words rarer than one in a million don't count: "classed" stopped "kit claude". Without
  them, 12 commands of 705 are saved, none is lost, and one more trap of 131 is obeyed.
- **Wait for the last sound.** voicy answers before the user stops, and "kit clo" was enough
  for "kit claude", right after another command. It now waits while a word that only differs
  at its end fits as well, within 1 nat. Of 35 "kit close", each said 18 times after a command,
  36 open Claude instead of 49, nearly all of them 3 takes heard as "claude" to their end; "kit
  cote" no longer passes for "kit code" in the quiet. It costs 12 ms on average, and maybe 3
  commands of 920. From 1.5 nats on, it costs more commands and stops nothing else. Counting
  the words that differ at their start only makes "kit code" slower.
- **Hear twice.** When unsure at the end of a speech, tune to this very speech, and
  decode it again: of first commands, half as many are missed. In loud noise, take the steady
  part of it away first. Doing so all the time is worse: far voices get clearer, and voicy
  believes the user still speaks.
- **Don't tune the limits on one prefix.** Six of them, for each word and for the phrase, were
  mostly chosen on "go". Two do as well: 2 nats per sound, and 8 for the first word. "kit"
  commands missed: 9 of 294, not 11; phrases without a prefix, obeyed by mistake in 2 hours of
  public speech: 14, not 40. Without the limit on the first word, 81 of 240 commands said
  without their "kit" are obeyed; with it, none. By synthetic voices,
  long first words such as "jarvis" or "copilote" do as well: 60 commands missed of 198, not
  58. The cost, by them too: 14 of 131 phrases said without one of their words are obeyed,
  not 10.
- **Try noise that never stops.** voicy ended speech at a lower threshold than the one it
  starts at. That helps when the noise starts 2.5 s before the command, as in our bench: 42
  missed of 207, not 51. But live, the fans never stop, and passed for speech without an end.
  With one threshold, speech ends after 400 ms of silence, not 304, or a command is cut in
  two when a noise starts: 24 missed of 210, not 19. With both, and the limits above, 106
  commands of 200 are heard right in fans that never stop, 6 dB below the voice, not 93.

Tried, and dropped:

- **Matching by example** (DTW on the network's layers, from 3 to 5 takes of each
  command): 84 "go" failed alone. Added to the sounds, no gain that holds.
- **Kroko** (a streaming French Zipformer), with sherpa-onnx's keyword spotter: as
  good on "go", worse on "kit" and on made-up words, for 150 MB more.
- **BranchShine-CR** (102 MB) and **ZIPA** (71 MB), two recent French models: alone, they
  miss more. As a second opinion, they refuse too many commands in noise.
- **[TinyASR](https://github.com/dkaraush/tinyasr)** (32 MB, French and German), kept to the phrases
  and their homophones: for about as many mistakes, 19 "kit" failed of 207 in the quiet, not 5, and
  113 with fans 9 dB below, not 63. Its own bias towards the phrases hears more, but then obeys
  every "kit close".
- **[FUTO's kiloVAD](https://huggingface.co/futo-org/asr4all-l)** (2,537 parameters), instead of
  earshot: 62 "kit" failed of 210 with fans 9 dB below, not 45, and 151 with speech without a pause,
  not 169. A stricter earshot does the same: 65 and 143, at 0.7. So the threshold makes the
  difference, not the model.

## English

vosk-model-small-en-us-0.15 (41 MB, Apache 2.0), with the limits of French. 109 speakers of the
[VCTK corpus](https://datashare.ed.ac.uk/handle/10283/3443), each with sentences they read as commands.
Any voice obeyed; the confidence and the fans as above.

| | libvosk | voicy |
|---|---|---|
| Sentences of 2 or 3 words failed, of 1430 | **21** | 47 |
| The same, fans 14 dB below | **74** | 110 |
| The same, fans 9 dB below | **138** | 212 |
| Last two words of a sentence failed, of 1395 | 326 | **193** |
| Other sentences obeyed, of 4360: as recorded, 14 dB, 9 dB | 1, 8, 38 | **0, 0, 2** |

- **Phrases of small words fail most**: "or is he", 15 of 129.
- **Hardly measured: a laptop's microphone.** Played by its speaker, in the quiet: 11 of 12 commands
  obeyed, 0 of 8 other sentences.
- **Not measured**: a prefix, names of apps, the user's own voice.

## Whose voice

voicy used to compare voices with Vosk's x-vector. It now runs
[ReDimNet2](https://github.com/PalabraAI/redimnet2) B0 (March 2026, MIT, 6 MB), in Rust too.
The user's voice was learnt from `voicy learn`, two days before; the strangers are 664
short speeches of the radio, as this microphone would hear them.

| The user refused, for 1 % of strangers obeyed | In the quiet | With fans, 14 dB | 9 dB |
|---|---|---|---|
| Vosk's x-vector | 52 % | 90 % | 93 % |
| CAM++ (29 MB) | 1 % | 8 % | 24 % |
| **ReDimNet2 B0** | **1 %** | **5 %** | **6 %** |
| ReDimNet2 B2 (16 MB) | 1 % | 9 % | 18 % |
| ReDimNet2 B3 (19 MB) | 1 % | 6 % | 28 % |

- **Give it speech only.** The silences sound alike, whoever speaks: with them, 24 % of
  strangers pass, not 2 %. `voicy learn` leaves them out too.
- **Try the phrase, then all the speech.** The phrase alone is too short in noise: of 880
  commands, 25 refused. All the speech alone fails when others talk behind. One, then
  the other: 8 refused, and 4 % of strangers obeyed, at a limit of 0.4.
- **Compare with the voice learnt on this microphone only.** With those of the headset
  too, twice as many strangers pass on the laptop's. Alone, at 0.43: 0.75 % of strangers,
  and still 2 "kit" refused of 438.
- **Hardly measured: someone else in the room.** At 0.4, voicy obeyed one of their six commands.

## When to look again

- A new French or English Vosk model, small or with a dynamic graph (`Gr.fst`,
  `HCLr.fst`): bench it against ours first. voicy reads the network itself: one built
  otherwise takes code.
- A general model that takes a forced language and is measured on short
  clips, or that supports phrase lists natively.
- A model that tells voices apart when they speak at once: for speech behind the user.

## The first bench: ten engines

What made us pick Vosk's small French model, earlier in December 2026, when voicy still gave
it the config's phrases as a grammar. **History: voicy no longer decides this way**, but the choice of
the network comes from here. Short answer: restricted to the phrases, that small model beats every
general-purpose one.

### The test set

- **71 commands**: 36 from real use, labelled by ear, and 35 recorded to a
  script (each command 5 times, near, far, quiet).
- **481 segments without a command**: conversation, a video game played
  next to the laptop's microphone, names said without the prefix
  ("claude", "copilote"), and 8 scripted decoys ("ferme firefox", "allez go").
- Labelling: a segment was played to a human when any engine took it for a
  command or heard it start with "go", plus one in ten of the others at
  random. The rest, 383 segments, counted as no command. The listener never
  saw the transcripts, so that no engine could sway the labels.
- Machine: Intel Core Ultra 9 275HX laptop, 4 threads for every engine.

The recordings and labels stay out of the repository, in `data/` (ignored).

### Results

Each engine with its best matching rule (below). RAM is the peak resident
memory, including about 100 MB of Python for the in-process engines.

| Engine | Missed | Wrong | False | Latency p50 / p95 | RAM |
|---|---|---|---|---|---|
| Vosk small-fr-0.22 + grammar, min confidence 0.5 | **5/71 (7.0 %)** | 2 | 1/481 | 22 / 75 ms | 151 MB |
| Vosk small-fr-0.22 + grammar, min confidence 0.6 | 8/71 (11.3 %) | 1 | 1/481 | 22 / 75 ms | 151 MB |
| Vosk fr-0.22-lgraph + grammar, 0.6 | 4/71 (5.6 %) | 1 | 4/481 | 115 / 369 ms | 384 MB |
| GigaAM-Multilingual-v2, French forced | 14/71 (19.7 %) | 0 | 0/481 | 66 / 165 ms | 1.2 GB |
| Cohere Transcribe 2.0 (2B), French forced | 20/71 (28.2 %) | 1 | 2/481 | 299 / 1035 ms | 2.6 GB |
| Parakeet TDT 0.6B v3 | 28/71 (39.4 %) | 0 | 0/481 | 43 / 91 ms | 1.3 GB |
| fluid-speech-pro | 29/71 (40.8 %) | 0 | 2/481 | 236 / 405 ms | 1.0 GB |
| Cohere Transcribe 2.0 Nano | 32/71 (45.1 %) | 0 | 1/481 | 80 / 271 ms | 0.8 GB |
| parakeet-ultra | 39/71 (54.9 %) | 0 | 0/481 | 58 / 130 ms | 1.3 GB |
| Whisper large-v3 French distil (dec16, q5) | 22–39 % (418 segments) | – | 0 | 7.3 s | 1.4 GB |

How each engine decides:

- **Vosk** as voicy does: a grammar of the config's phrases plus `[unk]`, an
  exact phrase in the result, and every word's confidence at least
  `min_confidence`.
- **The others** transcribe freely; the transcript counts as "go NAME" when
  its sounds are close enough. Both are lowercased, accents and spaces
  dropped, French and English spellings of a sound folded together (au, eau
  → o; c, qu → k; ch, tch → sh…), and the edit distance divided by the length
  must stay under 0.3 or 0.4. The transcript must start with the sound of the
  prefix: a name alone is no command. An exact match alone does much worse
  (Parakeet v3: 62 % missed).

With 71 commands, an error rate has a wide margin: 5/71 is 3 to 15 % (95 %
Wilson interval). One or two commands of difference between two engines mean
nothing; ten do.

### Conclusions

- **A grammar beats a better ear.** On a one-second command, a general model
  writes real words where the user said an app's name: "Google" for "go
  code", "Goûtez-le" for "go github", "Beaucoup changent là-bas" for "go
  terminal". A grammar makes the decoder choose among the commands only. The
  best general model, GigaAM, misses three times as many commands as Vosk's
  small model.
- **Dictation accuracy doesn't predict command accuracy.** On published
  French benchmarks, Parakeet or Cohere 2B make 3 to 5 times fewer errors
  than Vosk small (5 % word error rate against 24 %). Here, they miss 4 to 6
  times more commands.
- **Short clips break language detection.** Parakeet, parakeet-ultra and
  fluid-speech-pro can't be told the language, and guess English or even
  Japanese on one second of audio ("Go for your hugs" for "go firefox").
  Only GigaAM and Cohere take a forced language (Cohere: the system message
  `<|verbatim|><|fr|>`).
- **The bigger Vosk model isn't worth it.** fr-0.22-lgraph misses one command
  fewer than small (not significant) but fires four times as often by
  mistake, for 2.5 times the RAM.
- **The cheap levers are settings.** `min_confidence` from 0.6 to 0.5: 8
  missed commands down to 5, no more false triggers (at 0.4: 4 missed, 2
  false). Most remaining errors came from one command, whose name "code"
  sounds like "claude": renamed "dev", the confusion is gone.
- **Whisper is out on CPU**: it always encodes a 30 s window, 7 s per
  command even for "Non.".

### Choosing a command's name

A name was tested by putting it in the grammar in place of the command's
own, and replaying every segment without a command; then by recording it 5
times. Results for the IntelliJ command:

| Name | False triggers (of 481) | Missed (of 5) | Notes |
|---|---|---|---|
| code | 0 | 0 | heard "go claude" twice in real use |
| intelligent, intel idée | 0 | 0 | confidence 1.00 on every take |
| atelier | 0 | 1 | |
| bug, lab, job, bloc, ours | 0 | – | one syllable |
| **dev** (chosen), zen, geek, boss, pic, rhum | 1 | – | "dev" fired on "go deux" |
| jet, truc | 2 | – | |
| j, ide | 4 | – | "ide" also took another command's place |
| idea | 6 | – | |
| web | 6 | – | |

A name far from the others' sounds matters more than its length: "code" and
"claude" differ by one sound.

### Hypotheses tested and dropped

- **A bigger Vosk model.** fr-0.22 (1.4 GB) and LinTO's fr-0.6 have a static
  graph (`HCLG.fst`): libvosk logs "Runtime graphs are not supported by this
  model" and decodes freely over 443,000 words, ignoring the grammar without
  failing. Only `vosk-model-fr-0.22-lgraph` (119 MB, not listed on the models
  page, but on the server) keeps the grammar with the big acoustic model. See
  above: no gain.
- **General models with fuzzy matching**: Parakeet v3, parakeet-ultra,
  fluid-speech-pro, GigaAM-Multilingual-v2, Cohere 2.0 2B and Nano, Whisper.
  See above.
- **GigaAM in closed mode** (not built): score each of the config's phrases
  with the model's transducer, as Vosk's grammar does, and reject speech that
  a free transcript explains better. The only lead that might beat Vosk and
  lift the vocabulary limit ("go intellij" with any spelling). Dropped as too
  heavy: custom decoding code, 1.2 GB of RAM, and more recordings needed to
  show a gain over 5 missed commands in 71.
- **Retraining Vosk.** The small model ships without its phonetic tree: no
  retraining, unless Alpha Cephei sends its compile package on request. Adapting the acoustic model to one speaker
  could help (the only published measure, in English: command errors from
  85 % to 7 %), but takes hundreds of labelled commands and a Kaldi
  toolchain. Not needed while the error rate stays low.
- **Picovoice Rhino**: its free tier closed on 30 June 2026, and each change
  of commands goes through its cloud.

### Pitfalls of libvosk and the others

- A model folder with `HCLG.fst` silently turns the grammar off (above).
- Vosk's grammar is a bigram language model built from the phrases, not a
  strict list: it can output "go go claude" or "go" alone. voicy's exact
  match on the result is needed.
- `[unk]` is the noise phone, not a garbage model: speech outside the
  commands is often forced onto a command, with a high confidence.
- Write the grammar's JSON with its accents as they are: `é` escapes
  make Vosk drop the word ("idée"). serde_json, as voicy uses it, is fine;
  Python's `json.dumps` needs `ensure_ascii=False`.
- `pw-record` takes about half a second to open the microphone: a prompted
  recording must say "speak" only after it started, or the first word is
  cut. Check the takes: silence at both ends.
- A free-text matcher must require the whole phrase, "go" included, or every "claude" said in
  conversation fires.
- Homebrew's llama.cpp 1.1.1 can't load Cohere 2.0 (`cohere_asr_v2`); its
  source after 4 December 2026 can. sherpa-onnx 2.0.4 loads the Nano export
  but outputs nothing.

### How to bench engines again

The harness took a few hours; rewrite it along these lines.

1. **Segments.** Set `record_dir` in the config: voicy saves each segment it
   decodes. Add commands recorded to a script, prompted in a random order,
   so that their label is known.
2. **Decode** every segment with each engine, one engine at a time, 4
   threads, timing each segment, and the engine's peak RSS. Vosk through
   libvosk with the grammar, as voicy; the others through:
   - sherpa-onnx (Python wheel): the k2-fsa releases
     `sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8` and
     `sherpa-onnx-nemo-parakeet-tdt-0.6b-ultra-int8`, `model_type=nemo_transducer`;
   - onnx-asr: `FluidVoice-Labs/fluid-speech-pro-onnx` and
     `gigaam-multilingual-v2-rnnt` with `language="fr"`, both int8;
   - llama-server built from llama.cpp's source: `ggml-org/cohere-transcribe-2.0-GGUF`
     and `-nano-GGUF`, Q8_0 with their mmproj, French forced by the system
     message;
   - whisper-server: `bofenghuang/whisper-large-v3-french-distil-dec16`,
     `ggml-model-q5_0.bin`, `-l fr`.
3. **Label** by ear only the segments some engine took for a command or
   heard start with a phrase's first word, plus a random tenth of the others, without
   showing the transcripts.
4. **Score** per engine: missed, wrong and false, latency p50 and p95, RAM;
   sweep the matching threshold or `min_confidence`.

### The landscape, December 2026

From the survey, before the bench; French word error rates on dictation,
from the [Open ASR Leaderboard](https://huggingface.co/spaces/hf-audio/open_asr_leaderboard)
v1.19.0 (average of FLEURS, Common Voice, MLS) unless noted.

| Model | French WER | Size | Licence |
|---|---|---|---|
| Vosk small-fr-0.22 (2022) | 23.95 (Common Voice, vendor) | 41 MB | Apache 2.0 |
| Vosk fr-0.22 (2022) | 14.72 (Common Voice, vendor) | 1.4 GB | Apache 2.0 |
| Cohere Transcribe 2.0 (2B) | 3.30 | 2B | Apache 2.0 |
| GigaAM-Multilingual-v2 | 4.74 | 776M | MIT |
| Cohere Transcribe 2.0 Nano | 4.94 | 450M | Apache 2.0 |
| parakeet-ultra | 5.01 | 0.6B | CC-BY-4.0 |
| fluid-speech-pro | 5.10 | 0.63B | CC-BY-4.0 |
| Parakeet TDT 0.6B v3 | 5.40 | 0.6B | CC-BY-4.0 |
| Whisper large-v3 French distil | 7.18 (Common Voice, vendor) | ~1B | MIT |

Ruled out without a bench: LLM-based models (Voxtral, Qwen3-ASR,
Nemotron-30B…), too slow on CPU; Kyutai stt-1b-en_fr, 16 % on FLEURS;
sherpa-onnx keyword spotting, no French model; openWakeWord, English only.
