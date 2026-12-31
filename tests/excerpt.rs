//! What is shown of a passage that is too long: nothing that was left out may change what the
//! rest says.

use kept::chunking::{passages, pieces, Sizes};
use kept::excerpt::excerpt;
use std::ops::Range;

const FILLER: &str = "The pump, the timer and the pipes are looked at before the first warm week. ";

/// The excerpt of a note that is a single passage, around the first place of `found`.
fn around(body: &str, found: &str, size: usize) -> String {
    let at = body.find(found).unwrap();
    excerpt(body, 0..body.len(), at..at + found.len(), size)
}

#[test]
fn whole_sentences_are_shown_around_what_was_found() {
    let text: String = (0..40).map(|n| format!("Sentence number {n} says a thing. ")).collect();
    let text = text.trim();
    for (n, before, after) in [(0, false, true), (17, true, true), (39, true, false)] {
        let shown = around(text, &format!("Sentence number {n} "), 300);
        assert!(shown.contains(&format!("number {n} says")), "{n}: {shown}");
        assert!((240..=300).contains(&shown.chars().count()), "{n}: {shown}");
        assert_eq!((shown.starts_with("…\nSentence"), shown.ends_with(".\n…")), (before, after), "{n}: {shown}");
    }
    assert_eq!(excerpt("Short.", 0..6, 0..0, 300), "Short.");
    assert_eq!(excerpt("", 0..0, 0..0, 300), "");
    // What was found is itself too long: from its first sentence.
    let long = text.find("Sentence number 5 ").unwrap()..text.find("Sentence number 30 ").unwrap();
    assert!(excerpt(text, 0..text.len(), long, 100).starts_with("…\nSentence number 5 "));
}

#[test]
fn a_line_is_not_a_sentence() {
    let wrapped = format!("{}\n\nNever run the\nreset script on the base of the\nclients, e.g. at night. Ask first.\n\n{}", FILLER.repeat(4), FILLER.repeat(4));
    for found in ["Never run the", "Ask first"] {
        let shown = around(&wrapped, found, 90);
        assert!(shown.contains("Never run the\nreset script on the base of the\nclients, e.g. at night. Ask first."), "{shown}");
    }
}

/// An agent that is given the command without the line above it runs it.
#[test]
fn a_warning_stays_with_its_command() {
    let end = FILLER.repeat(12);
    for warning in [
        "Never run this on the production database:",
        "**Never run this on the production database.**",
        "## Never on the production database",
        "- Never on the\n  production database:",
    ] {
        for (open, close) in [("```\n", "```"), ("\n```sh\n", "```"), ("\n~~~~\n", "~~~~")] {
            let body = format!("{FILLER}\n\n{warning}\n{open}./reset.sh --all; echo done: ok\n{close}\n\n{end}");
            for size in [60, 180, 400, 700] {
                for found in ["./reset.sh", open.trim()] {
                    let shown = around(&body, found, size);
                    assert!(shown.contains(&format!("{warning}\n{open}./reset.sh --all; echo done: ok\n{close}")), "{size}: {shown}");
                    assert!(shown.ends_with("\n…"), "{size}: {shown}");
                }
            }
        }
    }
    // The warning is in one passage, the command in the next, which begins inside of the block.
    let first = format!("{FILLER}\n\nNever run this on the production database:");
    let body = format!("{first}\n\n```\ncd /srv\n\n./reset.sh --all\n```\n\nThen wait.");
    for start in ["```", "./reset.sh"] {
        let start = body.find(start).unwrap();
        let shown = excerpt(&body, start..body.len(), start..start, 700);
        assert_eq!(shown, "Never run this on the production database:\n\n```\ncd /srv\n\n./reset.sh --all\n```\n\nThen wait.");
    }
}

#[test]
fn what_introduces_a_list_or_an_item_comes_with_it() {
    let items: String = (0..30).map(|n| format!("- the table number {n}, with what it holds\n")).collect();
    let shown = around(&format!("Never empty these:\n\n{items}"), "- the table number 20,", 200);
    assert!(shown.starts_with("Never empty these:\n\n…\n- the table number 20,"), "{shown}");
    let body = format!("Never do this:\n- in production:\n  - {FILLER}\n  - reset it all\n- at night:\n  - {FILLER}\n\n{}", FILLER.repeat(5));
    let shown = around(&body, "- reset it all", 40);
    assert!(shown.starts_with("Never do this:\n- in production:\n…\n  - reset it all\n"), "{shown}");
    let shown = around(&body, "- at night", 20);
    assert!(shown.starts_with("Never do this:\n…\n- at night:") && !shown.contains("in production"), "{shown}");
    // The heading of the passage is one of those.
    let body = format!("## What we no longer do\n\n{}\n\nThe base is emptied on sunday.\n\n{}", FILLER.repeat(5), FILLER.repeat(5));
    let shown = around(&body, "The base is emptied", 60);
    assert_eq!(shown, "## What we no longer do\n\n…\nThe base is emptied on sunday.\n…");
}

