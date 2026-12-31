//! Dated copies of the database, in `backups/`, and how one is put back.
//!
//! What holds, and is tested:
//!
//! - The first write of a day is followed by a copy. SQLite makes it, from one moment of the
//!   memory, under another name; it takes its own once `quick_check` and the number of
//!   events are right. An interrupted copy never has the name of one.
//! - A copy that fails never fails the write. It is said once a day.
//! - Just before it, the searches and the reads of more than ninety days go, and the models
//!   nobody has used for a month.
//! - The last `COPIES` stay. Only files with exactly the name of a copy are deleted.
//! - After an erase there is one copy, made since: the text is in none.
//! - A restore first copies what it replaces, then changes the content of the database and
//!   not its file, in one transaction. Whoever has it open waits, then reads and writes the
//!   restored memory: a write that was acknowledged is in that copy or in the memory. Those
//!   who keep the notes in memory see it in `Store::changed_since`, notes that are gone
//!   included. A copy that is not sound changes nothing.
//!
//! - A database that is damaged cannot be copied first. It is set aside next to the new one,
//!   as it is, under a dated name.
//! - A restored memory goes on as another device. The one before has written events that are
//!   no longer there: their numbers would be given again, and a version from before the
//!   restore would pass for one of after, to an editor today, to another machine once they
//!   exchange their events.

use super::{schema, sql, Store, Uuid, DRAFT, FILE, NEWER};
use crate::hot::ymd;
use rusqlite::{Connection, OpenFlags, Transaction, TransactionBehavior};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

/// How many copies stay.
pub const COPIES: usize = 14;

const DIR: &str = "backups";
/// Holds the day and the reason of a copy that failed.
const FAILED: &str = "backup-failed";

/// What a copy holds.
pub struct Sound {
    pub events: usize,
    pub notes: usize,
}

pub struct Restored {
    pub notes: usize,
    /// The copy of what was replaced, none when there was no database, or no sound one.
    pub saved: Option<String>,
    /// Where a damaged database was set aside, next to the new one.
    pub aside: Option<String>,
}

fn today() -> String {
    ymd(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs())
}

fn place(root: &Path, when: &str) -> PathBuf {
    root.join(DIR).join(format!("kept-{when}.db"))
}

/// The day and the rank of a copy, from `YYYY-MM-DD`, or `YYYY-MM-DD-2` and so on for those
/// a restore made on a day that had one.
fn parse(when: &str) -> Option<(&str, u32)> {
    let (day, rank) = when.split_at_checked(10)?;
    let number = |range: std::ops::Range<usize>| day.get(range).filter(|n| n.bytes().all(|b| b.is_ascii_digit()))?.parse::<u32>().ok();
    let dashes = day.as_bytes()[4] == b'-' && day.as_bytes()[7] == b'-';
    let day = (dashes && number(0..4).is_some() && (1..=12).contains(&number(5..7)?) && (1..=31).contains(&number(8..10)?)).then_some(day)?;
    if rank.is_empty() {
        return Some((day, 1));
    }
    let rank: u32 = rank.strip_prefix('-')?.parse().ok()?;
    (rank > 1 && when == format!("{day}-{rank}")).then_some((day, rank))
}

/// The copies, the oldest first, by the word `restore` takes.
pub fn copies(root: &Path) -> Result<Vec<String>, String> {
    let dir = root.join(DIR);
    let failed = |e: std::io::Error| format!("{}: {e}", dir.display());
    let mut out = Vec::new();
    match std::fs::read_dir(&dir) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(failed(e)),
        Ok(listing) => {
            for file in listing {
                let name = file.map_err(failed)?.file_name();
                let when = name.to_str().and_then(|n| n.strip_prefix("kept-")?.strip_suffix(".db"));
                out.extend(when.filter(|when| parse(when).is_some()).map(str::to_string));
            }
        }
    }
    out.sort_by(|a, b| parse(a).cmp(&parse(b)));
    Ok(out)
}

