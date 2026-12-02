//! Every scalar type, crossing in both directions.

pub fn add(a: i64, b: i64) -> i64 {
    a + b
}

pub fn small(a: i8, b: i16, c: i32) -> i32 {
    a as i32 + b as i32 + c
}

pub fn unsigned(a: u8, b: u16, c: u32, d: u64) -> u64 {
    a as u64 + b as u64 + c as u64 + d
}

pub fn index(len: usize, back: isize) -> usize {
    (len as isize - back) as usize
}

pub fn mean(a: f64, b: f32) -> f64 {
    (a + b as f64) / 2.0
}

pub fn half(x: f32) -> f32 {
    x / 2.0
}

pub fn both(a: bool, b: bool) -> bool {
    a && b
}

pub fn answer() -> u8 {
    42
}

pub fn nothing(_x: i32) {}

pub fn divide(a: i64, b: i64) -> i64 {
    a / b // panics when b is 0
}

/// Uses `crate::` paths: the user's file is a real crate root.
pub fn doubled(x: i64) -> i64 {
    crate::helpers::twice(x)
}

mod helpers {
    pub fn twice(x: i64) -> i64 {
        x * 2
    }
}
