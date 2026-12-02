//! The same three functions as the C-ABI shim, written the usual PyO3 way.

use pyo3::buffer::PyBuffer;
use pyo3::prelude::*;

#[pyfunction]
fn add(a: i64, b: i64) -> i64 {
    a.wrapping_add(b)
}

#[pyfunction]
fn sum_bytes(data: &[u8]) -> u64 {
    data.iter().map(|&b| b as u64).sum()
}

#[pyfunction]
fn count_chars(s: &str) -> u64 {
    s.chars().count() as u64
}

// M2 step 3 reference: the usual PyO3 way to take and return lists.
#[pyfunction]
fn sum_list(v: Vec<i64>) -> i64 {
    v.iter().sum()
}

#[pyfunction]
fn floats(n: usize) -> Vec<f64> {
    (0..n).map(|i| i as f64 * 0.5).collect()
}

#[pyfunction]
fn total(xs: Vec<f64>) -> f64 {
    xs.iter().sum()
}

// M2 step 4 reference: the usual PyO3 way to take a buffer of f64 without copying.
#[pyfunction]
fn total_buf(py: Python<'_>, xs: PyBuffer<f64>) -> PyResult<f64> {
    let cells = xs
        .as_slice(py)
        .ok_or_else(|| pyo3::exceptions::PyTypeError::new_err("not a contiguous buffer"))?;
    Ok(cells.iter().map(|c| c.get()).sum())
}

// M2 step 6 reference: the usual PyO3 record.
#[pyclass(frozen, get_all)]
struct Point {
    x: f64,
    y: f64,
}

#[pymethods]
impl Point {
    #[new]
    fn new(x: f64, y: f64) -> Self {
        Point { x, y }
    }
}

#[pyfunction]
fn points(n: usize) -> Vec<Point> {
    (0..n).map(|i| Point { x: i as f64, y: 0.5 }).collect()
}

#[pyfunction]
fn norm(p: PyRef<'_, Point>) -> f64 {
    (p.x * p.x + p.y * p.y).sqrt()
}

// M3 step 4 reference: the usual PyO3 class.
#[pyclass]
struct Counter {
    n: i64,
}

#[pymethods]
impl Counter {
    #[new]
    fn new(start: i64) -> Self {
        Counter { n: start }
    }

    fn add(&mut self, by: i64) -> i64 {
        self.n += by;
        self.n
    }

    fn get(&self) -> i64 {
        self.n
    }
}

// M3 step 6 reference: the usual PyO3 maps.
#[pyfunction]
fn dict_total(m: std::collections::HashMap<String, i64>) -> i64 {
    m.values().sum()
}

#[pyfunction]
fn dict_make(n: usize) -> std::collections::HashMap<String, i64> {
    (0..n).map(|i| (format!("k{i}"), i as i64)).collect()
}

/// M4 step 2's reference: call a Python function for each item, holding the GIL.
#[pyfunction]
fn apply(xs: Vec<i64>, f: Bound<'_, PyAny>) -> PyResult<Vec<i64>> {
    xs.into_iter().map(|x| f.call1((x,))?.extract()).collect()
}

#[pymodule]
fn pyo3_reference(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(add, m)?)?;
    m.add_function(wrap_pyfunction!(apply, m)?)?;
    m.add_function(wrap_pyfunction!(sum_bytes, m)?)?;
    m.add_function(wrap_pyfunction!(count_chars, m)?)?;
    m.add_function(wrap_pyfunction!(sum_list, m)?)?;
    m.add_function(wrap_pyfunction!(floats, m)?)?;
    m.add_function(wrap_pyfunction!(total, m)?)?;
    m.add_function(wrap_pyfunction!(total_buf, m)?)?;
    m.add_class::<Point>()?;
    m.add_class::<Counter>()?;
    m.add_function(wrap_pyfunction!(dict_total, m)?)?;
    m.add_function(wrap_pyfunction!(dict_make, m)?)?;
    m.add_function(wrap_pyfunction!(points, m)?)?;
    m.add_function(wrap_pyfunction!(norm, m)?)?;
    Ok(())
}