#[test]
fn a_long_block_of_code_is_cut_between_two_commands_and_closed() {
    let commands: String = (0..40).map(|n| format!("run --step {n} \\\n  --of all: it; done\n\n")).collect();
    let body = format!("Only in staging:\n\n```sh\n{commands}```\n\n{FILLER}");
    for (n, before, after) in [(0, false, true), (20, true, true), (39, true, false)] {
        let shown = around(&body, &format!("run --step {n} "), 200);
        assert!(shown.starts_with(if before { "Only in staging:\n\n```sh\n…\nrun" } else { "Only in staging:\n\n```sh\nrun" }), "{shown}");
        assert!(shown.ends_with(if after { "done\n…\n```\n…" } else { "done\n```\n…" }), "{shown}");
        assert!(shown.contains(&format!("run --step {n} \\\n  --of all: it; done\n")), "{shown}");
        assert_eq!(shown.matches("run --step").count(), shown.matches("done\n").count(), "{shown}");
    }
}

#[test]
fn a_sentence_that_is_too_long_shows_what_was_found() {
    let long = (0..200).map(|n| format!("word{n}")).collect::<Vec<_>>().join(" ");
    let shown = around(&long, "word150 word151", 100);
    assert!(shown.starts_with("…\nword150 word151 ") && shown.ends_with("\n…") && shown.chars().count() <= 100, "{shown}");
    let shown = around(&long, "word3", 100);
    assert!(shown.starts_with("word0 word1 ") && shown.contains("word3 "), "{shown}");
    assert_eq!(excerpt(&"é".repeat(50), 0..100, 0..0, 14), format!("{}\n…", "é".repeat(10)), "nothing to cut at");
}

/// Every passage of notes made of everything, around every piece, in every size.
#[test]
fn whatever_is_cut_no_block_is_left_open_nor_without_what_introduces_it() {
    let blocks = [
        "## A section",
        FILLER,
        "One sentence. Another one, which is longer: with a colon; and more. é à ù.",
        "Never run block A:\n\n```sh\nA1; x: y\n\n# A2\nA3 \\\n  --more\n```",
        "Block B is for the staging.\n```\nB1\nB2\n```",
        "- an item\n- block C:\n  ```\n  C1\n  C2\n  ```\n- the last\n  one",
        "| a | b |\n|---|---|\n| 1 | 2 |",
        "~~~\n```\nD1\n~~~",
    ];
    let mut order = 7usize;
    let mut seen = 0;
    for _ in 0..200 {
        let mut body = String::new();
        for _ in 0..12 {
            order = (order * 1_103_515_245 + 12_345) % (1 << 31);
            body += blocks[(order >> 8) % blocks.len()];
            body += "\n\n";
        }
        let sizes = Sizes { long: 90, short: Some(30) };
        for passage in passages(&body, sizes) {
            let range = passage.start..passage.start + passage.text.len();
            let mut places: Vec<Range<usize>> =
                pieces(&passage.text, sizes).iter().map(|p| range.start + p.start..range.start + p.start + p.text.len()).collect();
            places.push(range.start..range.start);
            for found in places {
                for size in [0, 10, 60, 120, 250, 5_000] {
                    let shown = excerpt(&body, range.clone(), found.clone(), size);
                    let why = format!("{size}, {found:?} of {range:?}: {shown:?}\nin {body:?}");
                    let lines: Vec<&str> = shown.lines().map(str::trim).collect();
                    for (line, warning) in
                        [("A1; x: y", "Never run block A:"), ("A3 \\", "Never run block A:"), ("B1", "Block B is for the staging."), ("C2", "- block C:")]
                    {
                        if let Some(at) = lines.iter().position(|l| *l == line) {
                            assert!(lines[..at].contains(&warning), "{line} alone, {why}");
                            assert!(lines[at..].contains(&"```"), "{line} left open, {why}");
                        }
                    }
                    assert_eq!(lines.iter().filter(|l| l.starts_with("~~~")).count() % 2, 0, "{why}");
                    // Nothing is made up, and the order is the one of the note.
                    let mut rest = body.as_str();
                    for line in shown.lines().filter(|l| *l != "…" && !l.trim().starts_with("```")) {
                        let at = rest.find(line).unwrap_or_else(|| panic!("{line:?} is not there, {why}"));
                        rest = &rest[at + line.len()..];
                    }
                    assert!(shown.chars().count() <= 2 * size + 200, "{why}");
                    seen += 1;
                }
            }
        }
    }
    assert!(seen > 5_000, "{seen}");
}
