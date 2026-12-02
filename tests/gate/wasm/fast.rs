//! The Wasm example: the same file builds natively and as a Wasm component.

/// A point in the plane.
#[derive(Clone, Copy)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

/// A labelled reading.
pub struct Reading {
    pub label: String,
    pub values: Vec<f64>,
    pub when: Option<i64>,
}

pub enum Shade {
    Light,
    Dark,
}

/// Adds two numbers.
pub fn add(a: i64, b: i64) -> i64 {
    a + b
}

/// Counts characters, not bytes.
pub fn count(s: &str) -> u32 {
    s.chars().count() as u32
}

pub fn shout(s: String) -> String {
    s.to_uppercase()
}

pub fn total(xs: &[f64]) -> f64 {
    xs.iter().sum()
}

pub fn checksum(data: &[u8]) -> u64 {
    data.iter().map(|&b| b as u64).sum()
}

pub fn mid(a: Point, b: Point) -> Point {
    Point { x: (a.x + b.x) / 2.0, y: (a.y + b.y) / 2.0 }
}

pub fn corners(w: f64, h: f64) -> Vec<Point> {
    vec![Point { x: 0.0, y: 0.0 }, Point { x: w, y: h }]
}

pub fn summarise(r: Reading) -> String {
    format!("{}: {} values, sum {}, at {:?}", r.label, r.values.len(), r.values.iter().sum::<f64>(), r.when)
}

pub fn reading(label: &str) -> Reading {
    Reading { label: label.to_string(), values: vec![1.0, 2.5], when: None }
}

pub fn half(x: i64) -> Option<i64> {
    if x % 2 == 0 { Some(x / 2) } else { None }
}

pub fn greet(name: Option<&str>) -> String {
    format!("hello, {}", name.unwrap_or("world"))
}

pub fn flip(s: Shade) -> Shade {
    match s {
        Shade::Light => Shade::Dark,
        Shade::Dark => Shade::Light,
    }
}

/// Parses an integer; an error is raised as antweft.NativeError.
pub fn parse(s: &str) -> Result<i64, String> {
    s.trim().parse().map_err(|e| format!("not a number: {e}"))
}

pub fn words(s: &str) -> Vec<String> {
    s.split_whitespace().map(String::from).collect()
}

/// Panics when `i` is out of range: Python gets antweft.RustPanic.
pub fn pick(xs: Vec<i64>, i: usize) -> i64 {
    xs[i]
}
