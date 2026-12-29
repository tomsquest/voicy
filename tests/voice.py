#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# dependencies = ["piper-tts==1.9.2", "onnxruntime==1.32.0", "numpy"]
# ///
"""Says the sounds of the tests, with a synthetic voice, and has voicy learn it:
no user's voice is in this repository. Those of recordings/english come from a public
corpus. Only to run after a change of phrase: the others' sounds stay the same.

The voice is Piper's fr_FR-siwis-medium (https://huggingface.co/rhasspy/piper-voices),
made from the SIWIS French Speech Synthesis Database, by Honnet, Lazaridis, Garner and
Yamagishi (https://datashare.ed.ac.uk/handle/10283/2353, CC BY 4.0).
"""

import hashlib
import json
import os
import re
import subprocess
import urllib.request
import wave
import zlib
from pathlib import Path

import numpy as np

# Once imported, onnxruntime has already sent an event to its maker.
os.environ["ORT_DISABLE_TELEMETRY"] = "1"
import onnxruntime
from piper_tts import PiperVoice, SynthesisConfig

# Chosen among a few: some takes are too unlike what a test is about. Another one
# changes the print expected in src/voice/network.rs too.
SEED = 4
TESTS = Path(__file__).parent
TARGET = TESTS.parent / "target/voice"
VOICE = "fr_FR-siwis-medium.onnx"
REVISION = "97f2183611472245675bc257b5849a85ad0e853e"
URL = f"https://huggingface.co/rhasspy/piper-voices/resolve/{REVISION}/fr/fr_FR/siwis/medium/{VOICE}"
SHA256 = "b1d946fd68d0347155fa59bce0a018924abbef3c1561181db45ca463d83963ef"
RATE = 16_000
# It would say these as in English, or without their last sound.
SPELLED = {"firefox": "faillerfox", "gchat": "gé tchatte", "jarvis": "jarvisse"}
# How each phrase is said: its speed and its loudness, of 1.
WAYS = {"normal": (1.0, 0.2), "soft": (0.85, 0.06), "fast": (1.25, 0.2)}


def download():
    """The voice, once: 63 MB."""
    TARGET.mkdir(parents=True, exist_ok=True)
    model = TARGET / VOICE
    for path, url in ((model, URL), (Path(f"{model}.json"), f"{URL}.json")):
        if not path.exists():
            part = Path(f"{path}.part")
            urllib.request.urlretrieve(url, part)
            part.rename(path)
    if hashlib.sha256(model.read_bytes()).hexdigest() != SHA256:
        raise SystemExit(f"{model} isn't the voice expected: delete it, then try again")
    return model


def say(text, speed=1.0, loudness=0.2, take=""):
    """`text` between two silences of 0.3 s, over the faint noise of a room."""
    seed = zlib.crc32(f"{SEED} {take} {text} {speed}".encode()) >> 1
    # Only a voice loaded after it follows the seed.
    onnxruntime.set_seed(seed)
    piper = PiperVoice.load(MODEL)
    for word, spelled in SPELLED.items():
        text = re.sub(word, spelled, text, flags=re.IGNORECASE)
    config = SynthesisConfig(length_scale=1 / speed)
    said = np.concatenate([part.audio_float_array for part in piper.synthesize(text, config)])
    length = len(said) * RATE // piper.config.sample_rate
    said = np.fft.irfft(np.fft.rfft(said)[: length // 2 + 1], length)
    said = np.pad(said * loudness * 32767 / np.abs(said).max(), int(0.3 * RATE))
    return said + np.random.default_rng(seed).normal(0, 20, len(said))


def write_all(folder, sounds):
    """These replace those there."""
    folder.mkdir(parents=True, exist_ok=True)
    for old in folder.glob("*.wav"):
        old.unlink()
    for name, sound in sounds.items():
        with wave.open(str(folder / f"{name}.wav"), "wb") as file:
            file.setparams((1, 2, RATE, 0, "NONE", ""))
            file.writeframes(np.clip(np.round(sound), -32768, 32767).astype("<i2").tobytes())


def slug(phrase):
    return phrase.replace(" ", "-")


def phrases():
    config = (TESTS / "e2e/config.jsonc").read_text(encoding="utf-8")
    triggers = re.findall(r'"trigger": (\[.*?\])', config, re.DOTALL)
    return [phrase for trigger in triggers for phrase in json.loads(trigger)]


MODEL = download()
lines, story = (TESTS / "e2e/talk.txt").read_text(encoding="utf-8").strip().split("\n\n")
lines = lines.splitlines()

write_all(
    TESTS / "e2e/recordings",
    {
        f"{way}_said_{slug(phrase)}": say(phrase, *how)
        for way, how in WAYS.items()
        for phrase in phrases()
    }
    | {"normal_talk": np.concatenate([say(text) for text in (*lines, " ".join(story.split()))])},
)
write_all(
    TESTS / "recordings",
    {slug(text): say(text) for text in ("go claude", "go code", "go firefox", "go terminal", "zizi")}
    | {"quoi": say("c'est quoi, ça, dis donc ?")},
)
# Other takes than those the tests hear, as when a user has voicy learn theirs.
write_all(
    TARGET / "to_learn",
    {f"{i:02}": say(text, take="to learn") for i, text in enumerate(phrases() + lines)},
)
subprocess.run(
    ["cargo", "test", "--quiet", "--bin", "voicy", "learns_the_voice_of_the_tests", "--", "--ignored"],
    cwd=TESTS.parent,
    check=True,
)
