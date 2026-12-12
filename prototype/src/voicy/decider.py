"""NeuDecide, with the app-switching tools and a confidence score."""

import time
from dataclasses import dataclass

import numpy as np
from llguidance.numpy import apply_token_bitmask_inplace
from neudecide import NeuDecide
from neudecide.grammar import ConstrainedSelector
from neudecide.model import parse_calls

# Spoken names of the apps to switch to. The first one names the tool.
APPS = {
    "Claude": "the Claude desktop app, Anthropic's AI assistant",
    "Copilot": "the GitHub Copilot app",
    "IntelliJ": 'IntelliJ IDEA, the code editor, also called "Code"',
    "Firefox": "the Firefox web browser",
    "Terminal": 'the Ghostty terminal, also called "Ghostty"',
}

NO_ACTION = {
    "name": "noAction",
    "description": "The speech is not a request to switch app: conversation, noise, anything else.",
    "parameters": {"type": "object", "properties": {}},
}


def per_app_tools():
    """One tool per app, with no arguments: NeuDecide is better at picking a
    tool than at filling arguments."""
    tools = [
        {
            "name": f"switchTo{name}",
            "description": f"Switch to {description}.",
            "parameters": {"type": "object", "properties": {}},
        }
        for name, description in APPS.items()
    ]
    return tools + [NO_ACTION]


def enum_tools():
    """A single tool, the app as an enum argument. The grammar doesn't enforce
    enums: the model can still write another name."""
    focus = {
        "name": "focusApp",
        "description": "Switch to an app: "
        + "; ".join(f"{name} is {description}" for name, description in APPS.items())
        + ".",
        "parameters": {
            "type": "object",
            "properties": {"app": {"type": "string", "enum": list(APPS)}},
            "required": ["app"],
        },
    }
    return [focus, NO_ACTION]


class ScoringSelector(ConstrainedSelector):
    """The same constrained greedy decoding, recording the probability of each
    token picked among several allowed ones."""

    def __init__(self, base):
        super().__init__(base.matcher, base.tool_call_id, base.eos_id)
        self.choices = []  # (probability of the picked token, number of allowed tokens)

    def select(self, logits):
        if not self.started:
            self.started = True
            return self.tool_call_id
        if self.matcher.is_accepting():
            return self.eos_id
        logits = np.array(logits, dtype=np.float32).reshape(1, -1)
        mask = np.frombuffer(self.matcher.compute_bitmask(), dtype=np.int32)
        apply_token_bitmask_inplace(logits, mask)
        logits = logits[0]
        token = int(np.argmax(logits))
        allowed = np.isfinite(logits)
        if allowed.sum() > 1:
            exp = np.exp(logits[allowed] - logits[token])
            self.choices.append((float(1.0 / exp.sum()), int(allowed.sum())))
        if not self.matcher.consume_token(token):
            return self.eos_id
        return token


@dataclass
class Decision:
    calls: list
    confidence: float  # lowest probability among the model's choices; 1.0 if it had none
    seconds: float
    heard: str = ""  # what a speech recognizer heard, for engines that transcribe


class Decider:
    def __init__(self, tools, threads=2):
        self.tools = tools
        self.model = NeuDecide.from_pretrained(threads=threads)

    def decide(self, audio):
        started = time.perf_counter()
        selector = ScoringSelector(self.model.selector(self.tools))
        ids = self.model.generate_ids(audio, self.tools, sample_rate=16_000, selector=selector)
        calls = parse_calls(self.model.decode(ids))
        confidence = min((p for p, _ in selector.choices), default=1.0)
        return Decision(calls, confidence, time.perf_counter() - started)
