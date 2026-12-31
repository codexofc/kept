//! Near-duplicate notes, read from the vectors. Two active notes whose chunks are
//! almost identical in vector space say the same thing twice. No model is opened.

use crate::vectors::Vector;
use std::collections::HashMap;

/// A pair of notes and the maximal cosine between their chunks.
pub type Pair = (f32, String, String);

/// Pairs of notes with two chunks above `threshold`, closest first, from the path and the
/// vector of each chunk.
pub fn near_duplicates(chunks: &[(&str, Vector)], threshold: f32) -> Vec<Pair> {
    let mut best: HashMap<(&str, &str), f32> = HashMap::new();
    for (i, (pa, va)) in chunks.iter().enumerate() {
        for (pb, vb) in &chunks[i + 1..] {
            if pa == pb {
                continue;
            }
            let s = va.cosine(*vb);
            if s < threshold {
                continue;
            }
            let key = if pa < pb { (*pa, *pb) } else { (*pb, *pa) };
            let e = best.entry(key).or_insert(0.0);
            if s > *e {
                *e = s;
            }
        }
    }
    let mut out: Vec<Pair> = best.into_iter().map(|((a, b), s)| (s, a.to_string(), b.to_string())).collect();
    out.sort_by(|x, y| y.0.total_cmp(&x.0).then_with(|| x.1.cmp(&y.1)));
    out
}
