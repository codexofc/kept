//! The search by words.
use kept::words::{terms, Words};

fn memory() -> Words {
    Words::new([
        "The nightly export writes to the warehouse. It never reads the orders table.",
        "Le déploiement de la préproduction se fait le mardi.",
        "Call `flush_outbox` when the relay reports ERR_4021, then retry once.",
        "The team reads the orders together, every tuesday, and writes down the export errors of the week in the warehouse log.",
    ])
}

/// The place of the passage that shares the most with a query.
fn best(m: &Words, query: &str) -> Option<usize> {
    let scores = m.scores(query);
    (0..scores.len()).filter(|i| scores[*i] > 0.0).max_by(|a, b| scores[*a].total_cmp(&scores[*b]))
}

#[test]
fn a_name_is_also_its_parts() {
    for (text, expected) in [
        // The whole name is cut as any word made of letters.
        ("retryCount", "retry retry count"),
        ("max_retry_ms", "max_retry_ms max retry ms"),
        ("HTTPServer2", "httpserver2 http serve 2"),
        ("ERR_4021 sha256", "err_4021 err 4021 sha256"),
        ("__init__ _ v2_beta", "__init__ init _ v2_beta v 2 beta"),
        ("préProd Déploiement", "prepr pre prod deplo"),
        ("École ÉTÉ МирДом 🚀", "ecole ete мирдо мир дом"),
    ] {
        assert_eq!(terms(text).collect::<Vec<_>>().join(" "), expected, "{text}");
    }
}

#[test]
fn small_words_go_before_the_others_are_cut() {
    assert!(terms("The one that WAS, et celle où il était").eq(["one", "celle"]));
    // `wherever` is cut to a small word, and stays. The parts of a name can be small words too.
    assert!(terms("wherever whereIs there_is").eq(["where", "where", "there_is"]));
    assert!(terms("deployment deploying déployés deploy").eq(["deplo"; 4]));
}

#[test]
fn a_score_is_the_share_of_what_the_question_is_worth() {
    let m = Words::new(["red apple", "green apple", "green pear", "blue plum"]);
    let near = |a: f32, b: f32| assert!((a - b).abs() < 1e-5, "{a} {b}");
    // Every passage has the mean length: a word that is there once is worth its rarity.
    let rare = |held: f32| (1.0 + (4.0 - held + 0.5) / (held + 0.5)).ln();
    let scores = m.scores("the red apple");
    near(scores[0], 1.0);
    near(scores[1], rare(2.0) / (rare(1.0) + rare(2.0)));
    assert_eq!(scores[2..], [0.0, 0.0]);
    // A word nobody has counts for half of the rarest one, however many times it is asked.
    near(m.scores("red dragon, dragon!")[0], rare(1.0) / (rare(1.0) + rare(0.0) / 2.0));
    assert_eq!(m.scores("why is it there, et pourquoi"), [0.0; 4], "only small words");
    assert!(Words::new(["red red", "blue red"]).scores("red")[0] > 1.0, "more when it is repeated");
}

#[test]
fn an_exact_name_is_found() {
    let m = memory();
    assert_eq!(best(&m, "what does err_4021 mean"), Some(2));
    assert_eq!(best(&m, "flush_outbox"), Some(2));
    assert!(m.scores("err_4021").iter().map(|s| *s > 0.0).eq([false, false, true, false]));
    assert_eq!(best(&m, "why does flushOutbox retry"), Some(2), "written in another way");
}

#[test]
fn accents_and_case_do_not_matter() {
    assert!(terms("Préproduction, DÉPLOIEMENT!").eq(["prepr", "deplo"]));
    assert_eq!(best(&memory(), "PREPRODUCTION"), Some(1));
}

#[test]
fn nothing_shared_gives_nothing() {
    for query in ["", "???", "zzz", "\" OR * NEAR(", "🚀"] {
        assert_eq!(memory().scores(query), [0.0; 4], "{query}");
    }
    assert!(Words::default().scores("orders").is_empty());
}
