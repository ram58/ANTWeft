# Examples

Each folder is a complete project: run it with `antweft run main.py` from inside the folder. Its output is in
`expected.txt`, and CI checks every example prints exactly that (`python examples/run_all.py`).

| Example | What it shows |
| --- | --- |
| [01-rust-first-call](01-rust-first-call) | A Rust file next to `main.py`: `import fast` and call it |
| [02-c-and-rust-share-a-library](02-c-and-rust-share-a-library) | Rust calls a C file's function; one C counter for both |
| [03-cpp-class](03-cpp-class) | A C++ class with `std::string` and `std::vector` as a Python class |
| [04-go-concurrency](04-go-concurrency) | A Go function using goroutines, called from Python |
| [05-callbacks](05-callbacks) | Rust calling a Python `lambda` |
| [06-python-called-from-native](06-python-called-from-native) | C calling a Python function by name (`@antweft.export`) |
| [07-wasm](07-wasm) | The same program natively and as a Wasm component (`antweft run --wasm main.py`) |
| [08-ml-pipeline](08-ml-pipeline) | NumPy arrays around a model: C++ image pre-processing, Rust tokenising, Go non-maximum suppression, each checked against NumPy; `antweft run bench.py` times them |
