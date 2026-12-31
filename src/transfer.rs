//! Markdown in, markdown out.
//!
//! The import is the one moment when a whole memory changes place. It reads everything
//! back before anything moves, and at the first doubt it stops and leaves the files alone.

use crate::check::link_key;
use crate::chunking::Sizes;
use crate::chunking::{as_before, context, split};
use crate::feedback::Pair;
use crate::note::Note;
use crate::paths;
use crate::sparse::Sparse;
use crate::store::event::{name_of, Content, Kind, Status};
use crate::store::models::{weights, Identity};
use crate::store::usage::KEPT;
use crate::store::{passages, text_hash, Store, Uuid};
use crate::vectors::{pack, Name, Packed};
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

/// What an import did. The notes that differ are left as they are on both sides.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub added: usize,
    pub identical: usize,
    pub different: Vec<String>,
    /// Those whose name was the one of a note that is somewhere else now, and where it is.
    pub moved: Vec<(String, String)>,
    /// Passages that found the questions generated for them.
    pub questions: usize,
    /// Pairs of a question and its note.
    pub learned: usize,
    /// What made no sense in the traces of use of 0.7, a sentence for each file.
    pub aside: Vec<String>,
}

impl Report {
    /// Whether this file is left where it is.
    fn left(&self, name: &str) -> bool {
        self.different.iter().chain(self.moved.iter().map(|(name, _)| name)).any(|n| n == name)
    }
}

struct File {
    path: PathBuf,
    raw: String,
    key: String,
    note: Note,
    /// The name and the description as 0.7 read them: its questions are filed under them.
    before: (String, String),
}

/// What an import read, before it writes anything.
struct Source {
    files: Vec<File>,
    questions: HashMap<String, Vec<String>>,
    pairs: Vec<Pair>,
    aside: Vec<String>,
}

/// Brings the notes of `from`, and what was learned about them, into the database of
/// `root`. `sizes` are those the model in use reads, which a new database keeps. When `from` is the root itself, what is now in the database is moved aside.
pub fn import(root: &Path, from: &Path, sizes: impl Into<Sizes>) -> Result<Report, String> {
    let state = paths::state_dir(from);
    let (files, mut aside) = (read_notes(from)?, Vec::new());
    let questions = read_entries::<(String, Vec<String>)>(&state, "questions.json", &mut aside, |_| true).into_iter().collect();
    let pairs = read_entries(&state, "feedback.json", &mut aside, |p: &Pair| {
        // As the table takes them. 0.7 counted the days.
        plausible(p.last_day.saturating_mul(86_400)) && p.count > 0 && ["explicit", "missed"].contains(&p.source.as_str())
    });
    let source = Source { files, questions, pairs, aside };
    let at_home = from.canonicalize().is_ok_and(|f| root.canonicalize().is_ok_and(|r| f == r));
    let _alone = Store::lock(root)?;

    let mut report = match Store::existing(root)? {
        Some(mut store) => store.transaction(|store| {
            let report = complete(store, &source)?;
            verify(store, &source.files, &report).map(|_| report)
        })?,
        // An empty root is a new memory, an empty folder elsewhere is the wrong one.
        None if source.files.is_empty() && !at_home => return Err(format!("no note under {}", from.display())),
        None if !at_home && !crate::hot::notes_of(root).is_empty() => {
            return Err(format!("{} holds notes of its own, still in markdown: run `kept import` without a folder first", root.display()));
        }
        None => create(root, &source, &state, sizes.into()).inspect_err(|_| Store::discard(root))?,
    };
    // Now rather than at the next write, which would find the lock free.
    crate::store::backup::copy_of_the_day(&Store::open(root)?);
    // They can be made again: what cannot be carried over is, and the import stands.
    let _ = take_vectors(root, &state, &source);
    if at_home {
        for file in &source.files {
            let name = format!("{}.md", file.key);
            match std::fs::read(&file.path) {
                Ok(now) if now == file.raw.as_bytes() => {
                    if !report.left(&name) {
                        set_aside(root, file).map_err(|e| format!("the database is complete, but {name} could not be moved: {e}. Run `kept import` again"))?;
                    }
                }
                // The same file under another name, which has just been moved.
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                // Written to since it was read: what it says now is not in the database.
                _ => report.different.push(name),
            }
        }
    }
    Ok(report)
}

/// A place in the index of 0.7: `path#ordinal` for a passage, `path#ordinal?k` for the
/// question `k` generated for it, with the fingerprint of the file it was read from.
type Place = (String, u64);

