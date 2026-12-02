# Cross-language scenario 5 (regression test)

It needs:
- a C++20 file with an `extern "C"` API (`vector_core.cpp` / `.hpp`) in the shared native core,
  called from Python, Rust and Go, with one `g_queries_served`;
- a header that includes `<cstdint>` outside its `#ifdef __cplusplus` guard, read as C by cgo;
- Go `*C.float` + `C.size_t` as a list of floats;
- caller-allocated output arrays (`int32_t *out_ids, float *out_scores, size_t out_cap`) returned
  as lists, with a plain C callback after them;
- a Rust panic caught by the code's `catch_unwind` (`-99.0`), and 6,400 concurrent queries.

All 7 stages pass as the files are; the C++ class `VectorIndex` is skipped with its reason.
