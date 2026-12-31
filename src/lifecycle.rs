//! The life of a fact: write, complete, verify, replace, link, edit, delete. These
//! operations keep the rules without the caller having to know them.
//!
//! Each one looks at the notes and writes to them in one transaction: what it found is
//! still true when it writes, and it writes everything or nothing. `name` is what
//! `Store::find` takes, and `today` a date as `YYYY-MM-DD`.

use crate::check::{link_key, wiki_links, TYPES};
use crate::note::Note;
use crate::store::event::{questions, Content, Field, Kind, Seen, Status};
use crate::store::{Entry, Store, Uuid};

pub struct NewNote<'a> {
    /// `family/project`.
    pub project: &'a str,
    pub name: &'a str,
    pub kind: &'a str,
    pub description: &'a str,
    /// Questions about its subject, separated by ` | `: see `Note::asks`.
    pub asks: Option<&'a str>,
    pub depends_on: Option<&'a str>,
    pub source: Option<&'a str>,
    pub body: &'a str,
}

impl NewNote<'_> {
    fn key(&self) -> String {
        format!("{}/{}", self.project, self.name)
    }
}

/// Refuses what looks like a secret: better never written than erased an hour later.
pub fn refuse_secrets(text: &str) -> Result<(), String> {
    let hits = crate::secrets::scan_text("(input)", text);
    if hits.is_empty() {
        Ok(())
    } else {
        Err(format!("this contains what looks like a secret ({}): remove it first", hits.iter().map(|h| h.kind).collect::<Vec<_>>().join(", ")))
    }
}

/// A header value holds on one line.
fn one_line(text: &str) -> String {
    text.lines().map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>().join(" ")
}

/// Whether a note can stand there: the names follow the convention.
fn check_place(project: &str, name: &str) -> Result<(), String> {
    let kebab = |name: &str| name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    if name.is_empty() || !kebab(name) || name.starts_with('-') || name.ends_with('-') || name.contains("--") {
        return Err("name outside the convention: lowercase ASCII, digits and dashes only".into());
    }
    // The project is also a directory, the one of its hot index.
    let parts: Vec<&str> = project.split('/').collect();
    if parts.len() != 2 || parts.iter().any(|part| part.trim().is_empty() || part.starts_with('.')) {
        return Err("project must be `family/project`".into());
    }
    Ok(())
}

/// Whether this note can be written: its names, its type, its content, and its place.
pub fn check_new(store: &Store, n: &NewNote) -> Result<(), String> {
    if !TYPES.contains(&n.kind) {
        return Err(format!("invalid type `{}`, expected one of {TYPES:?}", n.kind));
    }
    check_place(n.project, n.name)?;
    if n.description.trim().is_empty() {
        return Err("a note needs a description: it is what the search shows".into());
    }
    if n.body.trim().is_empty() {
        return Err("a note needs a body".into());
    }
    let header = [Some(n.description), n.asks, n.depends_on, n.source];
    refuse_secrets(&format!("{}\n{}", header.into_iter().flatten().collect::<Vec<_>>().join("\n"), n.body))?;
    if store.get(&n.key())?.is_some() {
        let (key, name) = (n.key(), n.name);
        return Err(format!("{key}.md already exists: `kept append {name}` to complete it, `kept supersede {name} <new>` to replace it"));
    }
    Ok(())
}

/// The writes that make a new note.
fn put(store: &Store, n: &NewNote, today: &str) -> Result<(Uuid, Vec<(Uuid, Kind)>), String> {
    check_new(store, n)?;
    let content = Content {
        description: one_line(n.description),
        kind: n.kind.to_string(),
        body: format!("{}\n", n.body.trim_start_matches('\n').trim_end()),
        verified: Some(today.to_string()),
        depends_on: n.depends_on.map(one_line),
        source: n.source.map(one_line),
        asks: n.asks.map(|asks| questions(&one_line(asks))).unwrap_or_default(),
        ..Content::default()
    };
    let id = Uuid::now();
    Ok((id, vec![(id, Kind::Move { to: n.key() }), (id, Kind::Put(content))]))
}

/// Writes a new note and returns its place, as the operations below. One that had this name
/// and was deleted stays what it was.
pub fn create(store: &mut Store, n: &NewNote, today: &str) -> Result<String, String> {
    store.transaction(|store| store.write(&put(store, n, today)?.1, None))?;
    Ok(n.key())
}

