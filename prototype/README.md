# voicy prototype (Python)

Say an app name, switch to it. A prototype: it listens all the time and prints
what [NeuDecide](https://github.com/neuphonic/neudecide) would do with each
short utterance. It doesn't switch anything yet.

```
microphone -> Silero VAD -> segments -> isolated-word filter -> NeuDecide -> printed decision
```

- **Silero VAD** (ONNX, one thread) tells speech from silence, 32 ms at a time.
- **Isolated-word filter**: only speech of 0.2 to 2 s, after at least 0.5 s of
  silence, reaches the model. This replaces a wake word.
- **NeuDecide** gets one tool per app (`switchToClaude`, ...) plus `noAction`,
  and returns a call. The confidence is the lowest probability among the
  tokens it chose (computed by voicy; NeuDecide has none).

## Setup

The model is gated on Hugging Face: accept its conditions at
https://huggingface.co/neuphonic/neudecide, then log in once:

```bash
uv run hf auth login
```

## Run

```bash
uv run voicy                      # microphone, Ctrl+C prints CPU and counts
uv run voicy a.wav b.wav          # files, through the same pipeline
uv run voicy --save segments/     # keep each segment as a WAV, for a test set
uv run voicy --engine vosk        # Vosk (French model) limited to "go claude", "go code"... (src/voicy/vosk_decider.py)
uv run voicy --schema enum        # one focusApp(app) tool instead of one per app
uv run voicy --no-filter          # send every segment to the model
uv run voicy --help
```

Run from this folder. Apps and their descriptions are in `src/voicy/decider.py` (`APPS`).
