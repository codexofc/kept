//! The database: what was acknowledged is there after a crash, a full disk or four writers
//! at once, and a file this version does not know is left as it was.
mod common;

use common::{at, write};
use kept::store::event::{Content, Kind, Status};
use kept::store::{text_hash, Entry, Passage, Store, Uuid};
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

struct Root(PathBuf);

impl Drop for Root {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn root(name: &str) -> Root {
    let r = std::env::temp_dir().join(format!("kept-store-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&r);
    std::fs::create_dir_all(&r).unwrap();
    Root(r)
}

const KEY: &str = "fam/proj/alpha";
/// The note several processes write to before any of them has seen it.
const NOTE: Uuid = Uuid(1);

fn put(key: &str, body: &str) -> (String, Kind) {
    let content = Content { description: format!("about {key}"), kind: "project".into(), body: body.into(), ..Content::default() };
    (key.into(), Kind::Put(content))
}

fn append(text: &str) -> (String, Kind) {
    (KEY.into(), Kind::Append { text: text.into(), verified: "2026-01-02".into() })
}

fn body(store: &Store, key: &str) -> String {
    store.get(key).unwrap().expect("a note").note.body().to_string()
}

fn integrity(root: &Path) -> String {
    rusqlite::Connection::open(Store::path(root)).unwrap().query_row("pragma integrity_check", [], |r| r.get(0)).unwrap()
}

#[test]
fn a_written_note_is_read_back_after_reopening() {
    let r = root("reopen");
    assert!(Store::existing(&r.0).unwrap().is_none(), "looking does not create");
    assert!(!Store::path(&r.0).exists());
    let mut content = Content { description: "the alpha note".into(), kind: "reference".into(), body: "Body.\n".into(), ..Content::default() };
    content.source = Some("a talk".into());
    content.extra.insert("origin".into(), "session".into());
    let mut store = Store::open(&r.0).unwrap();
    write(&mut store, &[put("fam/proj/beta", "b")], None).unwrap();
    let archived = Status::Archived { by: at(&store, "fam/proj/beta") };
    write(&mut store, &[(KEY.into(), Kind::Put(content)), (KEY.into(), Kind::Status(archived))], None).unwrap();
    drop(store);

    let store = Store::existing(&r.0).unwrap().expect("a database");
    let entry = store.get(KEY).unwrap().expect("a note");
    assert_eq!((entry.key.as_str(), &entry.status, entry.conflict), (KEY, &archived, false));
    let field = |k| entry.note.field(k);
    assert_eq!((field("name"), field("description"), field("type")), (Some("alpha"), Some("the alpha note"), Some("reference")));
    assert_eq!((field("status"), field("superseded_by")), (Some("archived"), Some("[[beta]]")));
    assert_eq!((field("source"), field("origin"), field("verified")), (Some("a talk"), Some("session"), None));
    assert_eq!(entry.note.body(), "Body.\n");
    assert_eq!(store.history(entry.id).unwrap().len(), 3, "its place, its text, its status");
    assert!(store.get("fam/proj/other").unwrap().is_none());
}

#[test]
fn an_append_only_rewrites_the_rows_of_its_note() {
    let r = root("append");
    let mut store = Store::open(&r.0).unwrap();
    write(&mut store, &[put(KEY, "start"), put("fam/proj/beta", "other")], None).unwrap();
    let rev = store.all().unwrap().iter().map(|e| e.rev).max().unwrap();
    let other = Store::open(&r.0).unwrap();
    let version = other.data_version().unwrap();
    assert_eq!(other.data_version().unwrap(), version);
    write(&mut store, &[append("One more fact.")], None).unwrap();
    assert_ne!(other.data_version().unwrap(), version, "another process sees that something was written");
    let changed = store.changed_since(rev).unwrap();
    assert_eq!(changed.iter().map(|e| e.key.as_str()).collect::<Vec<_>>(), [KEY]);
    assert_eq!(body(&store, KEY), "start\n\nOne more fact.");
    assert_eq!(changed[0].note.field("verified"), Some("2026-01-02"));
    assert!(store.changed_since(changed[0].rev).unwrap().is_empty());
}

#[test]
fn a_rewrite_from_an_older_version_keeps_what_came_meanwhile() {
    let r = root("seen");
    let mut store = Store::open(&r.0).unwrap();
    write(&mut store, &[put(KEY, "start")], None).unwrap();
    let opened = store.seen().unwrap();
    write(&mut store, &[append("arrived while the editor was open")], None).unwrap();
    write(&mut store, &[put(KEY, "rewritten")], Some(&opened)).unwrap();
    assert_eq!(body(&store, KEY), "rewritten\n\narrived while the editor was open");
    write(&mut store, &[put(KEY, "settled")], None).unwrap();
    assert_eq!(body(&store, KEY), "settled");
}

#[test]
fn a_deleted_note_only_shows_among_what_changed() {
    let r = root("deleted");
    let mut store = Store::open(&r.0).unwrap();
    write(&mut store, &[put(KEY, "start"), put("fam/proj/beta", "other")], None).unwrap();
    let rev = store.all().unwrap()[0].rev;
    write(&mut store, &[(KEY.into(), Kind::Status(Status::Deleted))], None).unwrap();
    assert!(store.get(KEY).unwrap().is_none());
    assert_eq!(store.all().unwrap().len(), 1);
    let changed = store.changed_since(rev).unwrap();
    assert_eq!((changed.len(), &changed[0].status), (1, &Status::Deleted), "whoever keeps the notes in memory has to know");
}

fn texts(of: &[(kept::store::Entry, Vec<Passage>)]) -> Vec<(&str, Vec<String>)> {
    of.iter().map(|(e, passages)| (e.key.as_str(), passages.iter().map(|p| e.text(p)).collect())).collect()
}

#[test]
fn a_note_comes_with_its_passages_and_their_questions() {
    let r = root("passages");
    let mut store = Store::open(&r.0).unwrap();
    write(&mut store, &[put(KEY, "One.\n\n# Two\n\nThree."), put("fam/proj/empty", ""), put("fam/proj/other", "Other.")], None).unwrap();
    let [one, two] = ["One.", "# Two\n\nThree."].map(|text| format!("alpha\nabout fam/proj/alpha\n\n{text}"));
    write(&mut store, &[(KEY.into(), Kind::Questions { hash: text_hash(&two), items: vec!["What is three?".into()] })], None).unwrap();
    let all = store.passages_since(0).unwrap();
    let other = "other\nabout fam/proj/other\n\nOther.".to_string();
    // The oldest write first.
    assert_eq!(texts(&all), [("fam/proj/empty", vec![]), ("fam/proj/other", vec![other]), (KEY, vec![one.clone(), two])]);
    let of_alpha = &all[2].1;
    assert_eq!((of_alpha[0].hash, of_alpha[0].questions.len(), &of_alpha[1].questions[..]), (text_hash(&one), 0, &["What is three?".to_string()][..]));
    let rev = all[2].0.rev;
    write(&mut store, &[(KEY.into(), Kind::Status(Status::Deleted))], None).unwrap();
    let since = store.passages_since(rev).unwrap();
    assert_eq!((texts(&since), &since[0].0.status), (vec![(KEY, vec![])], &Status::Deleted));
}

#[test]
fn another_model_has_every_note_cut_again_and_the_same_one_none() {
    let r = root("cut");
    let mut store = Store::open(&r.0).unwrap();
    let paragraph = "word ".repeat(40);
    write(&mut store, &[put(KEY, &[paragraph.trim_end(); 6].join("\n\n")), put("fam/proj/gone", "text")], None).unwrap();
    write(&mut store, &[("fam/proj/gone".into(), Kind::Status(Status::Deleted))], None).unwrap();
    let count = |store: &Store, rev| store.passages_since(rev).unwrap().iter().map(|(_, p)| p.len()).collect::<Vec<_>>();
    let rev = |store: &Store| store.all().unwrap()[0].rev;
    let first = rev(&store);
    assert_eq!(count(&store, 0), [1, 0]);
    store.cut_for(store.budget().unwrap()).unwrap();
    assert_eq!(rev(&store), first, "nothing to do");
    store.cut_for(150).unwrap();
    assert_eq!((store.budget().unwrap(), count(&store, first).into_iter().max()), (150, Some(3)), "and whoever holds the notes sees it");
    // What is written later follows, and so does the way back.
    write(&mut store, &[put("fam/proj/beta", &[paragraph.trim_end(); 4].join("\n\n"))], None).unwrap();
    assert_eq!(store.passages_since(rev(&store)).unwrap().last().unwrap().1.len(), 2);
    store.cut_for(450).unwrap();
    assert_eq!(count(&store, 0).into_iter().sum::<usize>(), 2);
}

const DAY: u64 = 86_400;

#[test]
fn a_note_read_after_a_search_that_missed_it_is_learned_once_a_day() {
    let r = root("deduced");
    let mut store = Store::open(&r.0).unwrap();
    let all = [KEY, "fam/proj/shown", "fam/proj/gone"];
    write(&mut store, &all.map(|key| put(key, "text")), None).unwrap();
    let [alpha, shown, gone] = all.map(|key| store.get(key).unwrap().unwrap().id);
    write(&mut store, &[("fam/proj/gone".into(), Kind::Status(Status::Deleted))], None).unwrap();
    let events = store.seen().unwrap();

    let search = |at: u64, query: &str| (at, query.to_string(), vec![shown]);
    let searches = [search(10 * DAY, "before"), search(10 * DAY + 5, "q"), search(11 * DAY, " q "), search(11 * DAY + 3_000, "other"), search(12 * DAY, "")];
    store.put_searches(&searches).unwrap();
    for (at, note) in [
        (10 * DAY + 100, alpha),   // the last search before it is the one that missed it
        (10 * DAY + 200, alpha),   // the same day
        (10 * DAY + 300, shown),   // nothing to learn, it was shown
        (10 * DAY + 2_000, alpha), // too long after
        (11 * DAY + 10, alpha),    // another day
        (11 * DAY + 20, gone),     // it is no longer there
        (11 * DAY + 3_600, alpha), // to the second
        (12 * DAY + 1, alpha),     // after a search for nothing
    ] {
        store.put_read(at, note).unwrap();
    }
    assert_eq!(store.learn_from_reads(), Ok(3));
    assert_eq!(store.learn_from_reads(), Ok(0), "a read teaches once");
    let known = |store: &Store| store.feedback().unwrap().into_iter().map(|p| (p.query, p.source, p.count, p.last_day)).collect::<Vec<_>>();
    let row = |query: &str, source: &str, count: u32, day: u64| (query.to_string(), source.to_string(), count, day);
    assert_eq!(known(&store), [row("other", "missed", 1, 11), row("q", "missed", 2, 11)]);
    assert_eq!(store.seen().unwrap(), events, "no event: it stays on this machine");
    assert_eq!(store.last_read(5).unwrap(), [KEY, "fam/proj/shown"]);

    // Said on purpose, then deduced once more: it stays what someone said.
    write(&mut store, &[(KEY.into(), Kind::Learn { query: "q".into() })], None).unwrap();
    let today = known(&store)[1].3;
    store.put_searches(&[search((today + 1) * DAY, "q")]).unwrap();
    store.put_read((today + 1) * DAY + 1, alpha).unwrap();
    assert_eq!(store.learn_from_reads(), Ok(1));
    assert_eq!(known(&store)[1], row("q", "explicit", 4, today + 1));
    assert_eq!((store.forget("q"), store.forget("q")), (Ok(1), Ok(0)));
    assert_eq!((store.learn_from_reads(), known(&store).len()), (Ok(0), 1), "what was forgotten is not learned again from the same reads");
}

#[test]
fn an_erase_reaches_how_the_note_was_searched_for() {
    let r = root("erase-usage");
    let mut store = Store::open(&r.0).unwrap();
    write(&mut store, &[put(KEY, "a"), put("fam/proj/beta", "b")], None).unwrap();
    let [alpha, beta] = [KEY, "fam/proj/beta"].map(|key| store.get(key).unwrap().unwrap().id);
    let search = |at: u64, query: &str, shown: &[Uuid]| (at, query.to_string(), shown.to_vec());
    let searches = [search(1_000, "shows both", &[alpha, beta]), search(2_000, "led to alpha", &[beta]), search(9_000, "has nothing to do with it", &[beta])];
    store.put_searches(&searches).unwrap();
    for (at, note) in [(1_100, beta), (2_100, alpha), (9_100, beta)] {
        store.put_read(at, note).unwrap();
    }
    write(&mut store, &[(KEY.into(), Kind::Erase)], None).unwrap();
    let raw = rusqlite::Connection::open(Store::path(&r.0)).unwrap();
    let rows = |query: &str| raw.prepare(query).unwrap().query_map([], |r| r.get::<_, String>(0)).unwrap().map(Result::unwrap).collect::<Vec<_>>();
    assert_eq!(rows("select query from searches"), ["has nothing to do with it"]);
    assert_eq!(rows("select cast(at as text) from reads order by at"), ["1100", "9100"]);
}

#[test]
fn what_nobody_looks_at_any_more_goes_with_the_copy_of_the_day() {
    let r = root("old");
    let mut store = Store::open(&r.0).unwrap();
    write(&mut store, &[put(KEY, "a")], None).unwrap();
    let alpha = store.get(KEY).unwrap().unwrap().id;
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    for at in [now - 91 * DAY, now - 89 * DAY] {
        store.put_searches(&[(at, "q".into(), vec![alpha])]).unwrap();
        store.put_read(at, alpha).unwrap();
    }
    let raw = rusqlite::Connection::open(Store::path(&r.0)).unwrap();
    raw.execute_batch(&format!(
        "pragma foreign_keys = on;
         insert into models (id, name, weights, dir, dim, used_day) values (1, 'answers', 'w', '', 2, 0), (2, 'left', 'w', '', 2, {0} - 31), (3, 'recent', 'w', '', 2, {0} - 29);
         insert into meta values ('model', 1);
         insert into vectors (model_id, query, hash, scale, v) select m.id, query, hash, 1.0, x'0102' from texts, models m;",
        now / DAY
    ))
    .unwrap();
    let count = |table: &str| raw.query_row(&format!("select count(*) from {table}"), [], |r| r.get::<_, i64>(0)).unwrap();
    write(&mut store, &[put(KEY, "b")], None).unwrap();
    assert_eq!(["searches", "reads", "models", "vectors"].map(count), [2, 2, 3, 3], "the copy of today was made before them");
    for copy in kept::store::backup::copies(&r.0).unwrap() {
        std::fs::remove_file(r.0.join(format!("backups/kept-{copy}.db"))).unwrap();
    }
    write(&mut store, &[put(KEY, "c")], None).unwrap();
    assert_eq!(["searches", "reads", "models", "vectors"].map(count), [1, 1, 2, 2]);
}

#[test]
fn a_database_that_was_removed_or_replaced_is_noticed() {
    let r = root("replaced");
    let mut store = Store::open(&r.0).unwrap();
    write(&mut store, &[put(KEY, "start")], None).unwrap();
    assert_eq!(store.is_current(), Ok(true), "writing does not make it another one");
    let (path, aside) = (Store::path(&r.0), r.0.join("aside.db"));
    std::fs::rename(&path, &aside).unwrap();
    assert!(store.is_current().unwrap_err().contains("kept restore"));
    std::fs::copy(&aside, &path).unwrap();
    assert_eq!(store.is_current(), Ok(false));
}

// ------------------------------------------------------------- other processes

/// Not a test of its own: what the tests below run in processes of their own.
#[test]
fn writer() {
    let Ok(job) = std::env::var("STORE_WRITER") else { return };
    let (root, who) = job.split_once('|').unwrap();
    let mut store = Store::open(Path::new(root)).unwrap();
    if who == "full" {
        // A file that cannot grow, which is what a full disk is to a writer.
        let limit = libc::rlimit { rlim_cur: 256 * 1024, rlim_max: libc::RLIM_INFINITY };
        unsafe {
            libc::signal(libc::SIGXFSZ, libc::SIG_IGN);
            assert_eq!(libc::setrlimit(libc::RLIMIT_FSIZE, &limit), 0);
        }
        // The small one only meets the limit when it is committed.
        for times in [15_000, 200_000] {
            println!("ack {}", write(&mut store, &[append(&"too much ".repeat(times))], None).is_err());
            println!("ack {}", body(&store, KEY));
        }
        return;
    }
    let note = at(&store, KEY).unwrap_or(NOTE);
    for n in 0..100 {
        store.append(&[(note, append(&format!("{who}-{n}.")).1)], None).unwrap();
        println!("ack {who}-{n}.");
    }
}

fn spawn(root: &Path, who: &str) -> Child {
    Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "writer", "--nocapture"])
        .env("STORE_WRITER", format!("{}|{who}", root.display()))
        .stdout(Stdio::piped())
        .spawn()
        .unwrap()
}

fn acknowledged(text: &str) -> Vec<String> {
    // The last line may be cut, when its author was.
    text.split_inclusive('\n').filter_map(|l| l.strip_suffix('\n')?.split_once("ack ").map(|(_, said)| said.to_string())).collect()
}

#[test]
fn four_processes_writing_at_once_lose_nothing() {
    let r = root("four");
    // They also create the database at the same time.
    let writers: Vec<Child> = ["a", "b", "c", "d"].into_iter().map(|who| spawn(&r.0, who)).collect();
    for w in writers {
        assert!(w.wait_with_output().unwrap().status.success());
    }
    let mut store = Store::open(&r.0).unwrap();
    assert!(store.get(KEY).unwrap().is_none(), "paragraphs without a note wait for it");
    let start = [(NOTE, Kind::Move { to: KEY.into() }), (NOTE, put(KEY, "start").1)];
    store.append(&start, Some(&Default::default())).unwrap();
    let text = body(&store, KEY);
    let paragraphs: std::collections::BTreeSet<&str> = text.split("\n\n").collect();
    assert_eq!(paragraphs.len(), 401, "four times a hundred, and the start");
    assert_eq!(store.history(NOTE).unwrap().len(), 402);
    let first_a = text.split("\n\n").filter(|p| p.starts_with("a-")).collect::<Vec<_>>();
    assert_eq!(first_a[..3], ["a-0.", "a-1.", "a-2."], "each one in its order");
}

#[test]
fn a_writer_killed_midway_leaves_a_sound_database() {
    let r = root("killed");
    write(&mut Store::open(&r.0).unwrap(), &[put(KEY, "start")], None).unwrap();
    for round in 0..5 {
        let mut child = spawn(&r.0, &format!("r{round}"));
        let mut out = BufReader::new(child.stdout.take().unwrap());
        let mut said = String::new();
        while acknowledged(&said).len() <= round {
            assert!(out.read_line(&mut said).unwrap() > 0, "the writer stopped by itself: {said}");
        }
        child.kill().unwrap();
        child.wait().unwrap();
        out.read_to_string(&mut said).unwrap();
        let acknowledged = acknowledged(&said);
        assert!(acknowledged.len() < 100, "it was not killed midway");
        assert_eq!(integrity(&r.0), "ok");
        let text = body(&Store::open(&r.0).unwrap(), KEY);
        for paragraph in &acknowledged {
            assert!(text.contains(paragraph.as_str()), "{paragraph} was acknowledged and is gone");
        }
    }
}

#[test]
fn a_full_disk_leaves_the_previous_state() {
    let r = root("full");
    write(&mut Store::open(&r.0).unwrap(), &[put(KEY, "start")], None).unwrap();
    let out = spawn(&r.0, "full").wait_with_output().unwrap();
    let said = acknowledged(&String::from_utf8_lossy(&out.stdout));
    assert_eq!(said, ["true", "start", "true", "start"], "the write fails, and the note is still readable by its author");
    assert_eq!(integrity(&r.0), "ok");
    let mut store = Store::open(&r.0).unwrap();
    assert_eq!(body(&store, KEY), "start");
    write(&mut store, &[append("later")], None).unwrap();
    assert_eq!(body(&store, KEY), "start\n\nlater");
}

// ------------------------------------------------------------- files it does not know

fn refused_and_left_alone(root: &Path, why: &str) {
    let listing = || std::fs::read_dir(root).unwrap().map(|f| f.unwrap().file_name()).collect::<std::collections::BTreeSet<_>>();
    let before = (std::fs::read(Store::path(root)).unwrap(), listing());
    for outcome in [Store::open(root).map(|_| ()), Store::existing(root).map(|_| ())] {
        let message = outcome.expect_err("refused");
        assert!(message.contains(why) && message.contains("kept.db"), "{message}");
    }
    assert!((std::fs::read(Store::path(root)).unwrap(), listing()) == before, "the file changed, or left something next to it");
}

#[test]
fn a_newer_schema_is_refused_and_left_alone() {
    let r = root("newer");
    drop(Store::open(&r.0).unwrap());
    rusqlite::Connection::open(Store::path(&r.0)).unwrap().execute_batch("pragma user_version = 99").unwrap();
    refused_and_left_alone(&r.0, "newer version of kept");
}

#[test]
fn a_file_that_is_not_a_database_is_refused_and_left_alone() {
    let r = root("text");
    std::fs::write(Store::path(&r.0), "just a text that someone called kept.db\n".repeat(200)).unwrap();
    refused_and_left_alone(&r.0, "not a database");
}

#[test]
fn the_journal_of_a_lost_database_is_not_replayed_over_a_new_one() {
    let r = root("journal");
    let journal = r.0.join("kept.db-wal");
    std::fs::write(&journal, "what the last writes were").unwrap();
    let message = Store::open(&r.0).map(|_| ()).expect_err("refused");
    assert!(message.contains("kept.db-wal"), "{message}");
    assert!(journal.exists() && !Store::path(&r.0).exists());
}

#[test]
fn a_database_of_another_program_is_refused_and_left_alone() {
    let r = root("other");
    rusqlite::Connection::open(Store::path(&r.0)).unwrap().execute_batch("create table bookmarks (url text)").unwrap();
    refused_and_left_alone(&r.0, "not one of kept");
}

// ------------------------------------------------------------- details that others rely on

#[test]
fn the_hash_is_the_published_one() {
    assert_eq!(text_hash(""), 0x6c62272e07bb014262b821756295c58d);
    assert_eq!(text_hash("a"), 0xd228cb696f1a8caf78912b704e4a8964);
}

#[test]
fn an_erased_text_is_not_in_the_file() {
    let r = root("erased");
    let mut store = Store::open(&r.0).unwrap();
    let secret = "hunter2-hunter2";
    let long = format!("{}{secret}", "filler ".repeat(3_000));
    let of = |kind| (KEY.to_string(), kind);
    write(&mut store, &[put(KEY, &long), put("fam/proj/beta", "kept"), append(secret)], None).unwrap();
    write(&mut store, &[of(Kind::Learn { query: format!("what is {secret}") })], None).unwrap();
    write(&mut store, &[of(Kind::Questions { hash: 7, items: vec![format!("{secret}?")] })], None).unwrap();
    assert_eq!((store.feedback().unwrap().len(), store.questions().unwrap().len()), (1, 1));
    let bytes = || ["kept.db", "kept.db-wal"].map(|f| std::fs::read(r.0.join(f)).unwrap()).concat();
    let there = |bytes: &[u8]| bytes.windows(secret.len()).any(|w| w == secret.as_bytes());
    assert!(there(&bytes()));

    let Entry { id: note, rev, .. } = store.get(KEY).unwrap().unwrap();
    write(&mut store, &[of(Kind::Erase)], None).unwrap();
    assert!(!there(&bytes()), "neither in the database nor in its journal, while it is still open");
    assert!(store.get(KEY).unwrap().is_none());
    assert_eq!(store.changed_since(rev).unwrap().len(), 1);
    assert_eq!(store.history(note).unwrap().len(), 2, "where it was, and the erase");
    assert_eq!((store.feedback().unwrap().len(), store.questions().unwrap().len()), (0, 0));
    assert_eq!(body(&store, "fam/proj/beta"), "kept");
    write(&mut store, &[put(KEY, "clean")], None).unwrap();
    assert_eq!(body(&store, KEY), "clean", "the name can be used again");
}

#[test]
fn what_a_note_is_made_of_follows_its_text() {
    let r = root("rows");
    let mut store = Store::open(&r.0).unwrap();
    let mut content = Content { description: "d".into(), body: "See [[beta]], [[nowhere]].\n\n\n# Two\n\nÉté, [[Beta|again]].".into(), ..Content::default() };
    content.asks = vec!["why?".into(), "pourquoi ?".into()];
    write(&mut store, &[(KEY.into(), Kind::Put(content)), put("fam/proj/beta", "b")], None).unwrap();
    let raw = rusqlite::Connection::open(Store::path(&r.0)).unwrap();
    let rows = |query: &str| -> Vec<String> {
        let mut s = raw.prepare(query).unwrap();
        let out = s.query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect();
        out
    };
    let passages = "select s.ordinal || ':' || substr(cast(n.body as blob), s.start + 1, s.stop - s.start) from passages s join notes n on n.id = s.note_id
                    where n.name = 'alpha' order by s.ordinal";
    assert_eq!(rows(passages), ["0:See [[beta]], [[nowhere]].", "1:# Two\n\nÉté, [[Beta|again]]."], "a slice of the text, in bytes");
    let links = "select l.target || ' > ' || ifnull(n.name, '-') from links l left join notes n on n.id = l.to_id order by l.ordinal";
    assert_eq!(rows(links), ["beta > beta", "nowhere > -", "Beta > beta"]);
    assert_eq!(rows("select text from asks order by ordinal"), ["why?", "pourquoi ?"]);

    // A link finds its note when it arrives, and loses it when it goes.
    write(&mut store, &[put("other/proj/nowhere", "n"), ("fam/proj/beta".into(), Kind::Status(Status::Deleted))], None).unwrap();
    assert_eq!(rows(links), ["beta > -", "nowhere > nowhere", "Beta > -"]);
    // One in the same project comes before the others, and two elsewhere leave a doubt.
    write(&mut store, &[put("fam/proj/nowhere", "n"), put("other/proj/beta", "b"), put("third/proj/beta", "b")], None).unwrap();
    let place = "select l.target || ' > ' || ifnull(p.family, '-') from links l left join notes n on n.id = l.to_id left join projects p on p.id = n.project_id order by l.ordinal";
    assert_eq!(rows(place), ["beta > -", "nowhere > fam", "Beta > -"]);
    assert_eq!(rows("pragma foreign_key_check").len(), 0);

    write(&mut store, &[(KEY.into(), Kind::Status(Status::Deleted))], None).unwrap();
    assert!(rows("select text from asks").is_empty() && rows(links).is_empty() && rows(passages).is_empty(), "a deleted note is found by nothing");
}

#[test]
fn a_vector_goes_with_the_last_text_that_needs_it() {
    let r = root("vectors");
    let mut store = Store::open(&r.0).unwrap();
    let asking = |body: &str| Kind::Put(Content { body: body.into(), asks: vec!["why?".into()], ..Content::default() });
    write(&mut store, &[(KEY.into(), asking("one")), ("fam/proj/beta".into(), asking("two"))], None).unwrap();
    write(&mut store, &[(KEY.into(), Kind::Learn { query: "only here".into() })], None).unwrap();
    let raw = rusqlite::Connection::open(Store::path(&r.0)).unwrap();
    raw.execute_batch(
        "insert into models (id, name, weights, dir, dim, used_day) values (1, 'm', 'w', '', 2, 0);
         insert into vectors (model_id, query, hash, scale, v) select distinct 1, query, hash, 1.0, x'0102' from texts;",
    )
    .unwrap();
    let count = || raw.query_row("select count(*) from vectors", [], |r| r.get::<_, i64>(0)).unwrap();
    assert_eq!(count(), 4, "two passages, the question both carry, the one that was learned");
    write(&mut store, &[(KEY.into(), Kind::Status(Status::Deleted))], None).unwrap();
    assert_eq!(count(), 4, "a note that is only deleted may come back");
    write(&mut store, &[(KEY.into(), Kind::Erase)], None).unwrap();
    assert_eq!(count(), 2, "the passage of the other note, and the question it asks too");
}

#[test]
fn two_notes_of_one_name_both_stay_and_the_first_keeps_it() {
    let r = root("names");
    let mut store = Store::open(&r.0).unwrap();
    // As two machines would have written them, without seeing each other.
    let note = |id: u128, body: &str| [(Uuid(id), Kind::Move { to: KEY.into() }), (Uuid(id), put(KEY, body).1)];
    store.append(&note(20, "the second"), None).unwrap();
    assert_eq!(body(&store, KEY), "the second");
    let rev = store.get(KEY).unwrap().unwrap().rev;
    store.append(&note(10, "the first"), None).unwrap();
    assert_eq!((body(&store, KEY).as_str(), body(&store, "fam/proj/alpha-2").as_str()), ("the first", "the second"));
    let second = store.get("fam/proj/alpha-2").unwrap().unwrap();
    assert_eq!((second.id, second.asked.as_deref(), second.note.field("name")), (Uuid(20), Some(KEY), Some("alpha-2")));
    assert_eq!(store.conflicts().unwrap(), ["fam/proj/alpha-2"]);
    assert_eq!(store.changed_since(rev).unwrap().len(), 2, "both are to be read again");

    store.append(&[(Uuid(20), Kind::Move { to: "fam/proj/alpha-2".into() })], None).unwrap();
    assert!(store.conflicts().unwrap().is_empty(), "a name of its own");
    store.append(&[(Uuid(10), Kind::Status(Status::Deleted))], None).unwrap();
    assert!(store.get(KEY).unwrap().is_none() && store.get("fam/proj/alpha-2").unwrap().is_some());

    // One that lost its name takes it back when the other leaves.
    store.append(&[&note(30, "a")[..], &note(40, "b")].concat(), None).unwrap();
    assert_eq!(body(&store, "fam/proj/alpha-3"), "b");
    store.append(&[(Uuid(30), Kind::Move { to: "fam/proj/elsewhere".into() })], None).unwrap();
    assert_eq!((body(&store, KEY).as_str(), store.conflicts().unwrap().len()), ("b", 0));
}

#[test]
fn a_database_refuses_what_makes_no_sense() {
    let r = root("checks");
    let mut store = Store::open(&r.0).unwrap();
    write(&mut store, &[put(KEY, "a")], None).unwrap();
    let raw = rusqlite::Connection::open(Store::path(&r.0)).unwrap();
    raw.execute_batch("pragma foreign_keys = on").unwrap();
    for wrong in [
        "update notes set status = 'gone'",
        "update notes set type = 'idea'",
        "update notes set project_id = 99",
        "update notes set uuid = x'00'",
        "update notes set extra = 'not json'",
        "insert into passages values (99, 0, 0, 1, x'00')",
        "update passages set stop = start",
        "insert into feedback values (1, 'q', x'00', 'guessed', 1, 1)",
        "insert into notes (uuid, project_id, name, asked, slug, status, description, body, created_at, changed_at, conflict, rev, extra)
         select randomblob(16), project_id, name, asked, slug, status, '', '', 0, 0, 0, 0, '{}' from notes",
    ] {
        assert!(raw.execute_batch(wrong).is_err(), "accepted: {wrong}");
    }
}

/// Questions are written for a passage. Once it is cut in another way nobody can read them, and
/// they are not something left to read.
#[test]
fn the_questions_of_a_passage_that_is_gone_are_not_waited_for() {
    use kept::store::models::Identity;
    let r = root("gone-questions");
    let mut store = Store::open(&r.0).unwrap();
    write(&mut store, &[("fam/proj/alpha".to_string(), Kind::Put(Content { body: "A first paragraph.".into(), ..Content::default() }))], None).unwrap();
    let hashes = |store: &Store| store.passages_since(0).unwrap().iter().flat_map(|(_, p)| p.iter().map(|p| p.hash)).collect::<Vec<_>>();
    let (alpha, passage) = (common::at(&store, "fam/proj/alpha").unwrap(), hashes(&store)[0]);
    store.append(&[(alpha, Kind::Questions { hash: passage, items: vec!["what comes first".into()] })], None).unwrap();
    let model = store.model(&Identity { name: "m".into(), weights: "w".into(), before: "b".into(), dim: 1, dir: "".into() }).unwrap();
    store.answer_with(model, 450).unwrap();
    let read = |store: &mut Store, texts: Vec<u128>| {
        let vectors: Vec<_> = texts.into_iter().map(|hash| ((false, hash), (1.0, vec![1]), Default::default())).collect();
        store.put_vectors(model, &vectors).unwrap();
        store.share_read(&store.models().unwrap()[0]).unwrap()
    };
    assert_eq!(read(&mut store, vec![passage]), 0.5, "its question is still to be read");
    write(&mut store, &[("fam/proj/alpha".to_string(), Kind::Put(Content { body: "Another paragraph.".into(), ..Content::default() }))], None).unwrap();
    let now = hashes(&store);
    assert_eq!(read(&mut store, now), 1.0);
}
