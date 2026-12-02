//! options and enums.

pub enum Color {
    Red,
    Green = 5,
    Blue,
}

pub enum Sign {
    Minus = -1,
    Zero = 0,
    Plus = 1,
}

pub fn next(c: Color) -> Color {
    match c {
        Color::Red => Color::Green,
        Color::Green => Color::Blue,
        Color::Blue => Color::Red,
    }
}

pub fn value(c: Color) -> i64 {
    c as i64
}

pub fn sign(x: f64) -> Sign {
    if x < 0.0 {
        Sign::Minus
    } else if x > 0.0 {
        Sign::Plus
    } else {
        Sign::Zero
    }
}

pub fn count_red(cs: &[Color]) -> usize {
    cs.iter().filter(|c| matches!(c, Color::Red)).count()
}

pub fn palette() -> Vec<Color> {
    vec![Color::Blue, Color::Red]
}

pub fn half(x: i64) -> Option<i64> {
    if x % 2 == 0 { Some(x / 2) } else { None }
}

pub fn or_zero(x: Option<i64>) -> i64 {
    x.unwrap_or(0)
}

pub fn greet(name: Option<&str>) -> String {
    format!("hello {}", name.unwrap_or("stranger"))
}

pub fn shout(name: Option<String>) -> Option<String> {
    name.map(|n| n.to_uppercase())
}

pub fn first_word(s: &str) -> Option<String> {
    s.split_whitespace().next().map(str::to_string)
}

pub fn size(b: Option<&[u8]>) -> i64 {
    b.map_or(-1, |b| b.len() as i64)
}

pub fn total(xs: Option<&[f64]>) -> f64 {
    xs.map_or(0.0, |xs| xs.iter().fold(0.0, |a, b| a + b))
}

pub fn words(s: &str) -> Option<Vec<String>> {
    if s.is_empty() { None } else { Some(s.split(' ').map(str::to_string).collect()) }
}

pub fn present(xs: Vec<Option<i64>>) -> Vec<i64> {
    xs.into_iter().flatten().collect()
}

pub fn holes(n: usize) -> Vec<Option<String>> {
    (0..n).map(|i| if i % 2 == 0 { Some(format!("#{i}")) } else { None }).collect()
}

pub fn colors(xs: Vec<Option<Color>>) -> Vec<Option<Color>> {
    xs.into_iter().map(|c| c.map(next)).collect()
}

pub fn maybe_color(v: i64) -> Option<Color> {
    match v {
        0 => Some(Color::Red),
        5 => Some(Color::Green),
        _ => None,
    }
}

pub fn parse_color(s: &str) -> Result<Option<Color>, String> {
    match s {
        "red" => Ok(Some(Color::Red)),
        "" => Ok(None),
        other => Err(format!("unknown colour {other:?}")),
    }
}

pub fn flag(b: Option<bool>) -> &'static str {
    match b {
        Some(true) => "yes",
        Some(false) => "no",
        None => "unknown",
    }
}

pub fn small(x: Option<u8>) -> u32 {
    x.map_or(999, u32::from)
}