/// What a copy holds, or why it cannot be put back.
pub fn sound(root: &Path, when: &str) -> Result<Sound, String> {
    check(&place(root, when))
}

fn check(path: &Path) -> Result<Sound, String> {
    let damaged = |e: rusqlite::Error| format!("damaged: {e}");
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(damaged)?;
    let version = schema::version(&conn).map_err(damaged)?;
    if version > schema::STEPS.len() {
        return Err(NEWER.into());
    }
    let verdict: String = conn.query_row("pragma quick_check(1)", [], |r| r.get(0)).map_err(damaged)?;
    if version == 0 || verdict != "ok" {
        return Err(format!("damaged: {}", if version == 0 { "not a database of kept" } else { &verdict }));
    }
    let count = "select (select count(*) from events), (select count(*) from notes where status != 'deleted')";
    conn.query_row(count, [], |r| Ok(Sound { events: r.get(0)?, notes: r.get(1)? })).map_err(damaged)
}

/// Copies the database under this name, over the copy that has it.
fn make(store: &Store, when: &str) -> Result<(), String> {
    let dir = store.root().join(DIR);
    let draft = dir.join(DRAFT);
    // What an interrupted copy left. SQLite would take its journal for the one of the new file.
    let tidy = || [DRAFT.to_string(), format!("{DRAFT}-journal")].iter().for_each(|left| drop(std::fs::remove_file(dir.join(left))));
    tidy();
    copy_to(store, &dir, &draft)
        .and_then(|_| std::fs::rename(&draft, place(store.root(), when)).map_err(|e| format!("{}: {e}", draft.display())))
        .inspect_err(|_| tidy())
}

fn copy_to(store: &Store, dir: &Path, draft: &Path) -> Result<(), String> {
    let failed = |e: std::io::Error| format!("{}: {e}", draft.display());
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir).map_err(failed)?;
    // SQLite writes into an empty file and leaves it its mode.
    let file = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(draft).map_err(failed)?;
    let before = store.events()?;
    {
        // One sync at the end instead of one at each step: a third of the time. Read only, so
        // that this setting can never apply to the database itself.
        let reader = Connection::open_with_flags(&store.path, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(sql)?;
        reader.busy_timeout(super::PATIENCE).map_err(sql)?;
        reader.execute_batch("pragma synchronous = off").map_err(sql)?;
        reader.execute("vacuum into ?1", [draft.to_str().ok_or("the path of the memory is not UTF-8")?]).map_err(sql)?;
    }
    file.sync_all().map_err(failed)?;
    let events = check(draft)?.events;
    if !(before..=store.events()?).contains(&events) {
        return Err(format!("the copy holds {events} events, the memory {before}"));
    }
    Ok(())
}

/// Makes the copy of the day after a write, if there is none. 30 ms for five hundred notes,
/// once a day: not worth another process.
pub(super) fn daily(store: &Store) {
    if place(store.root(), &today()).exists() {
        return;
    }
    // Someone else is at it, or is restoring: the next write will see.
    if let Ok(Some(_alone)) = Store::try_lock(store.root()) {
        copy_of_the_day(store);
    }
}

/// The same for who holds the lock.
pub(crate) fn copy_of_the_day(store: &Store) {
    let (root, today) = (store.root(), today());
    if place(root, &today).exists() || failed_today(root).is_some() {
        return;
    }
    let failed = crate::paths::state_dir(root).join(FAILED);
    // First, so that the copy does not hold what nobody will look at.
    let old = Transaction::new_unchecked(&store.conn, TransactionBehavior::Immediate).map_err(sql);
    let forgotten = old.and_then(|tx| store.forget_old_usage().and_then(|_| store.forget_models()).and_then(|_| tx.commit().map_err(sql)));
    match forgotten.and_then(|_| make(store, &today)).and_then(|_| prune(root)) {
        Ok(()) => {
            let _ = std::fs::remove_file(failed);
        }
        Err(e) => {
            let _ = std::fs::write(failed, format!("{today}\t{e}"));
            eprintln!("kept: no copy of the memory was made today: {e}");
        }
    }
}

