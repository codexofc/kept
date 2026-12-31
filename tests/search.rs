//! Ranking is what the agent sees. A good note in ninth position is buried, not found.

use kept::cosine;
use kept::similarity::{Common, Scale};

#[test]
fn identical_vectors_have_a_cosine_of_one() {
    let v = vec![0.3, 0.4, 0.5];
    assert!((cosine(&v, &v) - 1.0).abs() < 1e-6);
}

#[test]
fn orthogonal_vectors_have_a_null_cosine() {
    assert!(cosine(&[1.0, 0.0], &[0.0, 1.0]).abs() < 1e-6);
}

#[test]
fn magnitude_does_not_change_the_cosine() {
    assert!((cosine(&[1.0, 2.0, 3.0], &[10.0, 20.0, 30.0]) - 1.0).abs() < 1e-6);
}

#[test]
fn a_null_vector_does_not_divide_by_zero() {
    assert_eq!(cosine(&[0.0, 0.0], &[1.0, 1.0]), 0.0);
}

fn note(passages: &[(Option<f32>, f32)]) -> Common {
    let mut common = Common::default();
    passages.iter().for_each(|&(cosine, words)| common.passage(cosine.map(|c| (c, 0.0)), cosine.is_some(), words));
    common
}

fn score(passages: &[(Option<f32>, f32)]) -> Option<f32> {
    note(passages).score(Scale { terms: 0.0, words: 0.1, guess: 0.8 })
}

#[test]
fn a_note_counts_by_its_best_passage_on_each_side() {
    // Maximum, not mean: a note whose ONE passage answers exactly is a good answer.
    let long = [(Some(0.1), 0.0), (Some(0.7), 0.2), (Some(0.2), 0.5)];
    assert_eq!(note(&long), Common { cosine: Some(0.7), words: 0.5, ..Common::default() });
    assert_eq!(score(&long), Some(0.7 + 0.1 * 0.5));
    assert_eq!(score(&[(Some(-0.2), 0.0)]), Some(-0.2));
    let mut asked = note(&long);
    asked.meaning(Some((0.9, 0.0)));
    asked.meaning(None);
    assert_eq!((asked.cosine, asked.words), (Some(0.9), 0.5), "a question written with the note counts for its meaning");
}

#[test]
fn the_terms_are_a_side_of_their_own() {
    let mut common = Common::default();
    for (cosine, terms) in [(0.7, 2.0), (0.2, 9.0), (0.5, 0.0)] {
        common.passage(Some((cosine, terms)), true, 0.0);
    }
    assert_eq!((common.cosine, common.terms), (Some(0.7), 9.0));
    assert_eq!(common.score(Scale { terms: 0.1, words: 0.1, guess: 0.8 }), Some(0.7 + 0.1 * 9.0));
    // A passage that waits for its vector has no terms either: `guess` counts for both.
    common.passage(None, false, 1.0);
    assert_eq!(common.score(Scale { terms: 0.1, words: 0.1, guess: 1.8 }), Some(1.8 + 0.1));
}

#[test]
fn a_passage_without_a_vector_counts_by_its_words() {
    assert_eq!(score(&[(None, 1.0)]), Some(0.8 + 0.1), "as close as the closest note, at best");
    assert_eq!(score(&[(None, 0.5)]), Some(0.4 + 0.05));
    assert_eq!(score(&[(Some(0.3), 0.2), (None, 1.0)]), Some(0.8 + 0.1), "a paragraph just added to a note");
    assert_eq!(score(&[(Some(0.7), 1.0), (None, 0.2)]), Some(0.7 + 0.1), "it takes nothing from the others");
    assert_eq!(score(&[(None, 0.0)]), None, "nothing says that it is about this");
    assert_eq!(score(&[]), None);
    assert_eq!(note(&[(None, 1.0)]).cosine, None, "the thresholds are not fooled");
}
