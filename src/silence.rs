//! When to say nothing.
//!
//! Something is always the closest. Whether it answers cannot be read from how close it is:
//! the same number is a good sign in one memory and a bad one in another, which is about a
//! single subject. So each memory says what is usual in it. Its own questions are asked
//! again, each one without the note that answers it: that is what a question without an
//! answer looks like here, and an answer has to do better than most of them.
//!
//! The shares were set on a public memory of 523 notes, with 24 requests that a past decision
//! settles, 60 questions its notes answer and 45 messages it has nothing to do with. With the
//! questions of the notes, the decision is in what the hook gives for 18 of the 24, the
//! expected note for 54 of the 60, and 7 of the 45 get something, one of them a passage. With
//! the descriptions, 17 or 18, 50 and about 7.

use serde::{Deserialize, Serialize};

/// What a question has in common with the best of the notes, on each side: the closest
/// vector, the sum of the terms, the share of the words.
pub type Numbers = [f32; 3];

/// What each of them weighs, once they are on the same scale.
const WEIGHTS: Numbers = [1.0, 0.6, 0.6];

/// Below this many notes, nothing can be said of what is usual.
pub const ENOUGH: usize = 15;
/// How many questions are asked again.
pub const MOST: usize = 300;

/// What was asked again: the questions of the notes, or their descriptions when too few have
/// some. These are longer, and closer to the other notes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Asked {
    Questions,
    Descriptions,
}

/// The share of the questions without an answer that a message has to beat, for each thing
/// that is said of what was found.
struct Shares {
    /// The hook names a note, to somebody who did not ask: a line costs little.
    named: f32,
    /// A search no longer warns that nothing clearly answers: who asked has to know how sure
    /// it is.
    trusted: f32,
    /// The hook gives a passage.
    given: f32,
}

impl Asked {
    fn shares(self) -> Shares {
        match self {
            Asked::Questions => Shares { named: 0.1, trusted: 0.5, given: 0.7 },
            Asked::Descriptions => Shares { named: 0.08, trusted: 0.2, given: 0.5 },
        }
    }
}

/// How much of what was found is worth saying.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    /// Nothing answers.
    #[default]
    Nothing,
    /// Probably nothing does, and the name of a note may still help.
    Faint,
    /// It may be related.
    Related,
    Answers,
}

/// What is usual in a memory.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Usual {
    asked: Asked,
    mean: Numbers,
    spread: Numbers,
    /// What each of the questions without an answer adds up to, sorted.
    sums: Vec<f32>,
}

impl Usual {
    /// From the numbers of questions that have no answer.
    pub fn new(cases: &[Numbers], asked: Asked) -> Self {
        let count = cases.len().max(1) as f32;
        let mean = [0, 1, 2].map(|i| cases.iter().map(|c| c[i]).sum::<f32>() / count);
        let spread = [0, 1, 2].map(|i| (cases.iter().map(|c| (c[i] - mean[i]).powi(2)).sum::<f32>() / count).sqrt().max(1e-6));
        let mut usual = Usual { asked, mean, spread, sums: Vec::new() };
        usual.sums = cases.iter().map(|c| usual.sum(*c)).collect();
        usual.sums.sort_unstable_by(f32::total_cmp);
        usual
    }

    fn sum(&self, numbers: Numbers) -> f32 {
        [0, 1, 2].iter().map(|&i| WEIGHTS[i] * (numbers[i] - self.mean[i]) / self.spread[i]).sum()
    }

    /// The share of the questions without an answer that these numbers beat, from 0 to 1.
    pub fn share(&self, numbers: Numbers) -> f32 {
        let sum = self.sum(numbers);
        let beaten = self.sums.partition_point(|s| *s <= sum);
        if beaten == 0 || beaten == self.sums.len() {
            return f32::from(u8::from(beaten > 0));
        }
        let (below, above) = (self.sums[beaten - 1], self.sums[beaten]);
        ((beaten - 1) as f32 + (sum - below) / (above - below)) / (self.sums.len() - 1) as f32
    }

    /// What such a share is worth here.
    pub fn level(&self, share: f32) -> Level {
        let Shares { named, trusted, given } = self.asked.shares();
        match share {
            share if share >= given => Level::Answers,
            share if share >= trusted => Level::Related,
            share if share >= named => Level::Faint,
            _ => Level::Nothing,
        }
    }
}
