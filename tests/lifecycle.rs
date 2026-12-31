//! The life of a note, on a database of its own: each operation keeps what it does not
//! touch, and none of them hides what somebody else wrote meanwhile.
use kept::lifecycle::{append, ask, ask_all, create, delete, edit, erase, link, relink, relocate, supersede, verify, Asked, NewNote};
use kept::store::event::{name_of, revision, Kind, Status};
use kept::store::{Entry, Store};
use std::path::PathBuf;

struct Root(PathBuf);

impl Drop for Root {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const DAY: &str = "2026-02-02";

fn new<'a>(name: &'a str, body: &'a str) -> NewNote<'a> {
    NewNote { project: "fam/proj", name, kind: "project", description: "what it says", asks: None, depends_on: None, source: None, body }
}

fn root(name: &str) -> (Root, Store) {
    let r = std::env::temp_dir().join(format!("kept-life-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&r);
    let mut store = Store::open(&r).unwrap();
    create(&mut store, &new("alpha", "First, see [[beta]] and [[Beta|that one]]."), "2026-01-01").unwrap();
    create(&mut store, &new("beta", "Body of beta."), "2026-01-01").unwrap();
    (Root(r), store)
}

fn note(store: &Store, name: &str) -> Entry {
    store.find(name, None).unwrap()
}

/// The note as the editor of somebody shows it, and the version it is.
fn opened(store: &Store, name: &str) -> (String, kept::store::event::Seen) {
    let (entry, seen) = store.at_revision(note(store, name).id).unwrap().unwrap();
    (entry.note.render(), seen)
}

#[test]
fn a_new_note_has_all_its_fields_and_takes_no_other_place() {
    let (_r, mut store) = root("create");
    let gamma = NewNote {
        description: "a rule: never\non two lines",
        asks: Some("Why? | Pourquoi ?"),
        depends_on: Some("tool 1.2"),
        source: Some("ticket 7"),
        ..new("gamma", "The body.\n\n")
    };
    assert_eq!(create(&mut store, &gamma, DAY).unwrap(), "fam/proj/gamma");
    let expected = "---\nname: gamma\ndescription: \"a rule: never on two lines\"\ntype: project\nstatus: active\nverified: 2026-02-02\ndepends_on: tool 1.2\nsource: ticket 7\nasks: Why? | Pourquoi ?\n---\n\nThe body.\n";
    assert_eq!(note(&store, "gamma").note.render(), expected);
    assert_eq!(note(&store, "gamma").note.asks(), ["Why?", "Pourquoi ?"]);

    let refused = |store: &mut Store, n: NewNote, why: &str| {
        let e = create(store, &n, DAY).unwrap_err();
        assert!(e.contains(why), "{why} is not in: {e}");
    };
    refused(&mut store, new("alpha", "again"), "already exists");
    refused(&mut store, new("Bad_Name", "b"), "convention");
    refused(&mut store, NewNote { kind: "idea", ..new("x", "b") }, "invalid type");
    refused(&mut store, NewNote { description: " ", ..new("x", "b") }, "description");
    refused(&mut store, new("x", "token glpat-ABCDEFGHIJKLMNOPQRS"), "secret");
    refused(&mut store, NewNote { description: "glpat-ABCDEFGHIJKLMNOPQRS", ..new("x", "b") }, "secret");
    for project in ["proj", "a/b/c", "../up", "fam/..", "/fam", "fam/", ".kept/x"] {
        refused(&mut store, NewNote { project, ..new("x", "b") }, "family/project");
    }
    assert_eq!(store.all().unwrap().len(), 3);
}

#[test]
fn of_several_writers_of_one_name_only_one_creates_it() {
    let (r, _store) = root("race");
    let start = std::sync::Barrier::new(8);
    let created = std::thread::scope(|scope| {
        let writers: Vec<_> = (0..8)
            .map(|n| {
                let (root, start) = (&r.0, &start);
                scope.spawn(move || {
                    let mut store = Store::open(root).unwrap();
                    start.wait();
                    create(&mut store, &new("gamma", &format!("from {n}")), DAY).is_ok()
                })
            })
            .collect();
        writers.into_iter().map(|w| w.join().unwrap()).filter(|&ok| ok).count()
    });
    assert_eq!(created, 1, "the others are told that it exists");
    assert!(!note(&Store::open(&r.0).unwrap(), "gamma").conflict);
}

#[test]
fn a_paragraph_and_a_verification_change_nothing_else() {
    let (_r, mut store) = root("append");
    let before = note(&store, "alpha").note;
    assert_eq!(append(&mut store, "Alpha", Some("fam/proj"), "\nOne more fact.\n", DAY).unwrap(), "fam/proj/alpha");
    let after = note(&store, "alpha").note;
    assert_eq!(after.body(), format!("{}\nOne more fact.\n", before.body()));
    assert_eq!((after.field("verified"), after.field("description")), (Some(DAY), before.field("description")));
    verify(&mut store, "beta", None, DAY).unwrap();
    assert_eq!(note(&store, "beta").note.field("verified"), Some(DAY));
    assert!(append(&mut store, "beta", None, "glpat-ABCDEFGHIJKLMNOPQRS", DAY).unwrap_err().contains("secret"));
    assert!(append(&mut store, "nope", None, "x", DAY).unwrap_err().contains("not found"));
}

#[test]
fn two_notes_of_one_name_are_told_apart_by_their_project() {
    let (_r, mut store) = root("homonyms");
    create(&mut store, &NewNote { project: "fam/other", ..new("alpha", "Elsewhere.") }, DAY).unwrap();
    let e = append(&mut store, "alpha", None, "x", DAY).unwrap_err();
    assert!(e.contains("fam/other/alpha.md, fam/proj/alpha.md") && e.contains("--project"), "{e}");
    assert_eq!(append(&mut store, "alpha", Some("fam/other"), "x", DAY).unwrap(), "fam/other/alpha");
    assert!(append(&mut store, "beta", Some("fam/oth"), "x", DAY).is_err(), "the start of a name is not a project");
}

#[test]
fn a_replaced_note_leaves_its_links_to_the_new_one() {
    let (_r, mut store) = root("supersede");
    create(&mut store, &new("older", "The way before."), DAY).unwrap();
    supersede(&mut store, "older", None, &new("beta-1", "Then this."), DAY).unwrap();
    supersede(&mut store, "beta-1", None, &new("beta-2", "Then that."), DAY).unwrap();
    let (old, new_key, links) = supersede(&mut store, "beta", None, &new("beta-3", "New body."), DAY).unwrap();
    assert_eq!((old.as_str(), new_key.as_str(), links), ("fam/proj/beta", "fam/proj/beta-3", 2));
    assert_eq!(note(&store, "alpha").note.body(), "First, see [[beta-3]] and [[beta-3|that one]].\n");
    assert_eq!(note(&store, "alpha").note.field("verified"), Some("2026-01-01"), "a link rewritten verifies nothing");
    let archived = |name: &str| note(&store, name).status;
    let id = |name: &str| Some(note(&store, name).id);
    assert_eq!(archived("beta"), Status::Archived { by: id("beta-3") });
    assert_eq!(archived("older"), Status::Archived { by: id("beta-2") }, "it leads to the note that is active");
    assert_eq!(note(&store, "beta").note.field("superseded_by"), Some("[[beta-3]]"));

    let e = supersede(&mut store, "alpha", None, &new("beta-3", "x"), DAY).unwrap_err();
    assert!(e.contains("already exists") && note(&store, "alpha").status == Status::Active, "all of it or nothing: {e}");
}

#[test]
fn a_note_that_moves_keeps_its_links_and_what_it_was() {
    let (_r, mut store) = root("move");
    let before = note(&store, "beta");
    let moved = relocate(&mut store, "beta", None, "fam/other/gamma").unwrap();
    assert_eq!(moved, ("fam/proj/beta".into(), "fam/other/gamma".into(), 2));
    assert_eq!(note(&store, "alpha").note.body(), "First, see [[gamma]] and [[gamma|that one]].\n", "the text says it, as it will be exported");
    let after = note(&store, "gamma");
    assert_eq!((after.id, after.note.body(), after.note.field("name")), (before.id, before.note.body(), Some("gamma")));
    assert!(store.find("beta", None).is_err());
    assert_eq!(store.citing(after.id).unwrap().iter().map(|e| e.key.as_str()).collect::<Vec<_>>(), ["fam/proj/alpha"]);

    // To another project under the same name, the links have nothing to change.
    assert_eq!(relocate(&mut store, "gamma", None, "fam/proj").unwrap(), ("fam/other/gamma".into(), "fam/proj/gamma".into(), 0));
    assert_eq!(store.citing(after.id).unwrap().len(), 1);
    // The note that replaced another keeps being its successor.
    supersede(&mut store, "alpha", None, &new("delta", "New."), DAY).unwrap();
    relocate(&mut store, "delta", None, "fam/proj/epsilon").unwrap();
    assert_eq!(note(&store, "alpha").note.field("superseded_by"), Some("[[epsilon]]"));

    for (to, why) in [
        ("fam/proj/epsilon", "already exists"),
        ("fam", "family/project"),
        ("../x", "family/project"),
        ("fam/proj/Bad", "convention"),
        ("fam/proj/a/b", "convention"),
    ] {
        let e = relocate(&mut store, "gamma", None, to).unwrap_err();
        assert!(e.contains(why), "{to}: {e}");
    }
    assert_eq!(note(&store, "gamma").key, "fam/proj/gamma");
}

#[test]
fn a_note_that_lost_its_name_gets_one_of_its_own() {
    let (_r, mut store) = root("displaced");
    // The one of another machine, older than ours.
    let other = [Kind::Move { to: "fam/proj/alpha".into() }, Kind::Put(kept::store::event::Content { body: "Elsewhere.\n".into(), ..Default::default() })];
    store.append(&other.map(|kind| (kept::store::Uuid(1), kind)), None).unwrap();
    assert_eq!(note(&store, "alpha").note.body(), "Elsewhere.\n");
    assert_eq!(note(&store, "alpha-2").asked.as_deref(), Some("fam/proj/alpha"));
    let (text, seen) = opened(&store, "alpha-2");
    assert!(!edit(&mut store, "alpha-2", None, &text, &seen).unwrap().1, "its text is not what is in question");
    relocate(&mut store, "alpha-2", None, "fam/proj/alpha-2").unwrap();
    assert_eq!((note(&store, "alpha-2").asked, store.conflicts().unwrap().len()), (None, 0));
}

#[test]
fn questions_for_a_whole_memory_only_reach_the_notes_without_any() {
    let (_r, mut store) = root("ask-all");
    ask(&mut store, "beta", None, &["Its own?"]).unwrap();
    let given = |path: &str, q: &str| (path.to_string(), vec![q.to_string(), "Et en français ?".to_string()]);
    let all = [given("fam/proj/alpha.md", "Why?"), given("fam/proj/alpha", "Twice?"), given("fam/proj/beta.md", "No."), given("fam/proj/gone.md", "Who?")];
    assert_eq!(ask_all(&mut store, &all).unwrap(), Asked { set: 1, skipped: 2, unknown: vec!["fam/proj/gone.md".into()] });
    assert_eq!((note(&store, "alpha").note.asks(), note(&store, "beta").note.asks()), (vec!["Why?", "Et en français ?"], vec!["Its own?"]));
    assert_eq!(ask_all(&mut store, &all).unwrap().set, 0);
    create(&mut store, &new("gamma", "g"), DAY).unwrap();
    let wrong = [given("fam/proj/gamma.md", "Fine?"), ("fam/proj/gamma.md".to_string(), vec![" ".to_string()])];
    assert!(ask_all(&mut store, &wrong).unwrap_err().contains("gamma") && note(&store, "gamma").note.asks().is_empty(), "all of it or nothing");
}

#[test]
fn a_link_is_added_both_ways_once() {
    let (_r, mut store) = root("link");
    for _ in 0..2 {
        assert_eq!(link(&mut store, "alpha", "beta", None).unwrap(), ("fam/proj/alpha".to_string(), "fam/proj/beta".to_string()));
        assert_eq!(note(&store, "beta").note.body(), "Body of beta.\n\nSee also [[alpha]], the same topic seen from proj.\n");
        assert_eq!(note(&store, "alpha").note.body().matches("[[beta]]").count(), 1, "it cited beta already");
        assert_eq!(note(&store, "beta").note.field("verified"), Some("2026-01-01"));
    }
}

#[test]
fn the_questions_of_a_note_are_replaced_as_a_whole() {
    let (_r, mut store) = root("ask");
    ask(&mut store, "beta", None, &["Why is it so?", " Pourquoi\nest-ce ainsi ? "]).unwrap();
    assert_eq!(note(&store, "beta").note.asks(), ["Why is it so?", "Pourquoi est-ce ainsi ?"]);
    ask(&mut store, "beta", None, &["Another one?"]).unwrap();
    assert_eq!(note(&store, "beta").note.asks(), ["Another one?"]);
    assert_eq!(note(&store, "beta").note.field("verified"), Some("2026-01-01"));
    assert!(ask(&mut store, "beta", None, &[" "]).is_err() && note(&store, "alpha").note.asks().is_empty());
}

#[test]
fn an_edit_keeps_what_was_appended_meanwhile() {
    let (_r, mut store) = root("edit");
    let (text, seen) = opened(&store, "alpha");
    append(&mut store, "alpha", None, "Arrived meanwhile.", DAY).unwrap();
    let text = text.replace("First,", "Rewritten,").replace("what it says", "what it says now");
    assert_eq!(edit(&mut store, "alpha", None, &text, &seen).unwrap(), ("fam/proj/alpha".to_string(), true));
    let now = note(&store, "alpha");
    assert_eq!(now.note.body(), "Rewritten, see [[beta]] and [[Beta|that one]].\n\nArrived meanwhile.\n");
    assert_eq!((now.note.field("description"), now.conflict), (Some("what it says now"), false));

    let (text, seen) = opened(&store, "alpha");
    let events = store.history(note(&store, "alpha").id).unwrap().len();
    assert!(!edit(&mut store, "alpha", None, &text, &seen).unwrap().1, "closed without a change");
    assert_eq!(store.history(note(&store, "alpha").id).unwrap().len(), events);
}

#[test]
fn an_edit_cannot_take_away_what_makes_a_note() {
    let (_r, mut store) = root("invalid");
    let (text, seen) = opened(&store, "alpha");
    for (spoiled, why) in [
        ("just a text".to_string(), "header"),
        (text.replace("name: alpha", "name: omega"), "supersede"),
        (text.replace("description: what it says\n", ""), "description"),
        (text.replace("type: project", "type: idea"), "type"),
        (text.replace("type: project", "- a list"), "- a list"),
        (text.split("First").next().unwrap().to_string(), "body"),
        (text.replace("First", "glpat-ABCDEFGHIJKLMNOPQRS"), "secret"),
    ] {
        let e = edit(&mut store, "alpha", None, &spoiled, &seen).unwrap_err();
        assert!(e.contains(why), "{why} is not in: {e}");
    }
    assert_eq!(opened(&store, "alpha").0, text);
}

#[test]
fn an_edit_settles_a_conflict_even_without_a_change() {
    let (_r, mut store) = root("settle");
    let (text, seen) = opened(&store, "alpha");
    edit(&mut store, "alpha", None, &text.replace("First", "One"), &seen).unwrap();
    edit(&mut store, "alpha", None, &text.replace("First", "Two"), &seen).unwrap();
    assert!(note(&store, "alpha").conflict);
    let (text, seen) = opened(&store, "alpha");
    assert!(edit(&mut store, "alpha", None, &text, &seen).unwrap().1);
    assert_eq!((note(&store, "alpha").conflict, opened(&store, "alpha").0), (false, text));
}

#[test]
fn an_edit_of_the_status_hides_only_what_its_author_saw() {
    let (_r, mut store) = root("status");
    let archive = |text: &str| text.replace("status: active", "status: archived");
    let (text, seen) = opened(&store, "alpha");
    append(&mut store, "alpha", None, "Arrived meanwhile.", DAY).unwrap();
    edit(&mut store, "alpha", None, &archive(&text), &seen).unwrap();
    let now = note(&store, "alpha");
    assert!(now.conflict && now.status == Status::Active && now.note.body().contains("meanwhile"), "{now:?}");

    let (text, seen) = opened(&store, "alpha");
    edit(&mut store, "alpha", None, &archive(&text), &seen).unwrap();
    assert_eq!((note(&store, "alpha").status, note(&store, "alpha").conflict), (Status::Archived { by: None }, false));
    let (text, seen) = opened(&store, "alpha");
    edit(&mut store, "alpha", None, &text.replace("archived", "active"), &seen).unwrap();
    assert_eq!((note(&store, "alpha").status, note(&store, "alpha").conflict), (Status::Active, false));
}

#[test]
fn a_deleted_note_keeps_its_history_and_an_erased_one_does_not() {
    let (_r, mut store) = root("delete");
    let first = note(&store, "alpha").id;
    assert_eq!(delete(&mut store, "alpha", None).unwrap(), "fam/proj/alpha");
    assert!(store.find("alpha", None).unwrap_err().contains("not found"));
    assert!(delete(&mut store, "alpha", None).is_err());
    assert_eq!(store.find_deleted("alpha", None).unwrap().id, first);
    assert!(store.history(first).unwrap().iter().any(|e| matches!(&e.kind, Kind::Put(c) if c.body.contains("First"))));

    create(&mut store, &new("alpha", "A new note."), DAY).unwrap();
    let second = note(&store, "alpha");
    assert_eq!((second.note.body(), second.conflict), ("A new note.\n", false));
    assert_ne!(second.id, first, "another note, which happens to have the name");

    delete(&mut store, "alpha", None).unwrap();
    assert_eq!(erase(&mut store, "alpha", None).unwrap(), ("fam/proj/alpha".to_string(), 1), "also once it is deleted, with the one before");
    assert_eq!(store.history(second.id).unwrap().len(), 2, "where it was, and the erase");
    assert_eq!(store.history(first).unwrap().len(), 2, "its name no longer reached it: who erases a name means all it held");
    create(&mut store, &new("alpha", "After."), DAY).unwrap();
    assert_eq!(name_of(&note(&store, "alpha").key), "alpha");
}

#[test]
fn a_revision_is_only_good_for_the_memory_it_comes_from() {
    let (_r, store) = root("revision");
    let seen = store.seen().unwrap();
    assert_eq!(store.seen_at(&revision(&seen)).unwrap(), seen);
    let ahead = seen.iter().map(|(device, seq)| (*device, seq + 1)).collect();
    for wrong in ["", "nonsense", "a:b", &revision(&ahead), "0123456789abcdef:1"] {
        assert!(store.seen_at(wrong).unwrap_err().contains("--rev"), "{wrong}");
    }
}

#[test]
fn relink_rewrites_every_spelling_of_the_old_name_and_keeps_aliases() {
    const TEXT: &str = "See [[beta]] and [[Beta_Two|that one]] and [[gamma#section]].\n";
    let (s, n) = relink(TEXT, "betatwo", "beta-three");
    assert_eq!(n, 1);
    assert!(s.contains("[[beta-three|that one]]"), "{s}");
    assert!(s.contains("[[beta]]") && s.contains("[[gamma#section]]"));
    let (s, n) = relink(TEXT, "beta", "beta-2");
    assert_eq!(n, 1);
    assert!(s.contains("[[beta-2]] and [[Beta_Two|that one]]"), "{s}");
}
