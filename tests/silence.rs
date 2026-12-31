//! What is worth saying is what does better than the questions of the memory that have no
//! answer in it.
use kept::silence::{Asked, Level, Usual};

/// A hundred questions without an answer, from the least close to the closest.
fn cases(shift: f32) -> Vec<[f32; 3]> {
    (0..100).map(|n| n as f32 / 100.0).map(|x| [shift + 0.2 * x, 5.0 + 3.0 * x, 0.3 + 0.4 * x]).collect()
}

/// What the case at this rank has.
fn at(shift: f32, rank: f32) -> [f32; 3] {
    [shift + 0.2 * rank, 5.0 + 3.0 * rank, 0.3 + 0.4 * rank]
}

fn level(usual: &Usual, numbers: [f32; 3]) -> Level {
    usual.level(usual.share(numbers))
}

#[test]
fn an_answer_does_better_than_most_questions_without_one() {
    let usual = Usual::new(&cases(0.4), Asked::Questions);
    let levels = [0.0, 0.09, 0.11, 0.49, 0.51, 0.68, 0.71, 2.0].map(|rank| level(&usual, at(0.4, rank)));
    let expected = [Level::Nothing, Level::Nothing, Level::Faint, Level::Faint, Level::Related, Level::Related, Level::Answers, Level::Answers];
    assert_eq!(levels, expected);
    assert_eq!(level(&Usual::new(&cases(0.4), Asked::Descriptions), at(0.4, 0.51)), Level::Answers);
}

#[test]
fn the_share_is_the_place_among_the_questions_without_an_answer() {
    let usual = Usual::new(&cases(0.4), Asked::Questions);
    for (rank, share) in [(-1.0, 0.0), (0.0, 0.0), (0.33, 1.0 / 3.0), (0.495, 0.5), (0.99, 1.0), (3.0, 1.0)] {
        assert!((usual.share(at(0.4, rank)) - share).abs() < 1e-3, "{rank}: {}", usual.share(at(0.4, rank)));
    }
}

#[test]
fn each_memory_has_its_own_threshold() {
    let (near, far) = (Usual::new(&cases(0.7), Asked::Questions), Usual::new(&cases(0.3), Asked::Questions));
    let numbers = at(0.5, 0.5);
    assert_eq!((level(&near, numbers), level(&far, numbers)), (Level::Nothing, Level::Answers), "the same numbers are poor here, and good there");
    assert_eq!(near, Usual::new(&cases(0.7), Asked::Questions), "the same memory, the same threshold");
}

#[test]
fn a_side_that_never_moves_counts_for_nothing() {
    // A model that finds no terms: that side is 0 for every question.
    let flat: Vec<[f32; 3]> = cases(0.4).into_iter().map(|[c, _, w]| [c, 0.0, w]).collect();
    let usual = Usual::new(&flat, Asked::Questions);
    let [cosine, _, words] = at(0.4, 0.81);
    assert_eq!(level(&usual, [cosine, 0.0, words]), Level::Answers);
    let same = Usual::new(&[[0.5, 1.0, 0.2]; 20], Asked::Questions);
    assert_eq!(level(&same, [0.5, 1.0, 0.2]), Level::Answers, "nothing is divided by zero");
}
