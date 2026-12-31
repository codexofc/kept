//! Two notes that say the same thing come out as one pair, never two chunks of one note.
use kept::duplicates::near_duplicates;
use kept::vectors::{pack, Vector};

#[test]
fn near_identical_chunks_of_two_notes_make_one_pair() {
    let chunks = [
        ("a.md", [1.0, 0.0, 0.0]),
        ("a.md", [0.99, 0.1, 0.0]),  // close to the other one of a: same note, ignored
        ("b.md", [0.98, 0.15, 0.0]), // close to both of a: one pair
        ("c.md", [0.0, 0.0, 1.0]),   // far from everything
    ]
    .map(|(path, v)| (path, pack(&v)));
    let chunks: Vec<(&str, Vector)> = chunks.iter().map(|(path, v)| (*path, Vector::of(v))).collect();
    let pairs = near_duplicates(&chunks, 0.9);
    assert_eq!(pairs.len(), 1);
    assert_eq!((pairs[0].1.as_str(), pairs[0].2.as_str()), ("a.md", "b.md"));
    assert!(pairs[0].0 > 0.98);
}
