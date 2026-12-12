"""Silero VAD v5 on onnxruntime, single-threaded.

models/silero_vad.onnx comes from https://github.com/snakers4/silero-vad (MIT).
Not pysilero-vad: its ggml build keeps worker threads spinning, ~50% of a core.
"""

from pathlib import Path

import numpy as np
import onnxruntime as ort

from .segmenter import CHUNK_SAMPLES, SAMPLE_RATE

MODEL = Path(__file__).parent / "models" / "silero_vad.onnx"
CONTEXT_SAMPLES = 64  # v5 sees the end of the previous chunk before each new one


class SileroVad:
    def __init__(self, model=MODEL):
        options = ort.SessionOptions()
        options.intra_op_num_threads = 1
        options.inter_op_num_threads = 1
        self.session = ort.InferenceSession(
            str(model), sess_options=options, providers=["CPUExecutionProvider"]
        )
        self.sr = np.asarray(SAMPLE_RATE, dtype=np.int64)
        self.reset()

    def reset(self):
        self.state = np.zeros((2, 1, 128), dtype=np.float32)
        self.context = np.zeros(CONTEXT_SAMPLES, dtype=np.float32)

    def __call__(self, chunk):
        """Probability of speech in one 512-sample float32 chunk."""
        if len(chunk) != CHUNK_SAMPLES:
            raise ValueError(f"expected {CHUNK_SAMPLES} samples, got {len(chunk)}")
        x = np.concatenate([self.context, chunk]).astype(np.float32)[None, :]
        out, self.state = self.session.run(None, {"input": x, "state": self.state, "sr": self.sr})
        self.context = x[0, -CONTEXT_SAMPLES:]
        return float(out[0, 0])
