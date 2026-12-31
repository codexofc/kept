//! The dated copies of the database: one a day, sound or not there, without the texts that
//! were erased, and put back under the feet of whoever has the memory open.
mod common;

use common::write;
use kept::hot::ymd;
use kept::store::backup::{copies, restore, COPIES};
use kept::store::event::{Content, Kind, Seen};
use kept::store::Store;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

struct Root(PathBuf);

impl Drop for Root {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const KEY: &str = "fam/proj/alpha";

fn put(key: &str, body: &str) -> (String, Kind) {
    (key.into(), Kind::Put(Content { description: "d".into(), kind: "project".into(), body: body.into(), ..Content::default() }))
}

fn append(text: &str) -> (String, Kind) {
    (KEY.into(), Kind::Append { text: text.into(), verified: "2026-01-01".into() })
}

fn root(name: &str) -> (Root, Store) {
    let r = std::env::temp_dir().join(format!("kept-backup-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&r);
    let store = Store::open(&r).unwrap();
    (Root(r), store)
}

fn today() -> String {
    ymd(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs())
}

fn copy(root: &Path, when: &str) -> PathBuf {
    root.join(format!("backups/kept-{when}.db"))
}

fn body(store: &Store, key: &str) -> Option<String> {
    store.get(key).unwrap().map(|e| e.note.body().to_string())
}

fn listing(dir: &Path) -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(dir).unwrap().map(|f| f.unwrap().file_name().into_string().unwrap()).collect();
    out.sort();
    out
}

/// The body of a note in a copy, read without kept.
fn in_copy(root: &Path, when: &str, key: &str) -> Option<String> {
    let conn = rusqlite::Connection::open_with_flags(copy(root, when), rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    assert_eq!(conn.query_row("pragma integrity_check", [], |r| r.get::<_, String>(0)).unwrap(), "ok");
    let name = key.rsplit('/').next().unwrap();
    conn.query_row("select max(body) from notes where name = ?1 and status != 'deleted'", [name], |r| r.get(0)).unwrap()
}

fn kept(root: &Path, args: &[&str]) -> (bool, String) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_kept"));
    command.args(args).env("HOME", root.join("home")).env("KEPT_ROOT", root).env("KEPT_MODEL", root.join("none")).env("KEPT_NO_DAEMON", "1");
    let out = command.stdin(Stdio::null()).output().unwrap();
    (out.status.success(), String::from_utf8_lossy(&[out.stdout, out.stderr].concat()).into_owned())
}

#[test]
fn the_first_write_of_a_day_makes_a_copy_that_only_the_owner_can_read() {
    let (r, mut store) = root("daily");
    assert!(!r.0.join("backups").exists(), "an empty memory has nothing to copy");
    write(&mut store, &[put(KEY, "first")], None).unwrap();
    assert_eq!(listing(&r.0.join("backups")), [format!("kept-{}.db", today())]);
    write(&mut store, &[append("later the same day")], None).unwrap();
    assert_eq!(in_copy(&r.0, &today(), KEY).as_deref(), Some("first"), "one a day");
    let mode = |path: PathBuf| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!((mode(copy(&r.0, &today())), mode(r.0.join("backups"))), (0o600, 0o700));
    assert_eq!((mode(r.0.join("kept.db")), mode(r.0.join("kept.db-wal"))), (0o600, 0o600));

    // Reading, or writing an index, is not a change.
    std::fs::remove_file(copy(&r.0, &today())).unwrap();
    store.all().unwrap();
    kept::hot::refresh(&mut store, &r.0, None).unwrap();
    assert!(copies(&r.0).unwrap().is_empty());
}

#[test]
fn only_the_last_copies_stay_and_nothing_else_is_deleted() {
    let (r, mut store) = root("prune");
    let dir = r.0.join("backups");
    std::fs::create_dir_all(&dir).unwrap();
    for day in 1..=20 {
        std::fs::write(dir.join(format!("kept-2020-01-{day:02}.db")), "old").unwrap();
    }
    let others = ["kept-2020-01-01.db.bak", "kept-2020-1-1.db", "kept-2020-13-01.db", "kept-mine.db", "my-kept-2020-01-01.db", "notes.txt"];
    for other in others {
        std::fs::write(dir.join(other), "mine").unwrap();
    }
    write(&mut store, &[put(KEY, "x")], None).unwrap();
    let kept = copies(&r.0).unwrap();
    assert_eq!((kept.len(), kept[0].as_str(), kept.last().unwrap()), (COPIES, "2020-01-08", &today()));
    assert!(others.iter().all(|other| dir.join(other).exists()));
    assert_eq!(listing(&dir).len(), COPIES + others.len());
}

// ------------------------------------------------------------- other processes

/// Not a test of its own: what the tests below run in processes of their own.
#[test]
fn writer() {
    let Ok(job) = std::env::var("BACKUP_WRITER") else { return };
    let (root, what) = job.split_once('|').unwrap();
    let root = Path::new(root);
    let mut store = Store::open(root).unwrap();
    match what {
        // Copies again and again, until somebody kills it.
        "copies" => loop {
            let _ = std::fs::remove_file(copy(root, &today()));
            write(&mut store, &[append("x")], None).unwrap();
            println!("ack");
        },
        "full" => {
            // Room for a write, not for a copy.
            let limit = libc::rlimit { rlim_cur: 512 * 1024, rlim_max: libc::RLIM_INFINITY };
            unsafe {
                libc::signal(libc::SIGXFSZ, libc::SIG_IGN);
                assert_eq!(libc::setrlimit(libc::RLIMIT_FSIZE, &limit), 0);
            }
            for n in 0..3 {
                write(&mut store, &[append(&format!("written {n}"))], None).unwrap();
            }
        }
        _ => {
            for n in 0..150 {
                write(&mut store, &[append(&format!("p{n}."))], None).unwrap();
                println!("ack p{n}.");
                // Room for the one who restores: nobody writes without a pause.
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }
    }
}

fn spawn(root: &Path, what: &str) -> Child {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command.args(["--exact", "writer", "--nocapture"]).env("BACKUP_WRITER", format!("{}|{what}", root.display()));
    command.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap()
}

#[test]
fn a_copy_interrupted_halfway_is_never_taken_for_one() {
    let (r, mut store) = root("interrupted");
    let large: Vec<_> = (0..300).map(|n| put(&format!("fam/proj/n{n}"), &"text ".repeat(4_000))).collect();
    write(&mut store, &large, None).unwrap();
    write(&mut store, &[put(KEY, "start")], None).unwrap();
    let left = r.0.join("backups/kept.db.new");
    let (mut halfway, mut tries) = (0, 0);
    // It can be done just before it is killed: again, until it was not.
    while halfway == 0 || tries < 12 {
        tries += 1;
        assert!(tries < 200, "no copy was interrupted: this proves nothing");
        let mut child = spawn(&r.0, "copies");
        let started = std::time::Instant::now();
        while !left.exists() {
            assert!(started.elapsed().as_secs() < 120, "no copy was started");
            std::thread::yield_now();
        }
        child.kill().unwrap();
        child.wait().unwrap();
        halfway += usize::from(left.exists());
        for when in copies(&r.0).unwrap() {
            assert!(in_copy(&r.0, &when, KEY).is_some(), "what has the name of a copy is a whole one");
        }
        let _ = std::fs::remove_file(copy(&r.0, &today()));
        write(&mut store, &[append("next")], None).unwrap();
        assert!(in_copy(&r.0, &today(), KEY).unwrap().contains("next"), "the next write makes it");
        assert_eq!(listing(&r.0.join("backups")), [format!("kept-{}.db", today())]);
    }
}

#[test]
fn a_copy_that_fails_says_so_once_and_the_write_goes_on() {
    let (r, mut store) = root("full");
    write(&mut store, &[put("fam/proj/large", &"text ".repeat(200_000)), put(KEY, "start")], None).unwrap();
    std::fs::remove_file(copy(&r.0, &today())).unwrap();
    drop(store); // and its journal, which counts in the room there is
    let out = spawn(&r.0, "full").wait_with_output().unwrap();
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{said}");
    assert_eq!(said.matches("no copy of the memory").count(), 1, "{said}");
    store = Store::open(&r.0).unwrap();
    assert!(body(&store, KEY).unwrap().ends_with("written 0\n\nwritten 1\n\nwritten 2"));
    assert_eq!(listing(&r.0.join("backups")), Vec::<String>::new(), "half a copy only takes room");
    let (_, status) = kept(&r.0, &["status"]);
    assert!(status.contains("last copy: none") && status.contains("today's failed"), "{status}");
    let (ok, check) = kept(&r.0, &["check"]);
    assert!(!ok && check.contains("kept.db\t") && check.contains("no copy"), "{check}");
}

#[test]
fn a_restore_while_others_write_loses_nothing_they_were_told_was_written() {
    let (r, mut store) = root("open");
    write(&mut store, &[put(KEY, "start"), put("fam/proj/beta", "b")], None).unwrap();
    std::fs::rename(copy(&r.0, &today()), copy(&r.0, "2026-01-01")).unwrap();
    write(&mut store, &[put("fam/proj/since", "written after the copy")], None).unwrap();
    let rev = store.all().unwrap().iter().map(|e| e.rev).max().unwrap();

    let mut child = spawn(&r.0, "writes");
    let mut out = std::io::BufReader::new(child.stdout.take().unwrap());
    let mut said = String::new();
    while said.matches("ack ").count() < 20 {
        std::io::BufRead::read_line(&mut out, &mut said).unwrap();
    }
    let saved = restore(&r.0, "2026-01-01").unwrap().saved.expect("a copy of what was there");
    std::io::Read::read_to_string(&mut out, &mut said).unwrap();
    assert!(child.wait().unwrap().success(), "the one that had it open goes on");

    let (now, before) = (body(&store, KEY).unwrap(), in_copy(&r.0, &saved, KEY).unwrap());
    let acknowledged: Vec<&str> = said.lines().filter_map(|l| l.split_once("ack ").map(|(_, p)| p)).collect();
    assert_eq!(acknowledged.len(), 150);
    let place = |p: &str| (before.split("\n\n").any(|x| x == p), now.split("\n\n").any(|x| x == p));
    assert!(acknowledged.iter().all(|p| place(p).0 != place(p).1), "each one is in the copy or in the memory");
    assert!(place(acknowledged[0]).0 && place(acknowledged[149]).1);

    // Whoever holds the notes in memory learns all of it from what changed.
    let changed = store.changed_since(rev).unwrap();
    let status = |key: &str| changed.iter().find(|e| e.key == key).map(|e| e.status);
    assert_eq!(status("fam/proj/since"), Some(kept::store::event::Status::Deleted));
    assert!(status("fam/proj/beta").is_some() && status(KEY).is_some());
    assert_eq!(body(&store, "fam/proj/since"), None);
    assert_eq!(in_copy(&r.0, &saved, "fam/proj/since").as_deref(), Some("written after the copy"));
}

// ------------------------------------------------------------- restore

#[test]
fn a_restore_can_be_taken_back_and_never_writes_over_a_copy() {
    let (r, mut store) = root("back");
    write(&mut store, &[put(KEY, "one")], None).unwrap();
    for (when, text) in [("2026-01-01", "two"), ("2026-01-02", "three")] {
        std::fs::rename(copy(&r.0, &today()), copy(&r.0, when)).unwrap();
        write(&mut store, &[put(KEY, text)], None).unwrap();
    }
    let first = restore(&r.0, "2026-01-01").unwrap();
    assert_eq!((first.notes, first.saved.clone()), (1, Some(format!("{}-2", today()))));
    assert_eq!(body(&store, KEY).as_deref(), Some("one"));
    let second = restore(&r.0, "2026-01-02").unwrap().saved.unwrap();
    assert_eq!((second.as_str(), body(&store, KEY).as_deref()), (format!("{}-3", today()).as_str(), Some("two")));
    assert_eq!(in_copy(&r.0, &first.saved.clone().unwrap(), KEY).as_deref(), Some("three"));
    restore(&r.0, &first.saved.unwrap()).unwrap();
    assert_eq!(body(&store, KEY).as_deref(), Some("three"));
    assert!(!r.0.join("kept.db.new").exists());
}

#[test]
fn a_restore_keeps_the_vectors_that_are_there() {
    let (r, mut store) = root("vectors");
    write(&mut store, &[put(KEY, "one"), put("fam/proj/beta", "two")], None).unwrap();
    let raw = rusqlite::Connection::open(Store::path(&r.0)).unwrap();
    raw.execute_batch(
        "insert into models (id, name, weights, dir, dim, used_day) values (1, 'm', 'w', '', 2, 0);
         insert into vectors (model_id, query, hash, scale, v) select 1, query, hash, 1.0, x'0102' from texts;",
    )
    .unwrap();
    restore(&r.0, &today()).unwrap();
    let count = |query: &str| raw.query_row(query, [], |r| r.get::<_, i64>(0)).unwrap();
    assert_eq!(count("select count(*) from vectors v join texts t on t.hash = v.hash"), 2, "nothing to embed again");
    assert_eq!(count("select count(*) from pragma_foreign_key_check"), 0);
}

#[test]
fn a_copy_that_is_not_sound_changes_nothing() {
    let (r, mut store) = root("damaged");
    let large: Vec<_> = (0..50).map(|n| put(&format!("fam/proj/n{n}"), &"text ".repeat(2_000))).collect();
    write(&mut store, &large, None).unwrap();
    let good = std::fs::read(copy(&r.0, &today())).unwrap();
    let mut torn = good.clone();
    torn[4096 * 10..4096 * 20].fill(0xff);
    let newer = {
        let mut bytes = good.clone();
        bytes[60..64].copy_from_slice(&99u32.to_be_bytes());
        bytes
    };
    std::fs::write(copy(&r.0, "2026-01-01"), torn).unwrap();
    std::fs::write(copy(&r.0, "2026-01-02"), &good[..good.len() / 2]).unwrap();
    std::fs::write(copy(&r.0, "2026-01-03"), "not a database").unwrap();
    std::fs::write(copy(&r.0, "2026-01-04"), newer).unwrap();
    write(&mut store, &[put(KEY, "now")], None).unwrap();
    let (seen, files) = (store.seen().unwrap(), listing(&r.0.join("backups")));
    for when in ["2026-01-01", "2026-01-02", "2026-01-03", "2026-01-04", "2026-01-05", "../kept", ""] {
        let e = restore(&r.0, when).map(|_| ()).expect_err(when);
        assert!(e.contains("nothing was changed"), "{when}: {e}");
    }
    assert_eq!((store.seen().unwrap(), listing(&r.0.join("backups"))), (seen, files));
    assert!(!r.0.join("kept.db.new").exists());
    let (ok, said) = kept(&r.0, &["restore"]);
    assert!(ok && said.contains("2026-01-01  damaged") && said.contains(&format!("{}  50 note(s)", today())), "{said}");
}

#[test]
fn a_lost_database_comes_back_from_its_copy_and_not_empty() {
    let (r, mut store) = root("lost");
    write(&mut store, &[put(KEY, "here")], None).unwrap();
    let mut stayed = Store::open(&r.0).unwrap();
    drop(store);
    for file in ["kept.db", "kept.db-wal", "kept.db-shm"] {
        let _ = std::fs::rename(r.0.join(file), r.0.join(format!("lost-{file}")));
    }
    for args in [&["import"][..], &["init", r.0.to_str().unwrap(), "--no-download"]] {
        let (ok, said) = kept(&r.0, args);
        assert!(!ok && said.contains("kept restore"), "an empty memory would hide the copies: {said}");
    }
    assert!(!Store::path(&r.0).exists());
    let (ok, said) = kept(&r.0, &["restore", &today()]);
    assert!(ok && said.contains("1 note(s)"), "{said}");
    assert_eq!(body(&Store::open(&r.0).unwrap(), KEY).as_deref(), Some("here"));
    let e = write(&mut stayed, &[append("into the file that was moved away")], None).unwrap_err();
    assert!(e.contains("replaced"), "{e}");
}

#[test]
fn a_restored_database_goes_on_as_another_device() {
    let (r, mut store) = root("chain");
    write(&mut store, &[put(KEY, "one")], None).unwrap();
    std::fs::rename(copy(&r.0, &today()), copy(&r.0, "2026-01-01")).unwrap();
    write(&mut store, &[append("two"), append("three")], None).unwrap();
    let before = store.seen().unwrap();
    let (device, last) = before.first_key_value().unwrap();
    let saved = restore(&r.0, "2026-01-01").unwrap().saved.unwrap();
    write(&mut store, &[append("another two")], None).unwrap();
    let after = store.seen().unwrap();
    assert_eq!((after.len(), after[device]), (2, last - 2), "what the first one had written before the copy is still its own");
    // The copy of what was replaced comes from the first device: no number was given twice.
    let events = |path: PathBuf| -> Vec<(Vec<u8>, i64, Vec<u8>)> {
        let raw = rusqlite::Connection::open(path).unwrap();
        let mut all = raw.prepare("select d.uuid, e.seq, e.uuid from events e join devices d on d.id = e.device_id").unwrap();
        let all = all.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap().map(Result::unwrap).collect();
        all
    };
    let (theirs, ours) = (events(copy(&r.0, &saved)), events(Store::path(&r.0)));
    assert!(ours.iter().all(|(d, n, e)| theirs.iter().all(|(o, m, f)| (d, n) != (o, m) || e == f)), "one number, one event");

    // An editor opened before the restore has seen events that are not there any more.
    let text = store.get(KEY).unwrap().unwrap().note.render();
    let e = kept::lifecycle::edit(&mut store, "alpha", None, &text.replace("one", "rewritten"), &before).unwrap_err();
    assert!(e.contains("restored"), "{e}");
    assert!(kept::lifecycle::edit(&mut store, "alpha", None, &text, &Seen::new()).is_ok());
}

/// The numbers of the events start again from the copy: a version from before the restore must
/// not pass for one of after, or what was written since would be dropped without a word.
#[test]
fn a_version_from_before_a_restore_is_no_longer_one() {
    let (r, mut store) = root("revision");
    write(&mut store, &[put(KEY, "one")], None).unwrap();
    write(&mut store, &[append("two"), append("three")], None).unwrap();
    let alpha = common::at(&store, KEY).unwrap();
    let (_, before) = store.at_revision(alpha).unwrap().unwrap();
    assert!(store.has_seen(&before).unwrap());
    restore(&r.0, &today()).unwrap();
    write(&mut store, &[append("another two"), append("another three"), append("four")], None).unwrap();
    assert!(!store.has_seen(&before).unwrap());
    let text = store.get(KEY).unwrap().unwrap().note.render().replace("four", "");
    let e = kept::lifecycle::edit(&mut store, "alpha", None, &text, &before).unwrap_err();
    assert!(e.contains("restored"), "{e}");
    assert!(body(&store, KEY).unwrap().ends_with("four"));

    // The same when there was no database left to restore over.
    let (_, before) = store.at_revision(alpha).unwrap().unwrap();
    drop(store);
    for left in ["kept.db", "kept.db-wal", "kept.db-shm"] {
        let _ = std::fs::remove_file(r.0.join(left));
    }
    restore(&r.0, &today()).unwrap();
    let mut store = Store::open(&r.0).unwrap();
    write(&mut store, &(0..6).map(|n| append(&format!("later {n}"))).collect::<Vec<_>>(), None).unwrap();
    assert!(!store.has_seen(&before).unwrap());
}

/// A restore is for that very day: it cannot ask for a sound copy of what is broken.
#[test]
fn a_damaged_database_is_set_aside_for_its_copy() {
    for how in ["a page", "all of it", "its beginning"] {
        let (r, mut store) = root("set-aside");
        write(&mut store, &[put(KEY, "one")], None).unwrap();
        let many: Vec<_> = (0..200).map(|n| put(&format!("fam/proj/note-{n}"), &"text ".repeat(300))).collect();
        write(&mut store, &many, None).unwrap();
        drop(store);
        let path = r.0.join("kept.db");
        // Everything is in the file, and not in the journal, which would repair it.
        rusqlite::Connection::open(&path).unwrap().query_row("pragma wal_checkpoint(truncate)", [], |_| Ok(())).unwrap();
        let mut bytes = std::fs::read(&path).unwrap();
        match how {
            "a page" => (100..140).for_each(|page| bytes[page * 4096..][..4096].fill(0xa5)),
            "all of it" => bytes = b"this was a database, once upon a time, and is no longer one".repeat(40),
            _ => bytes[..100].fill(0),
        }
        std::fs::write(&path, &bytes).unwrap();
        // A disk with room for the copy and nothing more: the first write to it fails.
        let copy = |sql: &str| rusqlite::Connection::open(copy(&r.0, &today())).unwrap().execute_batch(sql).unwrap();
        copy("create trigger full before insert on devices begin select raise(abort, 'the disk is full'); end");
        assert!(restore(&r.0, &today()).is_err_and(|e| e.contains("nothing was changed") && e.contains("the disk is full")), "{how}");
        assert!(std::fs::read(&path).unwrap() == bytes, "{how}: the damaged one is all there is, and is still there");
        copy("drop trigger full");
        let restored = restore(&r.0, &today()).unwrap_or_else(|e| panic!("{how}: {e}"));
        assert_eq!((restored.notes, restored.saved), (1, None), "{how}");
        let aside = restored.aside.unwrap();
        assert!(aside.contains(&today()) && std::fs::read(r.0.join(&aside)).unwrap() == bytes, "{how}: it is kept as it was, {aside}");
        let mut store = Store::open(&r.0).unwrap();
        assert_eq!(body(&store, KEY).as_deref(), Some("one"), "{how}");
        write(&mut store, &[append("goes on")], None).unwrap();
        drop(store);
        let (ok, said) = kept(&r.0, &["delete", "alpha", "--erase"]);
        assert!(ok && said.contains(&aside) && said.contains("may still hold the text"), "{said}");
    }
    // What is only written by a newer version is not damaged.
    let (r, mut store) = root("newer");
    write(&mut store, &[put(KEY, "one")], None).unwrap();
    drop(store);
    rusqlite::Connection::open(r.0.join("kept.db")).unwrap().execute_batch("pragma user_version = 99").unwrap();
    assert!(restore(&r.0, &today()).is_err_and(|e| e.contains("newer version")));
    assert!(r.0.join("kept.db").exists());
}

// ------------------------------------------------------------- erase

#[test]
fn an_erased_text_is_in_no_file_under_the_root() {
    let (r, store) = root("erase");
    drop(store);
    std::fs::remove_file(Store::path(&r.0)).unwrap();
    const SECRET: &str = "hunter2-hunter2";
    let file = |name: &str, body: &str| format!("---\nname: {name}\ndescription: about {body}\ntype: project\nasks: what is {body}?\n---\n\n{body}\n");
    std::fs::create_dir_all(r.0.join("fam/proj")).unwrap();
    std::fs::write(r.0.join("fam/proj/alpha.md"), file("alpha", SECRET)).unwrap();
    std::fs::write(r.0.join("fam/proj/beta.md"), file("beta", "kept")).unwrap();
    assert!(kept(&r.0, &["import"]).0 && kept(&r.0, &["verify", "alpha"]).0);
    for when in ["2026-01-01", "2026-01-02", "2026-01-02-2"] {
        std::fs::copy(copy(&r.0, &today()), copy(&r.0, when)).unwrap();
    }
    // What an interrupted copy, an interrupted restore and a refused edit leave.
    std::fs::copy(copy(&r.0, &today()), r.0.join("backups/kept.db.new")).unwrap();
    std::fs::copy(copy(&r.0, &today()), r.0.join("kept.db.new")).unwrap();
    std::fs::write(r.0.join(".kept/edit-alpha-1.md"), file("alpha", SECRET)).unwrap();
    std::fs::write(r.0.join(".kept/questions.json"), format!("{{\"1\": [\"{SECRET}?\"]}}")).unwrap();

    let holding = || {
        let (mut out, mut dirs) = (Vec::new(), vec![r.0.clone()]);
        while let Some(dir) = dirs.pop() {
            for path in std::fs::read_dir(dir).unwrap().map(|f| f.unwrap().path()) {
                if path.is_dir() {
                    dirs.push(path);
                } else if std::fs::read(&path).is_ok_and(|b| b.windows(SECRET.len()).any(|w| w == SECRET.as_bytes())) {
                    out.push(path);
                }
            }
        }
        out
    };
    // The database, its four copies, the original, the index and the four leftovers.
    assert_eq!(holding().len(), 11, "{:#?}", holding());
    let open = Store::open(&r.0).unwrap();
    let (ok, said) = kept(&r.0, &["delete", "alpha", "--erase"]);
    assert!(ok, "{said}");
    assert_eq!(holding(), Vec::<PathBuf>::new(), "also while a process has the memory open");
    drop(open);
    assert_eq!(copies(&r.0).unwrap(), [today()], "one copy, made since");
    assert!(in_copy(&r.0, &today(), "fam/proj/beta").is_some());
    assert!(r.0.join("before-kept-db/fam/proj/beta.md").exists());
}

#[test]
fn an_erase_that_cannot_renew_the_copies_says_so_and_can_be_run_again() {
    let (r, mut store) = root("stuck");
    write(&mut store, &[put(KEY, "a secret text")], None).unwrap();
    let dir = r.0.join("backups");
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o500)).unwrap();
    if std::fs::write(dir.join("probe"), "").is_ok() {
        return; // root writes everywhere
    }
    let (ok, said) = kept(&r.0, &["delete", "alpha", "--erase"]);
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(!ok && said.contains("copies may still hold it"), "{said}");
    assert_eq!(copies(&r.0).unwrap(), [today()], "the last copy is not deleted before there is another");
    assert!(kept(&r.0, &["delete", "alpha", "--erase"]).0);
    assert_eq!(in_copy(&r.0, &today(), KEY), None);
}

// ------------------------------------------------------------- what the commands say

#[test]
fn status_and_check_say_when_the_last_copy_was() {
    let (r, mut store) = root("say");
    write(&mut store, &[put(KEY, "x\n")], None).unwrap();
    let (_, said) = kept(&r.0, &["status"]);
    assert!(said.contains(&format!("last copy: {}", today())), "{said}");
    let (ok, said) = kept(&r.0, &["check"]);
    assert!(ok, "{said}");
    std::fs::rename(copy(&r.0, &today()), copy(&r.0, "2026-01-01")).unwrap();
    let (ok, said) = kept(&r.0, &["check"]);
    assert!(!ok && said.contains("kept.db\t") && said.contains("2026-01-01"), "{said}");

    use kept::upkeep::late_copy;
    let day = |n: u64| 20_000 * 86_400 + n * 86_400;
    let copied = ymd(day(0));
    assert_eq!(late_copy(Some(&copied), Some(day(2))), None);
    assert!(late_copy(Some(&copied), Some(day(3))).is_some());
    assert!(late_copy(Some(&format!("{copied}-2")), Some(day(3))).is_some());
    assert!(late_copy(None, Some(day(0))).is_some());
    assert_eq!(late_copy(None, None), None, "an empty memory has nothing to copy");
}

/// A name is used again: what was deleted under it before is to be erased as well.
#[test]
fn an_erase_reaches_the_older_notes_of_that_name() {
    let (r, mut store) = root("again");
    let deleted = |store: &mut Store| kept::lifecycle::delete(store, "alpha", None).unwrap();
    let new = |store: &mut Store, body: &str| {
        let note = kept::store::Uuid::now();
        store.append(&[(note, Kind::Move { to: KEY.into() }), (note, put(KEY, body).1)], None).unwrap();
        note
    };
    let first = new(&mut store, "the secret of the first one");
    deleted(&mut store);
    let second = new(&mut store, "the secret of the second one");
    // Somewhere else when it was deleted, and once here.
    kept::lifecycle::relocate(&mut store, "alpha", None, "fam/other/beta").unwrap();
    kept::lifecycle::delete(&mut store, "beta", None).unwrap();
    let third = new(&mut store, "the secret of the third one");
    let neighbour = kept::store::Uuid::now();
    store.append(&[(neighbour, Kind::Move { to: "fam/other/alpha".into() }), (neighbour, put("fam/other/alpha", "a neighbour").1)], None).unwrap();
    let (key, others) = kept::lifecycle::erase(&mut store, "alpha", Some("fam/proj")).unwrap();
    assert_eq!((key.as_str(), others), (KEY, 1));
    assert_eq!(store.note(second).unwrap().unwrap().note.body().trim(), "the secret of the second one", "it has another name now");
    assert_eq!(kept::lifecycle::erase(&mut store, "beta", None).unwrap(), ("fam/other/beta".to_string(), 0));
    for note in [first, second, third] {
        let left = store.history(note).unwrap();
        assert!(left.iter().all(|e| matches!(e.kind, Kind::Erase | Kind::Move { .. })), "{note}: a place is not a text");
    }
    assert_eq!(body(&store, "fam/other/alpha").as_deref(), Some("a neighbour"));
    assert_eq!(kept::lifecycle::erase(&mut store, "alpha", Some("fam/proj")).unwrap(), (KEY.to_string(), 0), "they are not erased twice");
    drop(store);
    assert_eq!(holding(&r.0, b"the secret of"), Vec::<PathBuf>::new());
    let (ok, said) = kept(&r.0, &["delete", "alpha", "--erase", "--project", "fam/other"]);
    assert!(ok && said.contains("erased: fam/other/alpha.md") && !said.contains("others"), "{said}");
}

/// Its file was taken in under one name, and it was moved since.
#[test]
fn an_erased_note_leaves_nothing_where_it_had_been() {
    let r = root("moved-away").0;
    std::fs::remove_file(r.0.join("kept.db")).unwrap();
    let _ = (std::fs::remove_file(r.0.join("kept.db-wal")), std::fs::remove_file(r.0.join("kept.db-shm")));
    std::fs::create_dir_all(r.0.join("fam/proj")).unwrap();
    std::fs::write(r.0.join("fam/proj/alpha.md"), "---\nname: alpha\ndescription: d\ntype: project\nstatus: active\n---\n\nThe secret of alpha.\n").unwrap();
    assert!(kept(&r.0, &["import"]).0);
    assert!(kept(&r.0, &["move", "alpha", "fam/other/beta"]).0 && kept(&r.0, &["move", "beta", "third/place/gamma"]).0);
    // What the menu wrote to have it read.
    let reading = kept::paths::reading_copy(&r.0, "fam/other/beta");
    std::fs::create_dir_all(reading.parent().unwrap()).unwrap();
    std::fs::write(&reading, "The secret of alpha.").unwrap();
    let (ok, said) = kept(&r.0, &["delete", "gamma", "--erase"]);
    assert!(ok, "{said}");
    assert_eq!(holding(&r.0, b"The secret of alpha"), Vec::<PathBuf>::new());
    assert!(!reading.exists());
}

/// Two notes had this name one after the other, each with its file.
#[test]
fn an_erase_leaves_the_file_of_another_note_that_passed_by() {
    let r = root("passed-by").0;
    for part in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(r.0.join(format!("kept.db{part}")));
    }
    std::fs::create_dir_all(r.0.join("fam/proj")).unwrap();
    let take_in = |text: &str| {
        std::fs::write(r.0.join("fam/proj/alpha.md"), format!("---\nname: alpha\ndescription: d\ntype: project\nstatus: active\n---\n\n{text}\n")).unwrap();
        kept(&r.0, &["import"])
    };
    assert!(take_in("The first one.").0 && kept(&r.0, &["move", "alpha", "fam/other/beta"]).0);
    // The name is not free for a file: it is said, with where the note is.
    let (ok, said) = take_in("The secret of the second one.");
    assert!(ok && said.contains("fam/proj/alpha.md is left where it is") && said.contains("fam/other/beta.md"), "{said}");
    std::fs::rename(r.0.join("fam/proj/alpha.md"), r.0.join("before-kept-db/fam/proj/alpha.md.1")).unwrap();
    let mut store = Store::open(&r.0).unwrap();
    let second = kept::store::Uuid::now();
    store.append(&[(second, Kind::Move { to: KEY.into() }), (second, put(KEY, "The secret of the second one.").1)], None).unwrap();
    drop(store);
    assert!(kept(&r.0, &["delete", "alpha", "--erase"]).0);
    assert_eq!(holding(&r.0, b"The secret of the second"), Vec::<PathBuf>::new());
    assert!(r.0.join("before-kept-db/fam/proj/alpha.md").exists(), "what the first one came from");
    assert!(kept(&r.0, &["delete", "beta", "--erase"]).0);
    assert_eq!(holding(&r.0, b"The first one"), Vec::<PathBuf>::new());
}

/// The files under a root that hold these bytes.
fn holding(root: &Path, what: &[u8]) -> Vec<PathBuf> {
    let (mut out, mut left) = (Vec::new(), vec![root.to_path_buf()]);
    while let Some(dir) = left.pop() {
        for path in std::fs::read_dir(dir).unwrap().map(|f| f.unwrap().path()) {
            if path.is_dir() {
                left.push(path);
            } else if std::fs::read(&path).is_ok_and(|bytes| bytes.windows(what.len()).any(|w| w == what)) {
                out.push(path);
            }
        }
    }
    out
}
