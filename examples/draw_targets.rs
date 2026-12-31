//! Draws benchmark targets and exposes ONLY the target passage.
//!
//! Blindness keeps the benchmark honest: an author who sees the title slips the
//! topic into the query and measures the heading again. Two families, drawn
//! separately: "note" targets the topic of a note, "detail" targets a passage in
//! the second half of its note, where an index by heading never looked.
//! Output: a JSON skeleton to fill in the `query` fields by hand.

use std::collections::BTreeMap;

/// Reproducible generator (xorshift64): a draw that changes at every run compares nothing.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

fn main() {
    let store = kept::store::Store::existing(&kept::paths::root()).expect("database").expect("no database, run `kept import`");
    let per_family: usize = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(30);
    let seed: u64 = std::env::args().nth(2).and_then(|s| s.parse().ok()).unwrap_or(0x5EED_1234_ABCD_0001);

    let mut notes: Vec<(String, String)> = Vec::new();
    let mut details: Vec<(String, usize, String)> = Vec::new();
    for (entry, passages) in store.passages_since(0).expect("notes") {
        let path = kept::upkeep::file_of(&entry.key);
        let field = |key| entry.note.field(key).unwrap_or_default();
        // Without the title, which would give the topic away.
        let title = kept::chunking::context(field("name"), field("description")).len();
        let mut texts = passages.iter().map(|p| entry.text(p)[title..].to_string());
        let Some(opening) = texts.next() else { continue };
        notes.push((path.clone(), opening));
        let second_half = (1..).zip(texts).skip((passages.len() / 2).max(1) - 1);
        details.extend(second_half.filter(|(_, text)| text.len() > 200).map(|(ordinal, text)| (path.clone(), ordinal, text)));
    }
    eprintln!("pools: {} notes, {} second-half passages", notes.len(), details.len());

    let mut rng = Rng(seed);
    let mut out: BTreeMap<String, Vec<serde_json::Value>> = BTreeMap::new();
    let draw = |rng: &mut Rng, n: usize, len: usize| -> Vec<usize> {
        let mut seen = std::collections::BTreeSet::new();
        let mut drawn = Vec::new();
        while drawn.len() < n.min(len) {
            let i = rng.below(len);
            if seen.insert(i) {
                drawn.push(i);
            }
        }
        drawn
    };
    let picked = draw(&mut rng, per_family, notes.len());
    out.insert(
        "note".into(),
        picked
            .iter()
            .map(|&i| serde_json::json!({"path": notes[i].0, "ordinal": 0, "passage": notes[i].1.chars().take(700).collect::<String>(), "query": ""}))
            .collect(),
    );
    let picked = draw(&mut rng, per_family, details.len());
    out.insert("detail".into(), picked.iter().map(|&i| serde_json::json!({"path": details[i].0, "ordinal": details[i].1, "passage": details[i].2.chars().take(700).collect::<String>(), "query": ""})).collect());
    println!("{}", serde_json::to_string_pretty(&out).unwrap());
}
