//! The terms of a text: the strongest are kept, on one byte each, and what a question shares
//! with every text comes out as if they had been multiplied one by one.
mod model;

use kept::sparse::{read, Sparse, Terms, TERMS};
use kept::vectors::{Row, Vectors};

/// Terms spread over a vocabulary, always the same ones.
fn some(count: usize, seed: u64) -> Terms {
    let mut x = seed;
    let mut next = |below: u64| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x % below
    };
    let mut terms: Terms = (0..count).map(|_| (next(30_522) as u16, 0.01 + next(1_000_000) as f32 / 400_000.0)).collect();
    terms.sort_unstable_by_key(|t| t.0);
    terms.dedup_by_key(|t| t.0);
    terms
}

fn sharing(question: &Terms, text: &Terms) -> f32 {
    let weight = |term| text.iter().find(|(t, _)| *t == term).map_or(0.0, |(_, w)| *w);
    question.iter().map(|(term, w)| w * weight(*term)).sum()
}

#[test]
fn the_strongest_are_kept_in_order_and_lose_less_than_a_hundredth() {
    let all = some(900, 0x2545_F491_4F6C_DD1D);
    let kept = Sparse::of(all.clone());
    assert_eq!((kept.terms.len(), kept.weights.len()), (TERMS, TERMS));
    assert!(kept.terms.is_sorted());
    let weight = |term: u16| all.iter().find(|(t, _)| *t == term).unwrap().1;
    let least = kept.terms.iter().map(|t| weight(*t)).fold(f32::MAX, f32::min);
    assert_eq!(all.iter().filter(|(_, w)| *w > least).count(), TERMS - 1, "nothing stronger was left out");
    for (term, w) in kept.terms.iter().zip(&kept.weights) {
        assert!((f32::from(*w) * kept.scale - weight(*term)).abs() < 0.01);
    }
}

#[test]
fn what_is_written_is_what_is_read() {
    let kept = Sparse::of(some(50, 7));
    let back: Vec<(u16, u8)> = read(&kept.bytes()).unwrap().collect();
    assert!(back.iter().map(|t| t.0).eq(kept.terms.iter().copied()) && back.iter().map(|t| t.1).eq(kept.weights.iter().copied()));
    assert_eq!(read(&[]).unwrap().count(), 0);
    assert!(read(&[1, 0, 9, 9]).is_none(), "not a whole number of terms");
    assert_eq!(Sparse::of(Vec::new()), Sparse::default());
    let faint = Sparse::of(vec![(3, 1.0), (4, 0.001)]);
    assert_eq!((faint.terms, faint.weights), (vec![3], vec![255]), "what rounds to nothing is not kept");
}

#[test]
fn a_question_shares_with_each_text_what_their_terms_say() {
    let texts: Vec<Terms> = (1..200u64).map(|n| some(n as usize * 2, n * 0x9E37_79B9)).collect();
    let mut all = Vectors::new(1);
    for (n, text) in texts.iter().enumerate() {
        let kept = Sparse::of(text.clone());
        all.push(&Row { name: (false, n as u128), scale: 1.0, v: &[1], terms_scale: kept.scale, terms: &kept.bytes() });
    }
    // One that has no terms, as another model leaves it.
    all.push(&Row { name: (false, 999), scale: 1.0, v: &[1], terms_scale: 0.0, terms: &[] });
    let question = some(60, 3);
    let found = all.sharing(&question);
    for (n, text) in texts.iter().enumerate() {
        let exact = sharing(&question, text);
        assert!((found[n] - exact).abs() <= 0.01 * exact.max(1.0), "{n}: {} {exact}", found[n]);
    }
    assert!(found.iter().filter(|s| **s > 0.0).count() > 20, "or this proves nothing");
    assert_eq!((found[199], all.sharing(&Vec::new()).iter().sum::<f32>()), (0.0, 0.0));
}

#[test]
fn both_graphs_give_the_same_vector_and_each_its_own_terms() {
    let dir = [kept::paths::model_dir(), kept::paths::model_dir_of(kept::paths::DEFAULT_MODEL_REPO)];
    let Some(dir) = dir.iter().find(|d| d.join(kept::models::QUESTIONS).exists()) else {
        model::absent("kept-embedding-v1");
        return;
    };
    let model = kept::embedder::Embedder::load(dir).unwrap();
    let text = "How do we roll back a deploy that broke the driver app?";
    let (note, question) = (model.encode_checked(text).unwrap(), model.encode_query(text).unwrap());
    let close = kept::cosine(&note.vector, &question.vector);
    assert!((close - 1.0).abs() < 1e-4, "{close}: a note just written is compared through the graph of the questions");
    assert_eq!(model.encode(text).unwrap(), question.vector);
    assert!(note.terms.len() > question.terms.len() && !question.terms.is_empty(), "{} {}", note.terms.len(), question.terms.len());
    assert!(note.terms.is_sorted_by_key(|t| t.0) && note.terms.iter().all(|t| t.1 > 0.0));
    // Closed and opened again, it says the same.
    model.close();
    assert_eq!(model.encode_query(text).unwrap(), question);
}
