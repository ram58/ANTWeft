//! Strings, bytes, Result and panics.

pub fn greet(name: &str) -> String {
    format!("héllo, {name} ✓")
}

pub fn shout(s: String) -> String {
    s.to_uppercase()
}

pub fn count_chars(s: &str) -> usize {
    s.chars().count()
}

pub fn version() -> &'static str {
    "1.0"
}

pub fn checksum(data: &[u8]) -> u64 {
    data.iter().map(|&b| b as u64).sum()
}

pub fn reversed(data: Vec<u8>) -> Vec<u8> {
    data.into_iter().rev().collect()
}

pub fn magic() -> &'static [u8] {
    b"\x89PNG"
}

pub fn repeat(s: &str, times: u32) -> String {
    s.repeat(times as usize)
}

pub fn parse_ratio(s: &str) -> Result<f64, String> {
    let (a, b) = s.split_once('/').ok_or(format!("expected a/b, got {s:?}"))?;
    let a: f64 = a.trim().parse().map_err(|e| format!("bad numerator: {e}"))?;
    let b: f64 = b.trim().parse().map_err(|e| format!("bad denominator: {e}"))?;
    Ok(a / b)
}

pub fn check(n: i64) -> Result<(), std::num::TryFromIntError> {
    u8::try_from(n).map(|_| ())
}

pub fn decode(data: &[u8]) -> Result<String, std::string::FromUtf8Error> {
    String::from_utf8(data.to_vec())
}

pub fn explode(msg: &str) -> String {
    panic!("boom: {msg}");
}

pub fn index(data: &[u8], i: usize) -> u8 {
    data[i]
}

pub fn words(v: (String, i64)) -> usize {
    v.0.len()
}
