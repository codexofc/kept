//! A vector on one byte per dimension points where it pointed, and is never taken for the
//! one of another text.
use kept::cosine;
use kept::vectors::{pack, Row, Vector, Vectors};

/// Vectors that go everywhere, always the same ones.
fn some(count: usize, dim: usize) -> Vec<Vec<f32>> {
    let mut x = 0x2545_F491_4F6C_DD1Du64;
    let mut next = || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        (x % 2_000_001) as f32 / 1_000_000.0 - 1.0
    };
    let mut one = || {
        let v: Vec<f32> = (0..dim).map(|_| next().powi(3)).collect();
        let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
        v.into_iter().map(|x| x / norm).collect()
    };
    (0..count).map(|_| one()).collect()
}

#[test]
fn a_cosine_moves_by_less_than_a_hundredth() {
    // 387 is not a multiple of what is added side by side.
    for dim in [384, 387, 768] {
        let all = some(40, dim);
        let packed: Vec<_> = all.iter().map(|v| pack(v)).collect();
        for (a, pa) in all.iter().zip(&packed) {
            assert!((Vector::of(pa).with(a) - 1.0).abs() < 1e-3);
            assert!((Vector::of(pa).cosine(Vector::of(pa)) - 1.0).abs() < 1e-6, "its length is 1");
            for (b, pb) in all.iter().zip(&packed) {
                let exact = cosine(a, b);
                assert!((Vector::of(pb).with(a) - exact).abs() < 0.01, "{dim}");
                assert!((Vector::of(pa).cosine(Vector::of(pb)) - exact).abs() < 0.01, "{dim}");
            }
        }
    }
    assert_eq!(pack(&[0.0; 4]), (0.0, vec![0; 4]), "a null vector is close to nothing, and does not divide by zero");
}

#[test]
fn a_vector_is_found_by_its_name_and_by_no_other() {
    let mut all = Vectors::new(2);
    assert!(all.is_empty() && all.get((false, 1)).is_none());
    let mut push = |name, v: &[u8], terms: &[u8]| all.push(&Row { name, scale: 0.5, v, terms_scale: 1.0, terms });
    push((false, 1), &[2, 0], &[]);
    push((true, 1), &[0, 2], &[]);
    push((false, 1), &[0, 254], &[]);
    push((false, 2), &[1, 2, 3], &[]);
    push((false, 2), &[1, 2], &[7, 0]);
    assert_eq!(all.len(), 2, "one is known already, one is of another dimension, one has half a term");
    let with = |name| all.get(name).map(|v| v.with(&[1.0, 0.0]));
    assert_eq!((with((false, 1)), with((true, 1)), with((false, 2))), (Some(1.0), Some(0.0), None), "the same text, read as a question");
}
