# Changelog

## 0.1.3 (5 December 2026)

### Arrays
- **Rust callbacks return arrays and write into them:** `impl Fn(..) -> Array1<f32>` takes what Python returns
  (checked like an array argument); `impl Fn(ArrayViewMut2<f32>)` gets a copy, and what Python leaves in it goes back.
- **Arrays in Wasm (Rust):** functions and methods taking `ArrayView*` and returning `Array*`, and records with
  fixed-size array fields, work under `--wasm`. A function writing into an array is left out with why.

### Sanitizers
- **`--sanitize address` on Windows**, with clang for MSVC (Visual Studio's or LLVM's): Python runs in a launcher
  built with AddressSanitizer, so a heap overflow in C or C++ is reported with its file and line, as on Linux and
  macOS. `undefined` and Go files are refused there with why.
- **The build's import check loads sanitized modules with the sanitizer's runtime** (before, on Linux, it passed
  without loading them).

## 0.1.2 (4 December 2026)

### Crate folders and eject
- **Rust crate folders are in the shared native core:** their `#[no_mangle] pub extern "C"` functions, from any
  file under `src/`, are callable from C and Go, as a single file's are, and eject builds them.
- **Rust crate folders build for Wasm** (`antweft run --wasm`).
- **`eject --bazel` builds the `@antweft.export` library** with Python's headers from rules_python (the version that
  ejected the project), and the C and C++ files calling it link it. Before, they were left to setup.py.

### Async
- **Rust async methods and static functions are awaitable**, like async functions.
- **Go functions and methods taking a `context.Context` first are awaitable and cancellable:** Python doesn't pass
  the context, and cancelling the asyncio task cancels it.