/// Why there is no copy of today, when one was tried.
pub fn failed_today(root: &Path) -> Option<String> {
    let said = std::fs::read_to_string(crate::paths::state_dir(root).join(FAILED)).ok()?;
    said.split_once('\t').filter(|(day, _)| *day == today()).map(|(_, why)| why.to_string())
}

fn prune(root: &Path) -> Result<(), String> {
    let copies = copies(root)?;
    remove(root, &copies[..copies.len().saturating_sub(COPIES)])
}

fn remove(root: &Path, copies: &[String]) -> Result<(), String> {
    copies.iter().map(|when| place(root, when)).try_for_each(|path| std::fs::remove_file(&path).map_err(|e| format!("{}: {e}", path.display())))
}

/// Leaves one copy, made now. For a text that was erased: no older copy may hold it, nor what
/// an interrupted copy, import or restore left.
pub(crate) fn renew(store: &Store) -> Result<(), String> {
    let _alone = Store::lock(store.root())?;
    Store::discard(store.root());
    let mut older = copies(store.root())?;
    let today = today();
    make(store, &today)?;
    older.retain(|when| *when != today);
    remove(store.root(), &older)
}

/// Puts a copy back in place of the memory, which is copied first.
pub fn restore(root: &Path, when: &str) -> Result<Restored, String> {
    let _alone = Store::lock(root)?;
    let copy = place(root, when);
    if parse(when).is_none() || !copy.exists() {
        return Err(format!("nothing was changed, there is no copy `{when}`: `kept restore` lists them"));
    }
    Store::discard(root);
    let draft = root.join(DRAFT);
    let outcome = check(&copy).and_then(|_| std::fs::copy(&copy, &draft).map_err(|e| format!("{}: {e}", draft.display()))).and_then(|_| put_back(root));
    Store::discard(root);
    outcome.map_err(|e| format!("nothing was changed, {when}: {e}"))
}

fn put_back(root: &Path) -> Result<Restored, String> {
    // Opening it brings a copy of an older version level.
    let draft = Store::drafted(root)?;
    let notes = draft.all()?.len();
    draft.close()?;
    let damaged = match Store::existing(root).and_then(|store| store.map(|store| replace(&store)).transpose()) {
        Ok(Some(saved)) => return Ok(Restored { notes, saved: Some(saved), aside: None }),
        Ok(None) => false,
        // Only what is wrong with the file itself: a full disk, or a version of kept to come,
        // is no reason to put a memory away.
        Err(e) => match check(&Store::path(root)) {
            Err(why) if why != NEWER => true,
            _ => return Err(e),
        },
    };
    // Everything that writes comes before the damaged one moves: a full disk leaves it where it
    // is. After that only names change.
    let draft = Store::drafted(root)?;
    go_on_as_another(&draft)?;
    draft.conn.execute_batch("pragma journal_mode = wal").map_err(sql)?;
    draft.close()?;
    let aside = damaged.then(|| {
        let day = today();
        let names = std::iter::once(format!("{DAMAGED}{day}.db")).chain((2..).map(|n| format!("{DAMAGED}{day}-{n}.db")));
        names.into_iter().find(|name| !root.join(name).exists()).expect("a free name")
    });
    if let Some(aside) = &aside {
        rename(root, FILE, aside)?;
    }
    Store::publish(root).inspect_err(|_| aside.iter().for_each(|aside| drop(rename(root, aside, FILE))))?;
    Ok(Restored { notes, saved: None, aside })
}

/// How the name of a database that was set aside begins.
const DAMAGED: &str = "kept-damaged-";

/// The damaged databases that were set aside. What is erased later may still be in them.
pub fn damaged(root: &Path) -> Vec<String> {
    let names = std::fs::read_dir(root).into_iter().flatten().flatten().map(|f| f.file_name().to_string_lossy().into_owned());
    let mut found: Vec<String> = names.filter(|name| name.starts_with(DAMAGED)).collect();
    found.sort();
    found
}

