//! Where the notes live: one SQLite file behind an event log.
//!
//! A note is its UUID. Its place, its text and its status are attributes, and what is around
//! it are rows that point to it: passages, questions, links, see `schema`. Every write adds
//! events, and brings the tables made from them level in the same transaction. `events` is
//! the truth. All the SQL of kept is here.
//!
//! What holds, and is tested unless said otherwise:
//!
//! - A write that returned `Ok` survives a `kill -9`. It survives a power cut too, which no
//!   test shows: that rests on SQLite, and on `fullfsync` for macOS.
//! - `append` writes everything it was given or nothing: a full disk or a crash in the
//!   middle leaves the previous state.
//! - Several processes read and write at once. A reader never waits. A writer waits for the
//!   others ten seconds at most, then says so and has written nothing.
//! - A write never cancels silently one that its author had not seen, see `fold`. Two notes
//!   that ask for one name both stay, and which one has it is the same on every machine.
//! - What comes from a text or from a name follows it in the same transaction: no passage,
//!   link or name is ever of another version than the note.
//! - An erased text is in none of the tables, nor in the journal.
//! - A file of a newer version, of another program, or that is no database is refused and
//!   not touched. One of an older version is brought level when it is opened, or left as it
//!   was, see `schema`. A process that stays open stops writing once a newer version has
//!   changed the tables.
//! - A new database appears under its name complete, or not at all.
//! - The first write of a day leaves a dated copy, and a copy can be put back while others
//!   have the memory open, see `backup`.
//! - The database and its copies are for their owner only (mode 600).
//!
//! What does not: a note is not encrypted, and `kept.db` copied by hand while a process is
//! writing is not a copy.

pub mod backup;
pub mod event;
pub mod fold;
pub mod models;
mod schema;
pub mod usage;

use crate::check::{link_key, wiki_links};
use crate::chunking::{self, context, pieces, split, Chunk, Sizes};
use crate::note::Note;
pub use event::Uuid;
use event::{Content, Event, Kind, Seen, Status};
use rusqlite::{params, Connection, ErrorCode, OpenFlags, Row, Transaction, TransactionBehavior};
use std::collections::{BTreeSet, HashMap};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

pub struct Store {
    conn: Connection,
    path: PathBuf,
    file: FileId,
}

/// Device and inode: what stays the same when a file is written to, and changes when
/// another one takes its place.
type FileId = (u64, u64);

/// A note as it stands, all its events taken into account.
#[derive(Debug, Clone)]
pub struct Entry {
    pub id: Uuid,
    /// Where it is: `family/project/name`. It can change, `id` does not.
    pub key: String,
    /// The place it was moved to, when another note has that name.
    pub asked: Option<String>,
    pub note: Note,
    pub status: Status,
    /// Two machines wrote to it or moved it apart, and nobody has settled it.
    pub conflict: bool,
    /// Grows with every write to the note.
    pub rev: u64,
}

/// What a note is found by: a stretch of its body, in bytes. `Entry::text` gives the text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Passage {
    /// `text_hash` of the text.
    pub hash: u128,
    pub start: usize,
    pub stop: usize,
    /// The hashes its questions are filed under, see `schema`.
    pub asked: Vec<u128>,
    /// The questions generated for it.
    pub questions: Vec<String>,
    /// Its short pieces, see `chunking::Sizes`.
    pub pieces: Vec<Piece>,
}

/// A stretch of a passage, that is embedded too.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Piece {
    pub hash: u128,
    pub start: usize,
    pub stop: usize,
}

impl Entry {
    /// A passage as it is embedded and searched for words: the name and the description of
    /// the note first.
    pub fn text(&self, passage: &Passage) -> String {
        opening(&self.note) + self.note.body().get(passage.start..passage.stop).unwrap_or_default()
    }
}

/// A write to a note.
#[derive(Debug, Clone)]
pub struct Change {
    /// Seconds since the epoch.
    pub at: u64,
    pub key: String,
    pub kind: Kind,
    /// The note had no text before.
    pub first: bool,
}

const FILE: &str = "kept.db";
const DRAFT: &str = "kept.db.new";
const RESTORE: &str = "`kept restore` puts a copy back, and sets this file aside";

/// How long a writer waits for the others.
const PATIENCE: std::time::Duration = std::time::Duration::from_secs(10);

const NEWER: &str = "was written by a newer version of kept: update this one";

fn sql(e: rusqlite::Error) -> String {
    match e.sqlite_error_code() {
        Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked) => format!("{FILE}: another process is still writing, nothing was written: try again"),
        Some(ErrorCode::DiskFull) => format!("{FILE}: the disk is full, nothing was written"),
        _ => format!("{FILE}: {e}"),
    }
}

fn file_id(path: &Path) -> Result<FileId, String> {
    let file = std::fs::metadata(path).map_err(|e| format!("{} is no longer there ({e}): put it back, or `kept restore` a copy", path.display()))?;
    Ok((file.dev(), file.ino()))
}

impl Store {
    pub fn path(root: &Path) -> PathBuf {
        root.join(FILE)
    }

    /// Opens the database of a root, created if there is none.
    pub fn open(root: &Path) -> Result<Store, String> {
        if let Some(store) = Self::existing(root)? {
            return Ok(store);
        }
        let _alone = Self::lock(root)?;
        if !Self::path(root).exists() {
            Self::draft(root)?.close()?;
            Self::publish(root)?;
        }
        Self::at(&Self::path(root))
    }

    pub fn existing(root: &Path) -> Result<Option<Store>, String> {
        let path = Self::path(root);
        path.try_exists().map_err(|e| format!("{}: {e}", path.display()))?.then(|| Self::at(&path)).transpose()
    }

    /// Held by the one that creates, copies or restores the database, until it is dropped.
    pub(crate) fn lock(root: &Path) -> Result<std::fs::File, String> {
        Self::lock_file(root).and_then(|f| f.lock().map(|_| f)).map_err(|e| format!("lock of {}: {e}", root.display()))
    }

    /// The same, nothing when somebody else holds it.
    fn try_lock(root: &Path) -> std::io::Result<Option<std::fs::File>> {
        Self::lock_file(root).map(|f| f.try_lock().is_ok().then_some(f))
    }

