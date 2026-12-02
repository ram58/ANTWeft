# Cross-language scenario 1 (regression test)

A regression test for the shared native core:
a C core with one atomic counter, Rust and Go calling it, Go calling Rust, and Python loading all
three with `ctypes`. Two edits from the original files, both things Antweft can't infer:

- `libanalyzer.rs` starts with `// antweft: edition = "2021"`;
- `main.py` finds libraries with `antweft.library(name)`, and the Go library by its module name
  (`ingest_worker`).

Run with `antweft run main.py`. Expected: `Alerts=3201 | Shared C Atomic Bytes=419,561,472`, and no
split brain. `crates/antweft-cli/tests/cli.rs` runs it.