/// Finds a note and writes to it what `what` says.
fn change(store: &mut Store, name: &str, project: Option<&str>, what: Kind) -> Result<String, String> {
    store.transaction(|store| {
        let entry = store.find(name, project)?;
        store.write(&[(entry.id, what)], None)?;
        Ok(entry.key)
    })
}

/// Adds a paragraph at the end, which also verifies the note.
pub fn append(store: &mut Store, name: &str, project: Option<&str>, text: &str, today: &str) -> Result<String, String> {
    refuse_secrets(text)?;
    change(store, name, project, Kind::Append { text: text.trim().to_string(), verified: today.to_string() })
}

pub fn verify(store: &mut Store, name: &str, project: Option<&str>, today: &str) -> Result<String, String> {
    change(store, name, project, Kind::Set { field: Field::Verified, value: today.to_string() })
}

/// The questions somebody who forgot the note would ask, as they are stored.
fn asked(given: &[impl AsRef<str>]) -> Result<String, String> {
    let given: Vec<String> = given.iter().map(|q| one_line(q.as_ref())).filter(|q| !q.is_empty()).collect();
    if given.is_empty() {
        return Err("no question given".into());
    }
    let value = given.join(" | ");
    refuse_secrets(&value).map(|_| value)
}

/// Sets the questions of a note, in place of those it had.
pub fn ask(store: &mut Store, name: &str, project: Option<&str>, given: &[&str]) -> Result<String, String> {
    let value = asked(given)?;
    change(store, name, project, Kind::Set { field: Field::Asks, value })
}

/// How many notes `ask_all` gave questions to, had some already, or are not there.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Asked {
    pub set: usize,
    pub skipped: usize,
    pub unknown: Vec<String>,
}

/// Gives questions to the notes that have none, all of them or none. `given` holds the place
/// of each note, with or without `.md`, and its questions.
pub fn ask_all(store: &mut Store, given: &[(String, Vec<String>)]) -> Result<Asked, String> {
    store.transaction(|store| {
        let (mut out, mut writes) = (Asked::default(), std::collections::BTreeMap::new());
        for (path, questions) in given {
            let value = asked(questions).map_err(|e| format!("{path}: {e}"))?;
            match store.get(path.strip_suffix(".md").unwrap_or(path))? {
                None => out.unknown.push(path.clone()),
                Some(entry) if !entry.note.asks().is_empty() || writes.contains_key(&entry.id) => out.skipped += 1,
                Some(entry) => {
                    writes.insert(entry.id, Kind::Set { field: Field::Asks, value });
                    out.set += 1;
                }
            }
        }
        store.write(&writes.into_iter().collect::<Vec<_>>(), None)?;
        Ok(out)
    })
}

/// The writes that make the notes citing `old` name it `now` instead, and how many links that
/// is. The text says it, and not only the tables: it is what is read, exported, and
/// understood on a machine where the citing note arrives later.
fn rename_links(store: &Store, old: &Entry, now: &str) -> Result<(Vec<(Uuid, Kind)>, usize), String> {
    let called = [link_key(crate::store::event::name_of(&old.key)), link_key(old.note.field("name").unwrap_or_default())];
    let (mut writes, mut links) = (Vec::new(), 0);
    for e in store.citing(old.id)? {
        let written: std::collections::BTreeSet<String> = wiki_links(e.note.body()).into_iter().map(link_key).filter(|slug| called.contains(slug)).collect();
        for from in written {
            links += relink(e.note.body(), &from, now).1;
            writes.push((e.id, Kind::Relink { from, to: now.to_string() }));
        }
    }
    Ok((writes, links))
}

/// Replaces a note: the new one takes its place, the old one is archived and says so, and
/// what pointed to it follows. Returns both and the number of links rewritten.
pub fn supersede(store: &mut Store, name: &str, project: Option<&str>, new: &NewNote, today: &str) -> Result<(String, String, usize), String> {
    store.transaction(|store| {
        let old = store.find(name, project)?;
        let (id, mut writes) = put(store, new, today)?;
        let archived = |note: Uuid| (note, Kind::Status(Status::Archived { by: Some(id) }));
        writes.push(archived(old.id));
        writes.extend(store.citing(old.id)?.into_iter().filter(|e| e.status == Status::Archived { by: Some(old.id) }).map(|e| archived(e.id)));
        let (renamed, links) = rename_links(store, &old, new.name)?;
        writes.extend(renamed);
        store.write(&writes, None)?;
        Ok((old.key, new.key(), links))
    })
}

