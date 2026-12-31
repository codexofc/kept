//! The sparse side of a text: the terms a model finds in it, written there or not, each
//! with a weight.
//!
//! A vector says what a text is about as a whole. The terms say which things it names, and
//! a model adds the ones it could have named: a question about a rollback finds the note
//! that only speaks of going back to the release before.

/// How many terms of a note are kept, the strongest ones. The full list finds as well.
pub const TERMS: usize = 384;

/// Terms of the vocabulary of the model, by their number, in order.
pub type Terms = Vec<(u16, f32)>;

/// The terms of a text as they are kept: one byte a weight, `scale` gives it back.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Sparse {
    pub scale: f32,
    pub terms: Vec<u16>,
    pub weights: Vec<u8>,
}

impl Sparse {
    /// The strongest of these terms.
    pub fn of(mut all: Terms) -> Self {
        if all.len() > TERMS {
            all.select_nth_unstable_by(TERMS, |a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
            all.truncate(TERMS);
            all.sort_unstable_by_key(|(term, _)| *term);
        }
        let scale = all.iter().fold(0.0f32, |top, (_, weight)| top.max(*weight)) / 255.0;
        if scale == 0.0 {
            return Sparse::default();
        }
        // What rounds to nothing weighs nothing.
        let kept = all.into_iter().map(|(term, weight)| (term, (weight / scale).round() as u8)).filter(|(_, weight)| *weight > 0);
        let (terms, weights) = kept.unzip();
        Sparse { scale, terms, weights }
    }

    /// The terms, then their weights.
    pub fn bytes(&self) -> Vec<u8> {
        self.terms.iter().flat_map(|t| t.to_le_bytes()).chain(self.weights.iter().copied()).collect()
    }
}

/// The terms and weights of `Sparse::bytes`, `None` when they are not that.
pub fn read(bytes: &[u8]) -> Option<impl Iterator<Item = (u16, u8)> + '_> {
    let (terms, weights) = bytes.split_at_checked(bytes.len() / 3 * 2).filter(|_| bytes.len().is_multiple_of(3))?;
    Some(terms.as_chunks::<2>().0.iter().map(|t| u16::from_le_bytes(*t)).zip(weights.iter().copied()))
}
