//! Splitting follows the markdown structure and never cuts inside a paragraph.

use kept::chunking::{passages, pieces, split, Chunk, Sizes};

fn note(body: &str) -> Vec<Chunk> {
    split(body, 300)
}

#[test]
fn a_short_note_yields_a_single_chunk() {
    let chunks = note("A short paragraph.\n");
    assert_eq!(chunks.len(), 1);
    assert_eq!(chunks[0].text.trim(), "A short paragraph.");
}

#[test]
fn an_empty_note_yields_nothing() {
    assert!(note("").is_empty());
    assert!(note("   \n\n  \n").is_empty());
}

#[test]
fn a_heading_starts_a_new_chunk() {
    // A heading marks a change of topic.
    let chunks = note("Before the heading.\n\n## A heading\n\nAfter the heading.\n");
    assert_eq!(chunks.len(), 2);
    assert!(chunks[0].text.contains("Before"));
    assert!(chunks[1].text.contains("A heading"));
    assert!(chunks[1].text.contains("After"));
}

#[test]
fn paragraphs_merge_until_the_budget_is_reached() {
    let short = "Short.\n\nShort.\n\nShort.\n";
    assert_eq!(split(short, 300).len(), 1);
}

#[test]
fn a_paragraph_is_never_split_even_when_it_exceeds_the_budget() {
    // The budget is a target, not a hard limit: a halved idea gives two vectors that
    // mean nothing.
    let long = format!("{}\n", "word ".repeat(500));
    assert_eq!(split(&long, 50).len(), 1, "a lone paragraph is never cut");
}

#[test]
fn a_chunk_knows_where_it_starts_in_the_note() {
    let chunks = note("First.\n\n## Heading\n\nSecond.\n");
    assert_eq!(chunks[0].start, 0);
    assert!(chunks[1].start > 0);
    assert!(chunks[1].start < "First.\n\n## Heading\n\nSecond.\n".len());
}

#[test]
fn chunks_are_numbered_in_reading_order() {
    let chunks = note("A.\n\n## T1\n\nB.\n\n## T2\n\nC.\n");
    let order: Vec<usize> = chunks.iter().map(|c| c.ordinal).collect();
    assert_eq!(order, vec![0, 1, 2]);
}

#[test]
fn a_chunk_carries_its_note_context_when_asked() {
    // The frontmatter IS the context: a paragraph about `DB_HOST` that never names
    // its note stays findable once it gets its title back.
    let c = Chunk { ordinal: 0, start: 0, text: "The worktree points DB_HOST at the agents database.".into() };
    let prefixed = c.with_context("agent-pipeline", "Agent pipeline on two repositories");
    assert!(prefixed.starts_with("agent-pipeline"));
    assert!(prefixed.contains("Agent pipeline"));
    assert!(prefixed.contains("DB_HOST"));
}

#[test]
fn a_note_without_description_still_gets_its_name() {
    let c = Chunk { ordinal: 0, start: 0, text: "body".into() };
    let prefixed = c.with_context("name-only", "");
    assert!(prefixed.starts_with("name-only"));
    assert!(prefixed.contains("body"));
}

#[test]
fn the_budget_is_derived_from_the_model_window() {
    assert_eq!(kept::chunking::budget_for(512), 450);
    assert_eq!(kept::chunking::budget_for(8192), 8130);
}

#[test]
fn a_tiny_window_still_leaves_room_for_content() {
    assert!(kept::chunking::budget_for(64) > 0);
}

const BOTH: Sizes = Sizes { long: 450, short: Some(166) };

/// Two hundred characters that say something.
fn paragraph(about: &str) -> String {
    format!("{about} is described here in a paragraph of its own. ").repeat(4)
}

fn texts(chunks: Vec<Chunk>) -> Vec<String> {
    chunks.into_iter().map(|c| c.text).collect()
}

#[test]
fn a_piece_that_says_nothing_goes_with_its_neighbour() {
    let (first, second) = (paragraph("The first thing").repeat(2), paragraph("The second one").repeat(2));
    let (first, second) = (first.trim(), second.trim());
    for nothing in [
        "**Why:** a legal risk.",
        "See [[a-note]], [[another-note]] and [[one-more-note-with-a-long-name-of-its-own-to-be-over-the-limit-of-characters]]",
        "- [the page of the vendor](https://example.org/a/very/long/address/that/goes/on/and/on/and/on/and/on/and/on)",
    ] {
        let passage = format!("{first}\n\n{second}\n\n{nothing}");
        assert_eq!(texts(pieces(&passage, BOTH)), [first.to_string(), format!("{second}\n\n{nothing}")], "{nothing}");
        // In first place there is only what follows.
        let passage = format!("{nothing}\n\n{first}\n\n{second}");
        assert_eq!(texts(pieces(&passage, BOTH)), [format!("{nothing}\n\n{first}"), second.to_string()], "{nothing}");
    }
    let passage = format!("{first}\n\n**Why:** a legal risk.");
    assert!(pieces(&passage, BOTH).is_empty(), "one piece is the passage");
    for piece in pieces(&format!("{first}\n\n{second}"), BOTH) {
        assert_eq!(&format!("{first}\n\n{second}")[piece.start..piece.start + piece.text.len()], piece.text);
    }
}

#[test]
fn a_last_passage_that_only_says_what_to_read_goes_with_the_one_before() {
    let body = format!(
        "# One\n\n{}\n\n# Two\n\n{}\n\n## See also\n\n- [[a-note]]\n- [[another-note]]\n",
        paragraph("The first thing").trim(),
        paragraph("The second one").trim()
    );
    let both = texts(passages(&body, BOTH));
    assert_eq!(both.len(), 2);
    assert!(both[1].starts_with("# Two") && both[1].ends_with("- [[another-note]]"), "{both:?}");
    assert_eq!(passages(&body, 450.into()).len(), 3, "the other models have read the notes cut as before");
    let short = body.replace("- [[a-note]]\n- [[another-note]]", "Everything is picked in september.");
    assert_eq!(passages(&short, BOTH).len(), 3, "a short section says something");
    assert_eq!(texts(passages("## See also\n\n- [[a-note]]", BOTH)), ["## See also\n\n- [[a-note]]"], "all there is");
}
