// every list form Rust can take and return (copying path).

pub fn total(xs: &[f64]) -> f64 {
    xs.iter().sum()
}

pub fn sum_list(v: Vec<i64>) -> i64 {
    v.iter().sum()
}

pub fn evens(n: usize) -> Vec<u32> {
    (0..n as u32).map(|i| 2 * i).collect()
}

pub fn small(v: Vec<i8>) -> Vec<i16> {
    v.iter().map(|&x| x as i16 * 2).collect()
}

pub fn flags(v: &[bool]) -> Vec<bool> {
    v.iter().map(|b| !b).collect()
}

pub fn shout_all(words: &[String]) -> Vec<String> {
    words.iter().map(|w| w.to_uppercase()).collect()
}

pub fn join(words: Vec<String>, sep: &str) -> String {
    words.join(sep)
}

pub fn lengths(blobs: Vec<Vec<u8>>) -> Vec<usize> {
    blobs.iter().map(Vec::len).collect()
}

pub fn chunks(data: &[u8], size: usize) -> Vec<Vec<u8>> {
    data.chunks(size.max(1)).map(<[u8]>::to_vec).collect()
}

pub fn transpose(rows: Vec<Vec<i64>>) -> Vec<Vec<i64>> {
    let w = rows.first().map_or(0, Vec::len);
    (0..w).map(|c| rows.iter().map(|r| r[c]).collect()).collect()
}

pub fn depth3(x: Vec<Vec<Vec<String>>>) -> usize {
    x.iter().flatten().flatten().map(String::len).sum()
}

pub fn grid(w: usize, h: usize) -> Vec<Vec<Vec<f32>>> {
    vec![vec![vec![0.5; 2]; w]; h]
}

pub fn parse_all(items: &[String]) -> Result<Vec<f64>, String> {
    items.iter().map(|s| s.parse::<f64>().map_err(|e| format!("{s:?}: {e}"))).collect()
}

pub fn nth(v: Vec<i64>, i: usize) -> i64 {
    v[i]
}

pub fn empty() -> Vec<String> {
    Vec::new()
}
