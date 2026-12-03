unsafe extern "C" {
    fn bump(by: i64) -> i64;
}

/// Bumps the C counter from Rust, `times` times.
pub fn bump_many(times: i64) -> i64 {
    let mut last = 0;
    for _ in 0..times {
        last = unsafe { bump(1) };
    }
    last
}
