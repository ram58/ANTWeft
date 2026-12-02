//! maps and sets.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

pub enum Color {
    Red,
    Green,
}

pub struct Inventory {
    pub name: String,
    pub stock: BTreeMap<String, u32>,
    pub tags: BTreeSet<String>,
}

pub fn count(words: Vec<String>) -> BTreeMap<String, i64> {
    let mut m = BTreeMap::new();
    for w in words {
        *m.entry(w).or_insert(0) += 1;
    }
    m
}

pub fn total(m: &HashMap<String, i64>) -> i64 {
    m.values().sum()
}

pub fn invert(m: HashMap<String, i64>) -> BTreeMap<i64, String> {
    m.into_iter().map(|(k, v)| (v, k)).collect()
}

pub fn groups(m: BTreeMap<String, Vec<i64>>) -> BTreeMap<String, i64> {
    m.into_iter().map(|(k, v)| (k, v.iter().sum())).collect()
}

pub fn unique(xs: Vec<i64>) -> BTreeSet<i64> {
    xs.into_iter().collect()
}

pub fn common(a: &HashSet<String>, b: &BTreeSet<String>) -> BTreeSet<String> {
    a.iter().filter(|x| b.contains(*x)).cloned().collect()
}

pub fn colors(m: HashMap<i32, Color>) -> usize {
    m.values().filter(|c| matches!(c, Color::Red)).count()
}

pub fn pick(m: BTreeMap<String, Option<f64>>) -> Vec<f64> {
    m.into_values().flatten().collect()
}

pub fn rows(n: usize) -> Vec<BTreeMap<String, usize>> {
    (0..n).map(|i| BTreeMap::from([("i".to_string(), i), ("sq".to_string(), i * i)])).collect()
}

pub fn restock(inv: Inventory) -> Inventory {
    let mut stock = inv.stock;
    for v in stock.values_mut() {
        *v += 10;
    }
    let mut tags = inv.tags;
    tags.insert("restocked".into());
    Inventory { name: inv.name, stock, tags }
}

pub fn maybe(found: bool) -> Option<HashMap<String, bool>> {
    found.then(|| HashMap::from([("yes".to_string(), true)]))
}

pub fn empty() -> HashMap<String, String> {
    HashMap::new()
}
