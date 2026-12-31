//! The vectors of one model, one byte per dimension, and the terms that go with them.
//!
//! A vector is a direction: it is kept as integers, and `scale` makes their length 1 again.
//! That is a quarter of the room, for at least 98.8 % of the same ten notes first on the
//! memories it was measured on.
//!
//! The terms are kept the other way round, by term: a question has some thirty of them, and
//! only the texts that have one of these are looked at. Both sides hang on the same row, so
//! a text has them both or neither.

use crate::sparse::{self, Terms};
use std::collections::HashMap;

/// What a vector stands for: whether the model read the text as a question, since some
/// models put another prefix before those, and `store::text_hash` of the text.
pub type Name = (bool, u128);

/// A vector as it is written: its scale and its integers.
pub type Packed = (f32, Vec<i8>);

/// What the database has of a text: its vector and its terms, empty for a model that finds
/// none.
pub struct Row<'a> {
    pub name: Name,
    pub scale: f32,
    pub v: &'a [u8],
    pub terms_scale: f32,
    /// As `Sparse::bytes` wrote them.
    pub terms: &'a [u8],
}

pub fn pack(v: &[f32]) -> Packed {
    let top = v.iter().fold(0.0f32, |top, x| top.max(x.abs()));
    if top == 0.0 {
        return (0.0, vec![0; v.len()]);
    }
    let packed: Vec<i8> = v.iter().map(|x| (x / top * 127.0).round() as i8).collect();
    let square: i32 = packed.iter().map(|&x| i32::from(x) * i32::from(x)).sum();
    (1.0 / (square as f32).sqrt(), packed)
}

#[derive(Debug, Clone, Copy)]
pub struct Vector<'a> {
    scale: f32,
    v: &'a [i8],
}

impl<'a> Vector<'a> {
    pub fn of((scale, v): &'a Packed) -> Self {
        Vector { scale: *scale, v }
    }

    /// The cosine with a question, whose vector is normalised.
    pub fn with(self, question: &[f32]) -> f32 {
        // Eight sums side by side, which the compiler turns into vector instructions: a sum
        // of floats has an order, and one alone would be done one term after the other.
        let mut sums = [0.0f32; 8];
        let ((q, q_rest), (v, v_rest)) = (question.as_chunks::<8>(), self.v.as_chunks::<8>());
        let rest: f32 = q_rest.iter().zip(v_rest).map(|(a, &b)| a * f32::from(b)).sum();
        for (a, b) in q.iter().zip(v) {
            for i in 0..8 {
                sums[i] += a[i] * f32::from(b[i]);
            }
        }
        (sums.iter().sum::<f32>() + rest) * self.scale
    }

    pub fn cosine(self, other: Vector) -> f32 {
        let dot: i32 = self.v.iter().zip(other.v).map(|(&a, &b)| i32::from(a) * i32::from(b)).sum();
        dot as f32 * self.scale * other.scale
    }
}

/// The vectors in memory, in one flat matrix.
#[derive(Debug, Default)]
pub struct Vectors {
    dim: usize,
    rows: HashMap<Name, usize>,
    scales: Vec<f32>,
    data: Vec<i8>,
    terms_scales: Vec<f32>,
    /// By term, the rows that have it, each with its weight in the last byte. That is room
    /// for sixteen million texts.
    having: Vec<Vec<u32>>,
}

impl Vectors {
    pub fn new(dim: usize) -> Self {
        Vectors { dim, ..Vectors::default() }
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// Adds a text, unless there is one of that name or it is not what this model makes.
    pub fn push(&mut self, new: &Row) {
        let Some(terms) = sparse::read(new.terms).filter(|_| new.v.len() == self.dim && !self.rows.contains_key(&new.name)) else { return };
        let row = self.scales.len();
        self.rows.insert(new.name, row);
        self.scales.push(new.scale);
        self.data.extend(new.v.iter().map(|&x| x as i8));
        self.terms_scales.push(new.terms_scale);
        for (term, weight) in terms {
            let term = usize::from(term);
            if self.having.len() <= term {
                self.having.resize_with(term + 1, Vec::new);
            }
            self.having[term].push((row as u32) << 8 | u32::from(weight));
        }
    }

    /// The row of a text.
    pub fn row(&self, name: Name) -> Option<usize> {
        self.rows.get(&name).copied()
    }

    pub fn at(&self, row: usize) -> Vector<'_> {
        Vector { scale: self.scales[row], v: &self.data[row * self.dim..][..self.dim] }
    }

    pub fn get(&self, name: Name) -> Option<Vector<'_>> {
        self.row(name).map(|row| self.at(row))
    }

    /// What each row has of the terms of a question: the sum of the products of the weights.
    pub fn sharing(&self, question: &Terms) -> Vec<f32> {
        let mut sums = vec![0.0f32; self.len()];
        for (term, weight) in question {
            for held in self.having.get(usize::from(*term)).into_iter().flatten() {
                sums[(held >> 8) as usize] += weight * (held & 255) as f32;
            }
        }
        sums.iter_mut().zip(&self.terms_scales).for_each(|(sum, scale)| *sum *= scale);
        sums
    }
}
