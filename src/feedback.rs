//! Learning from usage without self-confirmation.
//!
//! A feedback loop that reinforces what the engine itself ranked first turns an
//! early mistake into a fixed point. Nothing here is learned from the engine's own
//! results. Two signals only, both external:
//!
//! - **explicit**: someone says "for this query, this note";
//! - **missed**: after a search, a note the search did not show was read. Reading a
//!   note that was already shown teaches nothing.
//!
//! The influence is bounded three times: a capped bonus, applied only to candidates
//! already close to the top, decaying by half every sixty days.

use crate::embedder::Closeness;
use std::collections::HashMap;

/// Bonus per confirmed pair, before decay and cap, as a share of the window of the model: how
/// far from the closest note another one may be the right one.
pub const STEP: f32 = 0.3;
/// Cap of the learned bonus for one note, the same way.
pub const CAP: f32 = 0.5;
/// Half-life of a feedback pair, in days.
pub const HALF_LIFE_DAYS: f32 = 60.0;

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize, PartialEq)]
pub struct Pair {
    pub query: String,
    pub path: String,
    /// `explicit` or `missed`.
    pub source: String,
    pub count: u32,
    /// Civil day (seconds since the epoch / 86 400) of the last confirmation.
    pub last_day: u64,
}

pub fn decay(last_day: u64, today: u64) -> f32 {
    let age = today.saturating_sub(last_day) as f32;
    0.5f32.powf(age / HALF_LIFE_DAYS)
}

/// The learned bonus per note, from past queries close to the current one.
/// `similarity` gives the cosine between the current query and a past one.
pub fn learned_bonus<F: Fn(&str) -> Option<f32>>(pairs: &[Pair], today: u64, close: &Closeness, similarity: F) -> HashMap<String, f32> {
    let mut out: HashMap<String, f32> = HashMap::new();
    for p in pairs {
        let Some(sim) = similarity(&p.query) else { continue };
        if sim < close.same_question {
            continue;
        }
        let strength = (p.count.min(3) as f32) / 3.0;
        let bonus = STEP * close.window * sim * strength * decay(p.last_day, today);
        let e = out.entry(p.path.clone()).or_insert(0.0);
        *e = (*e + bonus).min(CAP * close.window);
    }
    out
}

/// Keeps the bonus only for notes already within the window of the top score: it
/// breaks ties, it never lifts a distant note.
pub fn within_window(bonus: HashMap<String, f32>, base_scores: &HashMap<String, f32>, close: &Closeness) -> HashMap<String, f32> {
    let top = base_scores.values().cloned().fold(f32::MIN, f32::max);
    bonus.into_iter().filter(|(path, _)| base_scores.get(path).is_some_and(|s| top - s <= close.window)).collect()
}
