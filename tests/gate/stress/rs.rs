//! the Rust side of the four-language stress test.

use std::collections::HashMap;

pub enum Shade {
    Light,
    Dark = 7,
}

pub struct Pt {
    pub x: f64,
    pub y: f64,
}

pub struct Tally {
    n: i64,
}

impl Tally {
    pub fn new(start: i64) -> Self {
        Tally { n: start }
    }

    pub fn bump(&mut self, by: i64) -> i64 {
        self.n += by;
        self.n
    }

    pub fn get(&self) -> i64 {
        self.n
    }
}

pub fn add(a: i64, b: i64) -> i64 {
    a.wrapping_add(b)
}

pub fn upper(s: &str) -> String {
    s.to_uppercase()
}

pub fn total(xs: &[f64]) -> f64 {
    xs.iter().sum()
}

pub fn checksum(b: &[u8]) -> u64 {
    b.iter().map(|&x| x as u64).sum()
}

pub fn mid(a: Pt, b: Pt) -> Pt {
    Pt { x: (a.x + b.x) / 2.0, y: (a.y + b.y) / 2.0 }
}

pub fn flip(s: Shade) -> Shade {
    match s {
        Shade::Light => Shade::Dark,
        Shade::Dark => Shade::Light,
    }
}

pub fn half(x: i64) -> Option<i64> {
    (x % 2 == 0).then_some(x / 2)
}

pub fn count(words: Vec<String>) -> HashMap<String, i64> {
    let mut m = HashMap::new();
    for w in words {
        *m.entry(w).or_insert(0) += 1;
    }
    m
}

pub fn parse(s: &str) -> Result<i64, String> {
    s.parse().map_err(|_| format!("not a number: {s}"))
}

pub fn boom(i: usize) -> i64 {
    let v = [1i64, 2, 3];
    v[i]
}

/// Python called back from 4 scoped threads, and from this one.
pub fn par_sum(n: i64, f: impl Fn(i64) -> i64 + Sync) -> i64 {
    std::thread::scope(|s| {
        let f = &f;
        let hs: Vec<_> = (0..4).map(|k| s.spawn(move || ((n * k / 4)..(n * (k + 1) / 4)).map(f).sum::<i64>())).collect();
        hs.into_iter().map(|h| h.join().unwrap()).sum()
    })
}

pub fn each_sum(xs: Vec<i64>, f: impl Fn(i64) -> i64) -> i64 {
    xs.into_iter().map(f).sum()
}
