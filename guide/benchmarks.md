# Benchmarks

How fast a call through Antweft is, against the hand-written bindings people use: **PyO3** for Rust and
**cffi** (API mode, its fastest) for C. Each row calls the same native function both ways; lower is faster, and the
last column is Antweft's time over the other's (below 1 means Antweft is faster).

Measured on 3 Dec 2026 on an Apple M4 Pro, macOS, Python 3.13.5, Antweft 0.1.0, release build. Every CI run
repeats these on Linux (x86_64, arm64), macOS and Windows, and fails if any case is more than 2x slower (2.5x for
callbacks on Windows and for copying a writable buffer).

## Rust: Antweft against PyO3

| Case | PyO3 | Antweft | Antweft / PyO3 |
| --- | --- | --- | --- |
| tiny call: add(40, 2) | 30 ns | 27 ns | 0.93x |
| small bytes: sum 64 B | 36 ns | 35 ns | 0.97x |
| small str: count 12 chars | 30 ns | 28 ns | 0.94x |
| bytes: sum 1 MiB | 49.1 µs | 49.4 µs | 1.01x |
| str: count ~100k chars | 5126 ns | 4842 ns | 0.94x |
| list[int] in: sum 1,000 | 3229 ns | 1684 ns | 0.52x |
| list[float] out: 1,000 | 6477 ns | 6630 ns | 1.02x |
| buffer: total 1M f64, read-only view | 539.9 µs | 537.7 µs | 1.00x |
| buffer: total 1M f64, writable array (copy-then-release) | 545.6 µs | 644.7 µs | 1.18x |
| records out: 1,000 Points | 10.2 µs | 14.8 µs | 1.46x |
| record in: norm(Point) | 47 ns | 57 ns | 1.21x |
| object: add(1) (&mut self) | 51 ns | 56 ns | 1.11x |
| object: get() (&self) | 45 ns | 55 ns | 1.22x |
| object: Counter(5) | 60 ns | 72 ns | 1.20x |
| dict in: 1,000 str -> int | 31.2 µs | 35.2 µs | 1.13x |
| dict out: 1,000 str -> int | 83.8 µs | 115.9 µs | 1.38x |

Enums and options, against the same call with a plain `i64` (PyO3 has no IntEnum to compare with):

| Case | Antweft | over a plain call |
| --- | --- | --- |
| enum in and out | 32 ns | 1.30x |
| enum in as a plain int | 32 ns | 1.30x |
| Option<i64> in, a value | 32 ns | 1.27x |
| Option<i64> in, None | 29 ns | 1.16x |

- **Callbacks**, 1,000 calls into Python: PyO3 34.3 µs, Antweft 53.6 µs (1.56x).
- **Zero copy**: passing a 1M-element buffer costs no more than 1,000 elements, beyond what passing raw bytes
  costs (+1 ns).

## C: Antweft against cffi

| Case | cffi | Antweft | Antweft / cffi |
| --- | --- | --- | --- |
| tiny call: add(40, 2) | 63 ns | 31 ns | 0.50x |
| small bytes: sum 64 B | 163 ns | 64 ns | 0.39x |
| small str: count 12 chars | 104 ns | 32 ns | 0.31x |
| bytes: sum 1 MiB | 49.5 µs | 49.4 µs | 1.00x |
| str: count ~100k chars | 21.0 µs | 18.3 µs | 0.87x |
| list[int] in: sum 1,000 | 9312 ns | 1558 ns | 0.17x |
| records out: 1,000 Points | 199.8 µs | 14.6 µs | 0.07x |
| buffer: total 1M f64, read-only view | 539.1 µs | 535.8 µs | 0.99x |
| buffer: total 1M f64, writable array (copy-then-release) | 536.7 µs | 643.2 µs | 1.20x |

## Pre- and post-processing around a model

The kernels of [examples/08-ml-pipeline](https://github.com/ram58/ANTWeft/tree/main/examples/08-ml-pipeline) against
what people write without Antweft: NumPy for the image and the boxes, plain Python for the tokeniser. Each gives
the same result as its NumPy or Python version (checked before timing). NumPy arrays cross without copying.
Reproduce with `antweft run bench.py` in that folder.

Measured on 3 Dec 2026 on an Apple M4 Pro (12 CPUs), macOS, Python 3.13.5, NumPy 2.5.5.

| Kernel | Without Antweft | Time | Antweft | Speed-up |
| --- | --- | --- | --- | --- |
| resize + normalise a 1080p frame to 3x224x224 (C++) | NumPy | 3.86 ms | 213.5 µs | 18.1x |
| non-maximum suppression, 2000 boxes (Go) | NumPy | 146.58 ms | 5.90 ms | 24.8x |
| tokenise 10,000 captions to a 10000x16 array (Rust) | Python | 40.22 ms | 3.04 ms | 13.2x |

Four frames on four threads take 348.4 µs, against 215.2 µs for one: 2.5x the throughput of one thread, as the call
releases the GIL.

## Big inputs run in parallel

Calls on big inputs release the GIL, so other Python threads keep running. Each check measures how far a
pure-Python loop gets in another thread during the call, next to `hashlib.sha256` (which releases the GIL): on 12
CPUs, both reach about 2x of a call that keeps the GIL, for bytes, lists, writable arrays and read-only views.

## Run them yourself

```sh
pip install ./tests/bench/pyo3ext        # the PyO3 reference
pip install cffi setuptools              # the cffi reference
antweft run tests/bench/speed/bench.py   # Rust against PyO3
antweft run tests/bench/speed-c/bench.py # C against cffi
```