### Arrays
- **Go methods take arrays** named in `antweft: array`, as functions do (Rust, C and C++ methods already did).
- **A GPU tensor is refused with its device named**, instead of a NumPy error.
- **Arrays in records:** a fixed-size array field of two or more dimensions (`float m[4][4]`, `[[f32; 4]; 4]`,
  `[4][4]float32`) is a NumPy array of that shape, and such a record compares by value. One-dimensional ones are
  lists of that length, now in Rust and Go too (C's already were).
- **Arrays in callbacks:** a Rust callback taking an `ndarray` view gets a NumPy copy; a C callback's
  `const T *p, size_t n` pair is a list. A callback returning or writing into an array is refused by `check` with
  why, instead of failing the build.

### C++ reach
- **A C++ header's ordinary functions cross**, global or in namespaces (`geo::mean` is `geo.mean`), through
  generated `extern "C"` wrappers. Before, they were read as C and failed to link. Overloads: the first crosses,
  `check` lists the others.
- **Outputs:** a non-const `T&` of a number or `bool` comes back after the result (`dx, dy = s.delta()`); a `void`
  function's one `std::string&`, vector, list of strings or map output is its result. C gets the same for
  `double *out_mean`-style parameters.
- **Classes as parameters and results:** `const Point&`, `Point&` and `Point*` take an object of another class in
  the header; a `Point` result is a new object.
- **Constructors take lists of strings and maps.**
- **Function templates** cross per instance: `// antweft: instantiate clamp<int64_t> as clamp_i`.

### C and C++ libraries of many files
- **A folder with `include/` and C or C++ sources is one module** named after the folder: its API is every header
  under `include/` (functions and C++ classes), and every source (not tests, examples, benchmarks) compiles with
  `include/` on the path into one library. `antweft check` shows it as a library; eject builds it with setup.py,
  CMake and Bazel, and `--wasm` builds it with zig.
- **`[c.modules.<name>]` in antweft.toml** makes a library in any layout one module: `sources` and `api` globs, and
  `include-dirs`.

### System libraries for C and C++
- **`[c]` in `antweft.toml`** names what C and C++ files need from the machine: `pkg-config` packages, `include-dirs`,
  `library-dirs`, `libraries`, `defines`, `cflags`, `ldflags`. A file can add its own with
  `// antweft: pkg-config zlib` and `// antweft: link z`. Library folders become rpaths; a package pkg-config can't
  find is an error naming what to install. Eject keeps them (setup.py, CMake `pkg_check_modules`, Bazel options);
  Wasm refuses them with a message.

### Installing and sharing
- **`antweft-runtime` is on PyPI.** The small `import antweft` package is its own project; the `antweft` wheel
  depends on it instead of carrying a copy, so Antweft and wheels made by `antweft package` install side by side
  and uninstalling one leaves the others working. A wheel you publish to PyPI now installs with plain
  `pip install` (no `--find-links`).
- **Antweft uses the virtual environment it's installed in** when none is active: `venv/bin/antweft run main.py`
  finds `venv`'s packages (not for pipx or `uv tool` environments).
- **Links on PyPI work:** the release points the README's relative links at GitHub.

## 0.1.1 (3 December 2026)

### NumPy arrays and wheels for every platform
- **NumPy arrays** cross without copying, in every language: Rust `ndarray` views and arrays and `&mut [T]`;
  C, C++ and Go name arrays and their sizes in `// antweft: array img[h][w][3], mut out[h][w], return[n]`.
  Sizes come from the shapes (Python doesn't pass them) and are checked across arrays. Results are NumPy arrays that
  own the native memory. Parameters also take DLPack objects (PyTorch tensors on the CPU) and nested lists.
- **`antweft package --abi3`**: one wheel for every CPython from 3.11 (the stable ABI).
- **manylinux**: Linux wheels are built against glibc 2.17 (`manylinux_2_17`), and their tag comes from what the
  built files need (musllinux on Alpine).
- **`antweft package --ci`** writes a GitHub Actions workflow building the wheels on Linux, macOS and Windows.
- **examples/08-ml-pipeline**: C++ image pre-processing, Rust tokenising and Go non-maximum suppression around a
  model, 13-25x faster than the NumPy or Python versions.

### New since the last notes
- **Async Rust**: a `pub async fn` is awaitable from Python (it runs on a worker thread with the GIL released);
  a crate naming Tokio gets a Tokio runtime. The stubs show `async def`.
- **C++ inheritance**: a class carries the public methods of its public base classes; virtual calls reach the
  derived class.
- **C++ class templates**: `// antweft: instantiate Stack<int64_t> as IntStack, Stack<double> as FloatStack`.
- **C++ maps and string lists**: `std::map`, `std::unordered_map` and `std::vector<std::string>` cross as `dict` and
  `list[str]`, in and out of methods and static functions.
- **C++ classes in Wasm**: they become component resources, matching the native build.
- **Go in Wasm**: a Go file (Go 1.24 or newer) is built by Go itself as a WASI module; numbers, bools and strings
  cross, and a panic raises `antweft.GoPanic`. No TinyGo needed.
- C functions taking or returning number lists now cross into Wasm too.

### C++ and Rust, deeper
- **C++ classes** take and return `std::string`, `std::string_view` and `std::vector` of numbers, `const T&` of
  numbers, have static member functions, and map `==`, `!=`, `<`, `<=`, `>`, `>=`, `+`, `-`, `*`, `/` to Python's
  operators.
- **Rust**: generic functions cross with `// antweft: instantiate <i64>, <f64>`; `impl Iterator` results come back
  as lists; a `pub trait`'s methods join the class that implements it.
- **C calls Rust**: a C file can call a Rust file's `extern "C"` functions (built after Rust; cycles are refused).

### Python called from native code
- `@antweft.export` takes and returns `bytes`, `list[int]` and `list[float]`, and an `async def` runs to completion.

### Wasm
- Rust classes (as component resources), callbacks, and C++ files' `extern "C"` functions run in `--wasm` builds.

### Ecosystem
- `examples/`: seven runnable projects, checked in CI. A guide site (MkDocs) and published benchmarks.
- `eject --bazel` output is built with Bazel in CI. Release wheels for musllinux and Windows arm64.

## 0.1.0

The first release, on PyPI as `antweft`: wheels for Linux (manylinux, x86_64 and aarch64), macOS (arm64 and
x86_64) and Windows (x86_64), and the sdist, built by the release workflow from a `v0.1.0` tag, with Sigstore
attestations, and published by PyPI trusted publishing.

### Project settings and packages
- **`antweft.toml`**: the Python, C compiler, zig, Go, Windows toolchain, C++ standard, files to leave out, and a
  GIL choice or `skip` per function. Environment variables win over it; mistakes name their line.
- **Python packages**: a script's PEP 723 metadata, or `pyproject.toml` dependencies, installed with uv (pip
  without it) into `.antweft/venv`, which runs the program. Recorded in `antweft.lock` and the SBOM.

### Calling across languages
- **`@antweft.export`**: Rust, C and Go call Python functions by name (numbers, bool, strings), from any thread.
- **C++ classes** are Python classes (public constructor and C-typed methods), each object deleted once; C++
  exceptions stop at the boundary. C++ headers needn't guard their C++ for C.
- **Rust statics** exist once in a file that is both a Python module and a C-ABI library.
- **Go module folders**: a type's constructor and methods may be in any of its files.

### Leaving and other targets
- **`antweft eject`** handles the shared native core (CMake builds its C and C++ libraries); `--cmake` and
  `--bazel` write those build files.
- **Wasm** builds take C files (numbers, bool and strings).

### Fixed
- Windows: C-only projects' libraries exported nothing (msvc); C++ builds with zig's MinGW target; the ejected
  extensions build with MSVC; a C file calling another links on Windows.
- A declared function nothing defines is named on every linker, with `@antweft.export` as one way out.

### Licence
- Antweft is now © 2026 RCT under the **PolyForm Noncommercial License 1.0.0**: free for personal and noncommercial
  use; commercial use needs a licence from RCT (`COMMERCIAL-LICENSE.md`). Earlier versions were MIT OR Apache-2.0
  and keep those terms.

### C++, output arrays, UBSan
- **C++ files** with an `extern "C"` API: compiled as C++20 into the shared core and callable from Python, C,
  Rust and Go. C++ classes are skipped with how to expose them. C stand-ins let C++ headers be read as C.
- **Output arrays:** `T *out_..., size_t ..._cap` come back as lists trimmed to the returned count.
- Go `*C.float` (any C number) with a length is a list.
- `--sanitize undefined` (UBSan), alone or with `address`.
- `antweft package` writes a CycloneDX SBOM next to the wheel.
- **Fixed:** a callback after output parameters was read from the wrong argument.

### Lockfile, SBOM, eject, sanitizers and more
- **`antweft.lock`** pins the crates and Go modules your files name, and records the toolchains; `--locked`
  (or `ANTWEFT_LOCKED=1`) builds exactly that or fails.
- **`antweft sbom`**: a CycloneDX 1.5 bill of materials (sources, built modules, crates, Go modules, toolchains).
- **`antweft eject`**: a standard setuptools package that builds the same modules without Antweft.
- **`--sanitize address`**: C files and all generated C glue under AddressSanitizer (Linux, macOS).
- **Folders with their own `Cargo.toml` or `go.mod`** are modules, built from those manifests.
- **C files can call each other's functions** (one shared library each, one copy of their globals).
- **C unions** cross from Python; **fixed-size array fields** in C structs are lists; a trailing
  `char *out, size_t cap` is returned as `str`.
- A folder holding `.antweft-skip` isn't scanned (vendored or generated code).
- Callbacks on the calling thread take the GIL faster.
- **Fixes found on the way:**
  - Go builds no longer fail in a repository git can't read.
  - Windows DLLs export every C function and keep the import name they were linked with.
  - rustup without a toolchain is reported as such.
- **Quality gates:**
  - converter fuzzing under ASan: 101,200 cases, 0 failures;
  - reference and buffer leak checks on every path, including errors: 2.6 million calls, 0 leaks;
  - dependency advisories (OSV) and licences checked.

### Dependencies named in the file
- **Rust:** a ```` ```cargo ```` block in a file's opening doc comment gives its `[dependencies]` (crates.io,
  git, or a `path` relative to the file), for native and Wasm builds. Projects with no dependencies still
  build offline.
- **Go:** `// antweft: require <module> <version>` lines above `package` go into the generated `go.mod`. An
  unrequired import builds with the newest version, and a warning prints the line that pins it.
- Mistakes (bad TOML, other tables, conflicting Go versions, unknown crates or versions, no network) name the
  file and line and say what to do.

### The Wasm target
- `antweft run --wasm` / `antweft build --wasm`: each Rust file builds as a Wasm component, and
  Python gets a module with the same API as the native one. The gate example prints the same output both ways.
- wasmtime is downloaded into Antweft's cache after asking, hash-checked against PyPI.
- Not yet: C and Go files, classes, callbacks, dicts and sets (left out with reasons).

### The shared native core
- **Shared native core:** Rust and Go call the project's C files. Every language links one shared
  library per C file, so C's globals exist once. Rust's `#[no_mangle] pub extern "C"` functions
  become a C-ABI library. `antweft.library(name)` finds a library for `ctypes`.
- **cgo:** files with `import "C"` build, including headers next to them. Their errors are reported
  against your files, never as Antweft's bug. Go `//export` functions written with cgo types are
  called through their C signatures.
- **Rust:** `// antweft: edition = "2021"` chooses a file's edition, and the error suggests it.
  `(*const T, usize)` pairs are `bytes` or lists. C type names (`c_uint`, ...) are understood.
- **Plain C callbacks** (no `void *` context, or Rust's `extern "C" fn`) take a Python callable or `None`.
  - **Kept:** a callback the C code stores in a global stays alive until it's replaced or cleared.
  - **GIL:** projects with a kept callback release the GIL in every call, so a kept callback can't deadlock.

### Build and ship
- Rust, C and Go build in parallel, and every language's errors are shown.
- Each language skips unchanged work, and Rust skips cargo entirely.
- A warm rerun takes about 20 ms on macOS and 7 ms on Linux.
- `antweft package` writes a wheel that installs with no compilers, built for a baseline CPU.
  - On macOS it targets the Python's oldest macOS, and the tag is read from the binaries.
  - The runtime is its own wheel, and each project's Go library has its own name, so wheels install
    side by side.
- macOS uses Apple's clang by default, with zig as the fallback.
- Doc comments become docstrings and go into the stubs.

### Both ways: callbacks
- Callbacks from Rust, C and Go into Python, also from threads native code starts. A callback's
  exception reaches the caller unchanged.
- Free-threaded Python (3.14t): the GIL stays off. Writable buffers get a private copy whenever the
  GIL can't protect them.

### Go, and objects
- Go files, merged into one Go runtime; classes in Rust, C and Go; dicts and sets.
- A one-hour stress test runs Python, Rust, C and Go together.

### Rich types
- Lists, records, options, enums, `Result` errors and zero-copy numeric buffers.
- `.pyi` stubs, and `antweft build`.

### First call
- `antweft run main.py` calls Rust and C with no configuration.
- Compiler errors point at your own file.
- `antweft check`, `doctor`, `clean` and `bug-report`.

### Fixed along the way (selected)
- Every build deleted the Go library, so any change rebuilt all Go code.
- A `bytearray` passed with a callback could change during the call.
- A kept C callback fired from a C thread during a GIL-holding call deadlocked.