    fn lock_file(root: &Path) -> std::io::Result<std::fs::File> {
        let state = crate::paths::state_dir(root);
        crate::paths::own_dir(&state).and_then(|_| std::fs::File::create(state.join("db.lock")))
    }

    /// A new database under another name. The others see a complete file or none: SQLite
    /// does not protect the first moments of one, when its journal is being set up.
    pub(crate) fn draft(root: &Path) -> Result<Store, String> {
        if !backup::copies(root)?.is_empty() {
            return Err(format!("{FILE} is gone, and copies of it are there: `kept restore` lists them"));
        }
        Self::discard(root);
        // For its owner only, and SQLite gives its journal the same mode.
        let draft = root.join(DRAFT);
        std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&draft).map_err(|e| format!("{}: {e}", draft.display()))?;
        let mut conn = Connection::open(&draft).map_err(sql)?;
        conn.execute_batch("pragma journal_mode = wal").map_err(sql)?;
        schema::migrate(&mut conn, &schema::STEPS).map_err(sql)?;
        conn.execute("insert into devices (uuid) values (?1)", [Uuid::now()]).map_err(sql)?;
        conn.execute("insert into meta values ('device', last_insert_rowid())", []).map_err(sql)?;
        drop(conn);
        Self::drafted(root)
    }

    /// Removes a draft, the one of an interrupted process for instance.
    pub(crate) fn discard(root: &Path) {
        for left in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(root.join(format!("{DRAFT}{left}")));
        }
    }

    pub(crate) fn drafted(root: &Path) -> Result<Store, String> {
        Self::at(&root.join(DRAFT))
    }

    /// Gives the draft, closed, its name.
    pub(crate) fn publish(root: &Path) -> Result<(), String> {
        let (draft, path) = (root.join(DRAFT), Self::path(root));
        let journal = |of: &str| root.join(format!("{of}-wal"));
        if journal(DRAFT).exists() {
            return Err(format!("{} could not be written whole", draft.display()));
        }
        // SQLite would replay it over the new file.
        if journal(FILE).exists() {
            return Err(format!("{} is there without its database: put the database back, or move this file away", journal(FILE).display()));
        }
        std::fs::rename(&draft, &path).map_err(|e| format!("{}: {e}", path.display()))
    }

    fn at(path: &Path) -> Result<Store, String> {
        let said = |e: rusqlite::Error| format!("{}: {e}", path.display());
        // Before it is opened: one that takes its place in between is then seen as another.
        let file = file_id(path)?;
        let mut conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE).map_err(said)?;
        conn.busy_timeout(PATIENCE).map_err(said)?;
        // Before anything that writes: a file this version does not know stays as it is.
        let version = schema::version(&conn).map_err(|e| match e.sqlite_error_code() {
            Some(ErrorCode::NotADatabase) => format!("{} is not a database: {RESTORE}", path.display()),
            _ => said(e),
        })?;
        if version == 0 {
            return Err(format!("{} is a database, but not one of kept: {RESTORE}", path.display()));
        }
        if version > schema::STEPS.len() {
            return Err(format!("{} {NEWER}", path.display()));
        }
        // `fullfsync`: without it, macOS keeps an acknowledged write in the cache of the disk.
        conn.execute_batch("pragma synchronous = full; pragma fullfsync = 1; pragma secure_delete = on; pragma foreign_keys = on;").map_err(said)?;
        if version < schema::STEPS.len() {
            schema::migrate(&mut conn, &schema::STEPS).map_err(said)?;
        }
        // Room for all the statements below, each prepared once.
        conn.set_prepared_statement_cache_capacity(64);
        Ok(Store { conn, path: path.to_path_buf(), file })
    }

    pub fn root(&self) -> &Path {
        self.path.parent().unwrap_or(Path::new(""))
    }

    /// Closes the file, and says so when something could not be written to it.
    pub(crate) fn close(self) -> Result<(), String> {
        self.conn.close().map_err(|(_, e)| sql(e))
    }

    /// Whether this connection still reads the database of its root. One that was removed or
    /// replaced, by a backup for instance, stays readable by whoever has it open: a process
    /// that lives long has to ask. An error when there is none in its place.
    pub fn is_current(&self) -> Result<bool, String> {
        Ok(file_id(&self.path)? == self.file)
    }

    /// The last event known from each device: the version a reader starts from.
    pub fn seen(&self) -> Result<Seen, String> {
        // From each device to its last event, by the index: not through all of them.
        self.rows("select uuid, (select max(seq) from events where device_id = devices.id) as last from devices where last is not null", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
    }

    /// Writes to notes, all of them or none. `seen` is the version the author started from;
    /// without it, each write knows everything that came before, the previous ones included.
    pub fn append(&mut self, writes: &[(Uuid, Kind)], seen: Option<&Seen>) -> Result<(), String> {
        self.transaction(|store| store.write(writes, seen))?;
        if writes.iter().any(|(_, kind)| *kind == Kind::Erase) {
            // The journal still holds what the tables no longer do.
            if self.one("pragma wal_checkpoint(truncate)", [], |r| r.get::<_, i64>(0))? != 0 {
                return Err(format!("{FILE}: erased, but its journal still holds the text, another process is reading: run it again"));
            }
        }
        Ok(())
    }

    /// What `f` writes is kept if it succeeds, and nothing of it otherwise. The first of a day
    /// to write to the notes also leaves a copy.
    pub(crate) fn transaction<T>(&mut self, f: impl FnOnce(&Store) -> Result<T, String>) -> Result<T, String> {
        // A database put back by hand: what is written to the old file would be lost.
        if !self.is_current()? {
            return Err(format!("{FILE} was replaced since this process opened it, nothing was written: start it again"));
        }
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate).map_err(sql)?;
        if self.one("pragma user_version", [], |r| r.get::<_, usize>(0))? > schema::STEPS.len() {
            return Err(format!("{FILE} {NEWER}"));
        }
        let before = self.rev()?;
        let out = f(self)?;
        let written = self.rev()? != before;
        tx.commit().map_err(sql)?;
        if written && self.path.ends_with(FILE) {
            backup::daily(self);
        }
        Ok(out)
    }

    fn rev(&self) -> Result<u64, String> {
        self.one("select cast(v as int) from meta where k = 'rev'", [], |r| r.get(0))
    }

    /// How many events the log holds.
    fn events(&self) -> Result<usize, String> {
        self.one("select count(*) from events", [], |r| r.get(0))
    }

    /// When the last event was, in seconds since the epoch.
    pub fn last_change(&self) -> Result<Option<u64>, String> {
        self.rows("select at from events order by hlc desc, device_id desc, seq desc limit 1", [], |r| r.get(0)).map(|at: Vec<u64>| at.first().copied())
    }

    /// `append`, inside a transaction already open.
    pub(crate) fn write(&self, writes: &[(Uuid, Kind)], seen: Option<&Seen>) -> Result<(), String> {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
        // Not kept from the opening: a restore may have brought another one.
        let (device_id, device): (i64, Uuid) =
            self.one("select id, uuid from devices where id = (select cast(v as int) from meta where k = 'device')", [], |r| Ok((r.get(0)?, r.get(1)?)))?;
        let mut known = self.seen()?;
        let last: u64 = self.one("select ifnull(max(hlc), 0) from events", [], |r| r.get(0))?;
        let mut hlc = last.max((now.as_millis() as u64) << 16);
        let last: Vec<Vec<u8>> = self.rows("select chain from events where device_id = ?1 order by seq desc limit 1", [device_id], |r| r.get(0))?;
        let mut chain = last.concat();
        let rev = self.next_rev()?;
        for (note, kind) in writes {
            let uuid = Uuid::now();
            chain.extend(uuid.0.to_be_bytes());
            chain = fnv(&chain).to_be_bytes().to_vec();
            hlc += 1;
            let seq = known.get(&device).unwrap_or(&0) + 1;
            let json = serde_json::to_value(kind).map_err(|e| e.to_string())?;
            let from = serde_json::to_string(seen.unwrap_or(&known)).map_err(|e| e.to_string())?;
            self.run(
                "insert into events (device_id, seq, uuid, chain, hlc, at, note, kind, payload, seen) values (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![device_id, seq, uuid, chain, hlc, now.as_secs(), note, json["kind"].as_str(), json["payload"].to_string(), from],
            )?;
            known.insert(device, seq);
        }
        let mut after = After::default();
        for note in writes.iter().map(|(note, _)| *note).collect::<BTreeSet<_>>() {
            self.refold(note, rev, &mut after)?;
        }
        for project in std::mem::take(&mut after.projects) {
            self.give_names(project, rev, &mut after)?;
        }
        for note in &after.notes {
            self.derive(*note)?;
        }
        for slug in &after.slugs {
            self.point_links("slug = ?1", slug)?;
        }
        for (note, kind) in writes {
            match kind {
                // Once a day at most, whatever the number of times it is said.
                Kind::Learn { query } => self.run(
                    "insert into feedback select id, ?2, ?3, 'explicit', 1, ?4 from notes where uuid = ?1 on conflict (note_id, query) do update
                     set source = 'explicit', count = count + (last_day < excluded.last_day), last_day = max(last_day, excluded.last_day)",
                    params![note, query, text_hash(query).to_be_bytes(), now.as_secs() / 86_400],
                )?,
                Kind::Questions { hash, items } => {
                    self.run("delete from questions where passage = ?1", [hash.to_be_bytes()])?;
                    for (n, text) in items.iter().enumerate() {
                        self.run("insert into questions values (?1, ?2, ?3, ?4)", params![hash.to_be_bytes(), n, text, text_hash(text).to_be_bytes()])?;
                    }
                    0
                }
                _ => 0,
            };
        }
        if after.erased {
            self.sweep()?;
        }
        Ok(())
    }

    fn next_rev(&self) -> Result<u64, String> {
        self.one("update meta set v = v + 1 where k = 'rev' returning cast(v as int)", [], |r| r.get(0))
    }

    /// Makes the row of a note again from its events, and says in `after` what follows from it.
    fn refold(&self, note: Uuid, rev: u64, after: &mut After) -> Result<(), String> {
        let events = self.history(note)?;
        let state = fold::fold(&events);
        let id = self.row_of(note)?;
        for event in state.erased.iter().map(|&i| &events[i]) {
            if let Kind::Questions { hash, .. } = &event.kind {
                self.run("delete from questions where passage = ?1", [hash.to_be_bytes()])?;
            }
            self.run("update events set payload = '' where uuid = ?1 and note = ?2 and hlc = ?3", params![event.uuid, note, event.hlc])?;
            self.forget_usage(id)?;
            after.erased = true;
        }
        let (was_in, had_asked, name, slug, title, was_live): (i64, String, String, String, Option<String>, bool) =
            self.one("select project_id, asked, name, slug, title_slug, status != 'deleted' from notes where id = ?1", [id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?))
            })?;

        // A note that was erased keeps an empty row: those who hold the notes in memory only
        // look at what changed, and have to learn that it is gone.
        let status = if state.note.is_some() { state.status } else { Status::Deleted };
        let live = status != Status::Deleted;
        let content = state.note.unwrap_or_default();
        let place = state.place.unwrap_or_else(|| note.to_string());
        let (family, project, asked) = parts(&place);
        self.run("insert or ignore into projects (family, name) values (?1, ?2)", [family, project])?;
        let project: i64 = self.one("select id from projects where family = ?1 and name = ?2", [family, project], |r| r.get(0))?;
        let new_title = content.extra.get("name").map(|name| link_key(name));
        let stays = (was_in, had_asked.as_str(), &title, was_live) == (project, asked, &new_title, live);
        // Until `give_names`, its own identity, which no other note has.
        let own = note.to_string();
        let name = if stays { name.as_str() } else { [asked, &own][usize::from(live)] };
        let by = match status {
            Status::Archived { by: Some(by) } => Some(self.row_of(by)?),
            _ => None,
        };
        let word = match status {
            Status::Active => "active",
            Status::Archived { .. } => "archived",
            Status::Deleted => "deleted",
        };
        let writes = || events.iter().filter(|e| !matches!(e.kind, Kind::Learn { .. } | Kind::Questions { .. })).map(|e| e.at);
        self.run(
            "update notes set project_id = ?2, name = ?3, asked = ?4, slug = ?5, title_slug = ?6, type = ?7, status = ?8, description = ?9, body = ?10,
                    verified = ?11, source = ?12, depends_on = ?13, replaced_by = ?14, created_at = ?15, changed_at = ?16, conflict = ?17, rev = ?18, extra = ?19
             where id = ?1",
            params![
                id,
                project,
                name,
                asked,
                if stays { slug.clone() } else { link_key(asked) },
                new_title,
                Some(&content.kind).filter(|kind| !kind.is_empty()),
                word,
                content.description,
                content.body,
                content.verified,
                content.source,
                content.depends_on,
                by,
                writes().min().unwrap_or(0),
                writes().max().unwrap_or(0),
                state.conflict,
                rev,
                serde_json::to_string(&content.extra).map_err(|e| e.to_string())?
            ],
        )?;
        self.run("delete from asks where note_id = ?1", [id])?;
        for (n, text) in content.asks.iter().enumerate().filter(|_| live) {
            self.run("insert into asks values (?1, ?2, ?3, ?4)", params![id, n, text, text_hash(text).to_be_bytes()])?;
        }
        after.notes.insert(id);
        if !stays {
            after.projects.extend([was_in, project]);
            after.slugs.extend([Some(slug), title, new_title].into_iter().flatten());
        }
        Ok(())
    }

    /// The row of a note, made empty if it has none yet: events may name a note before it
    /// has arrived.
    fn row_of(&self, note: Uuid) -> Result<i64, String> {
        self.run("insert or ignore into projects (family, name) values ('', '')", [])?;
        self.run(
            "insert or ignore into notes (uuid, project_id, name, asked, slug, status, description, body, created_at, changed_at, conflict, rev, extra)
             values (?1, (select id from projects where family = '' and name = ''), ?2, ?2, '', 'deleted', '', '', 0, 0, 0, 0, '{}')",
            params![note, note.to_string()],
        )?;
        self.one("select id from notes where uuid = ?1", [note], |r| r.get(0))
    }

    /// Gives the notes of a project their names, see `fold::names`.
    fn give_names(&self, project: i64, rev: u64, after: &mut After) -> Result<(), String> {
        type Row = (i64, Uuid, String, String, String);
        let notes: Vec<Row> = self.rows("select id, uuid, asked, name, slug from notes where project_id = ?1 and status != 'deleted'", [project], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })?;
        let given = fold::names(&notes.iter().map(|(_, note, asked, ..)| (*note, asked.as_str())).collect::<Vec<_>>());
        let changed: Vec<(&Row, String)> = notes.iter().zip(given).filter(|((.., name, _), given)| name != given).collect();
        // First out of the way of one another: two notes may exchange their names.
        for ((id, note, ..), _) in &changed {
            self.run("update notes set name = ?2 where id = ?1", params![id, note.to_string()])?;
        }
        for ((id, .., slug), given) in changed {
            let now = link_key(&given);
            self.run("update notes set name = ?2, slug = ?3, rev = ?4 where id = ?1", params![id, given, now, rev])?;
            after.notes.insert(*id);
            after.slugs.extend([slug.clone(), now]);
        }
        Ok(())
    }

    /// Makes again what comes from the text of a note and from its name.
    fn derive(&self, id: i64) -> Result<(), String> {
        self.run("delete from links where from_id = ?1", [id])?;
        let Some(entry) = self.cut(id, self.sizes()?)? else { return Ok(()) };
        for (n, target) in wiki_links(entry.note.body()).into_iter().enumerate() {
            self.run("insert into links (from_id, ordinal, target, slug) values (?1, ?2, ?3, ?4)", params![id, n, target, link_key(target)])?;
        }
        self.point_links("from_id = ?1", id)
    }

    /// Cuts a note in passages, and returns it unless it is deleted.
    fn cut(&self, id: i64, sizes: Sizes) -> Result<Option<Entry>, String> {
        self.run("delete from passages where note_id = ?1", [id])?;
        let Some(entry) = self.entries("n.id = ?1 and n.status != 'deleted'", [id])?.pop() else { return Ok(None) };
        let opening = opening(&entry.note);
        let put = |short: bool, ordinal: usize, start: usize, text: &str, asked: &[u128]| {
            let hash = text_hash(&(opening.clone() + text));
            let [asked, links] = [asked.first().or(Some(&hash)), asked.get(1)].map(|hash| hash.map(|hash| hash.to_be_bytes()));
            self.run(
                "insert into passages values (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![id, short, ordinal, start, start + text.len(), hash.to_be_bytes(), asked, links],
            )
        };
        let mut shorts = 0;
        for (chunk, asked) in cut_with_questions(&opening, entry.note.body(), sizes) {
            put(false, chunk.ordinal, chunk.start, &chunk.text, &asked)?;
            for piece in pieces(&chunk.text, sizes) {
                put(true, shorts, chunk.start + piece.start, &piece.text, &[])?;
                shorts += 1;
            }
        }
        Ok(Some(entry))
    }

    /// Says to which note some links lead: the one of that name in the project they are written
    /// in, else the only one of that name.
    fn point_links(&self, which: &str, of: impl rusqlite::ToSql) -> Result<(), String> {
        let update = format!(
            "update links set to_id = (
                 select case when max(home) then max(case when home then id end) when count(*) = 1 then max(id) end
                 from (select n.id, n.project_id = (select project_id from notes where id = links.from_id) as home
                       from notes n where (n.slug = links.slug or n.title_slug = links.slug) and n.status != 'deleted'))
             where {which}"
        );
        self.run(&update, [of]).map(|_| ())
    }

    /// Cuts the notes in passages of about these sizes, if they are not already: every note is
    /// then to be read again.
    fn cut_all(&self, sizes: Sizes) -> Result<(), String> {
        if self.sizes()? == sizes {
            return Ok(());
        }
        self.run("update meta set v = ?1 where k = 'budget'", [sizes.long])?;
        self.run("update meta set v = ?1 where k = 'short'", [sizes.short.unwrap_or(0)])?;
        for id in self.rows::<i64, Vec<_>>("select id from notes", [], |r| r.get(0))? {
            self.cut(id, sizes)?;
        }
        self.run("update notes set rev = ?1", [self.next_rev()?]).map(|_| ())
    }

    /// The same, for who is not in a transaction.
    pub fn cut_for(&mut self, sizes: impl Into<Sizes>) -> Result<(), String> {
        let sizes = sizes.into();
        self.transaction(|store| store.cut_all(sizes))
    }

    /// The note that is at this place, `family/project/name`.
    pub fn get(&self, key: &str) -> Result<Option<Entry>, String> {
        let (family, project, name) = parts(key);
        Ok(self.entries("p.family = ?1 and p.name = ?2 and n.name = ?3 and n.status != 'deleted'", [family, project, name])?.pop())
    }

    /// A note by its identity, deleted or not.
    pub fn note(&self, note: Uuid) -> Result<Option<Entry>, String> {
        Ok(self.entries("n.uuid = ?1", [note])?.pop())
    }

    /// Whether a note was ever at this place, even if it is deleted or somewhere else now.
    pub(crate) fn had(&self, key: &str) -> Result<bool, String> {
        let (family, project, name) = parts(key);
        self.one(
            "select exists (select 1 from notes n join projects p on p.id = n.project_id where n.slug = ?1 and n.asked = ?2 and p.family = ?3 and p.name = ?4)
                 or exists (select 1 from events where kind = 'move' and nullif(payload, '') ->> '$.to' = ?5)",
            [&link_key(name), name, family, project, key],
            |r| r.get(0),
        )
    }

    /// The note that was once at this place, where another note may come, and is elsewhere now.
    pub(crate) fn moved_from(&self, key: &str) -> Result<Option<String>, String> {
        let query = "select p.family, p.name, n.name from events e join notes n on n.uuid = e.note join projects p on p.id = n.project_id
             where e.kind = 'move' and nullif(e.payload, '') ->> '$.to' = ?1 and n.status != 'deleted' order by e.hlc desc limit 1";
        let found: Vec<String> = self.rows(query, [key], |r| Ok(crate::store::key(r.get(0)?, r.get(1)?, r.get(2)?)))?;
        Ok(found.into_iter().next())
    }

    /// The notes that were ever at this place, those that were erased aside.
    pub(crate) fn ever_at(&self, key: &str) -> Result<Vec<Uuid>, String> {
        self.rows("select distinct note from events where kind = 'move' and nullif(payload, '') ->> '$.to' = ?1", [key], |r| r.get(0))
    }

    /// The places a note was ever at, `family/project/name`.
    pub(crate) fn places(&self, note: Uuid) -> Result<BTreeSet<String>, String> {
        self.rows("select nullif(payload, '') ->> '$.to' from events where note = ?1 and kind = 'move' and payload != ''", [note], |r| r.get(0))
    }

    /// The notes that were at this place when they were deleted. Not those that had only passed
    /// by it, which have another name, nor those that were erased: only their moves are left.
    pub(crate) fn deleted_at(&self, key: &str) -> Result<Vec<Uuid>, String> {
        let (family, project, name) = parts(key);
        self.rows(
            "select n.uuid from notes n join projects p on p.id = n.project_id
             where n.slug = ?1 and n.name = ?2 and p.family = ?3 and p.name = ?4 and n.status = 'deleted'
               and exists (select 1 from events o where o.note = n.uuid and o.payload != '' and o.kind not in ('move', 'erase'))",
            [&link_key(name), name, family, project],
            |r| r.get(0),
        )
    }

    /// The single note of this name, which is the one of its place or its `name` field, under
    /// `project` if given. Two homonyms are an error to raise, not one to guess.
    pub fn find(&self, name: &str, project: Option<&str>) -> Result<Entry, String> {
        let note = self.single("n.status != 'deleted'", name, project)?;
        note.map_or(Ok(None), |note| self.note(note))?.ok_or_else(|| format!("not found: {name}"))
    }

    /// The same, or the last one deleted when no other has the name.
    pub fn find_deleted(&self, name: &str, project: Option<&str>) -> Result<Entry, String> {
        for among in ["n.status != 'deleted'", "n.status = 'deleted'"] {
            if let Some(note) = self.single(among, name, project)? {
                return self.note(note)?.ok_or_else(|| format!("not found: {name}"));
            }
        }
        Err(format!("not found: {name}"))
    }

    fn single(&self, among: &str, name: &str, project: Option<&str>) -> Result<Option<Uuid>, String> {
        let query = format!(
            "select n.uuid, p.family, p.name, n.name from notes n join projects p on p.id = n.project_id
             where (n.slug = ?1 or n.title_slug = ?1) and {among} order by n.rev desc"
        );
        let mut found: Vec<(Uuid, String)> = self.rows(&query, [link_key(name)], |r| Ok((r.get(0)?, key(r.get(1)?, r.get(2)?, r.get(3)?))))?;
        let under = project.map(|p| format!("{}/", p.trim_end_matches('/'))).unwrap_or_default();
        found.retain(|(_, key)| key.starts_with(&under));
        let paths: BTreeSet<String> = found.iter().map(|(_, key)| format!("{key}.md")).collect();
        if paths.len() > 1 {
            return Err(format!("several notes are named {name}: {}; add --project", paths.into_iter().collect::<Vec<_>>().join(", ")));
        }
        Ok(found.first().map(|(note, _)| *note))
    }

    /// The notes that link to this one, or say that it replaced them, by place.
    pub fn citing(&self, note: Uuid) -> Result<Vec<Entry>, String> {
        self.entries(
            "n.id in (select from_id from links where to_id = (select id from notes where uuid = ?1)
                      union select id from notes where replaced_by = (select id from notes where uuid = ?1))
             and n.uuid != ?1 and n.status != 'deleted' order by p.family, p.name, n.name",
            [note],
        )
    }

    /// A note and the version it is, read at the same moment: whoever rewrites it says with
    /// `append` which one that was.
    pub fn at_revision(&self, note: Uuid) -> Result<Option<(Entry, Seen)>, String> {
        let _snapshot = Transaction::new_unchecked(&self.conn, TransactionBehavior::Deferred).map_err(sql)?;
        let seen = self.seen()?;
        Ok(self.note(note)?.map(|entry| (entry, seen)))
    }

    /// The version a `revision` stands for, if this memory has known it.
    pub fn seen_at(&self, revision: &str) -> Result<Seen, String> {
        let part = |part: &str| part.split_once(':').and_then(|(device, seq)| Some((device.parse().ok()?, seq.parse().ok()?)));
        let seen: Option<Seen> = revision.split(',').map(part).collect();
        match seen {
            Some(seen) if self.has_seen(&seen)? => Ok(seen),
            _ => Err(format!("`{revision}` is not a revision of this memory: `kept read <name> --rev` gives it")),
        }
    }

    /// Whether every event of this version is there. After a restore, some are not.
    pub fn has_seen(&self, seen: &Seen) -> Result<bool, String> {
        let known = self.seen()?;
        Ok(seen.iter().all(|(device, seq)| known.get(device).is_some_and(|last| last >= seq)))
    }

    /// Every note, archived ones included, by place.
    pub fn all(&self) -> Result<Vec<Entry>, String> {
        self.entries("n.status != 'deleted' order by p.family, p.name, n.name", [])
    }

    /// How many notes `all` would give, without reading them.
    pub fn count(&self) -> Result<usize, String> {
        self.one("select count(*) from notes where status != 'deleted'", [], |r| r.get(0))
    }

    /// The notes written since a revision, the oldest write first, those deleted since included.
    /// One that was moved is at another place than before: it is told by its `id`.
    pub fn changed_since(&self, rev: u64) -> Result<Vec<Entry>, String> {
        self.entries("n.rev > ?1 order by n.rev, p.family, p.name, n.name", [rev])
    }

    /// The same notes, each with its passages in their order, all as they were at one moment.
    pub fn passages_since(&self, rev: u64) -> Result<Vec<(Entry, Vec<Passage>)>, String> {
        let _one_view = self.conn.unchecked_transaction().map_err(sql)?;
        // `cross join`: from the few notes that changed to their passages. SQLite would rather
        // walk through every passage, to have them in order.
        type Cut = (Uuid, bool, Passage);
        let rows: Vec<Cut> = self.rows(
            "select n.uuid, s.short, s.hash, s.start, s.stop, s.asked, s.links,
                    (select json_group_array(text order by passage = s.links, ordinal) from questions where passage in (s.asked, s.links))
             from notes n cross join passages s on s.note_id = n.id where n.rev > ?1 order by s.note_id, s.short, s.ordinal",
            [rev],
            |r| {
                let asked = std::iter::once(r.get(5)?).chain(r.get::<_, Option<_>>(6)?).map(u128::from_be_bytes).collect();
                let (hash, questions) = (u128::from_be_bytes(r.get(2)?), json(&r.get::<_, String>(7)?)?);
                Ok((r.get(0)?, r.get(1)?, Passage { hash, start: r.get(3)?, stop: r.get(4)?, asked, questions, pieces: Vec::new() }))
            },
        )?;
        let mut cuts: HashMap<Uuid, Vec<Passage>> = HashMap::new();
        for (note, short, cut) in rows {
            let passages = cuts.entry(note).or_default();
            if !short {
                passages.push(cut);
            } else if let Some(whole) = passages.iter_mut().rev().find(|p| p.start <= cut.start) {
                whole.pieces.push(Piece { hash: cut.hash, start: cut.start, stop: cut.stop });
            }
        }
        Ok(self.changed_since(rev)?.into_iter().map(|e| (cuts.remove(&e.id).unwrap_or_default(), e)).map(|(p, e)| (e, p)).collect())
    }

    fn entries(&self, which: &str, of: impl rusqlite::Params) -> Result<Vec<Entry>, String> {
        let query = format!(
            "select n.uuid, p.family, p.name as project, n.name, n.asked, n.type, n.status, n.description, n.body, n.verified, n.source, n.depends_on,
                    n.extra, n.conflict, n.rev, r.uuid as successor, r.name as successor_name,
                    (select json_group_array(text order by ordinal) from asks where note_id = n.id) as asks
             from notes n join projects p on p.id = n.project_id left join notes r on r.id = n.replaced_by where {which}"
        );
        self.rows(&query, of, |r| {
            let status = match r.get::<_, String>("status")?.as_str() {
                "archived" => Status::Archived { by: r.get("successor")? },
                "deleted" => Status::Deleted,
                _ => Status::Active,
            };
            let content = Content {
                description: r.get("description")?,
                kind: r.get::<_, Option<String>>("type")?.unwrap_or_default(),
                body: r.get("body")?,
                verified: r.get("verified")?,
                source: r.get("source")?,
                depends_on: r.get("depends_on")?,
                asks: json(&r.get::<_, String>("asks")?)?,
                extra: json(&r.get::<_, String>("extra")?)?,
            };
            let (family, project, name): (String, String, String) = (r.get("family")?, r.get("project")?, r.get("name")?);
            let asked = Some(r.get("asked")?).filter(|asked| *asked != name).map(|asked| key(family.clone(), project.clone(), asked));
            Ok(Entry {
                id: r.get("uuid")?,
                note: content.note(&name, &status, r.get::<_, Option<String>>("successor_name")?.as_deref()),
                key: key(family, project, name),
                status,
                conflict: r.get("conflict")?,
                asked,
                rev: r.get("rev")?,
            })
        })
    }

    /// Changes when another process has written.
    pub fn data_version(&self) -> Result<i64, String> {
        self.one("pragma data_version", [], |r| r.get(0))
    }

    /// What was written from a time on, in seconds since the epoch, the import left out.
    pub fn changes_since(&self, at: u64) -> Result<Vec<Change>, String> {
        // The clock is never behind the time of its event, so the index on it bounds the read.
        self.changes("e.hlc >= ?1 and e.at >= ?2", params![at.saturating_mul(1000 << 16).min(i64::MAX as u64), at])
    }

    /// What was written to one note, the import left out.
    pub fn changes_of(&self, note: Uuid) -> Result<Vec<Change>, String> {
        self.changes("e.note = ?1", [note])
    }

    /// The writes among the events: a confirmation or generated questions are not, nor what
    /// was imported, nor the place a note is created at.
    fn changes(&self, which: &str, of: impl rusqlite::Params) -> Result<Vec<Change>, String> {
        let query = format!(
            "select e.at, e.kind, e.payload, p.family, p.name as project, n.name,
                    not exists (select 1 from events b where b.note = e.note and b.kind = 'put' and b.payload != ''
                                and (b.hlc, b.device_id, b.seq) < (e.hlc, e.device_id, e.seq)) as first
             from events e join notes n on n.uuid = e.note join projects p on p.id = n.project_id
             where {which} and e.payload != '' and e.kind not in ('learn', 'questions') and not (e.kind = 'move' and first)
               and e.id > (select cast(v as int) from meta where k = 'imported')
             order by e.hlc, e.device_id, e.seq"
        );
        self.rows(&query, of, |r| {
            Ok(Change { at: r.get("at")?, key: key(r.get("family")?, r.get("project")?, r.get("name")?), kind: kind_of(r)?, first: r.get("first")? })
        })
    }

    /// The places of the notes two machines disagree about, those that lost their name to
    /// another one included.
    pub fn conflicts(&self) -> Result<Vec<String>, String> {
        self.rows(
            "select p.family, p.name, n.name from notes n join projects p on p.id = n.project_id
             where (n.conflict or n.name != n.asked) and n.status != 'deleted' order by 1, 2, 3",
            [],
            |r| Ok(key(r.get(0)?, r.get(1)?, r.get(2)?)),
        )
    }

    /// Says that everything written so far was imported, which is not writing.
    pub fn mark_imported(&self) -> Result<(), String> {
        self.run("update meta set v = (select ifnull(max(id), 0) from events) where k = 'imported'", []).map(|_| ())
    }

    /// What happened to a note, in the order of the clocks, without what was erased.
    pub fn history(&self, note: Uuid) -> Result<Vec<Event>, String> {
        self.rows(
            "select d.uuid as device, e.* from events e join devices d on d.id = e.device_id where e.note = ?1 and e.payload != '' order by e.hlc, e.device_id, e.seq",
            [note],
            |r| {
                Ok(Event {
                    device: r.get("device")?,
                    seq: r.get("seq")?,
                    uuid: r.get("uuid")?,
                    hlc: r.get("hlc")?,
                    at: r.get("at")?,
                    note,
                    kind: kind_of(r)?,
                    seen: json(&r.get::<_, String>("seen")?)?,
                })
            },
        )
    }

    /// The questions generated for each passage, by the hash of the passage.
    pub fn questions(&self) -> Result<HashMap<u128, Vec<String>>, String> {
        let mut out = HashMap::<u128, Vec<String>>::new();
        let rows: Vec<(u128, String)> =
            self.rows("select passage, text from questions order by passage, ordinal", [], |r| Ok((u128::from_be_bytes(r.get(0)?), r.get(1)?)))?;
        for (passage, text) in rows {
            out.entry(passage).or_default().push(text);
        }
        Ok(out)
    }

    /// How the notes are cut.
    pub fn sizes(&self) -> Result<Sizes, String> {
        let of = "select (select cast(v as int) from meta where k = 'budget'), (select cast(v as int) from meta where k = 'short')";
        self.one(of, [], |r| Ok(Sizes { long: r.get(0)?, short: Some(r.get(1)?).filter(|size| *size > 0) }))
    }

    /// The size of the passages, see `chunking::budget_for`.
    pub fn budget(&self) -> Result<usize, String> {
        self.sizes().map(|sizes| sizes.long)
    }

    /// Returns how many rows it wrote.
    fn run(&self, statement: &str, with: impl rusqlite::Params) -> Result<usize, String> {
        self.conn.prepare_cached(statement).and_then(|mut s| s.execute(with)).map_err(sql)
    }

    fn one<T>(&self, query: &str, of: impl rusqlite::Params, read: impl FnOnce(&Row) -> rusqlite::Result<T>) -> Result<T, String> {
        self.conn.prepare_cached(query).and_then(|mut s| s.query_row(of, read)).map_err(sql)
    }

    fn rows<T, C: FromIterator<T>>(&self, query: &str, of: impl rusqlite::Params, read: impl FnMut(&Row) -> rusqlite::Result<T>) -> Result<C, String> {
        self.conn.prepare_cached(query).and_then(|mut s| s.query_map(of, read)?.collect()).map_err(sql)
    }
}

