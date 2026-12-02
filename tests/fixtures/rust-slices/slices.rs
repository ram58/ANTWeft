//! numeric lists passed zero-copy from buffers (array.array, memoryview, NumPy).

pub fn total(xs: &[f64]) -> f64 {
    xs.iter().sum()
}

/// Where the slice's items live, to prove no copy was made.
pub fn addr(xs: &[f64]) -> usize {
    xs.as_ptr() as usize
}

pub fn sum_i32(xs: &[i32]) -> i64 {
    xs.iter().map(|&x| x as i64).sum()
}

pub fn sum_u16(xs: &[u16]) -> u64 {
    xs.iter().map(|&x| x as u64).sum()
}

pub fn sum_i64(xs: Vec<i64>) -> i64 {
    xs.iter().sum()
}

pub fn total_f32(xs: Vec<f32>) -> f32 {
    xs.iter().sum()
}

pub fn row_sums(m: Vec<Vec<f64>>) -> Vec<f64> {
    m.iter().map(|r| r.iter().sum()).collect()
}
