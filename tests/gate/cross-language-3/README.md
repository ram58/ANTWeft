# Cross-language scenario 3 (regression test)

It needs:
- C struct out-parameters (`PacketMeta *out_meta` → `(rc, meta)`);
- a C heap buffer returned with its length and freed by the library's own destructor
  (`core_build_digest_packet` / `core_free_buffer` → `bytes`);
- Rust heap objects handed out as `*mut AnalysisReport` and freed by `rust_free_report`;
- 96 distinct callbacks through the 64-slot trampoline pool;
- 4 Python threads × 16 goroutines × 40 iterations on one shared C core.

Stages 1 to 4 pass as the files are. Stage 5's expected total in `main.py` counts 3
`core_process_chunk` calls per Go iteration, but the code makes 4 (one directly, one in
`rust_analyze_buffer`, two in `rust_create_report`): the right total is 5,242,880, not
3,932,160. `crates/antweft-cli/tests/cli.rs` checks that, and that the copy with only that
number corrected passes all 5 stages.
