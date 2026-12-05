# Antweft

**Put Python, Rust, C, C++ and Go files in one folder, run one command, and they call each other as if they were one
language.**

```
$ cat fast.rs
pub fn add(a: i64, b: i64) -> i64 { a + b }
$ cat main.py
import fast
print(fast.add(40, 2))
$ antweft run main.py
42
```

No bindings to write, no build files, no config. Antweft reads your function signatures, generates the glue, builds it,
and runs your program. Calls run as fast as hand-written PyO3 (Rust) and cffi (C) bindings.

**For ML pipelines:** NumPy arrays (and CPU tensors such as PyTorch's, through DLPack) cross into Rust, C, C++ and Go
without being copied, so the pre- and post-processing around a model can be a native kernel. The kernels in
[examples/08-ml-pipeline](examples/08-ml-pipeline), against the same step in NumPy or Python:

| Step | Language | Antweft | Baseline | Faster |
| --- | --- | ---: | ---: | ---: |
| resize + normalise a 1080p frame to 3x224x224 | C++ | 213.5 µs | 3.86 ms (NumPy) | 18.1x |
| non-maximum suppression, 2000 boxes | Go | 5.90 ms | 146.58 ms (NumPy) | 24.8x |
| tokenise 10,000 captions to a 10000x16 array | Rust | 3.04 ms | 40.22 ms (Python) | 13.2x |

Apple M4 Pro, Python 3.13, NumPy 2.5, one thread; [how it's measured](guide/benchmarks.md). Then `antweft package
--abi3` makes one wheel per platform for CPython 3.11 to 3.14, `manylinux_2_17` on Linux.

> **Status: `0.1.2`.** Free for personal and noncommercial use, for a **30-day commercial
> evaluation** at any company, and for companies with **fewer than 5 developers** using it. Other commercial use
> needs a licence from RCT ([details](COMMERCIAL-LICENSE.md)).
> - **Platforms:** Python calling Rust, C, C++ and Go works on macOS, Linux and Windows.
> - **Wheels:** `antweft package --abi3` builds wheels that work on every CPython from 3.11, and `--ci` writes the
>   GitHub workflow that builds them for Linux, macOS and Windows.
> - **Install:** `pip install antweft` (macOS, Linux and Windows; Python 3.11 or newer).
> - **Records:** what's verified, and how, is in [Documents](#documents).

**Contents:**
1. [What you need](#1-what-you-need)
2. [Install](#2-install)
3. [Use it](#3-use-it)
4. [Commands](#4-commands)
5. [What you can write](#5-what-you-can-write)
6. [Errors](#6-errors)
7. [First run, by platform](#7-first-run-by-platform)
8. [Where things go](#8-where-things-go)
9. [Using Antweft in CI and production](#9-using-antweft-in-ci-and-production)
10. [Settings](#10-settings)
11. [Known limits](#11-known-limits)

Then [Documents](#documents) · [For contributors](#for-contributors) · [License](#license)

## 1. What you need

| | macOS | Linux | Windows |
| --- | --- | --- | --- |
| Python 3.11 or newer, 64-bit | ✅ | ✅ Debian/Ubuntu also need `sudo apt install python3-venv python3-dev` | ✅ (from python.org, with "Add to PATH" ticked) |
| Rust, for `.rs` files | [rustup.rs](https://rustup.rs), then open a new terminal | [rustup.rs](https://rustup.rs), then open a new terminal | [rustup.rs](https://rustup.rs), then open a new terminal |
| A C compiler, for `.c` files (and the glue for every language) | Apple's: `xcode-select --install` | `sudo apt update && sudo apt install build-essential` (or your distro's `gcc`) | Not needed: Antweft downloads zig after asking |
| A C++ compiler, for `.cpp` files | Comes with Apple's tools | `build-essential` includes `g++` | zig, as above |
| Go 1.22 or newer, for `.go` files | [go.dev/dl](https://go.dev/dl) | [go.dev/dl](https://go.dev/dl) | [go.dev/dl](https://go.dev/dl) |

You only need the toolchains for the languages you use. Antweft uses **zig** as its C and C++ compiler when there's
no system one, and always on Windows. It asks before downloading it (about 100 MB, checked against its published
checksums, into Antweft's own cache folder, not your Python environment). `antweft doctor` checks all of this and
prints the exact fix for anything missing.

## 2. Install

Install it from PyPI, from a wheel file, or from source. A virtual environment keeps things tidy:

```sh
python3 -m venv .venv              # Windows: python -m venv .venv
source .venv/bin/activate          # Windows: .venv\Scripts\activate
```

**From PyPI:**

```sh
pip install antweft
```

**From a wheel file** (any OS):

```sh
pip install antweft-0.1.2-py3-none-<your-platform>.whl
```

**From source:**

```sh
git clone https://github.com/ram58/ANTWeft.git      # if the repository is private, ask for access
cd ANTWeft
pip install ./python                                # antweft-runtime, the small `import antweft` package
pip install maturin
maturin build --release                             # builds the wheel into target/wheels/
pip install --no-index --find-links target/wheels antweft   # works in every shell
```

> **Windows: building from source needs Microsoft's C++ tools.** Install
> [Build Tools for Visual Studio](https://visualstudio.microsoft.com/visual-cpp-build-tools/) with the
> **"Desktop development with C++"** workload first, or `maturin build` stops with `link.exe not found`. You don't
> need them to *use* Antweft, only to build Antweft itself, so a wheel file avoids them entirely.

Check that it worked:

```sh
antweft --version
antweft doctor
```

## 3. Use it

Put `.rs`, `.c`, `.cpp` and `.go` files next to your Python code. Each file becomes a module named after it:
`fast.rs` is `import fast`, `img.c` is `import img`, `geo.go` is `import geo`. Then:

```sh
antweft run main.py
```

- **Builds:** the first run builds everything (a few seconds; see [First run](#7-first-run-by-platform)). Later runs
  rebuild only what changed, and when nothing changed, start as fast as `python main.py`.
- **Arguments:** those after the file go to your program: `antweft run main.py --input data.csv`. Antweft's own
  options go before the file: `antweft run --yes main.py`.
- **See what Python will see:** `antweft check` lists every function with its Python signature, and everything
  skipped, with why.
- **Folders:** a folder with its own `Cargo.toml` or `go.mod` is one module, built from that manifest (see
  [Folders and dependencies](#folders-and-dependencies)).

## 4. Commands

| Command | What it does |
| --- | --- |
| `antweft run [--yes] [--wasm] main.py [args...]` | Builds what changed, then runs `main.py` with every native file importable. `--yes` downloads zig (or wasmtime) without asking, if it's needed. `--wasm` builds the Rust files as Wasm components instead; see [Running as Wasm](#running-as-wasm). |
| `antweft build [folder] [--yes] [--wasm]` | Builds what changed and writes type stubs, without running anything: `run` minus Python. |
| `antweft check [folder] [--json]` | Lists every function Python will see, with its signature, whether it releases the GIL, and every function skipped and why. Doesn't build anything. |
| `antweft doctor [folder] [--yes]` | Checks Python, Rust, Go and the C compiler, and prints the exact fix for anything missing. With `--yes` it also downloads zig and prepares it, so the first run is fast. |
| `antweft package [folder] [--out dir] [--yes]` | Makes `dist/<name>-<version>-<tags>.whl`, which anyone with the same Python version and platform can `pip install` with no Antweft and no compilers, plus `<wheel>.cdx.json`, its bill of materials. **`--abi3`**: one wheel for every CPython from 3.11 (`manylinux_2_17` on Linux, so PyPI takes it). **`--ci`**: writes `.github/workflows/wheels.yml`, which builds the wheels for Linux (x86_64, arm64), macOS and Windows. See [Sharing your project](#sharing-your-project). |
| `antweft sbom [folder] [--out file]` | Builds, then writes `sbom.cdx.json`, a CycloneDX 1.5 bill of materials. See [Lockfile and SBOM](#lockfile-and-sbom). |
| `antweft eject [folder] [--out dir]` | Writes a standard Python package (setup.py, Cargo workspace, Go module) that builds the same modules without Antweft. See [Leaving Antweft](#leaving-antweft-antweft-eject). |
| `antweft clean [folder]` | Deletes the hidden `.antweft/` build folder. The next run rebuilds everything. |
| `antweft bug-report [folder]` | Writes `antweft-bug-report.md` about an Antweft bug (versions, the last failure, the generated code) for you to read and attach to an issue. Nothing is uploaded. |

Two flags work with any command:

| Flag | What it does |
| --- | --- |
| `--locked` (or `ANTWEFT_LOCKED=1`) | Builds exactly what `antweft.lock` records, with the toolchains it records, or fails. For CI. |
| `--sanitize address`, `--sanitize undefined`, `--sanitize address,undefined` | Builds C, C++ and all the generated glue with AddressSanitizer and/or UndefinedBehaviorSanitizer, and runs with their runtime. See [Finding memory errors](#finding-memory-errors---sanitize). |

`antweft --help` and `antweft <command> --help` show the same, plus the [settings](#10-settings).

## 5. What you can write

### What each language exports

- **Rust:** every top-level `pub fn` in the file.
  - **Generic functions** cross with the types you list: `// antweft: instantiate <i64>, <f64>` above
    `pub fn largest<T: PartialOrd>(a: T, b: T) -> T` gives `largest_i64` and `largest_f64`. Use `<A, B>` for two
    type parameters.
  - **`impl Iterator<Item = T>`** results come back as a list.
  - **`pub async fn`** is awaitable: `await fast.fetch(url)`. The future runs to completion on a worker thread,
    with the GIL released, so `asyncio.gather` runs several at once. With Tokio among the file's dependencies, it
    runs on a Tokio runtime, so Tokio's timers and I/O work. Async methods and static functions are awaitable the
    same way (`await account.deposit(5)`); an `async fn new` is an awaitable static, since a constructor can't
    await.
- **C:** every non-`static` function in the `.c` file. If there's a `.h` with the same name next to it, only the
  functions declared in the `.h`.
- **C++:** a `.cpp` (or `.cc`, `.cxx`) file with a header of the same stem (`.hpp`, `.hh`, `.h`), or a library
  folder (below).
  - **What Python sees:** the functions the header declares inside `extern "C"`, its other functions (global or
    in namespaces, `geo::mean` as `geo.mean`), and its classes. An overloaded function crosses once, as the first
    one declared; `antweft check` lists the others.
  - **How it's built:** as C++20 (`// antweft: std = c++17` at the top changes that), always as a shared library
    that C, Rust and Go files can call too.
  - **Classes:** a `class` in the header with a public constructor is a Python class, with its public methods and
    static member functions (`Doc.made()`), including those it inherits from public base classes (virtual calls
    reach the derived class; an abstract base itself isn't a class in Python). A class template crosses once per
    instance you name: `// antweft: instantiate Stack<int64_t> as IntStack, Stack<double> as FloatStack` above it.
    What crosses:
    - C types: numbers, `bool`, pointers to them, `const char *`, and a `const float *` with a `size_t` after it
      (a list or buffer from Python);
    - `std::string`, `const std::string&` and `std::string_view` (a `str`);
    - `std::vector` of numbers, in and out (a `list`);
    - `std::vector<std::string>` (a `list[str]`), and `std::map` / `std::unordered_map` with `std::string` or number
      keys and `std::string`, number or `bool` values (a `dict`), in and out of methods and static functions;
    - `const T&` of a number (the value);
    - outputs: a non-const `T&` of a number or `bool` isn't passed from Python; it starts at zero and comes back
      after the result (`void delta(double &dx, double &dy)` → `dx, dy = s.delta()`; `int64_t split(int64_t n,
      double &step)` → `(n, step)`). A `void` function whose one output is a `std::string&`, a `std::vector&`, a
      list of strings or a map returns it (`void label(std::string &out)` → `s.label()`);
    - the header's other classes (and this one): `const Point&`, `Point&` and `Point*` parameters take an object,
      and a `Point` result is a new object. A returned `Point&` or `Point*` doesn't cross, since who owns it isn't
      known;
    - the class itself as `const Doc&`, for operators: `==`, `!=`, `<`, `<=`, `>`, `>=`, `+`, `-`, `*` and `/`
      become Python's operators, and `+` returns a new object.
    - **Templates:** a class template crosses once per instance you name (above), and a function template, member
      or free, the same way: `// antweft: instantiate clamp<int64_t> as clamp_i, clamp<double> as clamp_f`.

    Antweft generates `extern "C"` functions for them and builds them into the file's library. Each object is deleted exactly once, by `close()`,
    `with`, or garbage collection. A C++ exception stops at that boundary: it's printed, and the method returns
    zero. `antweft check` lists the members it left out (templates without `instantiate`, other `std::` types,
    returned references), with why.
  - **Headers read from C:** the header needn't guard its C++ with `#ifdef __cplusplus`. Antweft reads its
    `extern "C"` functions from a copy with the classes, templates and namespaces blanked out. It also supplies C
    stand-ins for `<cstdint>`-style headers and empty ones for C++-only headers like `<string>`, from cgo too.
- **Go:** every exported (capitalised) top-level `func`, from any `package` name (even `main`).
  - **One runtime:** all Go files in a project share one Go runtime.
  - **Errors:** a returned `error` raises `antweft.NativeError`, and a panic raises `antweft.GoPanic` with the
    line it came from.
  - **Threads:** Go calls always let other Python threads run.
  - **Memory:** strings and bytes are copied into Go memory, so Go code may keep them.
  - **Cancelling:** a function whose first parameter is a `ctx context.Context` is awaitable, and Python doesn't
    pass the context: `await waiter.Wait(500)`. Cancelling the asyncio task (`task.cancel()`, a timeout) cancels
    that context, so the Go code sees `ctx.Done()`. Methods work the same way: `await timer.Sleep(500)`.

### Types

| Python | Rust | C / C++ (`extern "C"`) | Go |
| --- | --- | --- | --- |
| `int` | `i8` … `i64`, `u8` … `u64`, `usize`, `isize` | `int8_t` … `uint64_t`, `int`, `short`, `size_t`, `long` (with a warning: its size differs on Windows) | `int`…`int64`, `uint`…`uint64` |
| `float` | `f32`, `f64` | `float`, `double` | `float32`, `float64` |
| `bool` | `bool` | `bool` / `_Bool` | `bool` |
| `str` | `&str`, `String` (both directions) | `const char *` (NUL-terminated), or `const char *s, size_t len` | `string` |
| `bytes` | `&[u8]`, `Vec<u8>` (both directions) | `const uint8_t *data, size_t len` (also `const void *`, `unsigned char *`) | `[]byte` |
| `list[T]` (any sequence in; a `list` out) | `Vec<T>`, `&[T]`, nested to any depth (`Vec<Vec<String>>`) | `const T *xs, size_t n` for a number type `T`; a returned `T *` with a last `size_t *out_len` parameter | slices |
| `T \| None` | `Option<T>` (also `Option<&str>`, `Option<&[T]>`), both directions | a returned `char *` that may be `NULL` | pointers |
| an `enum.IntEnum` (`fast.Color`) | a `pub enum` without data (`enum Color { Red, Green = 5 }`) | `enum` / `typedef enum` | `type X int` with constants |
| a frozen dataclass (`fast.Point`) | a `pub struct` with named `pub` fields, fixed-size arrays of numbers among them (by value, `&Point`, in lists and options) | `struct` / `typedef struct` of numbers, `bool`, enums, other structs, unions and fixed-size arrays (by value, `const Point *`, a returned `Point *` as `Point \| None`) | structs with exported fields (fixed-size arrays of numbers too) |
| `dict[K, V]` / `set[T]` | `HashMap`, `BTreeMap` / `HashSet`, `BTreeSet` | | `map[K]V` / `map[T]struct{}` |
| a class (`fast.Counter`) | a `pub struct` with a private field and an `impl` with `pub fn`s; or a `*mut T` with an `extern "C"` free function | a type with `x_new(...)` and `x_free(T *)`, and `x_*` functions taking `T *` / `const T *` first | types with methods |
| raises `antweft.NativeError` | `Result<T, E>` (the error's `Display` text becomes the message) | `int` return marked `/* antweft: status */` (nonzero raises) | `(T, error)` / `error` |
| a callable | `impl Fn(..)`, `&dyn Fn(..)`, `F: Fn(..)`, `extern "C" fn(..)` | a function pointer, with or without `void *ctx` | `func(..)` |

**Keyword arguments work:** `fast.add(a=1, b=2)`, and `help(fast.add)` shows the signature.

### Data in more detail

- **A C length** is recognised when the parameter after the pointer is an integer whose name reads like a length
  (`len`, `size`, `count`, `n`, ...).
- **Lists are copied** for the call, so tuples, `range` and other sequences work too.
- **Big numeric data isn't copied.** A list of numbers also accepts a buffer (`array.array`, `memoryview`, a NumPy
  array) holding exactly that type in one contiguous dimension (`float64` for `f64`/`double`), and native code reads
  its memory directly.
  - Any other buffer (say `float32` for `f64`, or a non-contiguous slice) raises `TypeError` naming both types; it is
    never reinterpreted.
  - A writable buffer of 16 KiB or more is copied first, so the GIL can be released safely.
- **Enums** become `enum.IntEnum` classes in the module (`from fast import Color`).
  - Arguments take a member, or a plain `int` equal to one of its values.
  - Results are the class's own members, and a value outside the enum raises `ValueError`.
- **Structs** become frozen dataclasses (`from fast import Point`): `Point(3.0, 4.0)`, `==`, `repr`, `hash`,
  `dataclasses.replace`, pattern matching, `copy` and `pickle` all work.
  - Errors name the exact field, e.g. `area() argument 'shape.points[2].x' must be float, not str`.
  - **Fixed-size array fields** (`PriceLevel bids[8]`, `uint8_t tag[4]` in C, `[f32; 3]` in Rust, `[3]float32` in
    Go) are lists of exactly that many items; another length raises `TypeError`.
  - **Arrays of two or more dimensions** (`float m[4][4]`, `[[f32; 4]; 4]`, `[4][4]float32`) are NumPy arrays of that
    shape, copied both ways; going in, the item type and shape are checked like any array argument. A record holding
    one compares by value (`numpy.array_equal`) and isn't hashable, since arrays aren't.
  - **Unions** (`union { ... } payload`) are classes whose members are all `T | None`. From C, every member is read
    from the same bytes, and the union goes back to C byte for byte. From Python, set exactly one member. A struct or
    union defined inside a field is named after its place (`OrderPayload_limit`).
- **Dicts and sets** cross as copies.

### NumPy arrays and PyTorch tensors

N-dimensional arrays of numbers (or `bool`) cross without copying: a parameter reads (or writes) the caller's memory,
and a result's memory becomes the NumPy array's (Rust results and owned C results are handed over as they are; a Go
result, and a C result that isn't owned, is copied once). Results are NumPy arrays (a `memoryview` when NumPy isn't
installed). [examples/08-ml-pipeline](examples/08-ml-pipeline) uses all three kinds of kernel around a model.

- **Rust** uses [`ndarray`](https://docs.rs/ndarray) (0.16 or newer, named in the file's `cargo` block): views as
  parameters, owned arrays as results. `&mut [f32]` is a one-dimensional array the function writes into.

  ```rust
  pub fn to_chw(img: ArrayView3<u8>) -> Array3<f32> { ... }     // read: any array NumPy can read as one
  pub fn shift(mut m: ArrayViewMut2<f32>, k: f32) { m += k; }   // write into the caller's array
  ```

- **C, C++ and Go** name each array and its sizes in a comment above the function. A size that's a parameter is
  filled from the array's shape, so Python doesn't pass it; a number is checked; `mut` arrays are written into; a
  `return` array is the result (in C, `/* antweft: owned */` hands its `malloc`ed memory over; otherwise it's copied).

  ```c
  // antweft: array img[h][w][3], mut out[h][w]
  void grey(const uint8_t *img, size_t h, size_t w, float *out);       // grey(img, out)

  // antweft: array return[h][w]
  /* antweft: owned */
  float *zeros(size_t h, size_t w);                                     // zeros(2, 3) -> 2x3 array
  ```

  ```go
  // antweft: array scores[n][k], return[n]
  func Argmax(scores []float32, n, k int) []int64 { ... }              // Argmax(scores)
  ```

- **What a parameter takes:** a NumPy array (or any buffer) of exactly that item type; an object with `__dlpack__`
  on the CPU, such as a PyTorch tensor; or, for one the function only reads, a nested list. A non-contiguous view
  (a slice, a transpose) is copied for the call; an array the function writes into must be contiguous.
- **Checked:** the item type, the number of dimensions, fixed sizes, and that arrays sharing a size agree:
  `dot() argument 'b' has 4 along axis 0, but 'n' is 3 (from argument 'a')`.
- **Threads:** arrays aren't copied before the GIL is released (as with NumPy itself), so don't change an array from
  another thread while a call is using it.
- **Stubs:** parameters are `npt.ArrayLike` (or `npt.NDArray[numpy.float32]` when written into), results
  `npt.NDArray[...]`; `antweft check` shows the shapes: `grey(img: NDArray[uint8, (h, w, 3)], ...)`.
- **Methods:** class methods take and return arrays as functions do, in every language.
- **GPUs:** a tensor on a GPU (CUDA, ROCm, Metal) is refused with a message naming its device: pass a CPU copy
  (`t.cpu()`).
- **Records:** a fixed-size array field of two or more dimensions is a NumPy array (see "Data in more detail").
- **Callbacks:** a Rust callback taking a view (`impl Fn(ArrayView2<f32>)`) gets a NumPy array, a copy it may keep.
  One taking `ArrayViewMut2<f32>` gets a copy too, and what Python leaves in it is copied back when it returns. One
  returning an owned array (`impl Fn(i64) -> Array1<f32>`) takes whatever an array parameter takes, checked the same
  way. A C callback's `const float *p, size_t n` pair is a list, as for a C function, and a Go callback's slice is a
  list.
- **Wasm:** Rust functions and methods taking views and returning arrays work under `--wasm` too (NumPy needed); see
  "Running as Wasm".

### C outputs

- **A `char *` return** is copied into a `str`, and `NULL` becomes `None`. Mark it `/* antweft: owned */` and
  Antweft frees it after copying. A returned array is copied, and freed with `free()` when marked owned.
- **Byte buffers with their destructor:** `uint8_t *f(..., size_t *out_len)` returns `bytes`. When the file has a
  function that takes that pointer type and is named like a destructor (`*free*`, `*release*`, `*destroy*`), Antweft
  calls it after copying, and hides it from Python.
- **Out-parameters** are named as outputs (`out`, `out_...`, `..._out`, `result`) or marked `/* antweft: out */`.
  Python doesn't pass them, and gets them back after the function's own result:
  - a struct: `PacketMeta *out_meta` → `rc, meta = f(...)`;
  - a number or `bool`: `double *out_mean, bool *out_empty` → `(n, mean, empty)`, each starting at zero;
  - a text buffer: `char *out_buf, size_t out_cap` → `(rc, text)`, with a 4,096-byte buffer;
  - number arrays: `int32_t *out_ids, float *out_scores, size_t out_cap` → `(n, ids, scores)`, with 4,096 items
    each. The function's integer result says how many items it wrote, and a negative result gives empty lists.

### Objects

A type with methods stays on the native side, and Python holds it as a class.
- **Rust:** methods from the struct's `impl` and from its `impl Trait for` blocks of a `pub trait` in the same file.
  `pub fn new(...) -> Self` is the constructor, `Counter(5)`. `&self` methods read the object and
  `&mut self` methods change it; other `pub fn`s are static methods.
  - A function returning `*mut T`, with an `extern "C"` function named like a destructor, gives an object that
    destructor frees.
- **Go:** `New<Type>` is the constructor; pointer-receiver methods change it, value-receiver methods read it.
- **C:** `buffer_new` / `buffer_free` make and free it; `buffer_push(Buffer *b, ...)` becomes `b.push(...)`.
- **Safety:** an object is freed exactly once, by `del`, `obj.close()` or a `with` block, and a call after that
  raises `ValueError`. Two threads can't change one object at once. Passing the same object twice where one is
  changed raises `ValueError` instead of deadlocking.

### Callbacks

A function can take a Python callable, `fast.apply(xs, lambda x: x * 2)`, and call it, also from threads it starts.
- **For the call only:** Rust `impl Fn`, C function pointers with `void *ctx` (Python passes only the function) and
  Go `func` parameters.
- **What a callback receives:** numbers, `bool`, strings, enums and records, and lists (in C, a `const T *p, size_t
  n` pair). A Rust callback taking an `ndarray` view gets a NumPy array.
- **Plain C callbacks** (no context, e.g. `typedef void (*hook)(int)`, or Rust's `extern "C" fn`) take a callable or
  `None`. Up to 64 calls can use one at once.
  - **Kept callbacks:** when C stores the callback in a global (`g_hook = h;`), Antweft keeps it alive until it's
    replaced or cleared with `None`.
  - **Calls return values:** callbacks returning `int32_t` (or any number) work.
- **Exceptions come back unchanged.** If the callback raises, you get its own exception when the native function
  returns. Rust stops right there. C and Go can't stop mid-function: the callback returns zero to them, Python isn't
  called again, and their result is discarded.
- **Threads:** a call taking a callback always lets other Python threads run.

### Calling Python by name: `@antweft.export`

Native code can also call a Python function by its name, without being handed it:

```python
import antweft

@antweft.export
def scale(x: float, label: str) -> float:
    return x * 2
```

```rust
unsafe extern "C" {
    fn scale(x: f64, label: *const std::os::raw::c_char) -> f64;
}
```

In C, declare `double scale(double x, const char *label);`, and in Go put that prototype in the cgo comment and call
`C.scale`. Then call it like any C function, from any thread.
- **Types:** `int` is `int64_t`, `float` is `double`, `bool` is `bool`, `str` is a UTF-8 `const char *`.
  `bytes`, `list[int]` and `list[float]` are a pointer (`const uint8_t *`, `const int64_t *`, `const double *`) and
  a `size_t` length. As a result, the length comes back through a `size_t *out_len` added last. A `str`, bytes or
  list result stays valid until the same thread calls the same function again. `-> None` returns nothing.
- **`async def`** exports run to completion: native code gets the result (from a fresh event loop, on another thread
  when the calling thread is already running one).
- **Order:** the module with the `@antweft.export` must be imported before native code calls it. Otherwise the
  call reports a clear error and returns zero.
- **Exceptions:** there's no Python caller to raise to, so an exception is printed with its traceback (as
  "Exception ignored in …") and the native caller gets zero (or `NULL`).
- **The GIL:** in a project with exports, every native function lets other Python threads run during its call, so a
  native thread calling Python can't deadlock. Mark one `antweft: keep-gil` to opt out.
- `antweft check` lists the exports. A declared function that nothing defines is a build error naming it.

### The GIL

- **Released when it pays:** other Python threads keep running while a call works on text, bytes or lists of 16 KiB or
  more. Calls on numbers alone keep the GIL, because releasing it would cost more than the call.
- **Your choice:** put `// antweft: release-gil` or `// antweft: keep-gil` above a function (`/* ... */` in C).
  `antweft check` shows which applies.
- **Free-threaded Python** (3.14t) works with the GIL off.

### Markers you can write

| Marker | Where | Effect |
| --- | --- | --- |
| `// antweft: skip` | above a function | hides it from Python |
| `// antweft: release-gil` / `keep-gil` | above a function | chooses the GIL policy |
| `// antweft: edition = "2021"` | first line of a `.rs` file | builds it as that Rust edition (Antweft suggests it when it sees errors only Rust 2024 raises) |
| `// antweft: std = c++17` | first lines of a `.cpp` file | builds it as that C++ standard |
| `//! ```cargo` block | opening doc comment of a `.rs` file | its `[dependencies]` |
| `// antweft: require <module> <version>` | above `package` in a `.go` file | a Go module dependency |
| `/* antweft: owned */`, `/* antweft: status */`, `/* antweft: out */` | above a C declaration | see [C outputs](#c-outputs) and the types table |
| `// antweft: array img[h][w][3], mut out[n], return[n]` | above a C, C++ or Go function | NumPy arrays; see [NumPy arrays](#numpy-arrays-and-pytorch-tensors) |
| `// antweft: pkg-config zlib openssl`, `// antweft: link z` | anywhere in a `.c` or `.cpp` file | system libraries for that file; see [System libraries](#system-libraries-for-c-and-c) |

### Folders and dependencies

- **A Rust file's dependencies** go in a `cargo` block in its opening doc comment. Only `[dependencies]` is allowed,
  and a `path` is relative to the file's folder:

  ```rust
  //! ```cargo
  //! [dependencies]
  //! serde = { version = "1", features = ["derive"] }
  //! serde_json = "1"
  //! ```
  ```

- **A Go file's dependencies** go on lines above `package`:

  ```go
  // antweft: require github.com/google/uuid v1.6.0
  package ids
  ```

- **Python packages your program needs** go in the script's inline metadata (PEP 723), or in `[project]
  dependencies` in a `pyproject.toml` next to it:

  ```python
  # /// script
  # dependencies = ["requests>=2.31", "numpy"]
  # ///
  import fast, requests
  ```

  Antweft installs them into `.antweft/venv`, made from the Python it would otherwise use, and runs your program with
  it. It uses uv when it's installed, pip otherwise. A run whose packages are already there installs nothing, and the
  exact versions go in `antweft.lock`.
- **Downloads:** the first build fetches them (crates.io, the Go module proxy). Later builds reuse them offline, and a
  project with no dependencies never goes online. A Go import with no `require` line still builds with the newest
  version, and Antweft prints the line that pins it.
- **A folder with its own `Cargo.toml`** and a library is one module, `import <folder name>`, built from that
  manifest: its dependencies, edition and `mod` files. Its `#[no_mangle] pub extern "C"` functions (in any file
  under `src/`) are callable from C and Go like a single file's, and it builds for Wasm. A binary crate, a workspace
  or a `cdylib`-only library gets a note saying why it isn't a module.
- **A folder with its own `go.mod`** is one module too: its root package (every non-test `.go` file there), built from
  that `go.mod` with its dependencies. A type, its `New...` constructor and its methods may be in different files.
- **Leaving a folder out:** put an empty `.antweft-skip` file in it (vendored or generated code).

### C and C++ libraries of many files

A folder with an `include/` folder and C or C++ sources is one module, named after the folder, the usual layout of a
C or C++ library:

```
vision/
  include/vision/vision.hpp     # the API: what Python sees
  include/vision/detail.hpp
  src/box.cpp                   # every .c/.cc/.cpp/.cxx under the folder is compiled
  src/grow.cpp
  tests/test_box.cpp            # left out: test(s), example(s), bench(es/mark/marks), build, docs
```

`import vision` then has the functions every header under `include/` declares (inside `extern "C"` for C++) and its
classes. All the sources compile with `include/` on the include path and link into one library, so they can call each
other freely. `antweft check` shows it as `vision/ (library: 2 sources, 2 headers) → import vision`, eject builds it
the same way (setup.py, CMake, Bazel), and `--wasm` builds it with zig.

**Another layout:** name the library's files in `antweft.toml`, and it's one module the same way:

```toml
[c.modules.engine]                                   # import engine
sources = ["third_party/engine/src/**/*.cpp"]        # globs: `*` in a name, `**` for any folders
api = ["third_party/engine/include/engine/*.hpp"]    # the headers Python sees
include-dirs = ["third_party/engine/include"]        # default: the api headers' folders
```

Its files are then no longer modules of their own. A glob that matches nothing stops the run and names the line.

### System libraries for C and C++

C and C++ files can use libraries installed on the machine (zlib, OpenSSL, FFmpeg, OpenCV's C API, BLAS, ...). Name
them in `antweft.toml` for every C and C++ file:

```toml
[c]
pkg-config = ["zlib", "openssl"]        # their flags come from pkg-config
include-dirs = ["third_party/include"]  # -I (folders relative to the project)
library-dirs = ["/opt/foo/lib"]         # -L, and an rpath so the library loads at run time
libraries = ["foo"]                     # -lfoo
defines = ["USE_FOO", "LEVEL=2"]        # -D
cflags = ["-Wno-deprecated"]            # anything else, for compiling
ldflags = ["-framework", "Accelerate"]  # anything else, for linking
```

or in the file itself, for that file only:

```c
// antweft: pkg-config zlib
// antweft: link m
#include <zlib.h>
```

- **pkg-config** is the usual way on Linux and with Homebrew. If it can't find a package, Antweft says which and
  what to install (`apt install zlib1g-dev`, `brew install zlib`), or set `PKG_CONFIG_PATH` to the folder with its
  `.pc` file.
- **Run time:** every library folder (named, or from pkg-config) is an rpath, so a library outside the system folders
  loads without `LD_LIBRARY_PATH` or `DYLD_LIBRARY_PATH`.
- **`antweft check`** reads the headers with the same include folders and defines.
- **Eject** keeps them: setup.py runs pkg-config when it builds, CMake uses `pkg_check_modules`, and Bazel gets the
  flags as they were on the machine that ejected (Bazel has no pkg-config).
- **Wasm** can't link a machine's libraries: a file that needs one is refused under `--wasm` (include folders and
  defines still apply).
- **Packaging:** `antweft package` links the libraries the wheel's modules need, but doesn't put them in the wheel;
  the machine installing it needs them too, as with any wheel that uses system libraries.

### Code that calls across languages: the shared native core

Rust, Go and C files can call the project's C and C++ files, Go and C can call Rust, and C files can call each other,
all through the C ABI. A C file calling Rust is built after it; Rust calling back into such a file is a cycle, which
Antweft refuses with what to do. Antweft sees this and links everything to **one copy** of each library, with no build files or
environment variables:

- **Rust** declares C functions in an `extern "C"` block. **Go** includes the C file's header and calls `C.name(...)`.
  **C** just calls the other file's function.
- **The libraries:** each C or C++ file involved is built as a shared library, `lib<name>` (a leading `lib` in the
  file name is dropped), and its own Python module uses that same library. So a global counter in C is one counter
  for Python, Rust and Go.
- **Rust as a library:** a Rust file with `#[no_mangle] pub extern "C"` functions is also built as a library, which
  Go, C or `ctypes` can call.
- **Finding each other:** libraries find each other through their own folder (rpaths), so nothing needs
  `LD_LIBRARY_PATH`. From `ctypes`: `ctypes.CDLL(antweft.library("core_ring"))`.
- **Cycles:** two C files calling each other in a cycle are refused; move what they share into a third file.

## 6. Errors

- **Compiler errors** are shown exactly as rustc, the C/C++ compiler or Go wrote them, pointing at your file and line.
- **A Rust panic** raises `antweft.RustPanic`, e.g. `RustPanic: index out of bounds (fast.rs:12)`, and the module keeps
  working. **A Go panic** raises `antweft.GoPanic`.
- **A crash in C code** (a segfault) can't be caught, but Antweft names the function before Python's crash report:
  `antweft: the crash happened in native code, inside mathx.crash (mathx.c:2)`.
- **Anything Antweft can't carry** is skipped with a reason: `antweft check` shows it, and using it from Python
  raises an `AttributeError` that says why.
- **If something fails inside Antweft's generated code**, that's Antweft's bug, not yours: it says so and asks you to
  run `antweft bug-report`.

## 7. First run, by platform

| Platform | First build | What happens |
| --- | --- | --- |
| macOS | about 1–3 s | Uses Apple's clang (zig if Apple's command line tools aren't installed) |
| Linux | about 1–3 s | Uses zig if it's installed, otherwise your system C compiler |
| Linux without a C compiler | about 10–20 s | Asks to download zig, then builds |
| Windows with Visual Studio or Build Tools | about 10 s, plus a zig download the first time | Uses Microsoft's linker and libraries through zig |
| Windows without Visual Studio | **1–4 minutes, once per PC** | Asks to download zig, which then builds its Windows C runtime once. Needs `rustup target add x86_64-pc-windows-gnullvm` for `.rs` files; Antweft tells you if it's missing. Run `antweft doctor --yes` beforehand to get this out of the way. |

Go adds a few seconds the first time (its runtime is built once per project).

## 8. Where things go

- **`.antweft/`** in your project folder holds everything Antweft generates and builds. It has its own `.gitignore`,
  and `antweft clean` deletes it.
- **`typings/<module>.pyi`** holds a type stub for each module, so your editor and type checker see the real
  signatures, records and enums. Antweft never replaces a stub it didn't write.
  - **VS Code (Pylance) and pyright** read `typings/` with no setup. To hide their one warning per import
    (`could not be resolved from source`), add `reportMissingModuleSource = false` under `[tool.pyright]` in
    `pyproject.toml`.
  - **mypy** needs `MYPYPATH=typings` (or `mypy_path = "typings"` in its config).
- **`antweft.lock`** sits next to your code when your files name dependencies. Commit it.
- **Downloads** (zig, wasmtime) go to your user cache folder: `~/Library/Caches/antweft` (macOS), `~/.cache/antweft`
  (Linux), `%LOCALAPPDATA%\antweft` (Windows).

### Sharing your project

`antweft package` builds your modules for other machines and writes a wheel:

```sh
antweft package
pip install dist/demo_app-1.2.0-cp313-cp313-macosx_11_0_arm64.whl   # on any machine like it
python -m main
```

- **Inside:** every built module and shared library, the `.pyi` stubs, and your folder's `.py` files.
- **Beside it:**
  - Antweft's small runtime, `antweft-runtime`, which the wheel depends on. It's on PyPI, so pip fetches it; a copy
    (`antweft_runtime-<version>-py3-none-any.whl`) is written beside your wheel for offline installs
    (`pip install --find-links dist ...`). Several Antweft-made wheels, and Antweft itself, share it and install
    side by side; publishing your wheel to PyPI needs nothing else.
  - `<wheel>.cdx.json` is the wheel's CycloneDX bill of materials, with its SHA-256.
- **Name and version** come from `pyproject.toml` (`[project]` `name` and `version`). Without them the wheel is named
  after the folder, version `0.0.0`.
- **For other machines:** C is compiled for the architecture's baseline CPU, not yours. On macOS the modules support
  the same oldest macOS as your Python.
- **One wheel per Python version and platform**, or with **`--abi3`** one wheel per platform for every CPython from
  3.11 (`cp311-abi3`): the modules use only CPython's stable ABI. Not for free-threaded Python, which has none yet.
- **Linux:** the wheel is built with zig against glibc 2.17, so it's `manylinux_2_17` and installs on every Linux
  from 2014 on, and PyPI takes it. The tag comes from what the built files actually need, as auditwheel decides it:
  with `ANTWEFT_CC=system` it's the newer glibc of your machine, on Alpine it's `musllinux_1_2`, and a file needing
  a library that isn't on every Linux keeps `linux_<arch>` with a note naming it.
- **Every platform from one command:** `antweft package --ci` (with `--abi3` if you like) writes
  `.github/workflows/wheels.yml`, which builds the wheels on Linux (x86_64 and arm64), macOS and Windows when you push
  a `v*` tag.

### Leaving Antweft: `antweft eject`

`antweft eject` writes `ejected/`, a standard Python package that builds the same modules without Antweft. It
contains:
- a `pyproject.toml` and a `setup.py` that run cargo and go, then compile each extension with setuptools;
- the generated Cargo workspace (with its `Cargo.lock`) and Go module;
- a copy of your project in `src/`.

`pip install ./ejected` builds and installs it, and the program prints the same as under `antweft run`.
- **The shared native core** (files calling each other, C++ classes, `@antweft.export`): a `CMakeLists.txt` builds its
  C and C++ libraries, and `setup.py` runs it first. `cmake` comes from PyPI as a build requirement, so nothing extra
  is installed by hand. The libraries go next to the modules, as under Antweft.
- **`--cmake`** writes `CMakeLists.txt` for any project. On its own (`cmake -S ejected -B build`), it also builds the
  C and C++ modules' Python extensions; Rust and Go stay with `setup.py`.
- **`--bazel`** writes `MODULE.bazel` and `BUILD.bazel`: a `cc_library` and `cc_shared_library` per C or C++ file.
  The `@antweft.export` functions' library builds with Python's headers from
  [rules_python](https://github.com/bazel-contrib/rules_python), pinned to the Python version that ejected the
  project, and the files calling it link it.
- **Its own folder:** `ejected/` has a `.antweft-skip` file, so Antweft doesn't scan it.
- **Not yet supported:** Wasm builds.

### Running as Wasm

`antweft run --wasm main.py` builds every `.rs`, `.c` and `.cpp` file as a Wasm component instead, and gives Python a module
with the same name, functions, records and enums, so the same `main.py` runs either way.

- **Needs:** Rust's `wasm32-wasip2` target (`rustup target add wasm32-wasip2`), and the `wasmtime` Python package,
  which Antweft downloads into its cache after asking (hash-checked). C files also need zig, which compiles them for
  WASI.
- **C:** functions taking and returning numbers, `bool` and strings (`const char *`) cross. A returned string is
  copied, and freed when the function allocated it. Wasm is 32-bit, so `long` and `size_t` are 32 bits there. A
  function with a buffer, an output or a callback is left out of the Wasm build, with a note saying why.
- **Panics:** a panic raises `antweft.RustPanic`, and the component starts again fresh, losing its state (unlike
  native code).
- **Rust classes** cross as component resources: the constructor, methods and static functions with WIT's own
  types (numbers, bool, strings, bytes, lists, options). After a panic the component starts again, so objects made
  before it raise `antweft.RustPanic` saying they were lost.
- **Callbacks** (`impl Fn`, `&dyn Fn`) taking and returning numbers, bool and strings cross: the component calls
  back into Python. An exception raised in a callback comes back when the call returns. A callback can't call into
  the same Wasm module again.
- **C++:** its `extern "C"` functions and its classes cross, built with zig's libc++ for WASI, without exceptions:
  a `throw` stops the call with `antweft.RustPanic`. Class members taking or returning maps or lists of strings stay
  native-only for now.
- **Go:** a Go file (Go 1.24 or newer) is built by Go itself as a WASI module; its functions taking and returning
  numbers, `bool` and strings cross, and a panic raises `antweft.GoPanic`. Go module folders, cgo and dependencies
  stay native-only for now.
- **Library folders** and `[c.modules]` libraries build too: zig compiles every source.
- **NumPy arrays (Rust):** functions and methods taking `ArrayView*` and returning `Array*` work, and records with
  fixed-size array fields: each array crosses as its shape and bytes, a copy. A function writing into an array
  (`ArrayViewMut*`, `&mut [T]`) is left out with a note: the component's memory is its own, so return the array
  instead. C and Go functions in Wasm keep to numbers, `bool` and strings.
- **Not yet:** Rust `async fn`s and Go functions taking a context, dicts and sets, and callbacks taking arrays.
- **Speed:** a call into Wasm costs about 15 µs, against tens of nanoseconds natively, so batch the work.

## 9. Using Antweft in CI and production

### Lockfile and SBOM

- **`antweft.lock`**: when your files name dependencies (a `cargo` block, an `antweft: require` line, a crate or
  module folder, Python packages), Antweft writes `antweft.lock` next to them. It records the exact crate, Go module
  and Python package versions resolved, and the Rust, Go, Python and C compiler versions. **Commit it:** a fresh checkout, or a build after
  `antweft clean`, uses those versions.
- **`--locked`** (or `ANTWEFT_LOCKED=1`) in CI: the build uses exactly what the lock records, fails if a toolchain
  differs, and never rewrites the lock.
- **`antweft sbom`** writes `sbom.cdx.json`, a CycloneDX 1.5 software bill of materials, valid against the official
  schema. It lists your source files and the built modules with SHA-256 hashes, every crate and Go module (with
  package URLs, checksums, and licences where cargo knows them), and the toolchains. `antweft package` writes one
  next to every wheel.

### Finding memory errors: `--sanitize`

`antweft run --sanitize address main.py` (or `undefined`, or `address,undefined`) builds your C and C++ files, and the
generated C code around every Rust, C, C++ and Go module, with AddressSanitizer and/or UndefinedBehaviorSanitizer. It
uses the system compiler (clang or gcc), then runs Python with the sanitizer's runtime. Out-of-bounds access, use after
free, double free, signed overflow and other undefined behaviour stop the program with the file and line.

- **Linux, macOS and Windows.** On Windows, `address` only, with clang for MSVC: Visual Studio's "C++ Clang Compiler
  for Windows" component, or LLVM (`winget install LLVM.LLVM`). Python runs inside a small launcher Antweft builds
  with AddressSanitizer (Windows can't load ASan's runtime into a running Python), and Go files are refused there
  (cgo needs MinGW, the sanitizer MSVC).
- **Not instrumented:** Rust code itself (that needs nightly Rust), and cgo's C.
- **macOS:** use a Python without the hardened runtime (uv's or Homebrew's; python.org's has it) and point
  `ANTWEFT_PYTHON` at it. Antweft tells you if yours has it.

### A CI job, in short

```sh
antweft run --locked main.py                       # exact dependency and toolchain versions, or fail
antweft run --locked --sanitize address,undefined tests.py   # your test program under the sanitizers (Linux)
antweft package --locked                           # wheel + <wheel>.cdx.json
```

## 10. Settings

All optional. Put project settings in `antweft.toml`, next to your program:

```toml
python = ".venv/bin/python"     # the Python to run with
cc = "system"                   # "zig" or "system" (macOS and Linux)
zig = "/opt/zig/zig"            # a zig to use
go = "/usr/local/go/bin/go"     # a go to use
windows-toolchain = "gnullvm"   # "msvc" or "gnullvm"
cpp-std = "c++17"               # the C++ standard for every C++ file (default c++20)
exclude = ["vendor/", "tools/gen.rs"]   # files and folders to leave out

[c]                             # system libraries for C and C++; see "System libraries"
pkg-config = ["zlib"]
libraries = ["m"]

[c.modules.engine]              # a C or C++ library in its own layout; see "C and C++ libraries of many files"
sources = ["third_party/engine/src/**/*.cpp"]
api = ["third_party/engine/include/engine/*.hpp"]

[functions]
"mathx.checksum" = { gil = "release" }  # or "keep": overrides the GIL policy
"fast.debug_dump" = { skip = true }     # not exposed to Python
```

A path with a folder in it is relative to the project. A mistake, such as an unknown key or a function that doesn't
exist, stops the run and names the line. A file's own `// antweft: std = c++17` still wins over `cpp-std`.

The same settings as environment variables win over the file:

| Variable | Meaning |
| --- | --- |
| `ANTWEFT_PYTHON` | The Python to run your program with. Default: the active virtual environment, then `./.venv`, then the virtual environment Antweft is installed in (so `venv/bin/antweft run main.py` works without activating it; not a pipx or `uv tool` one), then `python3` (`python` on Windows). |
| `ANTWEFT_CC` | `zig` or `system`: which C compiler to use on macOS and Linux. Default: Apple's clang on macOS, zig (if installed) on Linux. |
| `CC`, `CXX` | The system C and C++ compilers, when `system` is used. |
| `ANTWEFT_ZIG` | Path to a zig to use. |
| `ANTWEFT_GO` | Path to a `go` to use. |
| `ANTWEFT_WINDOWS_TOOLCHAIN` | `msvc` or `gnullvm`. Default: `msvc` if Visual Studio or Build Tools are found. |
| `ANTWEFT_LOCKED` | `1`: the same as `--locked`. |
| `ANTWEFT_CACHE_DIR` | Where Antweft keeps downloads. |
| `RUSTFLAGS`, `CGO_CFLAGS`, `CGO_LDFLAGS`, `ASAN_OPTIONS`, `UBSAN_OPTIONS` | Passed on, added to Antweft's own. |
| `PKG_CONFIG`, `PKG_CONFIG_PATH` | The pkg-config to use, and where it looks for `.pc` files. |

## 11. Known limits

- **File names:** a file whose name isn't a valid Python module name, is a Python keyword, or matches a standard
  library module (`json.rs`, `math.c`) is skipped with a note and a suggested new name. So is a file hidden by a
  `.py` file of the same name.
- **C++:** a C++ file needs a header (a library folder needs its `include/`, or a `[c.modules]` table). Not yet
  crossing: returned pointers or references to classes, `std::` types other than strings, vectors, and maps, and
  overloads after the first. In Wasm, C++ outputs and class parameters don't cross yet.
- **Arrays:** CPU memory only: a GPU tensor is refused, so pass `t.cpu()` (CUDA arrays aren't supported yet). In
  Wasm, only Rust functions carry arrays, and none writes into one; Wasm callbacks don't take arrays.
- **Wasm:** a narrower set of types than native code (see "Running as Wasm"); system libraries, Go module folders,
  cgo and Go dependencies stay native-only.
- **Crate folders:** their own `[profile]` and `[patch]` sections don't apply.
- **Dependencies:** the exact versions live in `antweft.lock`. Without a lock, `antweft clean` forgets which versions
  were picked (versions you wrote down are kept).
- **Free-threaded Python** (3.14t): writable buffers (`bytearray`, a writable NumPy array) are copied for each call
  instead of shared, so other threads can't change them mid-call.
- **Packages:** wheels only, no single-file executable; a wheel is built on the platform it's for (`--ci` does that
  for you on GitHub).
- **Windows:** `--sanitize undefined` isn't available (`address` is), nor `--sanitize` with Go files. Callbacks cost
  more there (within 2.5x of PyO3, against 2x elsewhere).
  The first run without Visual Studio takes 1–4 minutes (zig builds its Windows C runtime once; see
  [First run](#7-first-run-by-platform)).
- **Memory on Linux with many threads:** glibc gives each thread its own memory pool and keeps memory freed there,
  so a program whose native code keeps starting threads can grow without leaking. If yours does, start it with
  `MALLOC_ARENA_MAX=2`; it's a standard glibc setting and costs little.

## Documents

| Document | What's in it |
| --- | --- |
| [`CHANGELOG.md`](CHANGELOG.md) | What changed, release by release |
| [`examples/`](examples) | Eight small projects, from a first Rust call to Wasm and an ML pipeline, each with its expected output (CI runs them) |
| [`guide/benchmarks.md`](guide/benchmarks.md) | Call speed against PyO3 and cffi, case by case, and how to measure it yourself |
| [`SECURITY.md`](SECURITY.md) | How to report a problem, what Antweft does that matters for security, and how its own generated code is checked (fuzzing, sanitizers, leak checks, dependency audit) |
| [`tests/gate/cross-language-1` … `-5`](tests/gate) | Cross-language programs (C, C++, Rust, Go, Python together) kept as regression tests |
| [`tests/fixtures/README.md`](tests/fixtures/README.md) | The example projects every build is tested against |
| [`LICENSE.md`](LICENSE.md), [`COMMERCIAL-LICENSE.md`](COMMERCIAL-LICENSE.md) | The licence (free for personal and noncommercial use) and how to get a commercial licence |

## For contributors

| Path | What it is |
| --- | --- |
| `crates/antweft-core` | The type core: one language-neutral description of every function; project discovery |
| `crates/antweft-scan-rust`, `-scan-c`, `-scan-go` | Read each language's source into the type core |
| `crates/antweft-gen` | Writes the glue: Rust shims, Go wrappers, the CPython extensions (`pyext/`), stubs, Wasm |
| `crates/antweft-build` | Runs the toolchains: building, linking, the shared native core, the lock, sanitizers |
| `crates/antweft-cli` | The `antweft` command; its tests are in `tests/` (`cli`, `languages`, `enterprise`) |
| `python/antweft/` | The small Python runtime package (`RustPanic`, `NativeError`, `antweft.library`) |
| `tests/fixtures/` | End-to-end example projects, one per language and feature |
| `tests/gate/` | Gates: the 2-minute first call, memory, stress, stubs, fuzzing and leak checks, Wasm, the cross-language scenarios |
| `tests/bench/` | Speed checks against PyO3 and cffi |

```sh
cargo test --workspace                                       # about 200 tests; Rust is pinned in rust-toolchain.toml
python tests/gate/two_minutes.py target/wheels/<the .whl>     # a first call in under 2 minutes
tests/gate/fuzz/run_all.sh target/debug/antweft              # every fixture fuzzed under ASan (Linux)
antweft run tests/bench/speed/bench.py                       # speed against PyO3 (needs `pip install tests/bench/pyo3ext`)
```

The tests that need the network (crates.io, the Go proxy) skip themselves, saying so, when it isn't there.

## License

© 2026 RCT. Antweft is licensed under the [PolyForm Noncommercial License 1.0.0](LICENSE.md).

- **Free** for personal use (study, hobby projects, research, experiments) and for the noncommercial organisations the
  licence names: charities, schools and universities, public research, and government.
- **Free to evaluate at work for 30 days**, including in CI, with nothing to sign: any company may try it.
- **Free for small teams**: a company with fewer than 5 developers using Antweft may use it commercially, including
  in production.
- **Other commercial use needs a separate licence from RCT.** See [COMMERCIAL-LICENSE.md](COMMERCIAL-LICENSE.md),
  which has an FAQ.

Versions published before 2 December 2026 were under MIT OR Apache-2.0, and keep those terms.
