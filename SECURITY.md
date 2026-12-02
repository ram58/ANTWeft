# Security

## Reporting a problem

Please report security problems privately through GitHub's "Report a vulnerability" (Security
advisories) on the repository, not in a public issue. Say what you found, how to reproduce it, and
what it affects. You'll get an answer, and a fix will be released before details are made public.

## What Antweft does that matters for security

- **It compiles and runs your code.** `antweft run` builds the native files in the folder and runs
  your Python program with them. Only run it on code you trust, as with `cargo run` or `python`.
- **Downloads, only after you agree** (or `--yes`):
  - zig 0.17.1 (for C, and always on Windows) and wasmtime 51.0.0 (for `--wasm`), installed with
    pip in hash-checking mode against the sha256 of every published wheel, so pip refuses any other
    file;
  - Rust crates and Go modules: cargo fetches `wit-bindgen` for Wasm builds, and the dependencies
    your files name (a `cargo` block, an `antweft: require` line, a crate folder's `Cargo.toml`, a
    module folder's `go.mod`). Without any, builds run offline.
- **Reproducible dependencies:** `antweft.lock` pins the versions resolved, and `--locked` fails
  rather than resolve anything new. `antweft sbom` lists every component with hashes (CycloneDX 1.5).
- **Nothing is uploaded.** `antweft bug-report` writes a local file for you to read and attach yourself.
- **Generated code stays in `.antweft/`** in your project, with its own `.gitignore`.
- **Native code runs inside your Python process,** and memory safety is your native code's
  responsibility. Antweft's boundary rules:
  - it never hands native code a live Python object;
  - writable buffers are copied when the GIL can't protect them;
  - panics become Python exceptions;
  - callbacks are reference-counted, so a stale one is never called after it's freed.
- **Packages** made by `antweft package` contain native binaries built on your machine. Treat them
  like any wheel with compiled code.

## How Antweft's own generated code is checked

- **Fuzzing under AddressSanitizer:** every fixture's functions get valid and hostile values (wrong
  types, out-of-range integers, NaN, lone surrogates, wrong-length arrays, union misuse,
  callbacks that raise) with the generated C built with ASan (`tests/gate/fuzz/run_all.sh`; a CI
  job). Result on 2 Dec 2026: 101,200 cases, no crash, no sanitizer report.
- **Leaks on every path:** `tests/gate/fuzz/leakcheck.py` repeats each call 2,000 times, errors
  included, and fails if Python's allocated blocks grow. Result: 2.6 million calls, no leak. A
  planted leak is caught.
- **Memory gates:** one million calls with flat memory, and a stress test on free-threaded Python.
- **Dependencies:** Antweft's own crates are checked against OSV's advisory database (none on
  2 Dec 2026), and all their licences are MIT, Apache-2.0, Unlicense or Zlib.
- **`--sanitize address`** lets you run your own C under ASan the same way.

