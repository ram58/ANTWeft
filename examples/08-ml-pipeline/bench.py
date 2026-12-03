# /// script
# dependencies = ["numpy"]
# ///
"""The pipeline's kernels against what people write without Antweft: NumPy for the image and
the boxes, plain Python for the tokeniser. Run: antweft run bench.py (from this folder).
Prints a Markdown table: median of repeated runs; lower is faster."""
import os
import platform
import statistics
import sys
import threading
import time

import numpy as np

import boxes
import tokens
import vision
from reference import nms_numpy, preprocess_numpy


def best(f, repeat=15):
    times = []
    for _ in range(repeat):
        t = time.perf_counter()
        f()
        times.append(time.perf_counter() - t)
    return statistics.median(times)


def fmt(s):
    return f"{s * 1e3:.2f} ms" if s >= 1e-3 else f"{s * 1e6:.1f} µs"


def encode_python(texts, max_len):
    out = np.zeros((len(texts), max_len), dtype=np.int64)
    for r, text in enumerate(texts):
        row = [1]
        for word in text.split():
            if len(row) + 1 >= max_len:
                break
            h = 0xCBF29CE484222325
            for b in word.lower().encode():
                h = ((h ^ b) * 0x100000001B3) & 0xFFFFFFFFFFFFFFFF
            row.append(3 + h % 30000)
        row.append(2)
        out[r, : min(len(row), max_len)] = row[:max_len]
    return out


rng = np.random.default_rng(0)
frame = rng.integers(0, 256, size=(1080, 1920, 3), dtype=np.uint8)
n = 2000
c = rng.uniform(0, 1000, size=(n, 2)).astype(np.float32)
b = np.concatenate([c, c + rng.uniform(10, 80, size=(n, 2)).astype(np.float32)], axis=1)
s = rng.random(n, dtype=np.float32)
words = ["the", "a", "cat", "dog", "sat", "on", "mat", "red", "blue", "runs", "quickly", "over"]
texts = [" ".join(rng.choice(words, size=12)) for _ in range(10_000)]

assert np.allclose(vision.preprocess(frame, 224, 224), preprocess_numpy(frame, 224, 224), atol=1e-3)
assert boxes.NMS(b, s, 0.5) == nms_numpy(b, s, 0.5)
assert (tokens.encode(texts, 16) == encode_python(texts, 16)).all()

rows = [
    ("resize + normalise a 1080p frame to 3x224x224 (C++)", "NumPy",
     best(lambda: preprocess_numpy(frame, 224, 224)), best(lambda: vision.preprocess(frame, 224, 224))),
    (f"non-maximum suppression, {n} boxes (Go)", "NumPy",
     best(lambda: nms_numpy(b, s, 0.5), 5), best(lambda: boxes.NMS(b, s, 0.5))),
    ("tokenise 10,000 captions to a 10000x16 array (Rust)", "Python",
     best(lambda: encode_python(texts, 16), 5), best(lambda: tokens.encode(texts, 16))),
]

# Four threads at once: Antweft releases the GIL for big arrays, so they run in parallel.
def threads(f, k=4):
    ts = [threading.Thread(target=f) for _ in range(k)]
    t = time.perf_counter()
    for x in ts:
        x.start()
    for x in ts:
        x.join()
    return time.perf_counter() - t

one = best(lambda: vision.preprocess(frame, 224, 224))
four = statistics.median(threads(lambda: vision.preprocess(frame, 224, 224)) for _ in range(9))

print(f"Measured on {platform.machine()}, {platform.system()}, Python {platform.python_version()}, "
      f"NumPy {np.__version__}, {os.cpu_count()} CPUs.\n")
print("| Kernel | Without Antweft | Time | Antweft | Speed-up |")
print("| --- | --- | --- | --- | --- |")
for what, base, t_base, t_aw in rows:
    print(f"| {what} | {base} | {fmt(t_base)} | {fmt(t_aw)} | {t_base / t_aw:.1f}x |")
print(f"\nFour frames on four threads: {fmt(four)}, against {fmt(one)} for one "
      f"({4 * one / four:.1f}x the throughput of one thread).")
