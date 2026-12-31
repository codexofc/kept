//! The tokenizer of our model must return exactly the ids of the reference: a different id
//! makes another vector without any signal.
mod model;

use kept::gemma::Gemma;
use std::path::{Path, PathBuf};

fn dir() -> Option<PathBuf> {
    // The one in use when it is of this family.
    let ours = |d: &PathBuf| d.join(kept::models::QUESTIONS).exists();
    let d = Some(kept::paths::model_dir()).filter(ours).unwrap_or_else(|| kept::paths::model_dir_of(kept::paths::DEFAULT_MODEL_REPO));
    let found = d.join("tokenizer.json").exists();
    if !found {
        model::absent("the tokenizer.json of kept-embedding-v1");
    }
    found.then_some(d)
}

fn texts() -> Vec<String> {
    fn walk(dir: &Path, out: &mut Vec<String>) {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, out);
            } else if p.extension().is_some_and(|x| x == "md" || x == "json") {
                out.push(std::fs::read_to_string(&p).unwrap());
            }
        }
    }
    let mut files = Vec::new();
    walk(&Path::new(env!("CARGO_MANIFEST_DIR")).join("bench/corpora"), &mut files);
    walk(&Path::new(env!("CARGO_MANIFEST_DIR")).join("docs"), &mut files);
    let mut out: Vec<String> = files.iter().flat_map(|f| f.lines().map(str::to_string)).collect();
    out.extend(files.iter().step_by(9).cloned());
    out.extend(
        [
            "",
            " ",
            "   three leading spaces and   three inside",
            "tab\tand\nnewline\n\n\nand more  ",
            "règle sur les signatures dans les commits",
            "DB_HOST=db_agents port 3334; see release-v2",
            "Ünïcödé « quotes » and emojis 🚀🧪👨‍👩‍👧, 中文, русский, العربية, ไทย",
            "a literal <unk> and <bos>x<eos> then  <mask> and <pad>, <0x0A>, <unused3>, [@BOS@], <not a token>, [x]",
            "▁ a real low line character ▁word▁",
            "\u{0} control \u{7f} \u{fffd} \u{10ffff} \u{e000}",
            "<mask> <mask>",
            "e\u{301} decomposed, é composed",
        ]
        .map(str::to_string),
    );
    out.push("x".repeat(3000));
    out.push("aZ09+/".repeat(2000));
    out
}

#[test]
fn the_ids_are_those_of_the_reference() {
    let Some(d) = dir() else { return };
    let ours = Gemma::from_dir(&d).unwrap();
    let mut reference = tokenizers::Tokenizer::from_file(d.join("tokenizer.json")).unwrap();
    // The file asks for a cut at the window, which is ours to make.
    reference.with_truncation(None).unwrap();
    let texts = texts();
    assert!(texts.len() > 10_000, "only {} texts", texts.len());
    for t in &texts {
        let expected = reference.encode(t.as_str(), false).unwrap();
        assert_eq!(ours.encode(t), expected.get_ids(), "{:?}", t.chars().take(200).collect::<String>());
    }
}

#[test]
fn a_long_text_costs_what_the_window_shows_of_it() {
    let Some(d) = dir() else { return };
    let ours = Gemma::from_dir(&d).unwrap();
    let text = "passage ".repeat(20_000);
    let time = |window: usize| {
        let started = std::time::Instant::now();
        (ours.encode_one(&text, window), started.elapsed())
    };
    let ((ids, truncated), short) = time(256);
    assert_eq!((ids.len(), truncated, ids[0]), (256, true, 2));
    let (_, whole) = time(usize::MAX);
    assert!(short * 4 < whole, "{short:?} for the window, {whole:?} for all of it");
}

#[test]
fn an_embedder_of_that_family_reads_a_text_as_its_reference_does() {
    let Some(d) = dir() else { return };
    // As in the directory of a model: the file, and nothing that says which tokenizer it is.
    let model = std::env::temp_dir().join(format!("kept-gemma-model-{}", std::process::id()));
    std::fs::create_dir_all(&model).unwrap();
    std::fs::copy(d.join("tokenizer.json"), model.join("tokenizer.json")).unwrap();
    let mut reference = tokenizers::Tokenizer::from_file(d.join("tokenizer.json")).unwrap();
    let limit = |max_length| Some(tokenizers::TruncationParams { max_length, ..Default::default() });
    let long = "the queue lives in the broker, ".repeat(40);
    for max in [8, 64, 512] {
        reference.with_truncation(limit(max)).unwrap();
        // The second time, from the file it has made.
        for _ in 0..2 {
            let ours = kept::tokenizer::AnyTokenizer::from_model_dir(&model, max, 256_000).unwrap();
            for text in ["", "where is the queue", "règle <mask> 🚀", &long] {
                let (got, expected) = (ours.encode(text), reference.encode(text, true).unwrap());
                assert_eq!((got.ids.as_slice(), got.truncated), (expected.get_ids(), !expected.get_overflowing().is_empty()), "{max}: {text:.40}");
            }
        }
    }
    std::fs::remove_dir_all(&model).unwrap();
}

#[test]
fn a_damaged_file_is_made_again() {
    let Some(d) = dir() else { return };
    let copy = std::env::temp_dir().join(format!("kept-gemma-{}", std::process::id()));
    std::fs::create_dir_all(&copy).unwrap();
    std::fs::copy(d.join("tokenizer.json"), copy.join("tokenizer.json")).unwrap();
    let expected = Gemma::from_dir(&copy).unwrap().encode("the queue");
    let bin = copy.join("tokenizer.bin");
    let whole = std::fs::read(&bin).unwrap();
    for damaged in [&whole[..whole.len() / 2], &b"KEPTTOK1"[..], &b""[..]] {
        std::fs::write(&bin, damaged).unwrap();
        assert_eq!(Gemma::from_dir(&copy).unwrap().encode("the queue"), expected);
    }
    std::fs::remove_dir_all(&copy).unwrap();
}
