"""voicy: listen all the time, print what NeuDecide would do with each short utterance."""

import argparse
import queue
import sys
import time
import wave
from datetime import datetime
from pathlib import Path

import numpy as np

from .segmenter import CHUNK_SAMPLES, SAMPLE_RATE, Segmenter


def parse_args(argv):
    p = argparse.ArgumentParser(prog="voicy", description=__doc__)
    p.add_argument("files", nargs="*", type=Path, help="WAV files to run instead of the microphone")
    p.add_argument("--engine", choices=["neudecide", "vosk"], default="neudecide",
                   help="NeuDecide (English, tool calls) or Vosk (French, fixed phrases)")
    p.add_argument("--schema", choices=["per-app", "enum"], default="per-app",
                   help="NeuDecide: one tool per app (default), or one tool with the app as an enum")
    p.add_argument("--min-speech", type=float, default=0.2, help="shorter speech is ignored (s)")
    p.add_argument("--max-speech", type=float, default=2.0, help="longer speech is ignored (s)")
    p.add_argument("--min-gap", type=float, default=0.5,
                   help="speech this soon after the previous segment is ignored (s)")
    p.add_argument("--no-filter", action="store_true", help="send every segment to the model")
    p.add_argument("--min-confidence", type=float, default=0.6)
    p.add_argument("--end-silence", type=float, default=0.4, help="silence that ends a segment (s)")
    p.add_argument("--threads", type=int, default=2, help="onnxruntime threads for NeuDecide")
    p.add_argument("--device", help="input device, name or index (see: python -m sounddevice)")
    p.add_argument("--save", type=Path, metavar="DIR", help="save each segment as a WAV file")
    return p.parse_args(argv)


def log(message):
    print(f"{datetime.now():%H:%M:%S}  {message}", flush=True)


def rejection(segment, args):
    """Why the isolated-word filter drops this segment, or None."""
    if args.no_filter:
        return None
    if segment.speech_seconds < args.min_speech:
        return f"too short (< {args.min_speech}s)"
    if segment.speech_seconds > args.max_speech:
        return f"too long (> {args.max_speech}s)"
    if segment.gap_before < args.min_gap:
        return f"follows other speech ({segment.gap_before:.1f}s gap < {args.min_gap}s)"
    return None


def save(segment, directory):
    directory.mkdir(parents=True, exist_ok=True)
    path = directory / f"{datetime.now():%Y%m%d-%H%M%S-%f}.wav"
    pcm = (np.clip(segment.audio, -1, 1) * 32767).astype(np.int16)
    with wave.open(str(path), "wb") as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(SAMPLE_RATE)
        w.writeframes(pcm.tobytes())
    return path


class Stats:
    def __init__(self):
        self.wall, self.cpu = time.perf_counter(), time.process_time()
        self.segments = self.model_calls = self.actions = 0
        self.model_seconds = 0.0

    def report(self, live):
        wall = time.perf_counter() - self.wall
        cpu = time.process_time() - self.cpu
        # From files, audio goes faster than real time: CPU per second means nothing.
        usage = (
            f"{wall:.0f}s listened, CPU {cpu:.1f}s = {100 * cpu / max(wall, 1e-9):.1f}% of one core | "
            if live
            else ""
        )
        log(
            f"{usage}{self.segments} segments, {self.model_calls} model calls "
            f"({1000 * self.model_seconds / max(self.model_calls, 1):.0f} ms avg), "
            f"{self.actions} actions"
        )


def handle(segment, decider, args, stats):
    stats.segments += 1
    head = f"{segment.speech_seconds:4.2f}s speech"
    if args.save:
        head += f" [{save(segment, args.save).name}]"
    reason = rejection(segment, args)
    if reason:
        log(f"{head}  -> ignored: {reason}")
        return
    decision = decider.decide(segment.audio)
    stats.model_calls += 1
    stats.model_seconds += decision.seconds
    timing = f"conf {decision.confidence:.2f}, {1000 * decision.seconds:.0f} ms"
    if decision.heard:
        timing = f'heard "{decision.heard}", {timing}'
    calls = [c for c in decision.calls if c["name"] != "noAction"]
    if not calls:
        log(f"{head}  -> no action ({timing})")
        return
    shown = ", ".join(
        c["name"] + (f"({c['arguments']})" if c.get("arguments") else "") for c in calls
    )
    if decision.confidence < args.min_confidence:
        log(f"{head}  -> {shown}?  ignored: low confidence ({timing})")
        return
    stats.actions += 1
    log(f"{head}  -> ACTION {shown}  ({timing})")


def chunks_from_files(paths):
    from neudecide.audio import prepare_audio

    silence = np.zeros(SAMPLE_RATE, dtype=np.float32)
    for path in paths:
        log(f"file {path}")
        audio = np.concatenate([silence, prepare_audio(str(path), None, SAMPLE_RATE), silence])
        for i in range(0, len(audio) - CHUNK_SAMPLES + 1, CHUNK_SAMPLES):
            yield audio[i : i + CHUNK_SAMPLES]


def chunks_from_microphone(device):
    import sounddevice as sd

    chunks = queue.Queue()

    def callback(indata, frames, time_info, status):
        if status:
            print(f"audio: {status}", file=sys.stderr)
        chunks.put(indata[:, 0].copy())

    with sd.InputStream(
        samplerate=SAMPLE_RATE,
        channels=1,
        dtype="float32",
        blocksize=CHUNK_SAMPLES,
        device=int(device) if device and device.isdigit() else device,
        callback=callback,
    ) as stream:
        log(f"listening on {sd.query_devices(stream.device)['name']} (Ctrl+C to stop)")
        while True:
            yield chunks.get()


def main(argv=None):
    args = parse_args(sys.argv[1:] if argv is None else argv)

    from .vad import SileroVad

    started = time.perf_counter()
    if args.engine == "vosk":
        from .vosk_decider import VoskDecider

        decider = VoskDecider()
        what = f"{len(decider.phrases)} phrases"
    else:
        from .decider import Decider, enum_tools, per_app_tools

        tools = per_app_tools() if args.schema == "per-app" else enum_tools()
        decider = Decider(tools, threads=args.threads)
        what = "tools: " + ", ".join(t["name"] for t in tools)
    vad = SileroVad()
    log(f"{args.engine} loaded in {time.perf_counter() - started:.1f}s; {what}")

    segmenter = Segmenter(end_silence=args.end_silence)
    stats = Stats()
    chunks = chunks_from_files(args.files) if args.files else chunks_from_microphone(args.device)
    try:
        for chunk in chunks:
            segment = segmenter.push(chunk, vad(chunk))
            if segment:
                handle(segment, decider, args, stats)
    except KeyboardInterrupt:
        print()
    stats.report(live=not args.files)
