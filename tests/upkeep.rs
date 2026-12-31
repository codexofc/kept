//! The maintenance commands on a temporary database, and what they compute. No model.
mod common;

use common::{at, write};
use kept::store::event::{Content, Kind, Seen};
use kept::store::Store;
use kept::upkeep;
use std::path::{Path, PathBuf};
use std::process::Command;

struct Root(PathBuf);

impl Drop for Root {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn empty(name: &str) -> Root {
    let r = std::env::temp_dir().join(format!("kept-upkeep-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&r);
    std::fs::create_dir_all(&r).unwrap();
    Root(r)
}

fn put(key: &str, description: &str, body: &str) -> (String, Kind) {
    let content =
        Content { description: description.into(), kind: "project".into(), body: body.into(), verified: Some("2026-01-01".into()), ..Content::default() };
    (key.into(), Kind::Put(content))
}

/// Two notes as an import leaves them, `alpha` citing `beta`.
fn root(name: &str) -> (Root, Store) {
    let r = empty(name);
    let mut store = Store::open(&r.0).unwrap();
    write(&mut store, &[put("fam/proj/alpha", "the alpha note", "See [[beta]].\n"), put("fam/proj/beta", "the beta note", "Body of beta.\n")], None).unwrap();
    store.mark_imported().unwrap();
    (r, store)
}

/// Success, standard output, standard error.
fn kept(root: &Path, args: &[&str]) -> (bool, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_kept"))
        .args(args)
        .env("HOME", root)
        .env("KEPT_ROOT", root)
        .env("KEPT_MODEL", root.join("no-model"))
        .env("KEPT_NO_DAEMON", "1")
        .output()
        .unwrap();
    (out.status.success(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
}

#[test]
fn check_list_curation_and_secrets_read_the_database() {
    let (r, mut store) = root("read");
    let (ok, out, err) = kept(&r.0, &["check"]);
    assert!(ok && out.contains("2 note(s) checked, 0 problem(s)."), "{out}{err}");
    let (ok, out, _) = kept(&r.0, &["list"]);
    assert!(ok && out == "fam\n  fam/proj\t2 note(s)\n", "{out}");
    let (ok, out, _) = kept(&r.0, &["curation"]);
    assert!(ok && out.contains("- [ ] `fam/proj/alpha.md`"), "{out}");
    assert!(kept(&r.0, &["secrets"]).0);

    write(&mut store, &[put("fam/proj/gamma", "d", "one\ntoken glpat-ABCDEFGHIJKLMNOPQRS\n")], None).unwrap();
    let (ok, out, _) = kept(&r.0, &["secrets"]);
    assert!(!ok && out.contains("fam/proj/gamma.md:") && out.contains("GitLab token"), "{out}");
    // A folder that is given is still read as files.
    let folder = r.0.join("elsewhere");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("x.md"), "password = Tr0ub4dor&3xx\n").unwrap();
    let (ok, out, _) = kept(&r.0, &["secrets", folder.to_str().unwrap()]);
    assert!(!ok && out.contains("x.md:1  password") && !out.contains("gamma"), "{out}");
}

#[test]
fn since_lists_what_was_written_and_not_the_import() {
    let (r, mut store) = root("since");
    let (ok, out, err) = kept(&r.0, &["since", "1"]);
    assert!(ok && out == "nothing changed in the last 1 day(s)\n", "{out}{err}");
    let append = Kind::Append { text: "More.".into(), verified: "2026-01-02".into() };
    write(&mut store, &[("fam/proj/alpha".into(), append), put("fam/other/gamma", "d", "g\n")], None).unwrap();
    write(&mut store, &[("fam/proj/beta".into(), Kind::Learn { query: "where is beta".into() })], None).unwrap();
    let (_, out, _) = kept(&r.0, &["since", "1"]);
    assert!(out.starts_with("fam/other\n") && out.contains(" added     gamma.md") && out.contains(" modified  alpha.md"), "{out}");
    assert!(!out.contains("beta.md"), "neither the import nor a confirmation is writing: {out}");
    write(&mut store, &[("fam/proj/beta".into(), Kind::Status(kept::store::event::Status::Deleted))], None).unwrap();
    assert!(kept(&r.0, &["since", "1"]).1.contains(" deleted   beta.md"));
}

#[test]
fn why_shows_the_events_and_the_citing_notes() {
    let (r, mut store) = root("why");
    let (ok, out, err) = kept(&r.0, &["why", "beta"]);
    assert!(ok, "{err}");
    assert!(out.starts_with("fam/proj/beta.md\n  name           beta\n") && out.contains("history (0 event(s))"), "{out}");
    assert!(out.contains("cited by 1 note(s)\n  fam/proj/alpha.md"), "{out}");
    let append = Kind::Append { text: "More.".into(), verified: "2026-01-02".into() };
    write(&mut store, &[("fam/proj/beta".into(), append)], None).unwrap();
    let out = kept(&r.0, &["why", "beta"]).1;
    assert!(out.contains("history (1 event(s))") && out.contains("  completed\n"), "{out}");
    let (ok, _, err) = kept(&r.0, &["why", "nope"]);
    assert!(!ok && err.contains("not found: nope"), "{err}");
}

#[test]
fn a_stray_file_is_reported() {
    let (r, _store) = root("stray");
    std::fs::create_dir_all(r.0.join("fam/proj")).unwrap();
    std::fs::write(r.0.join("fam/proj/MEMORY.md"), "# index\n").unwrap();
    std::fs::write(r.0.join("fam/proj/dropped.md"), "left here by an agent\n").unwrap();
    let (ok, out, _) = kept(&r.0, &["check"]);
    assert!(!ok && out.contains("fam/proj/dropped.md\t") && out.contains("kept import"), "{out}");
    assert!(!out.contains("MEMORY.md\t"), "{out}");
    let (ok, out, _) = kept(&r.0, &["status"]);
    assert!(ok && out.contains("fam/proj/dropped.md") && out.contains("kept import") && !out.contains("MEMORY.md"), "{out}");
}

#[test]
fn a_conflict_is_reported() {
    let (r, mut store) = root("conflict");
    // Two rewrites, neither of which had seen the other.
    write(&mut store, &[put("fam/proj/alpha", "d", "from here\n")], None).unwrap();
    write(&mut store, &[put("fam/proj/alpha", "d", "from there\n")], Some(&Seen::new())).unwrap();
    let (ok, out, _) = kept(&r.0, &["check"]);
    assert!(!ok && out.contains("fam/proj/alpha.md\t") && out.contains("conflict"), "{out}");
    let (ok, out, _) = kept(&r.0, &["status"]);
    assert!(ok && out.contains("conflict: fam/proj/alpha.md") && !out.contains("beta"), "{out}");
}

#[test]
fn a_root_without_a_database_asks_for_the_import() {
    let r = empty("markdown");
    std::fs::create_dir_all(r.0.join("fam/proj")).unwrap();
    std::fs::write(r.0.join("fam/proj/alpha.md"), "---\nname: alpha\n---\n\nbody\n").unwrap();
    for args in [&["check"][..], &["curation"], &["list"], &["secrets"], &["since"], &["why", "alpha"], &["status"]] {
        let (ok, _, err) = kept(&r.0, args);
        assert!(!ok && err.contains("run `kept import`"), "{args:?}: {err}");
    }
    assert!(!Store::path(&r.0).exists(), "asking does not create one");
    // The line of a prompt stays quiet.
    assert!(kept(&r.0, &["status", "--short"]).0);
}

#[test]
fn an_index_too_long_is_reported_from_the_notes_of_the_database() {
    let (r, mut store) = root("hot");
    let many = |kind: &str| -> Vec<(String, Kind)> {
        let content = |i: usize| Content { description: format!("{i} {}", "x".repeat(150)), kind: kind.into(), body: "b\n".into(), ..Content::default() };
        (0..200).map(|i| (format!("fam/{kind}/n-{i:03}"), Kind::Put(content(i)))).collect()
    };
    write(&mut store, &many("project"), None).unwrap();
    let (_, out, _) = kept(&r.0, &["curation"]);
    assert!(out.contains("- `fam/project`: ") && out.contains("notes left out of the hot index"), "{out}");
    assert!(!kept(&r.0, &["check"]).1.contains("above the"), "what can leave the index has left it");
    // Notes about the user never leave.
    write(&mut store, &many("user"), None).unwrap();
    let (ok, out, _) = kept(&r.0, &["check"]);
    assert!(!ok && out.contains("fam/user/MEMORY.md\tindex at ") && !out.contains("fam/project/MEMORY.md"), "{out}");
}

#[test]
fn a_review_lists_the_stale_the_long_and_the_undated() {
    let (_r, mut store) = root("review");
    let undated = Content { kind: "project".into(), body: "word ".repeat(2000), ..Content::default() };
    write(&mut store, &[("fam/proj/gamma".into(), Kind::Put(undated))], None).unwrap();
    let notes = store.all().unwrap();
    let review = upkeep::review(&notes, "2026-03-03");
    assert_eq!(review.stale, [(61, "fam/proj/alpha.md".to_string()), (61, "fam/proj/beta.md".to_string())]);
    assert_eq!(review.long, [(2500, "fam/proj/gamma.md".to_string())]);
    assert_eq!(review.undated, ["fam/proj/gamma.md"]);
    assert!(upkeep::review(&notes, "2026-03-02").stale.is_empty(), "sixty days is not yet stale");
}

#[test]
fn changes_leave_out_the_import_and_what_is_older() {
    let (_r, mut store) = root("changes");
    assert!(store.changes_since(0).unwrap().is_empty());
    write(&mut store, &[put("fam/proj/alpha", "d", "again\n"), put("fam/proj/gamma", "d", "g\n")], None).unwrap();
    let changes = store.changes_since(0).unwrap();
    let found: Vec<(&str, bool)> = changes.iter().map(|c| (c.key.as_str(), c.first)).collect();
    assert_eq!(found, [("fam/proj/alpha", false), ("fam/proj/gamma", true)]);
    assert!(store.changes_since(changes[1].at + 1).unwrap().is_empty());
    assert_eq!(store.changes_of(at(&store, "fam/proj/alpha").unwrap()).unwrap().len(), 1);
}

#[test]
fn a_database_that_cannot_be_read_says_what_to_do() {
    let r = empty("unreadable");
    let newer = |r: &Path| {
        Store::open(r).unwrap();
        rusqlite::Connection::open(Store::path(r)).unwrap().execute_batch("pragma user_version = 99").unwrap();
    };
    let text = |r: &Path| std::fs::write(Store::path(r), "not a database\n".repeat(200)).unwrap();
    for (spoil, said) in [(&newer as &dyn Fn(&Path), "update this one"), (&text, "`kept restore` puts a copy back")] {
        let _ = std::fs::remove_file(Store::path(&r.0));
        spoil(&r.0);
        for args in [&["check"][..], &["curation"], &["list"], &["secrets"], &["since"], &["why", "alpha"], &["status"]] {
            let out = Command::new(env!("CARGO_BIN_EXE_kept")).args(args).env("HOME", &r.0).env("KEPT_ROOT", &r.0).env("KEPT_NO_DAEMON", "1").output().unwrap();
            let err = String::from_utf8_lossy(&out.stderr);
            assert_eq!(out.status.code(), Some(1), "{args:?}: {err}");
            assert!(err.contains(said), "{args:?}: {err}");
        }
    }
}
