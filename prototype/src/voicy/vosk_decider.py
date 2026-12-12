"""Vosk (French small model) restricted to a fixed list of phrases.

The recognizer can only answer one of the phrases, or [unk]. Words must be in
the model's vocabulary: app names it lacks are spelled with words it has.
"""

import json
import time
import urllib.request
import zipfile
from pathlib import Path

import numpy as np
from vosk import KaldiRecognizer, Model, SetLogLevel

from .decider import Decision

MODEL_NAME = "vosk-model-small-fr-0.22"
MODEL_URL = f"https://alphacephei.com/vosk/models/{MODEL_NAME}.zip"
CACHE = Path.home() / ".cache" / "voicy"

# How each app is said, in words the model knows ("copilote": it lacks "copilot").
NAMES = {
    "Claude": "claude",
    "Copilot": "copilote",
    "Firefox": "firefox",
    "Terminal": "terminal",
    "IntelliJ": "code",
}
# Required before every name: names alone fired on noise ("code", "zizi" -> "idea")
# and on French phrases ("sur claude" -> "copilote").
PREFIX = "go"


def phrases():
    """Every phrase the recognizer may answer, and the app it means."""
    return {f"{PREFIX} {name}": app for app, name in NAMES.items()}


def model_path():
    path = CACHE / MODEL_NAME
    if not path.exists():
        CACHE.mkdir(parents=True, exist_ok=True)
        archive = CACHE / f"{MODEL_NAME}.zip"
        print(f"downloading {MODEL_URL} ...", flush=True)
        urllib.request.urlretrieve(MODEL_URL, archive)
        with zipfile.ZipFile(archive) as z:
            z.extractall(CACHE)
        archive.unlink()
    return path


class VoskDecider:
    def __init__(self):
        SetLogLevel(-1)
        self.phrases = phrases()
        grammar = json.dumps([*self.phrases, "[unk]"], ensure_ascii=False)
        self.recognizer = KaldiRecognizer(Model(str(model_path())), 16_000, grammar)
        self.recognizer.SetWords(True)

    def decide(self, audio):
        started = time.perf_counter()
        pcm = (np.clip(audio, -1, 1) * 32767).astype(np.int16).tobytes()
        self.recognizer.AcceptWaveform(pcm)
        result = json.loads(self.recognizer.FinalResult())  # also resets the recognizer
        heard = result.get("text", "")
        confidence = min((w["conf"] for w in result.get("result", [])), default=0.0)
        # Only an exact phrase counts: "[unk] claude" is someone talking about Claude.
        app = self.phrases.get(heard)
        calls = [{"name": f"switchTo{app}", "arguments": {}}] if app else []
        return Decision(calls, confidence if app else 1.0, time.perf_counter() - started, heard)