/// Moves a note to another project, under another name if `to` has a third part. Returns
/// where it was, where it is, and how many links follow its new name.
pub fn relocate(store: &mut Store, name: &str, project: Option<&str>, to: &str) -> Result<(String, String, usize), String> {
    store.transaction(|store| {
        let old = store.find(name, project)?;
        let was = crate::store::event::name_of(&old.key).to_string();
        let (place, name) = match to.match_indices('/').nth(1) {
            Some((end, _)) => (&to[..end], &to[end + 1..]),
            None => (to, was.as_str()),
        };
        // A name of before the convention may stay as it is.
        check_place(place, if name == was { "x" } else { name })?;
        let key = format!("{place}/{name}");
        if store.get(&key)?.is_some_and(|other| other.id != old.id) {
            return Err(format!("{key}.md already exists"));
        }
        let mut writes = vec![(old.id, Kind::Move { to: key.clone() })];
        let mut links = 0;
        if link_key(name) != link_key(&was) {
            let (renamed, found) = rename_links(store, &old, name)?;
            writes.extend(renamed);
            links = found;
        }
        store.write(&writes, None)?;
        Ok((old.key, key, links))
    })
}

/// A cross-reference in both directions, where there is none yet.
/// `project` settles a name that several notes have: the other one may be anywhere.
pub fn link(store: &mut Store, a: &str, b: &str, project: Option<&str>) -> Result<(String, String), String> {
    store.transaction(|store| {
        let find = |name: &str| store.find(name, None).or_else(|why| if project.is_some() { store.find(name, project) } else { Err(why) });
        let (a, b) = (find(a)?, find(b)?);
        let mut writes = Vec::new();
        for (from, to) in [(&a, &b), (&b, &a)] {
            let name = to.note.field("name").unwrap_or_default();
            if relink(from.note.body(), &link_key(name), name).1 == 0 {
                let project = to.key.split('/').nth(1).unwrap_or_default();
                // The date it had: a link verifies nothing.
                let verified = from.note.field("verified").unwrap_or_default().to_string();
                let text = format!("See also [[{name}]], the same topic seen from {project}.");
                writes.push((from.id, Kind::Append { text, verified }));
            }
        }
        store.write(&writes, None)?;
        Ok((a.key, b.key))
    })
}

/// Rewrites a note from the text of its whole file, as `Note::render` gave it, by an author
/// who started from the version `seen`: what was added since stays. Settles a conflict.
/// Returns its place, and whether there was anything to write.
pub fn edit(store: &mut Store, name: &str, project: Option<&str>, text: &str, seen: &Seen) -> Result<(String, bool), String> {
    let note = Note::parse(text);
    if note.fields().is_empty() {
        return Err("the header is missing: give the whole note, as `kept read` shows it".into());
    }
    if let Some(line) = Note::unread(text).first() {
        return Err(format!("this line of the header would be lost: {line}"));
    }
    if note.field("description").is_none() {
        return Err("a note needs a description: it is what the search shows".into());
    }
    if note.body().trim().is_empty() {
        return Err("the body is empty: `kept delete` removes a note".into());
    }
    refuse_secrets(text)?;
    store.transaction(|store| {
        if !store.has_seen(seen)? {
            return Err("the memory was restored since this version of the note was read: read it again".into());
        }
        let entry = store.find(name, project)?;
        if note.field("name") != entry.note.field("name") {
            return Err("the name cannot change here: `kept supersede` gives a note another one".into());
        }
        let kind = note.field("type").unwrap_or_default();
        if note.field("type") != entry.note.field("type") && !TYPES.contains(&kind) {
            return Err(format!("invalid type `{kind}`, expected one of {TYPES:?}"));
        }
        let note = note.or("status", "active");
        if note == entry.note && !entry.conflict {
            return Ok((entry.key, false));
        }
        // Whom it says it was replaced by: the same note as before, or one that is there.
        let by = note.field("superseded_by").map(link_key).filter(|_| !note.is_active());
        let same = by.is_some() && by == entry.note.field("superseded_by").map(link_key);
        let replaced_by = match (&entry.status, &by) {
            (Status::Archived { by }, _) if same => *by,
            (_, Some(by)) => Some(store.find(by, None).map_err(|e| format!("superseded_by: {e}"))?.id),
            _ => None,
        };
        let (content, status) = Content::of(crate::store::event::name_of(&entry.key), &note, replaced_by);
        // Whether somebody wrote to it since: only then can the status not have seen it, and
        // hiding the note would be a conflict instead of an answer to what is not known.
        let known = |device: Uuid, seq: u64| seen.get(&device).is_some_and(|&last| last >= seq);
        let writes = |kind: &Kind| !matches!(kind, Kind::Learn { .. } | Kind::Questions { .. });
        let overtaken = store.history(entry.id)?.iter().any(|e| writes(&e.kind) && !known(e.device, e.seq));
        store.write(&[(entry.id, Kind::Put(content))], Some(seen))?;
        if entry.conflict {
            // Two moves may be what the conflict is about: where it stands is where it stays.
            let to = entry.asked.clone().unwrap_or_else(|| entry.key.clone());
            store.write(&[(entry.id, Kind::Move { to })], Some(seen))?;
        }
        // Last, so that it has seen the other two.
        if entry.conflict || status != entry.status {
            store.write(&[(entry.id, Kind::Status(status))], overtaken.then_some(seen))?;
        }
        Ok((entry.key, true))
    })
}

