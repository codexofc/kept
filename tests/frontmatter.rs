//! The frontmatter is the contract of the memory: if it is misread, everything
//! derived from it lies.

use kept::Note;

#[test]
fn reads_top_level_fields() {
    let raw = "---\nname: token-rotation\ndescription: How a token gets renewed\ntype: reference\n---\n\nThe body of the fact.\n";
    let note = Note::parse(raw);
    assert_eq!(note.field("name"), Some("token-rotation"));
    assert_eq!(note.field("description"), Some("How a token gets renewed"));
    assert_eq!(note.field("type"), Some("reference"));
}

#[test]
fn separates_body_from_frontmatter() {
    let raw = "---\nname: x\n---\n\nThe body of the fact.\nOn two lines.\n";
    assert_eq!(Note::parse(raw).body(), "The body of the fact.\nOn two lines.\n");
}

#[test]
fn tolerates_a_file_without_frontmatter() {
    let raw = "Just text, no header.\n";
    let note = Note::parse(raw);
    assert_eq!(note.field("name"), None);
    assert_eq!(note.body(), "Just text, no header.\n");
}

#[test]
fn flattens_nested_keys_one_level() {
    // Tools that write notes often nest `type` under `metadata:`.
    let raw = "---\nname: x\nmetadata:\n  type: project\n  origin: session\n---\n\nbody\n";
    let note = Note::parse(raw);
    assert_eq!(note.field("name"), Some("x"));
    assert_eq!(note.field("type"), Some("project"));
    assert_eq!(note.field("origin"), Some("session"));
}

#[test]
fn a_top_level_key_wins_over_a_nested_one() {
    let raw = "---\ntype: reference\nmetadata:\n  type: project\n---\n\nbody\n";
    assert_eq!(Note::parse(raw).field("type"), Some("reference"));
}

#[test]
fn the_container_key_itself_is_not_a_field() {
    let raw = "---\nmetadata:\n  type: project\n---\n\nbody\n";
    assert_eq!(Note::parse(raw).field("metadata"), None);
}

#[test]
fn strips_quotes_around_a_value() {
    let raw = "---\ndescription: \"A quoted value\"\n---\n\nbody\n";
    assert_eq!(Note::parse(raw).field("description"), Some("A quoted value"));
}

#[test]
fn a_missing_status_means_active() {
    assert!(Note::parse("---\nname: x\n---\n\nbody\n").is_active());
}

#[test]
fn an_archived_status_makes_the_note_inactive() {
    assert!(!Note::parse("---\nname: x\nstatus: archived\n---\n\nbody\n").is_active());
}

#[test]
fn only_the_quotes_around_a_value_go_away() {
    let read = |value: &str| Note::parse(&format!("---\ndescription: {value}\n---\n\nbody\n")).field("description").unwrap_or_default().to_string();
    assert_eq!(read("a partial index WHERE status='OPEN'"), "a partial index WHERE status='OPEN'");
    assert_eq!(read("they said \"stop\""), "they said \"stop\"");
    assert_eq!(read("\"left\" and \"right\""), "\"left\" and \"right\"");
    assert_eq!(read("\"rule: never \\\"force\\\" it\""), "rule: never \"force\" it");
    assert_eq!(read("'it''s a rule: never'"), "it's a rule: never");
    assert_eq!(read("\"C:\\new\""), "C:\\new", "a backslash is only a backslash");
}

#[test]
fn what_is_rendered_is_read_back_the_same() {
    let values = [
        "plain",
        "rule: never do X",
        "ends with a colon:",
        "[a, b]",
        "[[other-note]]",
        "# not a comment",
        "\"quoted\"",
        "'quoted'",
        "\"left\" and \"right\"",
        "a \\\" backslash and a quote: \\",
        " spaces around ",
        "\"",
        "'",
        "é → ✓",
    ];
    let bodies =
        ["", "text", "text\n", "---\nrule\n---\n", "\ttab\n\n\n\nblank lines\n\n", "see [[a|b]] and [[c#d]]", "name: not a field\n", "\r\nwindows\r\n"];
    for value in values {
        for body in bodies {
            let fields = [("name", "x"), ("description", value), ("unknown", value)].map(|(k, v)| (k.to_string(), v.to_string()));
            let note = Note::new(fields.into(), body.to_string());
            assert_eq!(Note::parse(&note.render()), note, "{}", note.render());
        }
    }
}

#[test]
fn the_fields_are_rendered_in_a_known_order() {
    let raw = "---\nname: x\ndescription: \"d: e\"\ntype: project\nstatus: archived\nverified: 2026-01-01\ndepends_on: a\nsuperseded_by: [[y]]\nsource: b\nanother: c\n---\n\nbody\n";
    assert_eq!(Note::parse(raw).render(), raw);
}

#[test]
fn a_rule_right_under_the_header_belongs_to_the_body() {
    assert_eq!(Note::parse("---\nname: x\n---\n---\nbody\n").body(), "---\nbody\n");
}

#[test]
fn a_line_of_the_header_that_nobody_reads_is_named() {
    let unread = |header: &str| Note::unread(&format!("---\n{header}\n---\n\nbody: text\n- item\n")).join("|");
    assert_eq!(unread("name: x\n\nmetadata:\n  type: project\nempty: \"\""), "");
    assert_eq!(unread("name: x\ntags:\n  - one\n# why\ndescription: >\n  folded text"), "  - one|# why|  folded text");
    assert_eq!(unread("type: a\nmetadata:\n  type: b"), "  type: b", "hidden by the one above");
    assert!(Note::unread("no header\n- item\n").is_empty());
}
