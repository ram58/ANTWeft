/// Calls `visit` on each number, keeping the ones it accepts.
pub fn keep(xs: Vec<i64>, visit: impl Fn(i64) -> bool) -> Vec<i64> {
    xs.into_iter().filter(|x| visit(*x)).collect()
}
