// Leak check (check 3): lists in and out, through every boundary form.

pub fn transpose(rows: Vec<Vec<i64>>) -> Vec<Vec<i64>> {
    let w = rows.first().map_or(0, Vec::len);
    (0..w).map(|c| rows.iter().map(|r| r[c]).collect()).collect()
}

pub fn shout_all(words: &[String]) -> Vec<String> {
    words.iter().map(|w| w.to_uppercase()).collect()
}

pub fn chunks(data: &[u8], size: usize) -> Vec<Vec<u8>> {
    data.chunks(size.max(1)).map(<[u8]>::to_vec).collect()
}

pub fn parse_all(items: &[String]) -> Result<Vec<f64>, String> {
    items.iter().map(|s| s.parse::<f64>().map_err(|e| e.to_string())).collect()
}

// buffers, zero-copy or copied before the GIL is released.
pub fn row_sums(m: Vec<Vec<f64>>) -> Vec<f64> {
    m.iter().map(|r| r.iter().sum()).collect()
}

// options and enums.
pub enum Color {
    Red,
    Green = 5,
}

pub fn split_opt(s: Option<&str>) -> Option<Vec<String>> {
    s.map(|s| s.split(' ').map(str::to_string).collect())
}

pub fn swap(xs: Vec<Option<Color>>) -> Vec<Option<Color>> {
    xs.into_iter()
        .map(|c| c.map(|c| match c { Color::Red => Color::Green, Color::Green => Color::Red }))
        .collect()
}

// records holding text, lists, options and other records.
pub struct Item {
    pub name: String,
    pub sizes: Vec<f64>,
    pub note: Option<String>,
}

pub struct Order {
    pub id: u32,
    pub items: Vec<Item>,
    pub color: Color,
}

pub fn restock(o: &Order) -> Order {
    Order {
        id: o.id + 1,
        items: o
            .items
            .iter()
            .map(|i| Item { name: i.name.to_uppercase(), sizes: i.sizes.clone(), note: Some("again".into()) })
            .collect(),
        color: Color::Green,
    }
}

// objects, created and dropped every round.
pub struct Bag {
    words: Vec<String>,
}

impl Bag {
    pub fn new(first: &str) -> Self {
        Bag { words: vec![first.to_string()] }
    }

    pub fn push(&mut self, w: &str) -> usize {
        self.words.push(w.to_string());
        self.words.len()
    }

    pub fn all(&self) -> Vec<String> {
        self.words.clone()
    }

    pub fn fail(&self) -> Result<String, String> {
        Err(format!("{} words", self.words.len()))
    }
}

// maps and sets.
pub fn tally(words: Vec<String>) -> std::collections::HashMap<String, i64> {
    let mut m = std::collections::HashMap::new();
    for w in words {
        *m.entry(w).or_insert(0) += 1;
    }
    m
}

pub fn keys_of(m: &std::collections::HashMap<String, Vec<i64>>) -> std::collections::BTreeSet<String> {
    m.keys().cloned().collect()
}

/// Callbacks: text and lists out to Python and back.
pub fn relabel(words: Vec<String>, f: impl Fn(&str) -> String) -> Vec<String> {
    words.iter().map(|w| f(w)).collect()
}

pub fn map_rows(rows: Vec<Vec<i64>>, f: impl Fn(Vec<i64>) -> Vec<i64>) -> Vec<Vec<i64>> {
    rows.into_iter().map(f).collect()
}
