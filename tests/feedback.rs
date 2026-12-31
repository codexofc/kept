//! Learning must learn nothing from the engine itself, stay bounded, and decay.
use kept::embedder::Closeness;
use kept::feedback::{decay, learned_bonus, within_window, Pair, CAP, STEP};
use std::collections::HashMap;

const MODEL: Closeness = Closeness { answer: 0.7, lesson: 0.7, duplicate: 0.9, same_question: 0.85, window: 0.10, open: (0.0, 0.0) };

fn pair(query: &str, path: &str, count: u32, last_day: u64) -> Pair {
    Pair { query: query.into(), path: path.into(), source: "explicit".into(), count, last_day }
}

#[test]
fn the_bonus_is_capped_decays_and_only_applies_to_similar_queries() {
    let sim = |q: &str| Some(if q.starts_with('q') { 0.95 } else { 0.5 });
    let many = [pair("q", "a.md", 10, 9), pair("q again", "a.md", 10, 9), pair("far", "b.md", 1, 9)];
    let b = learned_bonus(&many, 9, &MODEL, sim);
    assert_eq!(b["a.md"], CAP * 0.10);
    assert!(!b.contains_key("b.md"), "a past query too different brings nothing");
    // One fresh pair: STEP of the window times the similarity times one third.
    let one = [pair("q", "a.md", 1, 100)];
    let b = learned_bonus(&one, 100, &MODEL, sim);
    assert!((b["a.md"] - STEP * 0.10 * 0.95 / 3.0).abs() < 1e-6, "{b:?}");
    // Sixty days later, half.
    let b = learned_bonus(&one, 160, &MODEL, sim);
    assert!((b["a.md"] - STEP * 0.10 * 0.95 / 3.0 * 0.5).abs() < 1e-6, "{b:?}");
    assert!((decay(0, 60) - 0.5).abs() < 1e-6);
    assert!(learned_bonus(&one, 100, &MODEL, |_| None).is_empty(), "a query that is not embedded yet");
}

#[test]
fn the_bonus_never_lifts_a_far_note() {
    let bonus: HashMap<String, f32> = [("near.md".to_string(), 0.05), ("far.md".to_string(), 0.05)].into_iter().collect();
    let base: HashMap<String, f32> = [("top.md".to_string(), 0.80), ("near.md".to_string(), 0.72), ("far.md".to_string(), 0.55)].into_iter().collect();
    let kept = within_window(bonus, &base, &MODEL);
    assert!(kept.contains_key("near.md") && !kept.contains_key("far.md"), "{kept:?}");
}
