//! Callbacks: Rust calling Python functions.

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mood {
    Calm,
    Loud,
}

#[derive(Clone, Debug)]
pub struct Pt {
    pub x: f64,
    pub y: f64,
}

pub fn apply(xs: &[i64], f: impl Fn(i64) -> i64) -> Vec<i64> {
    xs.iter().map(|&x| f(x)).collect()
}

pub fn keep<F>(words: Vec<String>, f: F) -> Vec<String>
where
    F: Fn(&str) -> bool,
{
    words.into_iter().filter(|w| f(w)).collect()
}

pub fn fold(xs: &[f64], start: f64, f: &dyn Fn(f64, f64) -> f64) -> f64 {
    xs.iter().fold(start, |acc, &x| f(acc, x))
}

pub fn each<F: FnMut(u32)>(n: u32, mut f: F) {
    for i in 0..n {
        f(i);
    }
}

pub fn shout(f: impl Fn(String) -> String) -> String {
    f("hello".to_string())
}

pub fn moods(f: impl Fn(Mood) -> Mood) -> Vec<Mood> {
    vec![f(Mood::Calm), f(Mood::Loud)]
}

pub fn moved(p: Pt, f: impl Fn(Pt) -> Pt) -> Pt {
    f(p)
}

pub fn lists(f: impl Fn(Vec<i32>) -> Vec<i32>) -> Vec<i32> {
    f(vec![1, 2, 3])
}

pub fn maybe(f: impl Fn(Option<i64>) -> Option<String>) -> Vec<Option<String>> {
    vec![f(Some(4)), f(None)]
}

pub fn raw(f: impl Fn(&[u8]) -> Vec<u8>) -> Vec<u8> {
    f(b"abc")
}

/// Calls `f` from 4 threads it starts and joins.
pub fn par_apply(xs: &[i64], f: impl Fn(i64) -> i64 + Sync) -> Vec<i64> {
    let chunk = xs.len().div_ceil(4).max(1);
    std::thread::scope(|s| {
        let hs: Vec<_> = xs.chunks(chunk).map(|c| s.spawn(|| c.iter().map(|&x| f(x)).collect::<Vec<_>>())).collect();
        hs.into_iter().flat_map(|h| h.join().unwrap()).collect()
    })
}

pub struct Bag {
    items: Vec<i64>,
}

impl Bag {
    pub fn new(items: Vec<i64>) -> Self {
        Bag { items }
    }

    pub fn visit(&self, f: impl Fn(i64)) {
        for &i in &self.items {
            f(i);
        }
    }

    pub fn retain(&mut self, f: impl Fn(i64) -> bool) -> usize {
        self.items.retain(|&i| f(i));
        self.items.len()
    }
}

pub fn kept(f: Box<dyn Fn(i64) -> i64 + 'static>) -> i64 {
    f(1)
}