/// Takes a note out of everything but its history.
pub fn delete(store: &mut Store, name: &str, project: Option<&str>) -> Result<String, String> {
    change(store, name, project, Kind::Status(Status::Deleted))
}

/// Empties a note and its history for good, also one that was deleted: in the database, in
/// its copies, and in what an import, an edit or the menu left of it. The notes deleted before
/// it under the same name go too, which the name alone no longer reaches: returns how many.
pub fn erase(store: &mut Store, name: &str, project: Option<&str>) -> Result<(String, usize), String> {
    let Entry { id, key, .. } = store.find_deleted(name, project)?;
    let mut notes = store.deleted_at(&key)?;
    notes.retain(|note| *note != id);
    let others = notes.len();
    notes.push(id);
    let mut places = std::collections::BTreeSet::from([key.clone()]);
    for note in &notes {
        places.extend(store.places(*note)?);
    }
    // First, since the places go with the history.
    for place in &places {
        // Another note may have been here too, and the file it came from says nothing of these.
        let mut others = store.ever_at(place)?;
        others.retain(|note| !notes.contains(note));
        let mut texts = std::collections::HashSet::new();
        for note in others {
            texts.extend(store.history(note)?.into_iter().filter_map(|e| if let Kind::Put(content) = e.kind { Some(content.body) } else { None }));
        }
        crate::transfer::forget(store.root(), place, &texts)
            .map_err(|e| format!("nothing is erased yet, a file that holds {key}.md cannot be removed: {e}"))?;
    }
    store.append(&notes.into_iter().map(|note| (note, Kind::Erase)).collect::<Vec<_>>(), None)?;
    let copies = |e| format!("{key}.md is erased from the memory, but the copies may still hold it: {e}. Run it again");
    crate::store::backup::renew(store).map_err(copies)?;
    Ok((key, others))
}

/// Rewrites `[[old]]` into `[[new]]` for every spelling the link resolver accepts
/// (case, `_` for `-`; aliases and anchors kept). Returns the text and the count.
pub fn relink(content: &str, old_key: &str, new_name: &str) -> (String, usize) {
    let mut out = String::with_capacity(content.len());
    let mut rest = content;
    let mut n = 0;
    while let Some(start) = rest.find("[[") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let Some(end) = after.find("]]") else {
            out.push_str(&rest[start..]);
            return (out, n);
        };
        let inner = &after[..end];
        let (target, tail) = match inner.find(['|', '#']) {
            Some(i) => (&inner[..i], &inner[i..]),
            None => (inner, ""),
        };
        if crate::check::link_key(target.trim()) == old_key {
            out.push_str(&format!("[[{new_name}{tail}]]"));
            n += 1;
        } else {
            out.push_str(&format!("[[{inner}]]"));
        }
        rest = &after[end + 2..];
    }
    out.push_str(rest);
    (out, n)
}
