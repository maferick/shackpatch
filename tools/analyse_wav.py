"""Checks that a WAV recorded by `shackpatch recv` holds one clean, unbroken tone.

usage: python analyse_wav.py FILE [HZ]        (needs numpy)
"""
import sys
import wave

import numpy as np

path, hz = sys.argv[1], float(sys.argv[2]) if len(sys.argv) > 2 else 1000.0
with wave.open(path) as w:
    rate = w.getframerate()
    x = np.frombuffer(w.readframes(w.getnframes()), "<i2") / 32768.0
print(f"file: {len(x) / rate:.2f} s at {rate} Hz")

loud = np.flatnonzero(np.abs(x) > 0.01)
if len(loud) == 0:
    sys.exit("no audio in file")
first, last = loud[0], loud[-1]
print(f"tone from {first / rate:.3f} s to {last / rate:.3f} s ({(last - first) / rate:.2f} s)")
# Ignore 20 ms at each edge: the filter filling up and the fade-out.
y = x[first + rate // 50 : last - rate // 50]

# Phase against an ideal tone, one value per 100 ms block (whole number of cycles).
block = rate // 10
n = np.arange(len(y) // block * block)
mix = (y[: len(n)] * np.exp(-2j * np.pi * hz * n / rate)).reshape(-1, block).mean(axis=1)
phase = np.unwrap(np.angle(mix))
slope, _ = np.polyfit(np.arange(len(phase)) * block / rate, phase, 1)
inst = np.diff(phase) / (2 * np.pi) * rate / block
print(f"frequency: {hz + slope / (2 * np.pi):.5f} Hz overall, "
      f"100 ms readings {hz + inst.min():.4f} to {hz + inst.max():.4f} Hz")
amp = 2 * np.abs(mix)
print(f"amplitude: {amp.min():.5f} to {amp.max():.5f}")

# A pure tone satisfies x[n+1] + x[n-1] = 2 cos(w) x[n]; any click or gap breaks that.
err = np.abs(y[2:] + y[:-2] - 2 * np.cos(2 * np.pi * hz / rate) * y[1:-1])
bad = np.flatnonzero(err > 0.001)
groups = 0 if len(bad) == 0 else 1 + int(np.sum(np.diff(bad) > rate // 100))
print(f"discontinuities: {groups} (largest deviation {err.max():.6f}, 16-bit rounding explains up to 0.00012)")

# Noise plus distortion: what is left after removing the best-fit tone from each 100 ms block.
noise = []
t = np.arange(block)
local = hz + np.append(inst, inst[-1])  # the drift correction moves the tone very slightly
for b, f in zip(y[: len(n)].reshape(-1, block), local):
    basis = np.stack([np.sin(2 * np.pi * f * t / rate), np.cos(2 * np.pi * f * t / rate)], axis=1)
    coef, *_ = np.linalg.lstsq(basis, b, rcond=None)
    noise.append(np.sqrt(np.mean((b - basis @ coef) ** 2)))
noise = np.array(noise)
print(f"noise+distortion: {20 * np.log10(noise.mean() * np.sqrt(2) / amp.mean()):.1f} dB average, "
      f"{20 * np.log10(noise.max() * np.sqrt(2) / amp.mean()):.1f} dB worst 100 ms, relative to the tone")