fn kind_of(r: &Row) -> rusqlite::Result<Kind> {
    json(&format!("{{\"kind\":\"{}\",\"payload\":{}}}", r.get::<_, String>("kind")?, r.get::<_, String>("payload")?))
}

/// What a write has to look at again once the notes are in place.
#[derive(Default)]
struct After {
    /// Where a name was taken or left.
    projects: BTreeSet<i64>,
    /// The names that lead to another note than before.
    slugs: BTreeSet<String>,
    /// The notes whose text or name changed.
    notes: BTreeSet<i64>,
    erased: bool,
}

/// A place cut in family, project and name. One that is less deep has empty parts, one that
/// is deeper a project of several.
fn parts(place: &str) -> (&str, &str, &str) {
    let (above, name) = place.rsplit_once('/').unwrap_or(("", place));
    let (family, project) = above.split_once('/').unwrap_or((above, ""));
    (family, project, name)
}

/// The reverse of `parts`.
fn key(family: String, project: String, name: String) -> String {
    [family, project, name].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join("/")
}

/// What precedes each passage of a note where it is embedded.
fn opening(note: &Note) -> String {
    let of = |key| note.field(key).unwrap_or_default();
    context(of("name"), of("description"))
}

/// The passages of a note, each with the hashes its questions are filed under: those of the
/// texts it is made of, however the model has them joined.
pub(crate) fn cut_with_questions(opening: &str, body: &str, sizes: Sizes) -> Vec<(Chunk, Vec<u128>)> {
    let apart = split(body, sizes.long);
    let asked = |chunk: &Chunk| {
        let within = apart.iter().filter(|part| (chunk.start..chunk.start + chunk.text.len()).contains(&part.start));
        within.map(|part| text_hash(&(opening.to_string() + &part.text))).collect()
    };
    chunking::passages(body, sizes).into_iter().map(|chunk| (asked(&chunk), chunk)).map(|(asked, chunk)| (chunk, asked)).collect()
}

