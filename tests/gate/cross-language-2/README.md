# Cross-language scenario 2 (regression test)

It needs:
- the shared native core (one `libcore_ring` for Python, Rust and Go);
- Rust `(*const u8, usize)` pairs as `bytes`;
- context-free C callbacks, including one C stores across calls (`core_register_global_hook`),
  and `None` as `NULL`;
- Go `//export` functions written with cgo types, called through their C signatures;
- 4 Python threads × 16 goroutines × 50 iterations calling back into Python from Go's threads.

Run with `antweft run main.py`. Expected last line: `=== ALL 4 STAGES PASSED ...`.
`crates/antweft-cli/tests/cli.rs` runs it.
