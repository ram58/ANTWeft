# Cross-language scenario 1 (regression test)

A regression test for the shared native core:
a C core with one atomic counter, Rust and Go calling it, Go calling Rust, and Python loading all
three with `ctypes`. Three edits from the original files:

- `libanalyzer.rs` starts with `// antweft: edition = "2021"`;
- `main.py` finds libraries with `antweft.library(name)`, and the Go library by its module name
  (`ingest_worker`);
- `ingest_worker.go`'s split-brain check reads the counter through Go before and after reading it
  through Rust. It compared one reading of each, which differs whenever another Python thread is
  still adding to the counter, even with one copy.

Run with `antweft run main.py`. Expected: `Alerts=3201 | Shared C Atomic Bytes=419,561,472`, and no
split brain. `crates/antweft-cli/tests/cli.rs` runs it.
