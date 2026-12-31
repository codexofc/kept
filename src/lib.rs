//! Local memory for coding agents.
//!
//! The notes are the source of truth. Everything else (vectors, hot indexes, caches) is
//! derived and disposable. Nothing is online and nothing runs at rest: one binary, the
//! notes on your disk, and an index that can be rebuilt.

pub mod bpe;
pub mod check;
pub mod chunking;
pub mod duplicates;
pub mod embedder;
pub mod engine;
pub mod excerpt;
pub mod feedback;
pub mod gemma;
pub mod hot;
pub mod install;
pub mod lifecycle;
pub mod model;
pub mod models;
pub mod note;
pub mod paths;
pub mod place;
pub mod pooling;
pub mod questions;
pub mod runtime;
pub mod secrets;
pub mod silence;
pub mod similarity;
pub mod sparse;
pub mod store;
pub mod tokenizer;
pub mod transfer;
pub mod upkeep;
pub mod vectors;
pub mod words;

pub use note::Note;
pub use similarity::cosine;
