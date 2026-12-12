"""Cut a stream of audio chunks into speech segments, using per-chunk speech probabilities."""

from collections import deque
from dataclasses import dataclass

import numpy as np

SAMPLE_RATE = 16_000
CHUNK_SAMPLES = 512  # what Silero expects: 32 ms at 16 kHz
CHUNK_SECONDS = CHUNK_SAMPLES / SAMPLE_RATE


@dataclass
class Segment:
    audio: np.ndarray  # float32 mono 16 kHz, with pre-roll and trailing silence
    start: float  # seconds since the stream started, first speech chunk
    speech_seconds: float  # first to last speech chunk
    gap_before: float  # silence since the previous segment ended (inf for the first one)


class Segmenter:
    """Hysteresis on the speech probability: a segment starts when it reaches
    `start_threshold` and ends after `end_silence` seconds below `end_threshold`."""

    def __init__(
        self,
        start_threshold=0.5,
        end_threshold=0.35,
        end_silence=0.4,
        preroll=0.3,  # 0.2 s lost the start of "passe sur ..."
        max_seconds=30.0,
    ):
        self.start_threshold = start_threshold
        self.end_threshold = end_threshold
        self.end_silence_chunks = max(1, round(end_silence / CHUNK_SECONDS))
        self.preroll = deque(maxlen=max(1, round(preroll / CHUNK_SECONDS)))
        self.max_chunks = round(max_seconds / CHUNK_SECONDS)
        self.chunk_index = 0
        self.chunks = None  # the current segment's chunks, None outside speech
        self.last_end = float("-inf")

    def push(self, chunk, speech_prob):
        """Feed one chunk; return a Segment when one just ended, else None."""
        now = self.chunk_index * CHUNK_SECONDS
        self.chunk_index += 1

        if self.chunks is None:
            self.preroll.append(chunk)
            if speech_prob >= self.start_threshold:
                self.chunks = list(self.preroll)
                self.speech_start = now
                self.last_speech = now
                self.silent_chunks = 0
                self.preroll.clear()
            return None

        self.chunks.append(chunk)
        if speech_prob >= self.end_threshold:
            self.silent_chunks = 0
            self.last_speech = now
        else:
            self.silent_chunks += 1
        if self.silent_chunks >= self.end_silence_chunks or len(self.chunks) >= self.max_chunks:
            return self._close()
        return None

    def _close(self):
        end = self.last_speech + CHUNK_SECONDS
        segment = Segment(
            audio=np.concatenate(self.chunks),
            start=self.speech_start,
            speech_seconds=end - self.speech_start,
            gap_before=self.speech_start - self.last_end,
        )
        self.last_end = end
        self.chunks = None
        return segment
