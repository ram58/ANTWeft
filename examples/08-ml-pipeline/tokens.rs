//! ```cargo
//! [dependencies]
//! ndarray = "0.16"
//! ```
use ndarray::Array2;

const CLS: i64 = 1;
const SEP: i64 = 2;
const VOCAB: u64 = 30_000;

/// Splits each text into lower-case words, maps each word to an id (FNV-1a hash), and returns
/// a `len(texts) x max_len` matrix: `[CLS] words.. [SEP]`, padded with 0.
pub fn encode(texts: Vec<String>, max_len: usize) -> Array2<i64> {
    let mut ids = Array2::<i64>::zeros((texts.len(), max_len));
    for (row, text) in texts.iter().enumerate() {
        let mut col = 0;
        let mut put = |id: i64, col: &mut usize| {
            if *col < max_len {
                ids[[row, *col]] = id;
                *col += 1;
            }
        };
        put(CLS, &mut col);
        for word in text.split_whitespace() {
            if col + 1 >= max_len {
                break;
            }
            let mut h: u64 = 0xcbf29ce484222325;
            for b in word.to_lowercase().bytes() {
                h = (h ^ u64::from(b)).wrapping_mul(0x100000001b3);
            }
            put(3 + (h % VOCAB) as i64, &mut col);
        }
        put(SEP, &mut col);
    }
    ids
}
