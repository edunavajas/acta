"""Genera el sonido de la reunión simulada con voces sintéticas libres (Piper).

Uso: python voces.py <carpeta de las voces> <carpeta de salida>
Deja `mic.wav` y `system.wav` (16 kHz, misma duración, sin solaparse) y
`esperado.json` con lo que dice cada pista.
"""
import json
import pathlib
import sys
import wave

import numpy as np
from piper import PiperVoice, SynthesisConfig

RATE = 16_000
voices_dir, out = map(pathlib.Path, sys.argv[1:3])
script = json.loads((pathlib.Path(__file__).parent / "guion.json").read_text("utf-8"))
loaded: dict[str, PiperVoice] = {}


def say(voice: str, text: str) -> np.ndarray:
    name, _, speaker = voice.partition(":")
    if name not in loaded:
        loaded[name] = PiperVoice.load(voices_dir / f"es_ES-{name}-medium.onnx")
    config = SynthesisConfig(speaker_id=int(speaker) if speaker else None)
    chunks = list(loaded[name].synthesize(text, syn_config=config))
    audio = np.concatenate([c.audio_float_array for c in chunks])
    rate = chunks[0].sample_rate
    at = np.arange(int(len(audio) * RATE / rate)) * rate / RATE
    return np.interp(at, np.arange(len(audio)), audio) * 0.8


silence = np.zeros(int(RATE * 0.8))
tracks = {"mic": [np.zeros(RATE * 2)], "system": [np.zeros(RATE * 2)]}
expected = {"mic": [], "system": []}
for turn in script["turnos"]:
    audio = np.concatenate([say(turn["voz"], turn["texto"]), silence])
    for track, parts in tracks.items():
        parts.append(audio if track == turn["pista"] else np.zeros(len(audio)))
    expected[turn["pista"]].append(turn["texto"])

out.mkdir(parents=True, exist_ok=True)
seconds = 0.0
for track, parts in tracks.items():
    audio = np.concatenate(parts)
    seconds = len(audio) / RATE
    with wave.open(str(out / f"{track}.wav"), "wb") as f:
        f.setnchannels(1)
        f.setsampwidth(2)
        f.setframerate(RATE)
        f.writeframes((np.clip(audio, -1, 1) * 32767).astype("<i2").tobytes())
result = {
    "segundos": seconds,
    "titulo": script["titulo"],
    "voces": len({t["voz"] for t in script["turnos"] if t["pista"] == "system"}),
    **{track: " ".join(texts) for track, texts in expected.items()},
}
(out / "esperado.json").write_text(json.dumps(result, ensure_ascii=False, indent=2), "utf-8")
print(json.dumps(result, ensure_ascii=False, indent=2))
