# Examples

Each folder is a complete project: run it with `antweft run main.py` from inside the folder. Its output is in
`expected.txt`, and CI checks every example prints exactly that (`python examples/run_all.py`).

| Example | What it shows |
| --- | --- |
| [01-rust-first-call](https://github.com/ram58/ANTWeft/tree/main/examples/01-rust-first-call) | A Rust file next to `main.py`: `import fast` and call it |
| [02-c-and-rust-share-a-library](https://github.com/ram58/ANTWeft/tree/main/examples/02-c-and-rust-share-a-library) | Rust calls a C file's function; one C counter for both |
| [03-cpp-class](https://github.com/ram58/ANTWeft/tree/main/examples/03-cpp-class) | A C++ class with `std::string` and `std::vector` as a Python class |
| [04-go-concurrency](https://github.com/ram58/ANTWeft/tree/main/examples/04-go-concurrency) | A Go function using goroutines, called from Python |
| [05-callbacks](https://github.com/ram58/ANTWeft/tree/main/examples/05-callbacks) | Rust calling a Python `lambda` |
| [06-python-called-from-native](https://github.com/ram58/ANTWeft/tree/main/examples/06-python-called-from-native) | C calling a Python function by name (`@antweft.export`) |
| [07-wasm](https://github.com/ram58/ANTWeft/tree/main/examples/07-wasm) | The same program natively and as a Wasm component (`antweft run --wasm main.py`) |