/// Where 0.7 had filed the vector of each text.
fn places(source: &Source, budget: usize) -> HashMap<Place, u128> {
    let mut out = HashMap::new();
    for file in &source.files {
        let (fingerprint, (name, description)) = (content_hash(&file.raw), &file.before);
        for (chunk, text) in split(file.note.body(), budget).iter().zip(passages(&file.note, budget)) {
            let (place, before) = (format!("{}.md#{}", file.key, chunk.ordinal), context(name, description) + &as_before(&chunk.text));
            for (k, question) in source.questions.get(&content_hash(&before).to_string()).into_iter().flatten().enumerate() {
                out.insert((format!("{place}?{k}"), fingerprint), text_hash(question));
            }
            if before == text {
                out.insert((place, fingerprint), text_hash(&text));
            }
        }
    }
    out
}

/// The vectors of 0.7: what made them, then a place and a row of floats for each.
#[derive(serde::Deserialize)]
struct OldIndex {
    header: OldHeader,
    entries: Vec<OldEntry>,
}

#[derive(serde::Deserialize)]
struct OldHeader {
    model: String,
    weights_hash: String,
    dim: usize,
    pooling: String,
    prompts: String,
}

#[derive(serde::Deserialize)]
struct OldEntry {
    path: String,
    hash: u64,
}

type Placed = Vec<(Place, Vec<f32>)>;

/// The vectors of a file of 0.7, `None` when it is cut short or is something else.
fn read_vectors(file: &Path) -> Option<(OldHeader, Placed)> {
    let bytes = std::fs::read(file).ok()?;
    let (length, rest) = bytes.strip_prefix(b"MEMIDX1\n")?.split_first_chunk()?;
    let (front, rest) = rest.split_at_checked(u32::from_le_bytes(*length) as usize)?;
    let OldIndex { header, entries } = serde_json::from_slice(front).ok()?;
    let row = header.dim.checked_mul(4).filter(|row| *row > 0)?;
    if entries.len().checked_mul(row)? != rest.len() {
        return None;
    }
    let vector = |row: &[u8]| row.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect();
    let rows = entries.into_iter().zip(rest.chunks_exact(row)).map(|(e, row)| ((e.path, e.hash), vector(row))).collect();
    Some((header, rows))
}

/// Files by text the vectors 0.7 had filed by place, when the text is still the same. The
/// model that made them answers until the one in use has made its own.
fn take_vectors(root: &Path, state: &Path, source: &Source) -> Result<(), String> {
    let Some((header, vectors)) = read_vectors(&state.join("vectors.bin")) else { return Ok(()) };
    // The places depend on how the notes were cut, which followed the window of the model.
    let Some(known) = crate::models::find(&header.model) else { return Ok(()) };
    let budget = crate::chunking::budget_for(known.window);
    let text_at = places(source, budget);
    let of_notes = vectors.iter().filter_map(|(place, v)| Some(((false, *text_at.get(place)?), pack(v))));
    // The queries that were learned had a file of their own, where the place is the query.
    let queries = read_vectors(&state.join("queries.bin")).filter(|(of, _)| of.model == header.model && of.weights_hash == header.weights_hash);
    let queries = queries.map(|(_, vectors)| vectors).unwrap_or_default();
    let of_queries = queries.iter().map(|((query, _), v)| ((true, text_hash(query)), pack(v)));
    let taken: Vec<_> = of_notes.chain(of_queries).map(|(name, v): (Name, Packed)| (name, v, Sparse::default())).collect();
    if taken.is_empty() {
        return Ok(());
    }

    let before = weights(&header.weights_hash, &header.pooling, &header.prompts);
    let in_use = paths::model_dir();
    let dir = if in_use.file_name().is_some_and(|n| *n == *header.model) { in_use } else { paths::model_dir_of(&header.model) };
    // Said as this version says it when the model is there, else as 0.7 did.
    let model = crate::engine::identity(&dir).ok().filter(|m| m.before == before);
    let model = model.unwrap_or(Identity { name: header.model, weights: before.clone(), before, dim: header.dim, dir });
    let mut store = Store::loose(root)?;
    let id = store.model(&model)?;
    store.put_vectors(id, &taken)?;
    if store.answering()?.is_none() {
        store.answer_with(id, budget)?;
    }
    // A question nobody has learned from is not worth its vector.
    store.sweep_vectors(id).map(|_| ())
}

