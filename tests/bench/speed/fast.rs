//! The same functions as the PyO3 reference extension (tests/bench/pyo3ext).

pub fn add(a: i64, b: i64) -> i64 {
    a.wrapping_add(b)
}

pub fn sum_bytes(data: &[u8]) -> u64 {
    data.iter().map(|&b| b as u64).sum()
}

pub fn count_chars(s: &str) -> u64 {
    s.chars().count() as u64
}

// lists (copying path).
pub fn sum_list(v: Vec<i64>) -> i64 {
    v.iter().sum()
}

pub fn floats(n: usize) -> Vec<f64> {
    (0..n).map(|i| i as f64 * 0.5).collect()
}

pub fn total(xs: &[f64]) -> f64 {
    xs.iter().sum()
}

// zero-copy slices. `addr*` do no work, so their time is the call's own cost.
pub fn addr(xs: &[f64]) -> usize {
    xs.as_ptr() as usize
}

pub fn addr_bytes(data: &[u8]) -> usize {
    data.as_ptr() as usize
}

// enums and options, against the same call with a plain i64.
pub enum Color {
    Red,
    Green = 5,
    Blue,
}

pub fn same_color(c: Color) -> Color {
    c
}

pub fn same_i64(x: i64) -> i64 {
    x
}

pub fn or_zero(x: Option<i64>) -> i64 {
    x.unwrap_or(0)
}

// records (S1's cases), against PyO3's #[pyclass(frozen, get_all)].
pub struct Point {
    pub x: f64,
    pub y: f64,
}

pub fn points(n: usize) -> Vec<Point> {
    (0..n).map(|i| Point { x: i as f64, y: 0.5 }).collect()
}

pub fn norm(p: Point) -> f64 {
    (p.x * p.x + p.y * p.y).sqrt()
}

// GIL annotations. A numbers-only loop releases the GIL only when asked to.
// antweft: release-gil
pub fn spin(n: u64) -> u64 {
    let mut x = 0x9E37_79B9_7F4A_7C15u64;
    for _ in 0..n {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
    }
    x
}

/// Big data, but holding the GIL on purpose.
/// antweft: keep-gil
pub fn total_held(xs: &[f64]) -> f64 {
    xs.iter().sum()
}

// an object, against PyO3's #[pyclass].
pub struct Counter {
    n: i64,
}

impl Counter {
    pub fn new(start: i64) -> Self {
        Counter { n: start }
    }

    pub fn add(&mut self, by: i64) -> i64 {
        self.n += by;
        self.n
    }

    pub fn get(&self) -> i64 {
        self.n
    }
}

// maps, against PyO3's HashMap<String, i64>.
pub fn dict_total(m: std::collections::HashMap<String, i64>) -> i64 {
    m.values().sum()
}

pub fn dict_make(n: usize) -> std::collections::HashMap<String, i64> {
    (0..n).map(|i| (format!("k{i}"), i as i64)).collect()
}

/// a Python callback called 1,000 times.
pub fn apply(xs: Vec<i64>, f: impl Fn(i64) -> i64) -> Vec<i64> {
    xs.into_iter().map(f).collect()
}
