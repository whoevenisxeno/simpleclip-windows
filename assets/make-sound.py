"""Writes assets/sounds/stack.wav, SimpleClip's own sound for a saved clip.

Three notes for the three frames of the logo: two quiet ones behind, then the
bright front one landing with a short click. Run from the repository root.
"""
import math
import random
import struct
import wave

RATE = 44100
LENGTH = 0.75
# start (s), pitch (Hz), loudness, ring (s), position from left (0) to right (1)
NOTES = [
    (0.000, 587.33, 0.30, 0.060, 0.34),
    (0.070, 880.00, 0.48, 0.085, 0.50),
    (0.140, 1318.51, 1.00, 0.170, 0.62),
]
# partial, loudness, how much faster it dies
PARTIALS = [(1.0, 1.0, 1.0), (2.0, 0.22, 1.8), (2.76, 0.12, 3.0), (5.40, 0.05, 5.0)]


def render():
    n = int(RATE * LENGTH)
    left, right = [0.0] * n, [0.0] * n

    def add(i, value, pan):
        left[i] += value * math.cos(pan * math.pi / 2)
        right[i] += value * math.sin(pan * math.pi / 2)

    for start, pitch, level, ring, pan in NOTES:
        first = int(start * RATE)
        for i in range(first, n):
            t = (i - first) / RATE
            attack = min(1.0, t / 0.003)
            value = sum(
                a * math.exp(-t * speed / ring) * math.sin(2 * math.pi * pitch * h * t)
                for h, a, speed in PARTIALS
            )
            add(i, value * level * attack, pan)
    # The click as the front frame lands: a few milliseconds of bright noise.
    noise = random.Random(7)
    first = int(NOTES[-1][0] * RATE)
    last = 0.0
    for k in range(int(0.012 * RATE)):
        x = noise.uniform(-1, 1)
        add(first + k, (x - last) * 0.28 * math.exp(-k / (0.0025 * RATE)), NOTES[-1][4])
        last = x
    peak = max(max(map(abs, left)), max(map(abs, right)))
    gain = 0.42 / peak
    fade = int(0.08 * RATE)
    frames = bytearray()
    for i in range(n):
        g = gain * min(1.0, (n - 1 - i) / fade)
        frames += struct.pack("<hh", int(left[i] * g * 32767), int(right[i] * g * 32767))
    return bytes(frames)


with wave.open("assets/sounds/stack.wav", "wb") as w:
    w.setnchannels(2)
    w.setsampwidth(2)
    w.setframerate(RATE)
    w.writeframes(render())