/// Takes the last ninety days of the logs of 0.7, for the notes that are here.
fn take_usage(store: &Store, state: &Path, aside: &mut Vec<String>) -> Result<(), String> {
    let notes: HashMap<String, Uuid> = store.all()?.into_iter().map(|e| (format!("{}.md", e.key), e.id)).collect();
    let recent = |at: u64| at > now().saturating_sub(KEPT);
    for (at, rest) in read_lines(state, "searches.log", 3, aside).into_iter().filter(|(at, _)| recent(*at)) {
        let shown = rest[1].split(',').filter_map(|path| notes.get(path)).copied().collect();
        store.put_search(&(at, rest[0].clone(), shown))?;
    }
    for (at, rest) in read_lines(state, "reads.log", 2, aside).into_iter().filter(|(at, _)| recent(*at)) {
        if let Some(note) = notes.get(&rest[0]) {
            store.read_at(at, *note)?;
        }
    }
    // 0.7 had learned from them, and the import leaves some of that behind on purpose.
    store.learned_until("unixepoch()")
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Whether kept could have written at this time: between 2020 and tomorrow.
fn plausible(at: u64) -> bool {
    (1_577_836_800..=now().saturating_add(86_400)).contains(&at)
}

/// The lines of a log of 0.7: a time, then the rest of its columns. Two processes could write
/// at once, and their lines run together. What makes no sense is counted in `aside`: a trace
/// of use is not worth stopping an import.
fn read_lines(state: &Path, name: &str, columns: usize, aside: &mut Vec<String>) -> Vec<(u64, Vec<String>)> {
    let bytes = std::fs::read(state.join(name)).unwrap_or_default();
    let read = |line: &[u8]| {
        let mut line = std::str::from_utf8(line).ok()?.split('\t');
        let at = line.next()?.parse().ok().filter(|at| plausible(*at))?;
        Some((at, line.map(str::to_string).collect::<Vec<_>>())).filter(|(_, rest)| rest.len() + 1 == columns)
    };
    let written: Vec<&[u8]> = bytes.split(|b| *b == b'\n').filter(|line| !line.is_empty()).collect();
    let lines: Vec<_> = written.iter().filter_map(|line| read(line)).collect();
    if lines.len() < written.len() {
        aside.push(format!("{} line(s) of {name}", written.len() - lines.len()));
    }
    lines
}

/// The entries of a JSON file of 0.7, those of an object as pairs, the same way.
fn read_entries<T: serde::de::DeserializeOwned>(state: &Path, name: &str, aside: &mut Vec<String>, sound: impl Fn(&T) -> bool) -> Vec<T> {
    use serde_json::Value;
    let Ok(bytes) = std::fs::read(state.join(name)) else { return Vec::new() };
    let written: Vec<Value> = match serde_json::from_slice(&bytes) {
        Ok(Value::Array(entries)) => entries,
        Ok(Value::Object(entries)) => entries.into_iter().map(|(key, value)| Value::Array(vec![key.into(), value])).collect(),
        // It stays where it is: once it is repaired, another import takes it.
        _ => {
            aside.push(format!("all of {name}, which cannot be read"));
            return Vec::new();
        }
    };
    let count = written.len();
    let entries: Vec<T> = written.into_iter().filter_map(|entry| serde_json::from_value(entry).ok()).filter(sound).collect();
    if entries.len() < count {
        aside.push(format!("{} entries of {name}", count - entries.len()));
    }
    entries
}

/// The fingerprint 0.7 gave to a file or to a paragraph.
pub fn content_hash(content: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    content.hash(&mut h);
    h.finish()
}

/// A new database, under its name only once everything has been read back from the file.
fn create(root: &Path, source: &Source, state: &Path, sizes: Sizes) -> Result<Report, String> {
    let mut store = Store::draft(root)?;
    store.cut_for(sizes)?;
    let report = store.transaction(|store| {
        let mut report = complete(store, source)?;
        take_usage(store, state, &mut report.aside)?;
        store.mark_imported().map(|_| report)
    })?;
    store.close()?;
    let store = Store::drafted(root)?;
    verify(&store, &source.files, &report)?;
    store.close()?;
    Store::publish(root)?;
    Ok(report)
}

/// Every note of a folder, or the list of what cannot be read whole.
fn read_notes(from: &Path) -> Result<Vec<File>, String> {
    let (paths, mut refused) = crate::hot::find_notes(from);
    let mut files = Vec::new();
    for path in paths {
        let rel = paths::relative(&path, from);
        let raw = match std::fs::read_to_string(&path) {
            Ok(raw) if path.to_str().is_some() => raw,
            Ok(_) => {
                refused.push(format!("{rel}: its name is not UTF-8"));
                continue;
            }
            Err(e) => {
                refused.push(format!("{rel}: {e}"));
                continue;
            }
        };
        refused.extend(Note::unread(&raw).into_iter().map(|line| format!("{rel}: this line of the header would be lost: {line}")));
        let key = rel.strip_suffix(".md").unwrap_or(&rel).to_string();
        let note = Note::parse(&raw);
        let description = raw.lines().find_map(|l| l.strip_prefix("description:")).unwrap_or_default();
        let before = (note.field("name").unwrap_or_default().to_string(), description.trim().trim_matches(['"', '\'']).to_string());
        // What the absence of these two means, said.
        let note = note.or("name", name_of(&key)).or("status", "active");
        files.push(File { path, raw, key, note, before });
    }
    if refused.is_empty() {
        Ok(files)
    } else {
        Err(format!("nothing was changed, this cannot be imported whole:\n  {}", refused.join("\n  ")))
    }
}

/// The same note, but for the spelling of what is not text: a link to the note that replaced
/// it, the spaces between its questions.
fn same(one: &Note, other: &Note) -> bool {
    let apart = |n: &Note| (n.field("superseded_by").map(link_key), n.asks().join(" | "));
    let rest =
        |n: &Note| n.fields().iter().filter(|(k, _)| !["superseded_by", "asks"].contains(&k.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect::<Vec<_>>();
    one.body() == other.body() && apart(one) == apart(other) && rest(one) == rest(other)
}

/// Writes what the database does not have. What it has is never touched.
fn complete(store: &Store, source: &Source) -> Result<Report, String> {
    let mut report = Report { aside: source.aside.clone(), ..Report::default() };
    // The identity of each note comes first: one may say that another replaced it.
    let mut taken: Vec<(&File, Uuid, bool)> = Vec::new();
    for file in &source.files {
        match store.get(&file.key)? {
            Some(entry) if same(&entry.note, &file.note) => {
                report.identical += 1;
                taken.push((file, entry.id, false));
            }
            // Never there: a note that was deleted does not come back with an old copy.
            None if !store.had(&file.key)? => {
                report.added += 1;
                taken.push((file, Uuid::now(), true));
            }
            here => {
                let name = format!("{}.md", file.key);
                match store.moved_from(&file.key)?.filter(|_| here.is_none()) {
                    Some(now) => report.moved.push((name, format!("{now}.md"))),
                    None => report.different.push(name),
                }
            }
        }
    }
    let place = |key: &str| (link_key(name_of(key)), key.rsplit_once('/').map(|(project, _)| project.to_string()));
    let mut named = HashMap::<String, Vec<(Uuid, Option<String>)>>::new();
    let there = store.all()?.into_iter().map(|e| (e.key, e.id));
    for (key, id) in there.chain(taken.iter().filter(|(.., added)| *added).map(|(file, id, _)| (file.key.clone(), *id))) {
        let (name, project) = place(&key);
        named.entry(name).or_default().push((id, project));
    }
    // The one of its own project, since that is where `supersede` writes, else the only one.
    let replaced_by = |file: &File, own: Uuid| {
        let candidates: Vec<_> = named.get(&link_key(file.note.field("superseded_by")?))?.iter().filter(|(id, _)| *id != own).collect();
        let at_home = candidates.iter().find(|(_, project)| *project == place(&file.key).1);
        at_home.or(candidates.first().filter(|_| candidates.len() == 1)).map(|(id, _)| *id)
    };

    let mut writes = Vec::new();
    for (file, id, _) in taken.iter().filter(|(.., added)| *added) {
        let (content, status) = Content::of(name_of(&file.key), &file.note, replaced_by(file, *id));
        writes.extend([(*id, Kind::Move { to: file.key.clone() }), (*id, Kind::Put(content))]);
        if status != Status::Active {
            writes.push((*id, Kind::Status(status)));
        }
    }
    let (budget, answered) = (store.budget()?, store.questions()?);
    for (file, id, _) in &taken {
        let (name, description) = &file.before;
        for (chunk, text) in split(file.note.body(), budget).iter().zip(passages(&file.note, budget)) {
            let before = content_hash(&(context(name, description) + &as_before(&chunk.text)));
            let hash = text_hash(&text);
            if let Some(items) = source.questions.get(&before.to_string()).filter(|_| !answered.contains_key(&hash)) {
                writes.push((*id, Kind::Questions { hash, items: items.clone() }));
                report.questions += 1;
            }
        }
    }
    store.write(&writes, None)?;

    let known = store.feedback()?;
    for pair in &source.pairs {
        let pair = Pair { path: pair.path.strip_suffix(".md").unwrap_or(&pair.path).to_string(), ..pair.clone() };
        // The prompt hook once searched for the notices of a tool and whole pasted texts.
        let meant = pair.source == "explicit" || (!pair.query.starts_with('<') && pair.query.chars().count() <= 300);
        if !meant || known.iter().any(|k| (&k.query, &k.path) == (&pair.query, &pair.path)) {
            continue;
        }
        let Some(note) = store.get(&pair.path)?.map(|entry| entry.id) else { continue };
        if pair.source == "explicit" {
            store.write(&[(note, Kind::Learn { query: pair.query.clone() })], None)?;
        }
        // Over what the event has just counted: its number of times, and its last day.
        store.put_feedback(note, &pair)?;
        report.learned += 1;
    }
    Ok(report)
}

/// Every note that is said to be in the database comes out of it as its file says, field
/// by field and body included.
fn verify(store: &Store, files: &[File], report: &Report) -> Result<(), String> {
    for file in files.iter().filter(|f| !report.left(&format!("{}.md", f.key))) {
        if store.get(&file.key)?.is_none_or(|entry| !same(&Note::parse(&entry.note.render()), &file.note)) {
            return Err(format!("nothing was changed, {}.md does not come out of the database as it went in", file.key));
        }
    }
    Ok(())
}

/// Where the original of a note is, the first one or those that came back since.
fn original(root: &Path, key: &str, n: usize) -> PathBuf {
    root.join(paths::ORIGINALS).join(if n == 0 { format!("{key}.md") } else { format!("{key}.md.{n}") })
}

/// Moves an original out of the notes, without ever taking the place of another one.
fn set_aside(root: &Path, file: &File) -> std::io::Result<()> {
    let to = (0..).map(|n| original(root, &file.key, n)).find(|p| !p.exists()).expect("a free name");
    std::fs::create_dir_all(to.parent().expect("under the root"))?;
    std::fs::rename(&file.path, to)
}

/// Removes what is left of a note that was at this place next to the database: its originals,
/// the texts of edits that were refused, its copy to be read, and what 0.7 had written down,
/// which the import has taken in. Not the originals that say one of the `others`.
pub(crate) fn forget(root: &Path, key: &str, others: &HashSet<String>) -> Result<(), String> {
    let gone = |path: PathBuf| match std::fs::remove_file(&path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("{}: {e}", path.display())),
        _ => Ok(()),
    };
    let first = original(root, key, 0);
    let dir = first.parent().unwrap_or(root);
    let files = match std::fs::read_dir(dir) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        files => files.and_then(|files| files.collect()).map_err(|e| format!("{}: {e}", dir.display()))?,
    };
    for file in files {
        let (name, path) = (file.file_name().to_string_lossy().into_owned(), file.path());
        let rank = name.strip_prefix(&format!("{}.md", name_of(key)));
        let ours = rank.is_some_and(|rank| rank.is_empty() || rank.strip_prefix('.').is_some_and(|n| n.parse::<u32>().is_ok()));
        if ours && !std::fs::read_to_string(&path).is_ok_and(|raw| others.contains(Note::parse(&raw).body())) {
            gone(path)?;
        }
    }
    gone(paths::reading_copy(root, key))?;
    let state = paths::state_dir(root);
    for file in ["questions.json", "feedback.json", "searches.log", "reads.log"] {
        gone(state.join(file))?;
    }
    for file in std::fs::read_dir(&state).into_iter().flatten().flatten() {
        if paths::is_edit_of(&file.file_name().to_string_lossy(), name_of(key)) {
            gone(file.path())?;
        }
    }
    Ok(())
}

/// Writes every note as a file, archived ones included, and returns how many. A file that
/// is already there and says something else is not written over.
pub fn export(store: &Store, dir: &Path) -> Result<usize, String> {
    let entries = store.all()?;
    for entry in &entries {
        let (path, text) = (dir.join(format!("{}.md", entry.key)), entry.note.render());
        let said = |e: std::io::Error| format!("{}: {e}", path.display());
        if std::fs::read(&path).is_ok_and(|there| there == text.as_bytes()) {
            continue;
        }
        paths::own_dir(path.parent().unwrap_or(dir)).map_err(said)?;
        let mut file = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path).map_err(said)?;
        file.write_all(text.as_bytes()).map_err(said)?;
    }
    Ok(entries.len())
}
