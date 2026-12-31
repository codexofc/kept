//! Markdown into the database and back: nothing is lost, nothing is altered, and an import
//! that cannot promise it changes nothing.
mod common;

use kept::chunking::Sizes;
use kept::feedback::Pair;
use kept::store::event::{Kind, Status};
use kept::store::{text_hash, Store};
use kept::transfer::{content_hash, export, import, Report};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

struct Dir(PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn dir(name: &str) -> Dir {
    let d = std::env::temp_dir().join(format!("kept-transfer-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    Dir(d)
}

const BUDGET: usize = 450;

fn note(name: &str, body: &str) -> String {
    format!("---\nname: {name}\ndescription: about {name}\ntype: project\nstatus: active\nverified: 2026-01-01\n---\n\n{body}")
}

fn write(root: &Path, rel: &str, text: impl AsRef<[u8]>) {
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// Every file under a directory but the state of kept and its copies, with its bytes.
fn files(root: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut out = BTreeMap::new();
    let mut dirs = vec![root.to_path_buf()];
    while let Some(d) = dirs.pop() {
        for path in std::fs::read_dir(d).unwrap().map(|e| e.unwrap().path()) {
            if path.is_dir() && !path.ends_with(".kept") && !path.ends_with("backups") {
                dirs.push(path);
            } else if path.is_file() {
                out.insert(path.strip_prefix(root).unwrap().to_str().unwrap().to_string(), std::fs::read(&path).unwrap());
            }
        }
    }
    out
}

fn body(store: &Store, key: &str) -> String {
    store.get(key).unwrap().expect("a note").note.body().to_string()
}

/// What a file says, without the parser of kept: the lines of its header in any order and
/// without their quoting, and its body to the byte.
fn says(raw: &[u8]) -> (Vec<String>, String) {
    let raw = String::from_utf8(raw.to_vec()).unwrap();
    let (header, body) = raw.strip_prefix("---\n").unwrap().split_once("\n---\n\n").unwrap();
    let mut lines: Vec<String> = header.lines().map(|l| l.replace(['"', '\\'], "")).collect();
    lines.sort();
    (lines, body.to_string())
}

#[test]
fn a_folder_goes_in_and_comes_out_the_same() {
    for corpus in ["small", "large"] {
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("bench/corpora").join(corpus);
        let mut before = files(&source);
        before.retain(|path, _| path.ends_with(".md"));
        let (root, out) = (dir(&format!("root-{corpus}")), dir(&format!("out-{corpus}")));
        let report = import(&root.0, &source, BUDGET).unwrap();
        assert_eq!(report, Report { added: before.len(), ..Report::default() });
        assert_eq!(export(&Store::open(&root.0).unwrap(), &out.0).unwrap(), before.len());
        let after = files(&out.0);
        assert!(before.len() > 10 && before.keys().eq(after.keys()));
        for (path, raw) in &before {
            assert_eq!(says(&after[path]), says(raw), "{path}");
        }
        assert!(files(&source).len() > before.len(), "a folder that is not the root stays where it is");

        // The export is a memory again, and says the same as the database.
        let again = import(&root.0, &out.0, BUDGET).unwrap();
        assert_eq!(again, Report { identical: before.len(), ..Report::default() });
    }
}

#[test]
fn odd_notes_survive() {
    let (root, out) = (dir("odd"), dir("odd-out"));
    let odd = [
        ("rule", note("rule", "---\n\nabove\n\n---\n\nbelow\n---\n")),
        ("links", note("links", "see [[other|that one]] and [[other#part]] and [[unclosed\n")),
        ("tabs", note("tabs", "\tcode\there\n\n\n\nafter three blank lines  \n")),
        ("no-newline", note("no-newline", "no final newline")),
        ("newlines", note("newlines", "many final newlines\n\n\n")),
        ("empty", note("empty", "")),
        ("quotes", note("quotes", "x\n").replace("about quotes", "\"where: \\\"status\\\" = 'OPEN'\"")),
        ("last-quote", note("last-quote", "x\n").replace("about last-quote", "a partial index WHERE status='OPEN'")),
        (
            "unknown",
            note("unknown", "x\n").replace(
                "verified: 2026-01-01",
                "verified: 2026-01-01\ndepends_on: \"[[rule]]: its order\"\nsource: a talk\nauthor: someone\ntags: \"[a, b]\"",
            ),
        ),
        ("renamed", note("another-name", "x\n")),
        ("archived", note("archived", "x\n").replace("status: active", "status: archived").replace("\n---\n\nx", "\nsuperseded_by: [[rule]]\n---\n\nx")),
        ("no-successor", note("no-successor", "x\n").replace("status: active", "status: archived")),
        ("draft", note("draft", "x\n").replace("status: active", "status: draft")),
        ("symbols", note("symbols", "\u{feff}é ✓ \u{0} 🚀\r\nend\r\n")),
    ];
    for (name, text) in &odd {
        write(&root.0, &format!("fam/proj/{name}.md"), text);
    }
    // No header, one level too deep, and one level short.
    write(&root.0, "fam/proj/sub/bare.md", "just text\n\n---\n\nand a rule\n");
    write(&root.0, "top.md", note("top", "x\n"));
    import(&root.0, &root.0, BUDGET).unwrap();
    let store = Store::open(&root.0).unwrap();
    export(&store, &out.0).unwrap();
    let after = files(&out.0);
    for (name, text) in &odd {
        assert_eq!(String::from_utf8_lossy(&after[&format!("fam/proj/{name}.md")]), text.as_str());
    }
    assert_eq!(says(&after["top.md"]), says(note("top", "x\n").as_bytes()));
    let bare = String::from_utf8_lossy(&after["fam/proj/sub/bare.md"]);
    assert_eq!(bare, "---\nname: bare\nstatus: active\n---\n\njust text\n\n---\n\nand a rule\n", "it gains the header it lacked");
    assert_eq!(store.get("fam/proj/archived").unwrap().unwrap().status, Status::Archived { by: Some(store.get("fam/proj/rule").unwrap().unwrap().id) });
    assert_eq!(store.get("fam/proj/draft").unwrap().unwrap().status, Status::Active);
}

#[test]
fn a_note_knows_which_one_replaced_it() {
    let root = dir("replaced");
    let archived = |name: &str, by: &str| {
        note(name, "x\n").replace("status: active", "status: archived").replace("\n---\n\nx", &format!("\nsuperseded_by: [[{by}]]\n---\n\nx"))
    };
    write(&root.0, "fam/proj/home.md", archived("home", "deploy"));
    write(&root.0, "fam/proj/far.md", archived("far", "Only_There"));
    write(&root.0, "fam/proj/doubt.md", archived("doubt", "twice"));
    write(&root.0, "fam/proj/lost.md", archived("lost", "nowhere"));
    for there in ["fam/proj/deploy", "other/proj/deploy", "other/proj/only-there", "a/proj/twice", "b/proj/twice"] {
        write(&root.0, &format!("{there}.md"), note(there.rsplit('/').next().unwrap(), "x\n"));
    }
    import(&root.0, &root.0, BUDGET).unwrap();
    let store = Store::open(&root.0).unwrap();
    let by = |name: &str| {
        let entry = store.get(&format!("fam/proj/{name}")).unwrap().unwrap();
        let Status::Archived { by } = entry.status else { panic!("{entry:?}") };
        (by.map(|by| store.note(by).unwrap().unwrap().key), entry.note.field("superseded_by").unwrap().to_string())
    };
    assert_eq!(by("home"), (Some("fam/proj/deploy".into()), "[[deploy]]".into()), "the one of its own project");
    assert_eq!(by("far"), (Some("other/proj/only-there".into()), "[[only-there]]".into()), "the only one there is");
    assert_eq!(by("doubt"), (None, "[[twice]]".into()), "what cannot be told is left as it was written");
    assert_eq!(by("lost"), (None, "[[nowhere]]".into()));
}

#[test]
fn the_originals_are_moved_only_once_verified() {
    let root = dir("moved");
    write(&root.0, "fam/proj/alpha.md", note("alpha", "A.\n"));
    write(&root.0, "fam/common/beta.md", note("beta", "B.\n"));
    write(&root.0, "fam/proj/MEMORY.md", "# generated\n");
    let before = files(&root.0);
    import(&root.0, &root.0, BUDGET).unwrap();
    let mut after = files(&root.0);
    assert!(after.remove("kept.db").is_some());
    for note in ["fam/proj/alpha.md", "fam/common/beta.md"] {
        assert_eq!(after.remove(&format!("before-kept-db/{note}")), before.get(note).cloned(), "{note}");
    }
    assert_eq!(after.into_keys().collect::<Vec<_>>(), ["fam/proj/MEMORY.md"]);
    assert_eq!(kept::hot::notes_of(&root.0), Vec::<PathBuf>::new(), "the originals are no longer notes");

    // A note that comes back under a name already put aside does not take its place.
    let mut store = Store::open(&root.0).unwrap();
    assert!(store.changes_since(0).unwrap().is_empty(), "an import is not something written");
    common::write(&mut store, &[("fam/proj/alpha".into(), Kind::Append { text: "More.".into(), verified: "2026-02-02".into() })], None).unwrap();
    assert_eq!(store.changes_since(0).unwrap().len(), 1);
    export(&store, &root.0).unwrap();
    assert_eq!(import(&root.0, &root.0, BUDGET).unwrap(), Report { identical: 2, ..Report::default() });
    assert_eq!(files(&root.0).get("before-kept-db/fam/proj/alpha.md"), before.get("fam/proj/alpha.md"));
    assert!(kept::hot::notes_of(&root.0).is_empty());
}

#[test]
fn an_interrupted_import_is_finished_by_the_next_one() {
    let root = dir("interrupted");
    for name in ["alpha", "beta"] {
        write(&root.0, &format!("fam/proj/{name}.md"), note(name, "Text.\n"));
    }
    // Stopped while it wrote, then once the database was in place and half the files moved.
    write(&root.0, "kept.db.new", "half a database");
    import(&root.0, &root.0, BUDGET).unwrap();
    std::fs::rename(root.0.join("before-kept-db/fam/proj/beta.md"), root.0.join("fam/proj/beta.md")).unwrap();
    assert_eq!(import(&root.0, &root.0, BUDGET).unwrap(), Report { identical: 1, ..Report::default() });
    let left: Vec<String> = files(&root.0).into_keys().collect();
    assert_eq!(left, ["before-kept-db/fam/proj/alpha.md", "before-kept-db/fam/proj/beta.md", "kept.db"]);
}

#[test]
fn a_note_written_to_during_the_import_is_not_put_aside() {
    let root = dir("meanwhile");
    write(&root.0, "fam/proj/alpha.md", note("alpha", "Before.\n"));
    write(&root.0, "fam/proj/beta.md", note("beta", "B.\n"));
    std::os::unix::fs::symlink(root.0.join("fam/proj"), root.0.join("fam/alias")).unwrap();
    std::fs::create_dir_all(root.0.join(".kept")).unwrap();
    // The import reads this file after the notes, and waits for someone to write in it.
    let pipe = root.0.join(".kept/questions.json");
    let name = std::ffi::CString::new(pipe.to_str().unwrap()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
    let from = root.0.clone();
    let running = std::thread::spawn(move || import(&from, &from, BUDGET));
    let mut questions = std::fs::OpenOptions::new().write(true).open(&pipe).unwrap();
    write(&root.0, "fam/proj/alpha.md", note("alpha", "Meanwhile.\n"));
    std::io::Write::write_all(&mut questions, b"{}").unwrap();
    drop(questions);
    let report = running.join().unwrap().unwrap();
    assert_eq!((report.added, report.different.len()), (4, 2), "alpha, under its two names: {report:?}");
    assert!(std::fs::read_to_string(root.0.join("fam/proj/alpha.md")).unwrap().contains("Meanwhile."));
    assert!(!root.0.join("fam/proj/beta.md").exists());
}

/// An import that fails names every culprit and leaves each file where it was.
fn refused(root: &Path, from: &Path, culprits: &[&str]) {
    let before = files(root);
    let message = import(root, from, BUDGET).expect_err("refused");
    for culprit in culprits {
        assert!(message.contains(culprit), "{culprit} is not in: {message}");
    }
    assert!(files(root) == before, "something changed");
}

#[test]
fn a_file_that_does_not_come_back_stops_everything() {
    let root = dir("unreadable");
    write(&root.0, "fam/proj/alpha.md", note("alpha", "A.\n"));
    write(&root.0, "fam/proj/latin.md", b"---\nname: latin\n---\n\ncaf\xe9\n");
    write(&root.0, "fam/proj/list.md", "---\nname: list\ntags:\n  - one\n---\n\nbody\n");
    write(&root.0, "fam/proj/ruled.md", "---\n\nA text between two rules.\n\n---\n\nAnd the rest.\n");
    refused(&root.0, &root.0, &["fam/proj/latin.md", "fam/proj/list.md", "- one", "fam/proj/ruled.md"]);
    for name in ["latin", "list", "ruled"] {
        std::fs::remove_file(root.0.join(format!("fam/proj/{name}.md"))).unwrap();
    }

    // At the last step, when everything is written: the journal of a lost database is there.
    write(&root.0, "kept.db-wal", "what the last writes were");
    refused(&root.0, &root.0, &["kept.db-wal"]);
    std::fs::remove_file(root.0.join("kept.db-wal")).unwrap();

    // The same when there is a database already.
    import(&root.0, &root.0, BUDGET).unwrap();
    write(&root.0, "fam/proj/beta.md", note("beta", "B.\n"));
    write(&root.0, "fam/proj/latin.md", b"caf\xe9\n");
    refused(&root.0, &root.0, &["fam/proj/latin.md"]);
    assert!(Store::open(&root.0).unwrap().get("fam/proj/beta").unwrap().is_none());
}

#[test]
fn a_directory_that_cannot_be_listed_stops_the_import() {
    use std::os::unix::fs::PermissionsExt;
    let root = dir("closed");
    write(&root.0, "fam/proj/alpha.md", note("alpha", "A.\n"));
    write(&root.0, "fam/closed/beta.md", note("beta", "B.\n"));
    let closed = root.0.join("fam/closed");
    std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(0o000)).unwrap();
    let listed = std::fs::read_dir(&closed).is_ok(); // root reads everything
    let outcome = import(&root.0, &root.0, BUDGET);
    std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(0o755)).unwrap();
    if !listed {
        assert!(outcome.unwrap_err().contains("fam/closed"));
        assert!(!Store::path(&root.0).exists() && root.0.join("fam/proj/alpha.md").exists());
    }
}

#[test]
fn an_import_from_the_wrong_place_does_not_make_a_database() {
    let (root, other) = (dir("wrong"), dir("wrong-other"));
    write(&root.0, "fam/proj/alpha.md", note("alpha", "A.\n"));
    refused(&root.0, &other.0.join("absent"), &["absent"]);
    refused(&root.0, &other.0, &["no note"]);
    // Its own notes would be left behind, out of every search.
    write(&other.0, "fam/proj/beta.md", note("beta", "B.\n"));
    refused(&root.0, &other.0, &["kept import"]);
}

#[test]
fn an_existing_database_is_completed_never_overwritten() {
    let root = dir("completed");
    for name in ["same", "changed", "deleted", "erased"] {
        write(&root.0, &format!("fam/proj/{name}.md"), note(name, "From the start.\n"));
    }
    import(&root.0, &root.0, BUDGET).unwrap();
    let mut store = Store::open(&root.0).unwrap();
    let key = |name: &str| format!("fam/proj/{name}");
    common::write(&mut store, &[(key("changed"), Kind::Append { text: "Since.".into(), verified: "2026-02-02".into() })], None).unwrap();
    common::write(&mut store, &[(key("deleted"), Kind::Status(Status::Deleted)), (key("erased"), Kind::Erase)], None).unwrap();

    for name in ["absent", "same", "changed", "deleted", "erased"] {
        write(&root.0, &format!("fam/proj/{name}.md"), note(name, "From the start.\n"));
    }
    let report = import(&root.0, &root.0, BUDGET).unwrap();
    let different = ["changed", "deleted", "erased"].map(|n| format!("fam/proj/{n}.md")).to_vec();
    assert_eq!(report, Report { added: 1, identical: 1, different, ..Report::default() });
    assert_eq!(body(&store, &key("changed")), "From the start.\n\nSince.\n");
    assert_eq!(body(&store, &key("absent")), "From the start.\n");
    assert!(store.get(&key("deleted")).unwrap().is_none() && store.get(&key("erased")).unwrap().is_none(), "they do not come back");
    let left: Vec<String> = files(&root.0).into_keys().filter(|f| f.starts_with("fam/")).collect();
    assert_eq!(left, ["fam/proj/changed.md", "fam/proj/deleted.md", "fam/proj/erased.md"], "what was not taken stays in sight");
}

#[test]
fn questions_and_confirmations_come_along() {
    let root = dir("learned");
    let two = "A first paragraph.\n\n## Another topic\n\nA second one.\n";
    write(&root.0, "fam/proj/alpha.md", note("alpha", two));
    // 0.7 left the backslashes in and took both last quotes away, and filed the questions
    // under that.
    write(&root.0, "fam/proj/beta.md", note("beta", "B.\n").replace("about beta", "\"never: \\\"force\\\"\""));
    let old = |text: &str| content_hash(text).to_string();
    let questions = serde_json::json!({
        old("alpha\nabout alpha\n\n## Another topic\n\nA second one."): ["Which topic?", "And then?"],
        old("beta\nnever: \\\"force\\\n\nB."): ["What is forbidden?"],
        "12345": ["about a paragraph that has changed since"],
    });
    write(&root.0, ".kept/questions.json", questions.to_string());
    let pair = |query: &str, path: &str, source: &str| Pair { query: query.into(), path: path.into(), source: source.into(), count: 2, last_day: 20_000 };
    let long = "why ".repeat(100);
    let pairs = [
        pair("<how> said on purpose", "fam/proj/alpha.md", "explicit"),
        pair("read after a search", "fam/proj/beta.md", "missed"),
        pair("<task-notification> done", "fam/proj/alpha.md", "missed"),
        pair(&long, "fam/proj/alpha.md", "missed"),
        pair("about a note that is gone", "fam/proj/gone.md", "explicit"),
    ];
    write(&root.0, ".kept/feedback.json", serde_json::to_string(&pairs).unwrap());

    let report = import(&root.0, &root.0, BUDGET).unwrap();
    assert_eq!(report, Report { added: 2, questions: 2, learned: 2, ..Report::default() });
    let store = Store::open(&root.0).unwrap();
    let found = store.questions().unwrap();
    assert_eq!(found.len(), 2);
    assert_eq!(found[&text_hash("alpha\nabout alpha\n\n## Another topic\n\nA second one.")], ["Which topic?", "And then?"]);
    assert_eq!(found[&text_hash("beta\nnever: \"force\"\n\nB.")], ["What is forbidden?"]);
    let expected = [pair("<how> said on purpose", "fam/proj/alpha", "explicit"), pair("read after a search", "fam/proj/beta", "missed")];
    assert_eq!(store.feedback().unwrap(), expected, "with their count and their day");
    assert!(store.find_deleted("gone", None).is_err());
    let said = |key: &str| store.history(store.get(key).unwrap().unwrap().id).unwrap().iter().filter(|e| matches!(e.kind, Kind::Learn { .. })).count();
    assert_eq!((said("fam/proj/alpha"), said("fam/proj/beta")), (1, 0), "only what someone said travels");

    // Once more: nothing counts twice.
    export(&store, &root.0).unwrap();
    assert_eq!(import(&root.0, &root.0, BUDGET).unwrap(), Report { identical: 2, ..Report::default() });
    assert_eq!(store.feedback().unwrap(), expected);
}

/// A last section that only says what to read as well has no passage of its own for a model that
/// reads pieces. Its questions, and those of the text before it, were filed one by one.
#[test]
fn the_questions_of_passages_that_are_joined_are_found_whatever_the_model() {
    let root = dir("joined");
    let body = "The pump runs at five in the morning.\n\n## See also\n\n- [[timer]]\n";
    write(&root.0, "fam/proj/pump.md", note("pump", body));
    let old = |text: &str| content_hash(&format!("pump\nabout pump\n\n{text}")).to_string();
    let questions =
        serde_json::json!({ old("The pump runs at five in the morning."): ["When does it run?"], old("## See also\n\n- [[timer]]"): ["What else is there?"] });
    write(&root.0, ".kept/questions.json", questions.to_string());
    let both = Sizes { long: BUDGET, short: Some(166) };
    assert_eq!(import(&root.0, &root.0, both).unwrap().questions, 2);
    let mut store = Store::open(&root.0).unwrap();
    let found = |store: &Store| store.passages_since(0).unwrap()[0].1.iter().map(|p| p.questions.clone()).collect::<Vec<_>>();
    let waited_for = |store: &Store| {
        let raw = rusqlite::Connection::open(Store::path(store.root())).unwrap();
        raw.query_row("select count(*) from texts", [], |r| r.get::<_, i64>(0)).unwrap()
    };
    let joined = [["When does it run?", "What else is there?"]];
    assert_eq!((found(&store), waited_for(&store)), (joined.map(|q| q.map(str::to_string).to_vec()).to_vec(), 3));
    // Another model, then this one again.
    store.cut_for(BUDGET).unwrap();
    assert_eq!((found(&store), waited_for(&store)), (vec![vec!["When does it run?".to_string()], vec!["What else is there?".to_string()]], 4));
    store.cut_for(both).unwrap();
    assert_eq!(found(&store)[0].len(), 2);
    // One more link is not another text to have questions written for.
    kept::lifecycle::append(&mut store, "pump", None, "- [[well]]", "2026-01-02").unwrap();
    assert_eq!(found(&store), [["When does it run?"]]);
    // And they go with the note.
    kept::lifecycle::erase(&mut store, "pump", None).unwrap();
    assert!(store.questions().unwrap().is_empty());
}

/// A file of vectors as 0.7 wrote it, `(place, fingerprint of the file, first of the floats)`.
fn vectors_of_0_7(model: &str, entries: &[(&str, u64, f32)]) -> Vec<u8> {
    let list: Vec<_> = entries.iter().map(|(path, hash, _)| serde_json::json!({"path": path, "hash": hash})).collect();
    let header = serde_json::json!({"model": model, "weights_hash": "onnx-7", "dim": 2, "pooling": "cls", "prompts": ""});
    let front = serde_json::json!({"header": header, "entries": list}).to_string();
    let mut out = b"MEMIDX1\n".to_vec();
    out.extend((front.len() as u32).to_le_bytes());
    out.extend(front.bytes());
    entries.iter().flat_map(|(.., x)| [*x, (1.0 - x * x).sqrt()]).for_each(|x| out.extend(x.to_le_bytes()));
    out
}

const MODEL: &str = "granite-embedding-278m-multilingual";

#[test]
fn the_vectors_come_along_when_their_text_is_the_same() {
    let root = dir("vectors");
    let two = note("alpha", "A first paragraph.\n\n## Another topic\n\nA second one.\n");
    write(&root.0, "fam/proj/alpha.md", &two);
    write(&root.0, "fam/proj/beta.md", note("beta", "Written to since.\n"));
    let second = "alpha\nabout alpha\n\n## Another topic\n\nA second one.";
    write(&root.0, ".kept/questions.json", serde_json::json!({content_hash(second).to_string(): ["Which topic?", "And then?"]}).to_string());
    write(&root.0, ".kept/feedback.json", r#"[{"query": "where is it", "path": "fam/proj/alpha.md", "source": "explicit", "count": 1, "last_day": 20000}]"#);
    let of_alpha = content_hash(&two);
    let entries = [
        ("fam/proj/alpha.md#0", of_alpha, 0.1),
        ("fam/proj/alpha.md#1", of_alpha, 0.2),
        ("fam/proj/alpha.md#1?1", of_alpha, 0.3),
        ("fam/proj/beta.md#0", 5, 0.4),
    ];
    write(&root.0, ".kept/vectors.bin", vectors_of_0_7(MODEL, &entries));
    write(&root.0, ".kept/queries.bin", vectors_of_0_7(MODEL, &[("where is it", 0, 0.5), ("a query nobody learned from", 0, 0.6)]));
    import(&root.0, &root.0, BUDGET).unwrap();

    let store = Store::open(&root.0).unwrap();
    let models = store.models().unwrap();
    assert_eq!((models.len(), models[0].name.as_str(), models[0].answers), (1, MODEL, true), "it answers until another one is ready");
    let mut found = BTreeMap::new();
    store.vectors_after(models[0].id, 0, |row| _ = found.insert(row.name, (row.scale * f32::from(row.v[0] as i8) * 100.0).round())).unwrap();
    let names = [(false, "alpha\nabout alpha\n\nA first paragraph."), (false, second), (false, "And then?"), (true, "where is it")];
    let expected: BTreeMap<_, _> = names.into_iter().map(|(query, text)| (query, text_hash(text))).zip([10.0, 20.0, 30.0, 50.0]).collect();
    assert_eq!(found, expected);
}

#[test]
fn vectors_that_cannot_be_trusted_stay_behind_and_stop_nothing() {
    let text = note("alpha", "A.\n");
    let entries = [("fam/proj/alpha.md#0", content_hash(&text), 0.1)];
    let good = vectors_of_0_7(MODEL, &entries);
    let cases = [good[..good.len() - 1].to_vec(), good[..15].to_vec(), b"something else".to_vec(), vectors_of_0_7("a-model-of-somebody", &entries), Vec::new()];
    for (n, bytes) in cases.into_iter().enumerate() {
        let root = dir(&format!("untrusted-{n}"));
        write(&root.0, "fam/proj/alpha.md", &text);
        write(&root.0, ".kept/vectors.bin", bytes);
        assert_eq!(import(&root.0, &root.0, BUDGET).unwrap().added, 1);
        assert!(Store::open(&root.0).unwrap().models().unwrap().is_empty(), "case {n}");
    }
}

#[test]
fn the_searches_and_the_reads_of_three_months_come_along() {
    let root = dir("usage");
    for name in ["alpha", "beta"] {
        write(&root.0, &format!("fam/proj/{name}.md"), note(name, "Text.\n"));
    }
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    let (old, recent) = (now - 91 * 86_400, now - 86_400);
    let searches = format!("{old}\ttoo old\tfam/proj/alpha.md\n{recent}\twhat is it\tfam/proj/alpha.md,fam/proj/gone.md\nnot a line\n{recent}\tnothing\t\n");
    write(&root.0, ".kept/searches.log", searches);
    write(&root.0, ".kept/reads.log", format!("{old}\tfam/proj/alpha.md\n{}\tfam/proj/beta.md\n{recent}\tfam/proj/gone.md\n", recent + 5).into_bytes());
    import(&root.0, &root.0, BUDGET).unwrap();
    let mut store = Store::open(&root.0).unwrap();
    let raw = rusqlite::Connection::open(Store::path(&root.0)).unwrap();
    let rows = "select s.query || ': ' || ifnull(group_concat(n.name), '') from searches s left join json_each(s.shown) j left join notes n on n.id = j.value group by s.rowid";
    let rows: Vec<String> = raw.prepare(rows).unwrap().query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect();
    assert_eq!(rows, ["what is it: alpha", "nothing: "]);
    assert_eq!(store.last_read(5).unwrap(), ["fam/proj/beta"]);
    assert_eq!(store.learn_from_reads(), Ok(0), "0.7 had learned from them already");
    // What is typed about a note may be in these files as well.
    kept::lifecycle::erase(&mut store, "alpha", None).unwrap();
    assert!(!root.0.join(".kept/searches.log").exists() && !root.0.join(".kept/reads.log").exists());
}

/// Two processes that wrote at once, a disk that was full: what is left of the use of 0.7 may
/// hold anything, and is not worth a note.
#[test]
fn no_trace_of_use_stops_an_import() {
    let root = dir("torn");
    write(&root.0, "fam/proj/alpha.md", note("alpha", "A.\n"));
    let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() - 3_600;
    let torn = |good: &str, rest: &str| {
        let half = &good[..good.len() / 2];
        let mut log =
            format!("{good}\n\n17964170421{at}{rest}\n{half}\n{good}{good}\n99999999999999999999999{rest}\n-{at}{rest}\n1{rest}\n{}{rest}\n", at + 9 * 86_400)
                .into_bytes();
        log.extend(format!("{at}{rest} \u{e9}").into_bytes().into_iter().filter(|b| *b != 0xc3));
        log.extend([0xff, b'\n']);
        log.extend(good.as_bytes());
        log
    };
    write(&root.0, ".kept/searches.log", torn(&format!("{at}\twhat is it\tfam/proj/alpha.md"), "\twhat is it\tfam/proj/alpha.md"));
    write(&root.0, ".kept/reads.log", torn(&format!("{at}\tfam/proj/alpha.md"), "\tfam/proj/alpha.md"));
    let day = at / 86_400;
    let pair = |query: &str, source: &str, count: i64, day: &str| {
        format!(r#"{{"query":"{query}","path":"fam/proj/alpha.md","source":"{source}","count":{count},"last_day":{day}}}"#)
    };
    let pairs = [
        pair("good", "missed", 1, &day.to_string()),
        pair("too big", "missed", 1, "18446744073709551615"),
        pair("never", "missed", 0, &day.to_string()),
        pair("less than never", "missed", -1, &day.to_string()),
        pair("nobody", "torn", 1, &day.to_string()),
        "7".into(),
        "{}".into(),
    ];
    write(&root.0, ".kept/feedback.json", format!("[{}]", pairs.join(",")));
    write(&root.0, ".kept/questions.json", r#"{"1": ["fine?"], "2": "not a list", "3": [4]}"#);
    let report = import(&root.0, &root.0, BUDGET).unwrap();
    assert_eq!((report.added, report.learned), (1, 1));
    // A read cut in the middle of its path is one of a note that is no longer there.
    assert_eq!(report.aside, ["2 entries of questions.json", "6 entries of feedback.json", "8 line(s) of searches.log", "7 line(s) of reads.log"]);
    let store = Store::open(&root.0).unwrap();
    assert_eq!(
        (store.searched(9).unwrap(), store.last_read(5).unwrap(), store.feedback().unwrap().len()),
        (vec!["what is it".to_string()], vec!["fam/proj/alpha".to_string()], 1)
    );
}

#[test]
fn a_file_of_use_that_cannot_be_read_is_said_and_taken_once_repaired() {
    for (file, whole) in [("questions.json", "{}"), ("feedback.json", "[]")] {
        let root = dir("conflict");
        write(&root.0, "fam/proj/alpha.md", note("alpha", "A.\n"));
        write(&root.0, &format!(".kept/{file}"), "<<<<<<< ours\n{}\n");
        let report = import(&root.0, &root.0, BUDGET).unwrap();
        assert_eq!((report.added, report.aside), (1, vec![format!("all of {file}, which cannot be read")]));
        assert_eq!(std::fs::read_to_string(root.0.join(".kept").join(file)).unwrap(), "<<<<<<< ours\n{}\n", "it stays as it is");
        write(&root.0, &format!(".kept/{file}"), whole);
        std::fs::rename(root.0.join("before-kept-db/fam/proj/alpha.md"), root.0.join("fam/proj/alpha.md")).unwrap();
        assert_eq!(import(&root.0, &root.0, BUDGET).unwrap(), Report { identical: 1, ..Report::default() });
    }
}

/// The old folder is imported once more, after a note of it was moved.
#[test]
fn a_note_that_was_moved_does_not_come_back_with_its_old_file() {
    let (root, old) = (dir("moved-since"), dir("moved-since-old"));
    for name in ["alpha", "beta"] {
        write(&old.0, &format!("fam/proj/{name}.md"), note(name, "Text.\n"));
    }
    assert_eq!(import(&root.0, &old.0, BUDGET).unwrap().added, 2);
    let mut store = Store::open(&root.0).unwrap();
    kept::lifecycle::relocate(&mut store, "alpha", None, "fam/other/alpha").unwrap();
    kept::lifecycle::relocate(&mut store, "beta", None, "fam/proj/gamma").unwrap();
    kept::lifecycle::relocate(&mut store, "gamma", None, "fam/proj/delta").unwrap();
    drop(store);
    write(&old.0, "fam/proj/gamma.md", note("gamma", "Where it was for a while.\n"));
    write(&old.0, "fam/proj/new.md", note("new", "Never seen.\n"));
    let report = import(&root.0, &old.0, BUDGET).unwrap();
    let left = [("alpha", "fam/other/alpha.md"), ("beta", "fam/proj/delta.md"), ("gamma", "fam/proj/delta.md")];
    let left = left.map(|(name, now)| (format!("fam/proj/{name}.md"), now.to_string())).to_vec();
    assert_eq!(report, Report { added: 1, moved: left, ..Report::default() });
    let keys: Vec<String> = Store::open(&root.0).unwrap().all().unwrap().into_iter().map(|e| e.key).collect();
    assert_eq!(keys, ["fam/other/alpha", "fam/proj/delta", "fam/proj/new"]);
}

#[test]
fn an_export_never_writes_over_something_else() {
    let (root, out) = (dir("over"), dir("over-out"));
    write(&root.0, "fam/proj/alpha.md", note("alpha", "A.\n"));
    import(&root.0, &root.0, BUDGET).unwrap();
    let store = Store::open(&root.0).unwrap();
    write(&out.0, "fam/proj/alpha.md", "something else");
    assert!(export(&store, &out.0).unwrap_err().contains("fam/proj/alpha.md"));
    assert_eq!(files(&out.0)["fam/proj/alpha.md"], b"something else");
}

#[test]
fn both_work_from_the_command_line() {
    let (root, home, out) = (dir("cli"), dir("cli-home"), dir("cli-out"));
    write(&root.0, "fam/proj/alpha.md", note("alpha", "A.\n"));
    let kept = |args: &[&str]| {
        let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_kept"));
        let out = command.args(args).env("KEPT_ROOT", &root.0).env("HOME", &home.0).env("KEPT_MODEL", home.0.join("none")).output().unwrap();
        (out.status.success(), String::from_utf8_lossy(&[out.stdout, out.stderr].concat()).into_owned())
    };
    let (ok, said) = kept(&["export", out.0.to_str().unwrap()]);
    assert!(!ok && said.contains("run `kept import`"), "{said}");
    let (ok, said) = kept(&["import"]);
    assert!(ok && said.contains("1 note(s) added") && said.contains("before-kept-db"), "{said}");
    let hot = std::fs::read_to_string(root.0.join("fam/proj/MEMORY.md")).unwrap();
    assert!(hot.contains("- alpha: about alpha"), "the index no longer points to files: {hot}");
    let (ok, said) = kept(&["export", out.0.to_str().unwrap()]);
    assert!(ok && said.contains("1 note(s)"), "{said}");
    assert_eq!(files(&out.0)["fam/proj/alpha.md"], note("alpha", "A.\n").as_bytes());

    // The export, with one note changed, into the same memory.
    write(&out.0, "fam/proj/alpha.md", note("alpha", "Another text.\n"));
    let (ok, said) = kept(&["import", out.0.to_str().unwrap()]);
    assert!(ok && said.contains("1 different") && said.contains("fam/proj/alpha.md"), "{said}");
    let (ok, said) = kept(&["export"]);
    assert!(!ok && said.contains("kept export <folder>"), "{said}");
}
