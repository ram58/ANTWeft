# Cross-language scenario 4 (regression test)

It needs:
- a C struct with fixed-size arrays of structs (`PriceLevel bids[8]`), returned through an
  out-parameter (`lob_get_snapshot(OrderBookSnapshot *out_snap)` → `(rc, snap)`);
- a C callback returning `int32_t`, kept globally and also passed inline through Rust and Go;
- a thread-local `const char *` (`lob_last_error`), copied, never freed;
- a Rust panic caught by the code's own `catch_unwind` (`-99`);
- 4 Python threads × 16 goroutines × 100 orders through Go → Rust → C → Python.

All 6 stages pass as the files are. `crates/antweft-cli/tests/cli.rs` checks that, and what
`antweft check` says about the union (`OrderPayload`), the function-pointer struct
(`EngineVTable`) and the caller-supplied text buffer (`lob_format_audit_line`).