/// The texts a note is found by, in the order of its passages.
pub(crate) fn passages(note: &Note, budget: usize) -> impl Iterator<Item = String> + '_ {
    split(note.body(), budget).into_iter().map(move |chunk| opening(note) + &chunk.text)
}

fn json<T: serde::de::DeserializeOwned>(text: &str) -> rusqlite::Result<T> {
    serde_json::from_str(text).map_err(|e| rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e)))
}

/// The hash of a text, the same on every machine and in every version: FNV-1a, 128 bits.
pub fn text_hash(text: &str) -> u128 {
    fnv(text.as_bytes())
}

pub(crate) fn fnv(bytes: &[u8]) -> u128 {
    bytes.iter().fold(0x6c62272e07bb014262b821756295c58d, |h, &b| (h ^ u128::from(b)).wrapping_mul(0x0000000001000000000000000000013b))
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "fam/proj/alpha";
    const NOTE: Uuid = Uuid(1);

    fn store(name: &str) -> (PathBuf, Store) {
        let root = std::env::temp_dir().join(format!("kept-unit-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mut store = Store::open(&root).unwrap();
        let content = Content { body: "start, see [[beta]]".into(), asks: vec!["why?".into()], ..Content::default() };
        store.append(&[(NOTE, Kind::Move { to: KEY.into() }), (NOTE, Kind::Put(content))], None).unwrap();
        (root, store)
    }

    fn append(text: &str) -> [(Uuid, Kind); 1] {
        [(NOTE, Kind::Append { text: text.into(), verified: "2026-01-01".into() })]
    }

    /// The statements a connection holds prepared, which are all those it has run.
    fn prepared(conn: &Connection) -> Vec<String> {
        let mut out = Vec::new();
        unsafe {
            let mut statement = std::ptr::null_mut();
            loop {
                statement = rusqlite::ffi::sqlite3_next_stmt(conn.handle(), statement);
                if statement.is_null() {
                    return out;
                }
                out.push(std::ffi::CStr::from_ptr(rusqlite::ffi::sqlite3_sql(statement)).to_string_lossy().into_owned());
            }
        }
    }

    #[test]
    fn no_statement_looks_for_its_rows_in_a_whole_table() {
        let (root, mut store) = store("plans");
        let of = |kind| [(NOTE, kind)];
        store.append(&of(Kind::Learn { query: "q".into() }), None).unwrap();
        store.append(&of(Kind::Questions { hash: 1, items: Vec::new() }), None).unwrap();
        store.put_feedback(NOTE, &store.feedback().unwrap()[0]).unwrap();
        store.put_searches(&[(1, "q".into(), vec![NOTE])]).unwrap();
        store.put_read(2, NOTE).unwrap();
        store.learn_from_reads().unwrap();
        store.last_read(5).unwrap();
        let named = |name: &str, dir: &str| models::Identity { name: name.into(), weights: "w".into(), before: "b".into(), dim: 1, dir: dir.into() };
        let model = store.model(&named("m", "")).unwrap();
        assert_eq!((store.model(&named("m", "elsewhere")), store.model(&named("m", "elsewhere"))), (Ok(model), Ok(model)));
        store.put_vectors(model, &[((false, 1), (1.0, vec![1]), Default::default())]).unwrap();
        store.answer_with(model, 450).unwrap();
        assert_eq!((store.answering().unwrap().unwrap().0, store.models().unwrap().len(), store.embedded(model).unwrap().len()), (model, 1, 1));
        store.vectors_after(model, 0, |_| {}).unwrap();
        store.sweep_vectors(model).unwrap();
        store.forget_models().and_then(|_| store.forget_old_usage()).unwrap();
        store.forget("q").unwrap();
        store.cut_for(9).unwrap();
        store.passages_since(0).unwrap();
        store.append(&of(Kind::Erase), None).unwrap();
        store.find_deleted("alpha", None).unwrap();
        store.had(KEY).unwrap();
        store.citing(NOTE).unwrap();
        store.count().unwrap();
        store.all().unwrap();
        store.changed_since(0).unwrap();
        store.questions().unwrap();
        store.changes_since(0).unwrap();
        store.changes_of(NOTE).unwrap();
        store.conflicts().unwrap();
        store.last_change().unwrap();
        store.mark_imported().unwrap();

        let statements = prepared(&store.conn);
        assert!(statements.len() > 20, "{statements:#?}");
        for statement in statements.iter().filter(|s| !s.starts_with("pragma")) {
            let mut explain = store.conn.prepare(&format!("explain query plan {statement}")).unwrap();
            let steps: Vec<String> = explain.raw_query().mapped(|r| r.get("detail")).map(Result::unwrap).collect();
            // `all` and `count` are about all the notes, `sweep` about all the vectors. An erase
            // reads three months of searches, to find those that showed the note.
            let whole =
                !statement.contains("where") || statement.contains("where status != 'deleted'") || statement.contains("where n.status != 'deleted' order by");
            for step in &steps {
                let read = step.strip_prefix("SCAN ").unwrap_or_default();
                // There are a few devices, and a few models. The index of the notes in conflict holds no other, so
                // it is read from end to end, and what a subquery gives is already small.
                let few = ["CONSTANT", "devices", "models", "vectors", "searches", "json_each", "(subquery"];
                let bounded = statement.contains("limit 200") && (read == "r" || read.contains("reads_at"));
                let small = bounded || read.contains("notes_conflict") || few.iter().any(|t| read.starts_with(t));
                assert!(whole || read.is_empty() || small, "{statement}\n{steps:#?}");
                assert!(!statement.contains("from events") || !step.contains("TEMP B-TREE"), "{statement}\n{steps:#?}");
            }
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_writer_that_waited_too_long_says_so_and_has_written_nothing() {
        let (root, mut store) = store("busy");
        store.conn.busy_timeout(std::time::Duration::from_millis(50)).unwrap();
        let other = Connection::open(Store::path(&root)).unwrap();
        other.execute_batch("begin immediate").unwrap();
        assert!(store.append(&append("too late"), None).unwrap_err().contains("another process"));
        assert_eq!(store.get(KEY).unwrap().unwrap().note.body(), "start, see [[beta]]", "reading does not wait");
        other.execute_batch("rollback").unwrap();
        store.append(&append("then"), None).unwrap();
        assert_eq!(store.get(KEY).unwrap().unwrap().note.body(), "start, see [[beta]]\n\nthen");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_process_that_stayed_open_does_not_write_to_newer_tables() {
        let (root, mut store) = store("overtaken");
        Connection::open(Store::path(&root)).unwrap().execute_batch("pragma user_version = 99").unwrap();
        assert!(store.append(&append("from before"), None).unwrap_err().contains("newer version of kept"));
        assert_eq!(store.get(KEY).unwrap().unwrap().note.body(), "start, see [[beta]]");
        std::fs::remove_dir_all(root).unwrap();
    }
}
