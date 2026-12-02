//! Rust objects. Ordinary Rust: a struct with private fields and an `impl`.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};

static DROPS: AtomicUsize = AtomicUsize::new(0);
static SPINNING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether `spin` has started: the test closes the object only once it's running.
pub fn spinning() -> bool {
    SPINNING.load(Ordering::SeqCst)
}

pub struct Counter {
    n: i64,
    name: String,
}

impl Counter {
    pub fn new(start: i64) -> Self {
        Counter { n: start, name: format!("counter-{start}") }
    }

    pub fn zero() -> Counter {
        Counter::new(0)
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        text.trim().parse().map(Counter::new).map_err(|e| format!("not a number: {e}"))
    }

    pub fn version() -> &'static str {
        "1.0"
    }

    pub fn add(&mut self, by: i64) -> i64 {
        self.n += by;
        self.n
    }

    pub fn get(&self) -> i64 {
        self.n
    }

    pub fn name(&self) -> String {
        self.name.clone()
    }

    pub fn rename(&mut self, name: &str) {
        self.name = name.to_string();
    }

    pub fn absorb(&mut self, other: &Counter) -> i64 {
        self.n += other.n;
        self.n
    }

    pub fn split(&self) -> Option<Counter> {
        (self.n >= 2).then(|| Counter::new(self.n / 2))
    }

    pub fn checked(&self, limit: i64) -> Result<i64, String> {
        if self.n > limit { Err(format!("{} is over {limit}", self.n)) } else { Ok(self.n) }
    }

    pub fn crash(&self) -> i64 {
        let v: Vec<i64> = Vec::new();
        v[self.n as usize]
    }

    // antweft: release-gil
    pub fn spin(&mut self, steps: u64) -> i64 {
        SPINNING.store(true, Ordering::SeqCst);
        for _ in 0..steps {
            self.n = self.n.wrapping_mul(6364136223846793005).wrapping_add(1);
        }
        self.n
    }

    pub fn consume(self) -> i64 {
        self.n
    }
}

impl Drop for Counter {
    fn drop(&mut self) {
        DROPS.fetch_add(1, Ordering::SeqCst);
    }
}

pub fn drops() -> usize {
    DROPS.load(Ordering::SeqCst)
}

pub fn total(a: &Counter, b: &Counter) -> i64 {
    a.get() + b.get()
}

pub fn transfer(from: &mut Counter, to: &mut Counter, amount: i64) {
    from.n -= amount;
    to.n += amount;
}

/// A class with no constructor: made only by functions.
pub struct Inventory {
    items: BTreeMap<String, u32>,
}

impl Inventory {
    pub fn add(&mut self, item: &str, count: u32) -> u32 {
        let c = self.items.entry(item.to_string()).or_insert(0);
        *c += count;
        *c
    }

    pub fn names(&self) -> Vec<String> {
        self.items.keys().cloned().collect()
    }
}

pub fn empty_inventory() -> Inventory {
    Inventory { items: BTreeMap::new() }
}
