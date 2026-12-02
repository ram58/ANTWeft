//! Gate check 4: every type adds, for type checkers to see through the stubs.

pub enum Color {
    Red,
    Green = 5,
}

pub struct Point {
    pub x: f64,
    pub y: f64,
}

pub struct Shape {
    pub name: String,
    pub color: Color,
    pub points: Vec<Point>,
    pub note: Option<String>,
}

pub fn total(xs: &[f64]) -> f64 {
    xs.iter().sum()
}

pub fn counts(words: Vec<String>) -> Vec<usize> {
    words.iter().map(|w| w.len()).collect()
}

pub fn half(x: i64) -> Option<i64> {
    (x % 2 == 0).then_some(x / 2)
}

pub fn greet(name: Option<&str>) -> String {
    format!("hi {}", name.unwrap_or("you"))
}

pub fn next(c: Color) -> Color {
    match c {
        Color::Red => Color::Green,
        Color::Green => Color::Red,
    }
}

pub fn centroid(s: &Shape) -> Option<Point> {
    let n = s.points.len() as f64;
    (n > 0.0).then(|| Point {
        x: s.points.iter().map(|p| p.x).sum::<f64>() / n,
        y: s.points.iter().map(|p| p.y).sum::<f64>() / n,
    })
}

pub fn checksum(data: &[u8]) -> u64 {
    data.iter().map(|&b| b as u64).sum()
}

pub fn parse(text: &str) -> Result<Vec<f64>, String> {
    text.split(',').map(|t| t.trim().parse::<f64>().map_err(|e| e.to_string())).collect()
}

/// a class.
pub struct Tally {
    n: i64,
}

impl Tally {
    pub fn new(start: i64) -> Self {
        Tally { n: start }
    }

    pub fn add(&mut self, by: i64) -> i64 {
        self.n += by;
        self.n
    }

    pub fn copy(&self) -> Option<Tally> {
        Some(Tally { n: self.n })
    }
}

pub fn sum_tallies(a: &Tally, b: &Tally) -> i64 {
    a.n + b.n
}

/// maps and sets.
pub fn word_counts(words: Vec<String>) -> std::collections::HashMap<String, i64> {
    let mut m = std::collections::HashMap::new();
    for w in words {
        *m.entry(w).or_insert(0) += 1;
    }
    m
}

pub fn tags_of(t: std::collections::HashSet<String>) -> usize {
    t.len()
}

/// Calls `f` on each item (callbacks).
pub fn mapped(xs: Vec<i64>, f: impl Fn(i64) -> String) -> Vec<String> {
    xs.into_iter().map(f).collect()
}
