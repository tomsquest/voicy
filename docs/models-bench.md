# Speech models for voicy: the bench

December 2026. Which local speech engine hears voicy's commands best? We
compared ten candidates on real recordings, after a survey of the French
models of the day. Short answer: Vosk's small French model, restricted to the
config's phrases, beats every general-purpose model. The settings and the
names of the commands matter more than the model.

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

## The test set

- **71 commands**: 36 from real use, labelled by ear, and 35 recorded to a
  script (each command 5 times, near, far, quiet).
- **481 segments without a command**: conversation, a child playing a video
  game next to the laptop's microphone, names said without the prefix
  ("claude", "copilote"), and 8 scripted decoys ("ferme firefox", "allez go").
- Labelling: a segment was played to a human when any engine took it for a
  command or heard it start with "go", plus one in ten of the others at
  random. The rest, 383 segments, counted as no command. The listener never
  saw the transcripts, so that no engine could sway the labels.
- Machine: Intel Core Ultra 9 275HX laptop, 4 threads for every engine.

The recordings and labels stay out of the repository, in `data/` (ignored).

## Results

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

## Conclusions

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

## Choosing a command's name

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

## Hypotheses tested and dropped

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
- **Retraining or adapting Vosk.** The small model ships without its lexicon
  or phonetic tree: no new word, no retraining, unless Alpha Cephei sends its
  compile package on request. Adapting the acoustic model to one speaker
  could help (the only published measure, in English: command errors from
  85 % to 7 %), but takes hundreds of labelled commands and a Kaldi
  toolchain. Not needed while the error rate stays low.
- **Picovoice Rhino**: its free tier closed on 30 June 2026, and each change
  of commands goes through its cloud.

## Pitfalls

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

## How to bench again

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

## When to look again

- A new French Vosk model, small or with a dynamic graph (`Gr.fst`,
  `HCLr.fst`): bench it against small-fr-0.22 first, it is a one-line change.
- A general model that takes a forced language and is measured on short
  clips, or that supports phrase lists natively.
- Missed commands back above a few percent in daily use: then GigaAM in
  closed mode, or adapting the acoustic model, with more recordings.

## The landscape, December 2026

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
