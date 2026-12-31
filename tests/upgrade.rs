//! Someone has the notes of 0.7 and installs this version: what the first command says, what
//! an import that is cut anywhere leaves, and what becomes of the old files.
mod model;

use kept::store::Store;
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::Instant;

struct Root(PathBuf);

impl Drop for Root {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for file in std::fs::read_dir(from).unwrap().map(|f| f.unwrap().path()) {
        let to = to.join(file.file_name().unwrap());
        if file.is_dir() {
            copy(&file, &to);
        } else {
            std::fs::copy(&file, to).unwrap();
        }
    }
}

/// What 0.7 keeps next to the notes.
const STATE: [&str; 7] = ["vectors.bin", "queries.bin", "feedback.json", "questions.json", "searches.log", "reads.log", "usage.log"];

/// The large public corpus as 0.7 leaves it: its notes, a hot index, and its state.
fn root_of_0_7(name: &str) -> Root {
    let root = std::env::temp_dir().join(format!("kept-up-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    copy(&Path::new(env!("CARGO_MANIFEST_DIR")).join("bench/corpora/large"), &root);
    std::fs::write(root.join("ops/storage/MEMORY.md"), "- [a note](a-note.md): said 0.7\n").unwrap();
    std::fs::create_dir_all(root.join(".kept")).unwrap();
    for file in STATE {
        std::fs::write(root.join(".kept").join(file), if file.ends_with("json") { "{}" } else { "from 0.7\n" }).unwrap();
    }
    std::fs::write(root.join(".kept/feedback.json"), "[]").unwrap();
    Root(root)
}

/// The files under a directory, by their path in it.
fn files(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let (mut out, mut left) = (BTreeMap::new(), vec![dir.to_path_buf()]);
    while let Some(d) = left.pop() {
        for path in std::fs::read_dir(d).unwrap().map(|f| f.unwrap().path()) {
            if path.is_dir() {
                left.push(path);
            } else if path.is_file() {
                out.insert(path.strip_prefix(dir).unwrap().to_path_buf(), std::fs::read(&path).unwrap());
            }
        }
    }
    out
}

fn command(root: &Path, args: &[&str]) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_kept"));
    c.args(args).env("KEPT_ROOT", root).env("HOME", root.join(".kept/home")).env("KEPT_MODEL", root.join(".kept/no-model")).env("KEPT_NO_DAEMON", "1");
    c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    c
}

fn run(root: &Path, args: &[&str], stdin: &str) -> (bool, String) {
    let mut child = command(root, args).spawn().unwrap();
    // A command that refuses at once leaves without reading: what it says is what counts.
    let _ = child.stdin.take().unwrap().write_all(stdin.as_bytes());
    let Output { status, stdout, stderr } = child.wait_with_output().unwrap();
    (status.success(), String::from_utf8_lossy(&[stdout, stderr].concat()).into_owned())
}

/// The notes, wherever they are: where 0.7 had them, or where the import puts them.
fn originals(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let is_note = |p: &Path| p.extension().is_some_and(|x| x == "md") && !p.ends_with("MEMORY.md");
    files(root)
        .into_iter()
        .map(|(p, text)| (p.strip_prefix(kept::paths::ORIGINALS).map(Path::to_path_buf).unwrap_or(p), text))
        .filter(|(p, _)| is_note(p))
        .collect()
}

#[test]
fn the_first_command_says_what_to_run_and_touches_nothing() {
    let r = root_of_0_7("first");
    let before = files(&r.0);
    let note = "how do we roll back a deploy of the driver app";
    let commands: [&[&str]; 14] = [
        &["search", note],
        &["index"],
        &["read", "object-store-buckets-and-layout"],
        &["write", "ops/storage", "new", "--type", "project", "--description", "d"],
        &["append", "object-store-buckets-and-layout"],
        &["edit", "object-store-buckets-and-layout"],
        &["delete", "object-store-buckets-and-layout"],
        &["list"],
        &["check"],
        &["curation"],
        &["since"],
        &["regen"],
        &["learn"],
        &["status"],
    ];
    for args in commands {
        let (ok, said) = run(&r.0, args, "a text");
        assert!(!ok && said.contains("run `kept import`"), "{args:?}: {said}");
    }
    let after = files(&r.0);
    for (path, text) in &before {
        // The one 0.7 also added a line to at each command.
        assert!(path.ends_with("usage.log") || after.get(path) == Some(text), "{} changed", path.display());
    }
    let new: Vec<_> = after.keys().filter(|p| !before.contains_key(*p) && !p.starts_with(".kept")).collect();
    assert!(new.is_empty(), "{new:?}");
}

#[test]
fn the_import_takes_everything_and_leaves_the_old_files_as_they_were() {
    let r = root_of_0_7("import");
    let (before, notes) = (files(&r.0), originals(&r.0));
    assert!(notes.len() > 500);
    // The warm process of 0.7 is still there: it is told to leave.
    let socket = std::os::unix::net::UnixListener::bind(r.0.join(".kept/kept.sock")).unwrap();
    let told = std::thread::spawn(move || {
        let mut said = String::new();
        socket.accept().unwrap().0.read_to_string(&mut said).unwrap();
        said
    });
    let (ok, said) = run(&r.0, &["import"], "");
    assert!(ok && said.contains(&format!("{} note(s) added", notes.len())), "{said}");
    assert_eq!(told.join().unwrap(), "stop\n");

    assert_eq!(originals(&r.0), notes, "byte for byte");
    let after = files(&r.0);
    for (path, text) in before.iter().filter(|(p, _)| p.starts_with(".kept") && !p.ends_with("usage.log")) {
        assert_eq!(after.get(path), Some(text), "{} is left alone", path.display());
    }
    assert!(!String::from_utf8_lossy(&after[Path::new("ops/storage/MEMORY.md")]).contains("(a-note.md)"), "the hot index no longer names files");
    let (ok, said) = run(&r.0, &["search", "rollback of the driver app"], "");
    assert!(ok && said.contains(".md:"), "{said}");
    assert!(run(&r.0, &["import"], "").1.starts_with("0 note(s) added, 0 already there, 0 different"));
}

#[test]
fn an_import_cut_anywhere_loses_nothing_and_the_next_one_finishes_it() {
    let r = root_of_0_7("whole");
    let notes = originals(&r.0);
    let started = Instant::now();
    assert!(run(&r.0, &["import"], "").0);
    let whole = started.elapsed();
    let (mut before, mut between) = (0, 0);
    for step in 0..12u32 {
        let r = root_of_0_7("cut");
        let mut child = command(&r.0, &["import"]).spawn().unwrap();
        std::thread::sleep(whole * step / 10);
        let _ = child.kill();
        child.wait().unwrap();
        // Each note is in one of its two places, as it was.
        assert_eq!(originals(&r.0), notes, "step {step}");
        let left = files(&r.0).keys().filter(|p| !p.starts_with(kept::paths::ORIGINALS) && p.extension().is_some_and(|x| x == "md")).count() - 1;
        match Store::existing(&r.0) {
            Ok(None) => {
                before += 1;
                assert_eq!(left, notes.len(), "step {step}: nothing moves before the database is there");
                assert!(run(&r.0, &["list"], "").1.contains("run `kept import`"));
            }
            store => {
                between += usize::from(left > 0);
                assert_eq!(store.unwrap().unwrap().count(), Ok(notes.len()), "step {step}: a database is there whole or not at all");
            }
        }
        let (ok, said) = run(&r.0, &["import"], "");
        assert!(ok && said.contains("0 different"), "step {step}: {said}");
        assert_eq!((Store::open(&r.0).unwrap().count(), originals(&r.0)), (Ok(notes.len()), notes.clone()), "step {step}");
        assert!(kept::hot::notes_of(&r.0).is_empty(), "step {step}: all of them have moved");
        assert!(!r.0.join("kept.db.new").exists());
    }
    eprintln!("whole in {whole:?}: cut {before} times before the database, {between} while the files moved");
    assert!(before > 0, "it was never cut before the end, this proves nothing");
}

/// From the model of 0.7 to the one of this version, which has vectors of another size, and
/// terms. Killed at every moment, it goes on from where it was, and the notes are found all
/// along.
#[test]
fn a_change_of_model_cut_anywhere_goes_on_and_answers_meanwhile() {
    let (former, new) = (kept::paths::model_dir_of(kept::paths::FORMER_MODEL_REPO), kept::paths::model_dir());
    if !kept::install::has_model(&former) || !new.join(kept::models::QUESTIONS).exists() {
        model::absent("the model of 0.7 and the one of this version");
        return;
    }
    let root = std::env::temp_dir().join(format!("kept-up-model-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    copy(&Path::new(env!("CARGO_MANIFEST_DIR")).join("bench/corpora/small/studio"), &root.join("studio"));
    let root = Root(root);
    let with = |model: &Path, args: &[&str]| {
        let mut c = command(&root.0, args);
        c.env("KEPT_MODEL", model).env("ORT_DYLIB_PATH", kept::runtime::library());
        c
    };
    let search = || String::from_utf8(with(&new, &["search", "how does undo work in the level editor"]).output().unwrap().stdout).unwrap();
    assert!(with(&former, &["import"]).output().unwrap().status.success() && with(&former, &["index"]).output().unwrap().status.success());
    let expected = "studio/tools/level-editor-undo.md";
    assert!(search().contains(expected));

    let store = || Store::open(&root.0).unwrap();
    let vectors = store().models().unwrap()[0].vectors;
    let sizes = || {
        let raw = rusqlite::Connection::open(Store::path(&root.0)).unwrap();
        let wrong = "select count(*) from vectors v join models m on m.id = v.model_id where length(v.v) != m.dim or (m.dim = 384) != (length(v.terms) > 0)";
        raw.query_row(wrong, [], |r| r.get::<_, i64>(0)).unwrap()
    };
    let (mut cuts, mut begun) = (0, 0);
    loop {
        // Slowly, for it to be cut more than once on any machine.
        let mut index = with(&new, &["index"]).env("KEPT_READ_PAUSE", "20").stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(200 * (cuts + 1)));
        if index.try_wait().unwrap().is_some_and(|status| status.success()) {
            break;
        }
        let _ = index.kill();
        index.wait().unwrap();
        cuts += 1;
        let models = store().models().unwrap();
        begun += usize::from(models.len() == 2 && models.iter().all(|m| m.vectors > 0));
        assert!(models.len() == 1 || models.iter().any(|m| m.answers && m.vectors == vectors), "the former one keeps all it had: {models:?}");
        assert_eq!(sizes(), 0, "cut {cuts} times");
        assert!(search().contains(expected), "cut {cuts} times");
        assert!(cuts < 60, "it never ends");
    }
    assert!(begun > 1, "it was not cut in the middle, or this proves nothing");
    let models = store().models().unwrap();
    let raw = rusqlite::Connection::open(Store::path(&root.0)).unwrap();
    let texts = raw.query_row("select count(*) from (select distinct query, hash from texts)", [], |r| r.get::<_, i64>(0)).unwrap() as usize;
    assert_eq!((models.len(), models[0].answers, models[0].vectors, sizes()), (1, true, texts, 0), "{models:?}");
    assert_eq!(models[0].name, new.file_name().unwrap().to_string_lossy());
    assert!(search().contains(expected));
}

/// How many vectors were ever written, those that were replaced or that are gone included.
fn ever_made(root: &Path) -> usize {
    let raw = rusqlite::Connection::open(Store::path(root)).unwrap();
    raw.query_row("select ifnull((select seq from sqlite_sequence where name = 'vectors'), 0)", [], |r| r.get::<_, i64>(0)).unwrap() as usize
}

/// Ten notes and a command that works on them with a model.
fn ten_notes(name: &str) -> (Root, impl Fn(&Path, &[&str]) -> Command) {
    let root = std::env::temp_dir().join(format!("kept-up-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    copy(&Path::new(env!("CARGO_MANIFEST_DIR")).join("bench/corpora/small/studio/tools"), &root.join("studio/tools"));
    let at = root.clone();
    let with = move |model: &Path, args: &[&str]| {
        let mut c = command(&at, args);
        c.env("KEPT_MODEL", model).env("ORT_DYLIB_PATH", kept::runtime::library()).stdout(Stdio::piped()).stderr(Stdio::piped());
        c
    };
    (Root(root), with)
}

fn said(child: std::process::Child) -> (bool, String) {
    let out = child.wait_with_output().unwrap();
    (out.status.success(), String::from_utf8_lossy(&[out.stdout, out.stderr].concat()).into_owned())
}

/// The day of an upgrade: the menu, the servers of the agents, the hook and a command all open
/// the new model within the same second, on a memory that does not know it. None fails, and
/// one of them reads for all.
#[test]
fn six_processes_that_open_a_new_model_together_read_it_once() {
    let (former, new) = (kept::paths::model_dir_of(kept::paths::FORMER_MODEL_REPO), kept::paths::model_dir());
    if !kept::install::has_model(&new) {
        model::absent("the model in use");
        return;
    }
    for before in [None, Some(&former).filter(|former| kept::install::has_model(former) && **former != new)] {
        let (root, with) = ten_notes("together");
        assert!(with(before.unwrap_or(&new), &["import"]).output().unwrap().status.success());
        assert!(before.is_none_or(|former| with(former, &["index"]).output().unwrap().status.success()));
        let made = ever_made(&root.0);

        // Nobody writes until they have all seen that the model is not there.
        let door = rusqlite::Connection::open(Store::path(&root.0)).unwrap();
        door.execute_batch("begin immediate").unwrap();
        const ASK: [&str; 2] = ["search", "how does undo work in the level editor"];
        let all: Vec<_> = (0..6)
            .map(|n| match n % 3 {
                0 => with(&new, &["index"]).spawn().unwrap(),
                // One that does the work itself, and one that has the warm process do it.
                1 => with(&new, &ASK).env("KEPT_NO_DAEMON", "1").spawn().unwrap(),
                _ => with(&new, &ASK).env_remove("KEPT_NO_DAEMON").env("KEPT_IDLE", "5").spawn().unwrap(),
            })
            .collect();
        std::thread::sleep(std::time::Duration::from_secs(3));
        door.execute_batch("commit").unwrap();
        drop(door);
        for (n, child) in all.into_iter().enumerate() {
            let (ok, said) = said(child);
            assert!(ok && (n % 3 == 0 || said.contains("studio/tools/level-editor-undo.md")), "{n}: {said}");
        }
        assert!(with(&new, &["index"]).output().unwrap().status.success());
        let _ = with(&new, &["stop"]).output();
        let models = Store::open(&root.0).unwrap().models().unwrap();
        assert_eq!((models.len(), models[0].answers, models[0].name.as_str()), (1, true, new.file_name().unwrap().to_str().unwrap()), "{models:?}");
        assert_eq!(ever_made(&root.0) - made, models[0].vectors, "no text was read twice");
    }
}

#[test]
fn an_index_follows_the_one_that_reads_and_takes_over_when_it_dies() {
    let new = kept::paths::model_dir();
    if !kept::install::has_model(&new) {
        model::absent("the model in use");
        return;
    }
    let (root, with) = ten_notes("follows");
    assert!(with(&new, &["import"]).output().unwrap().status.success());
    // Slow enough to be there until it is killed.
    let mut first = with(&new, &["index"]).env("KEPT_READ_PAUSE", "1000").spawn().unwrap();
    let started = Instant::now();
    while ever_made(&root.0) == 0 {
        assert!(started.elapsed().as_secs() < 120, "it never reads");
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let mut second = with(&new, &["index"]).spawn().unwrap();
    let mut heard = String::new();
    std::io::BufRead::read_line(&mut std::io::BufReader::new(second.stderr.take().unwrap()), &mut heard).unwrap();
    assert!(heard.contains("another process is reading the notes"), "{heard}");
    // A search neither reads nor waits for the end.
    let (ok, found) = said(with(&new, &["search", "how does undo work in the level editor"]).env("KEPT_NO_DAEMON", "1").spawn().unwrap());
    assert!(ok && found.contains("studio/tools/") && found.contains("still being indexed"), "{found}");
    assert!(first.try_wait().unwrap().is_none() && second.try_wait().unwrap().is_none());
    first.kill().unwrap();
    first.wait().unwrap();
    let (ok, told) = said(second);
    let vectors = Store::open(&root.0).unwrap().models().unwrap()[0].vectors;
    assert!(ok && !told.contains(" 0 embedded"), "{told}");
    assert_eq!(ever_made(&root.0), vectors, "what the first one had written was not read again");
}