/// Gives the database and its journal another name, all of them or none.
fn rename(root: &Path, from: &str, to: &str) -> Result<(), String> {
    const PARTS: [&str; 3] = ["-wal", "-shm", ""];
    let named = |name: &str, part: &str| root.join(format!("{name}{part}"));
    for (n, part) in PARTS.iter().enumerate() {
        match std::fs::rename(named(from, part), named(to, part)) {
            Err(e) if part.is_empty() || e.kind() != std::io::ErrorKind::NotFound => {
                for moved in &PARTS[..n] {
                    let _ = std::fs::rename(named(to, moved), named(from, moved));
                }
                return Err(format!("{}: {e}", named(from, part).display()));
            }
            _ => {}
        }
    }
    Ok(())
}

/// Gives the memory a new device: the next events are its own.
fn go_on_as_another(store: &Store) -> Result<(), String> {
    store.run("insert into main.devices (uuid) values (?1)", [Uuid::now()])?;
    store.run("update main.meta set v = last_insert_rowid() where k = 'device'", []).map(|_| ())
}

/// Replaces the content of the database by the one of the draft, and says under which name
/// what was there is copied.
fn replace(store: &Store) -> Result<String, String> {
    let root = store.root();
    let run = |statement: &str| store.conn.execute_batch(statement).map_err(sql);
    store.conn.execute("attach ?1 as saved", [root.join(DRAFT).to_str().ok_or("the path of the memory is not UTF-8")?]).map_err(sql)?;
    let tx = Transaction::new_unchecked(&store.conn, TransactionBehavior::Immediate).map_err(sql)?;
    // Under the lock of the writers: nothing is written between this copy and the end.
    let day = today();
    let ranks = std::iter::once(day.clone()).chain((2..).map(|n| format!("{day}-{n}")));
    let saved = ranks.into_iter().find(|when| !place(root, when).exists()).expect("a free name");
    make(store, &saved)?;

    let rev: u64 = store.one(
        "select max(cast(v as int)) + 1 from (select v from main.meta where k = 'rev' union all select v from saved.meta where k = 'rev')",
        [],
        |r| r.get(0),
    )?;
    // The notes that the copy does not have come back as deleted ones: who had read them
    // before learns it from `changed_since`.
    run("create temp table gone as select n.uuid, n.name, n.slug, p.family, p.name as project from main.notes n join main.projects p on p.id = n.project_id
         where n.uuid not in (select uuid from saved.notes)")?;
    // Everything is emptied before anything comes back: a row that goes takes with it those
    // that point to it. The vectors stay, they belong to texts and not to notes.
    run("pragma defer_foreign_keys = on")?;
    let tables: Vec<String> = store.rows(
        "select name from saved.sqlite_master where type = 'table' and name not in ('models', 'vectors') and name not like 'sqlite_%'",
        [],
        |r| r.get(0),
    )?;
    for table in &tables {
        run(&format!("delete from main.{table}"))?;
    }
    for table in &tables {
        run(&format!("insert into main.{table} select * from saved.{table}"))?;
    }
    run("insert or ignore into main.projects (family, name) select family, project from gone")?;
    run("insert into main.notes (uuid, project_id, name, asked, slug, status, description, body, created_at, changed_at, conflict, rev, extra)
         select g.uuid, p.id, g.name, g.name, g.slug, 'deleted', '', '', 0, 0, 0, 0, '{}' from gone g join main.projects p on p.family = g.family and p.name = g.project")?;
    run("drop table gone")?;
    // Every row is of a new revision, for the same reason.
    store.run("update main.notes set rev = ?1", [rev])?;
    store.run("update main.meta set v = ?1 where k = 'rev'", [rev])?;
    go_on_as_another(store)?;
    tx.commit().map_err(sql)?;
    // The content is in place: what follows only tidies up.
    let _ = run("detach saved");
    let _ = store.one("pragma wal_checkpoint(truncate)", [], |_| Ok(()));
    Ok(saved)
}
