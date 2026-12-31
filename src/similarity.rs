//! How close a note is to a question. Rank matters as much as presence: a good note in
//! ninth position is not found, it is buried.

/// Cosine similarity. Returns 0 rather than NaN on a zero vector.
pub fn cosine(a: &[f32], b: &[f32]) -> f32 {
    let (mut dot, mut norm_a, mut norm_b) = (0.0f32, 0.0f32, 0.0f32);
    for (x, y) in a.iter().zip(b) {
        dot += x * y;
        norm_a += x * x;
        norm_b += y * y;
    }
    let denom = norm_a.sqrt() * norm_b.sqrt();
    if denom == 0.0 {
        0.0
    } else {
        dot / denom
    }
}

/// What a note has in common with a question: the best of its passages on each side,
/// taken apart. A note whose single passage answers is a good answer, even if the rest is
/// about something else.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Common {
    /// The meaning, `None` as long as nothing of the note is embedded.
    pub cosine: Option<f32>,
    /// The terms, as they add up.
    pub terms: f32,
    /// The words, about 1 for a passage that has all those of the question.
    pub words: f32,
    /// The words of the passages that have no vector yet.
    pub waiting: f32,
}

/// What each side weighs in the score of a note.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Scale {
    pub terms: f32,
    pub words: f32,
    /// What the words are worth to a passage without a vector.
    pub guess: f32,
}

impl Common {
    /// Counts the vectors of a passage, or of a question written with the note.
    pub fn meaning(&mut self, near: Option<(f32, f32)>) {
        let Some((cosine, terms)) = near else { return };
        self.cosine = Some(self.cosine.map_or(cosine, |c| c.max(cosine)));
        self.terms = self.terms.max(terms);
    }

    /// Counts a passage, by the closest of its vectors if it has any. It is `read` once the
    /// whole of it is: what was already there of an older text does not say what is new.
    pub fn passage(&mut self, near: Option<(f32, f32)>, read: bool, words: f32) {
        self.meaning(near);
        self.words = self.words.max(words);
        if !read {
            self.waiting = self.waiting.max(words);
        }
    }

    /// The meaning and the terms together.
    pub fn close(&self, terms: f32) -> Option<f32> {
        self.cosine.map(|cosine| cosine + terms * self.terms)
    }

    /// What sorts the notes. `None` when the note has nothing to do with the question as far
    /// as can be told.
    ///
    /// A passage that is not embedded yet is judged by its words alone, each worth `guess`: the
    /// one of the whole memory that shares the most is taken to be as close as the closest
    /// note, and one that shares half of that, half as close.
    pub fn score(&self, scale: Scale) -> Option<f32> {
        let guess = (self.waiting > 0.0).then_some(self.waiting * scale.guess);
        let close = self.close(scale.terms).into_iter().chain(guess).reduce(f32::max)?;
        Some(close + scale.words * self.words)
    }
}
