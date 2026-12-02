// antweft: edition = "2021"

use std::ffi::c_char;
use std::panic::{self, AssertUnwindSafe};
use std::slice;

pub type ProgressCb = extern "C" fn(i32, i32, *const c_char);

extern "C" {
    fn vec_get_queries_served() -> u64;
    fn vec_cosine_similarity(a: *const f32, a_len: usize, b: *const f32, b_len: usize) -> f32;
}

#[no_mangle]
pub extern "C" fn rust_hnsw_rerank(
    query: *const f32,
    query_len: usize,
    candidate: *const f32,
    candidate_len: usize,
    on_progress: Option<ProgressCb>,
) -> f32 {
    let res = panic::catch_unwind(AssertUnwindSafe(|| {
        if query.is_null() || candidate.is_null() || query_len == 0 || query_len != candidate_len {
            return -1.0f32;
        }
        let q = unsafe { slice::from_raw_parts(query, query_len) };
        if q[0].is_nan() {
            panic!("intentional NaN embedding panic test");
        }

        if let Some(cb) = on_progress {
            let stage = b"rust-hnsw-hop\0";
            cb(1, 2, stage.as_ptr() as *const c_char);
        }

        let base_sim = unsafe { vec_cosine_similarity(query, query_len, candidate, candidate_len) };

        if let Some(cb) = on_progress {
            let stage = b"rust-hnsw-done\0";
            cb(2, 2, stage.as_ptr() as *const c_char);
        }

        base_sim * 1.05f32
    }));

    match res {
        Ok(score) => score,
        Err(_) => -99.0f32,
    }
}

#[no_mangle]
pub extern "C" fn rust_observed_queries() -> u64 {
    unsafe { vec_get_queries_served() }
}
