//! What this memory has close together, to judge by eye what `Closeness` lets through:
//! everything above the threshold of the model that answers, then the twenty just below. It
//! writes nothing.
//!
//!     KEPT_ROOT=<root> cargo run --release --example closeness -- duplicates
//!     KEPT_ROOT=<root> cargo run --release --example closeness -- lessons
//!     KEPT_ROOT=<root> cargo run --release --example closeness -- questions
//!
//! `duplicates` are pairs of active notes, `lessons` what a note is shown with, `questions`
//! the last two thousand searches next to the queries that were learned.
use kept::duplicates::near_duplicates;
use kept::embedder::Embedder;
use kept::store::{text_hash, Store};
use kept::upkeep::file_of;
use kept::vectors::{Vector, Vectors};

/// How many searches are read again, the last ones: ten milliseconds each.
const RECENT: usize = 2_000;
/// How many are shown under the threshold.
const BELOW: usize = 20;

fn main() -> Result<(), String> {
    let what = std::env::args().nth(1).unwrap_or_default();
    let store = Store::existing(&kept::paths::root())?.ok_or("no database, run `kept import`")?;
    let (row, dir) = store.answering()?.ok_or("no model has read this memory, run `kept index`")?;
    let model = Embedder::load(&dir)?;
    let mut vectors = Vectors::new(model.dim());
    store.vectors_after(row, 0, |text| vectors.push(text))?;
    let close = model.closeness();
    let notes: Vec<_> = store.passages_since(0)?.into_iter().filter(|(e, _)| e.note.is_active()).collect();
    let paths: Vec<String> = notes.iter().map(|(e, _)| file_of(&e.key)).collect();
    let of = |i: usize| notes[i].1.iter().filter_map(|p| vectors.get((false, p.hash))).collect::<Vec<Vector>>();

    let (threshold, mut pairs) = match what.as_str() {
        "duplicates" => {
            let chunks: Vec<(&str, Vector)> = (0..notes.len()).flat_map(|i| of(i).into_iter().map(|v| (paths[i].as_str(), v)).collect::<Vec<_>>()).collect();
            (close.duplicate, near_duplicates(&chunks, close.duplicate - 0.15))
        }
        "lessons" => {
            let lessons: Vec<usize> = (0..notes.len()).filter(|&i| notes[i].0.note.field("type") == Some("feedback")).collect();
            let mut pairs = Vec::new();
            for i in 0..notes.len() {
                let ours = of(i);
                let closest = |j: usize| of(j).into_iter().flat_map(|v| ours.iter().map(move |o| o.cosine(v))).reduce(f32::max);
                let mut near: Vec<_> = lessons.iter().filter(|&&j| j != i).filter_map(|&j| Some((closest(j)?, paths[i].clone(), paths[j].clone()))).collect();
                near.sort_by(|a, b| b.0.total_cmp(&a.0));
                pairs.extend(near.into_iter().take(4));
            }
            (close.lesson, pairs)
        }
        "questions" => {
            let learned = store.feedback()?;
            let mut pairs = Vec::new();
            for query in store.searched(RECENT)? {
                let asked = model.encode_query(&query)?.vector;
                let near = learned
                    .iter()
                    .filter(|p| p.query != query)
                    .filter_map(|p| Some((vectors.get((true, text_hash(&p.query)))?.with(&asked), query.clone(), format!("{} -> {}", p.query, p.path))));
                pairs.extend(near.filter(|(score, ..)| *score > close.same_question - 0.15));
            }
            (close.same_question, pairs)
        }
        other => return Err(format!("`{other}`: duplicates, lessons or questions")),
    };
    pairs.sort_by(|a, b| b.0.total_cmp(&a.0));
    let above = pairs.iter().filter(|(score, ..)| *score >= threshold).count();
    println!("{above} {what} from {threshold}, with {}\n", dir.display());
    for (n, (score, a, b)) in pairs.iter().take(above + BELOW).enumerate() {
        if n == above {
            println!("\n---- not taken\n");
        }
        println!("{score:.3}  {a}\n       {b}");
    }
    Ok(())
}
