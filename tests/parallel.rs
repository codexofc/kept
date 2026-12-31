//! Parallel encoding must return exactly the sequential vectors, in order: the core
//! count of a machine must not change the index.
mod model;

use kept::embedder::Embedder;
use std::path::PathBuf;

fn model_dir() -> Option<PathBuf> {
    let d = kept::paths::model_dir();
    if !kept::install::has_model(&d) {
        model::absent("the model in use");
        return None;
    }
    Some(d)
}

#[test]
fn several_threads_get_the_vectors_of_one() {
    let Some(dir) = model_dir() else { return };
    let embedder = Embedder::load(&dir).expect("model");
    let texts: Vec<String> = (0..16)
        .map(|i| format!("Paragraph {i}: the agents database listens on port 3334, and each worktree reaches it through DB_HOST set in the compose file."))
        .collect();
    let alone = embedder.encode_many(&texts).expect("one thread");
    let together: Vec<_> = std::thread::scope(|scope| {
        let handles: Vec<_> = texts.chunks(4).map(|part| scope.spawn(|| embedder.encode_many(part).expect("four threads"))).collect();
        handles.into_iter().flat_map(|h| h.join().unwrap()).collect()
    });
    assert_eq!(alone, together);
    assert!(embedder.encode_many(&[]).expect("empty").is_empty());
}

#[test]
fn a_query_overtakes_the_notes_being_embedded() {
    let Some(dir) = model_dir() else { return };
    let embedder = Embedder::load(&dir).expect("model");
    let window = "the queue, the workers and the certificates move one after the other ".repeat(60);
    let started = std::time::Instant::now();
    embedder.encode_many(std::slice::from_ref(&window)).expect("one window");
    // One full window at most is in the way, never the forty, however slow the machine.
    let one = started.elapsed();
    let limit = one * 8;
    let notes = vec![window; 40];
    std::thread::scope(|scope| {
        let batch = scope.spawn(|| embedder.encode_many(&notes).expect("batch"));
        std::thread::sleep(one);
        for _ in 0..3 {
            let started = std::time::Instant::now();
            embedder.encode_query("where is the queue").expect("query");
            assert!(started.elapsed() < limit, "the query waited {:?}, more than {limit:?}", started.elapsed());
            assert!(!batch.is_finished(), "the batch must still run, or this proves nothing");
        }
    });
}

#[test]
fn odd_texts_give_a_finite_vector() {
    let Some(dir) = model_dir() else { return };
    let embedder = Embedder::load(&dir).expect("model");
    for text in ["", " ", "\n\n\n", "🚀🧪👨‍👩‍👧", "\u{0}\u{fffd}", &"x".repeat(100_000), &"a b ".repeat(50_000)] {
        let v = embedder.encode_query(text).unwrap_or_else(|e| panic!("{:?}: {e}", text.chars().take(20).collect::<String>()));
        assert!(v.vector.iter().all(|x| x.is_finite()));
    }
}

#[test]
fn a_long_text_gives_a_finite_unit_vector() {
    // F16 weights returned an all-NaN vector past three hundred tokens while passing
    // the concordance on short sentences. This test keeps a real-sized paragraph.
    let Some(dir) = model_dir() else { return };
    let embedder = Embedder::load(&dir).expect("model");
    let long: String =
        (0..60).map(|i| format!("Paragraph {i}: the worktree points DB_HOST at the agents database on port 3334, database unit_tests. ")).collect();
    let read = embedder.encode_checked(&long).expect("encoding");
    assert!(read.vector.iter().all(|x| x.is_finite()), "non-finite vector");
    let norm: f32 = read.vector.iter().map(|x| x * x).sum::<f32>().sqrt();
    assert!((norm - 1.0).abs() < 1e-3, "norm {norm}");
    assert!(read.truncated, "sixty paragraphs exceed the window");
}
