use kept::note::Note;
use kept::secrets::{scan_notes, scan_text};
use kept::store::event::Status;
use kept::store::Entry;

#[test]
fn real_looking_secrets_are_found_with_their_line() {
    let text = "title\nglpat-ABCDEFGHIJKLMNOPQR\nnothing\nsk-ant-abcdefghijklmnopqrstuvwxyz\npassword = Tr0ub4dor&3xx\n";
    let hits = scan_text("a.md", text);
    let kinds: Vec<(&str, usize)> = hits.iter().map(|h| (h.kind, h.line)).collect();
    assert!(kinds.contains(&("GitLab token", 2)), "{kinds:?}");
    assert!(kinds.contains(&("Anthropic key", 4)), "{kinds:?}");
    assert!(kinds.contains(&("password", 5)), "{kinds:?}");
}

#[test]
fn documented_placeholders_are_not_secrets() {
    let text = "grant_type=password&username=x\npassword: <fill in>\nmdp = ...\npassword=MY_PASSWORD_HERE\nthe word passwd: short\n10 POST `password=WRONG` then locked\n";
    assert!(scan_text("a.md", text).is_empty());
}

#[test]
fn a_note_is_scanned_header_included_under_the_path_of_its_file() {
    let note = Note::parse("---\nname: a\nsource: glpat-ABCDEFGHIJKLMNOPQR\n---\n\nfirst\npassword = Tr0ub4dor&3xx\n");
    let entry = Entry { id: Default::default(), asked: None, key: "fam/proj/a".into(), note, status: Status::Active, conflict: false, rev: 1 };
    let hits = scan_notes(&[entry]);
    let found: Vec<(&str, &str, usize)> = hits.iter().map(|h| (h.path.as_str(), h.kind, h.line)).collect();
    assert_eq!(found, [("fam/proj/a.md", "GitLab token", 3), ("fam/proj/a.md", "password", 7)]);
}
