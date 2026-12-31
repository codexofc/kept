//! Retrieval benchmark on the delivered code path, without the command line around it.
//!
//! Families are reported SEPARATELY and never merged into one score. The metric
//! that counts is whether the expected NOTE is among the five returned, since that
//! is what `kept search` shows; the second says whether the right passage was
//! the one put forward for that note.
//!
//! Queries come from a JSON file (`KEPT_BENCH`, default `<root>/.kept/bench-queries.json`)
//! of the form `{"family": [{"path": "...", "ordinal": 0, "query": "..."}]}`. Write
//! them blind: the author sees only the target passage, never the title.
//!
//! Variants, by environment variable, on the same index:
//! `KEPT_WORDS=0` leaves out the words, `KEPT_LEARN=0` what was learned, which earlier
//! runs of the same queries would have taught. `KEPT_LEXICAL=1` is a words-only baseline.

use kept::check::link_key;
use kept::engine::Engine;
use kept::note::Note;
use kept::place::Place;
use kept::store::Store;
use kept::upkeep::file_of;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;

#[derive(serde::Deserialize)]
struct Case {
    path: String,
    ordinal: usize,
    query: String,
    /// Other notes that answer as well, found by reading them.
    #[serde(default)]
    also: Vec<String>,
}

fn main() {
    let (root, model) = (kept::paths::root(), kept::paths::model_dir());
    let store = Store::existing(&root).expect("database").expect("no database, run `kept import`");
    let passages = store.passages_since(0).expect("notes");
    let notes: HashMap<String, Note> = passages.iter().map(|(e, _)| (file_of(&e.key), e.note.clone())).collect();
    let engine = Engine::open(&root, &model, store).expect("engine");
    engine.embed().expect("vectors");

    // The words-only baseline: the best passage per note, the archived ones left out.
    let places: Vec<(String, usize, String)> = passages
        .iter()
        .filter(|(e, _)| e.note.is_active())
        .flat_map(|(e, passages)| passages.iter().enumerate().map(|(i, p)| (file_of(&e.key), i, e.text(p))))
        .collect();
    let words = std::env::var("KEPT_LEXICAL").is_ok().then(|| kept::words::Words::new(places.iter().map(|(.., text)| text)));
    let find = |query: &str| -> Vec<(String, usize)> {
        let Some(words) = &words else {
            return engine.find(query, true, 5, &Place::default()).expect("search").0.into_iter().take(5).map(|f| (f.path, f.ordinal)).collect();
        };
        let mut hits: Vec<(f32, &(String, usize, String))> = words.scores(query).into_iter().zip(&places).filter(|(score, _)| *score > 0.0).collect();
        hits.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(b.1)));
        let mut seen = HashSet::new();
        hits.into_iter().filter(|(_, (path, ..))| seen.insert(path)).take(5).map(|(_, (path, i, _))| (path.clone(), *i)).collect()
    };

    let bench = std::env::var("KEPT_BENCH").map(PathBuf::from).unwrap_or_else(|_| kept::paths::state_dir(&root).join("bench-queries.json"));
    let raw = std::fs::read_to_string(&bench).unwrap_or_else(|e| panic!("{}: {e}", bench.display()));
    let cases: BTreeMap<String, Vec<Case>> = serde_json::from_str(&raw).expect("unreadable queries");

    println!("# model {}, {} vectors\n", model.file_name().unwrap().to_string_lossy(), engine.vectors().expect("vectors"));
    println!("{:<12} {:>6} {:>8} {:>8} {:>10} {:>12}", "family", "cases", "top 1", "top 5", "passage", "top 5 tol.");
    for (family, list) in &cases {
        let (mut first, mut top5, mut right_passage, mut tolerant) = (0usize, 0usize, 0usize, 0usize);
        let mut misses: Vec<&str> = Vec::new();
        for case in list {
            let hits = find(&case.query);
            let accepted = accepted_paths(&notes, &case.path);
            tolerant += usize::from(hits.iter().any(|(path, _)| accepted.contains(path)));
            right_passage += usize::from(hits.contains(&(case.path.clone(), case.ordinal)));
            match hits.iter().position(|(path, _)| *path == case.path || case.also.contains(path)) {
                Some(rank) => {
                    first += usize::from(rank == 0);
                    top5 += 1;
                }
                None => misses.push(&case.query),
            }
        }
        let share = |n: usize| n as f32 * 100.0 / list.len() as f32;
        println!("{family:<12} {:>6} {:>7.0}% {:>7.0}% {:>9.0}% {:>11.0}%", list.len(), share(first), share(top5), share(right_passage), share(tolerant));
        for m in &misses {
            println!("             missed: {m}");
        }
    }
}

/// The expected note, plus those it cross-references ("See also") and the one that
/// replaces it: right answers to the same question.
fn accepted_paths(notes: &HashMap<String, Note>, path: &str) -> HashSet<String> {
    let mut out = HashSet::from([path.to_string()]);
    let Some(note) = notes.get(path) else { return out };
    let see_also = note.body().lines().filter(|l| l.starts_with("See also") || l.starts_with("Voir aussi"));
    let links = see_also.chain(note.field("superseded_by")).flat_map(|text| text.split("[[").skip(1)).filter_map(|rest| rest.split_once("]]"));
    let wanted: HashSet<String> = links.map(|(link, _)| link_key(link.split(['|', '#']).next().unwrap_or("").trim())).collect();
    out.extend(
        notes
            .iter()
            .filter(|(p, n)| wanted.contains(&kept::engine::link_to(p)) || n.field("name").is_some_and(|n| wanted.contains(&link_key(n))))
            .map(|(p, _)| p.clone()),
    );
    out
}
