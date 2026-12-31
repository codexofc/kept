//! The engine of the search.
//!
//! It owns the model that reads the notes and the questions, one connection to the
//! database, the notes as the search needs them, and their vectors with their terms. All of
//! it comes from the database, the vectors too: one that is missing is made, written there,
//! then read from there, whoever made it.
//!
//! **What runs at the same time.** Any number of searches, one reading of the database and
//! one embedding pass. A search works on the notes as they were when it started, whatever
//! is written meanwhile. It waits for the database to say what changed, which takes a few
//! milliseconds, and for the vectors only as long as it is told to: a passage that has none
//! yet is found by its words.
//!
//! | lock | who takes it | for how long |
//! |---|---|---|
//! | `embedding` | the embedding pass, and what removes vectors | the whole pass, minutes for a new memory. No search needs it |
//! | `desk` | who has a model read a question, and the one that fills, while there are two models | one text |
//! | `source` | the reading of the database | a few milliseconds, ten seconds if another process holds the file for itself |
//! | `notes`, `learned`, `folders`, `space`, `usual`, `behind`, `searched` | everyone | the time to copy or to replace a pointer |
//! | `vectors` | searches, the reading of the database writes | the ranking, a few milliseconds; the reading of new vectors |
//!
//! They are taken in this order. Nothing is embedded under a lock that a search needs, but
//! for the `desk`, nor inside a transaction.
//!
//! **When the database changes under it.** Written to by another process: only the notes of
//! a later revision are read again, and only the vectors that are new. Removed: every search
//! says so until it is back. Replaced, by a copy for instance: everything is read again from
//! the new one. Held by another process: the answer comes from what is in memory, and says
//! so.
//!
//! **When the model changes.** The model whose vectors are there goes on answering. The new
//! one makes its own when nobody asks for anything (`fill`), over the notes cut for it, and
//! takes the place of the other in one transaction once none is missing. A search that comes
//! meanwhile is served first, and the two models are never in memory together: that is what
//! the `desk` is for. The vectors of the one that leaves go with it. A process takes such a
//! decision once in its life, and from then on follows the model that answers: two processes
//! with two models on one root do not undo each other's work for ever, the last one that
//! started decides.

use crate::chunking::{self, context, Sizes};
use crate::embedder::Embedder;
use crate::excerpt::excerpt;
use crate::feedback::{learned_bonus, within_window, Pair};
use crate::models;
use crate::note::Note;
use crate::place::Place;
use crate::silence::{self, Asked, Level, Numbers, Usual};
use crate::similarity::{Common, Scale};
use crate::sparse::{Sparse, Terms};
use crate::store::event::{Kind, Status};
use crate::store::models::{weights, Identity};
use crate::store::usage::Searched;
use crate::store::{self, fnv, text_hash, Entry, Piece, Store, Uuid};
use crate::upkeep::file_of;
use crate::vectors::{pack, Name, Packed, Vector, Vectors};
use crate::words::Words;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};
use std::sync::mpsc::RecvTimeoutError;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, RwLock};
use std::time::{Duration, Instant};

/// Separates the wordings of one question.
pub const OTHER: char = '\u{1f}';

/// Said to whoever asked and got nothing good, see `silence`: it saves the next three
/// searches.
pub const HOPELESS: &str = "(none of these clearly answers: if the first one does not, the memory probably does not know)\n";

/// How many texts are embedded between two looks at what is missing.
const STEP: usize = 16;
/// How long a search waits for the database to say what changed.
const READ_WAIT: Duration = Duration::from_secs(3);

/// What the terms weigh next to the meaning, for the note that shares the most.
const TERMS: f32 = 0.5;
/// What the words weigh next to these two: they only bring what no model knows, an error code
/// or a name. For a model that finds no terms they do more.
const WORDS: f32 = 0.05;
const WORDS_ALONE: f32 = 0.15;

/// What a warm process keeps between two requests, and what an isolated call makes then
/// drops.
pub struct Engine {
    base: PathBuf,
    /// The model that answers.
    space: RwLock<Arc<Space>>,
    /// The one this process was asked to use, as long as it still has to make its vectors.
    wanted: RwLock<Option<Arc<Model>>>,
    /// `None` until the database that took the place of the last one is opened.
    source: Mutex<Option<Source>>,
    notes: RwLock<Arc<Notes>>,
    learned: RwLock<Arc<Vec<Pair>>>,
    /// The folders notes were written from, see `place`.
    folders: RwLock<Arc<HashMap<String, String>>>,
    embedding: Mutex<()>,
    /// Whether this process has said which model answers.
    decided: AtomicBool,
    /// Why it does not follow the one that answers now, when it cannot.
    behind: RwLock<Option<String>>,
    desk: Mutex<()>,
    /// How many requests are being answered.
    asking: AtomicUsize,
    /// The searches that are not written down yet.
    searched: Mutex<Vec<Searched>>,
    /// Passages the questions command could not answer about: not asked again.
    given_up: Mutex<HashSet<u128>>,
}

/// A model, and its row in the database, which is another one in another database.
struct Model {
    identity: Identity,
    row: AtomicI64,
}

impl Model {
    fn new(identity: Identity, store: &mut Store) -> Result<Self, String> {
        Ok(Model { row: AtomicI64::new(store.model(&identity)?), identity })
    }

    fn row(&self) -> i64 {
        self.row.load(Ordering::SeqCst)
    }

    fn find_row(&self, store: &mut Store) -> Result<(), String> {
        self.row.store(store.model(&self.identity)?, Ordering::SeqCst);
        Ok(())
    }
}

/// A model and what it has read.
struct Space {
    model: Model,
    embedder: Embedder,
    vectors: RwLock<Vectors>,
    /// The last one of the database that is in `vectors`.
    last: AtomicI64,
    /// What is usual here for this model, once that is known.
    usual: RwLock<Option<Usual>>,
}

impl Space {
    fn new(model: Model, embedder: Embedder) -> Self {
        Space { model, vectors: RwLock::new(Vectors::new(embedder.dim())), embedder, last: AtomicI64::new(0), usual: RwLock::default() }
    }

    /// The model of a row of the database, if it is still where it was and what it was.
    fn open(row: i64, dir: &Path, store: &mut Store) -> Result<Self, String> {
        let embedder = Embedder::load(dir)?;
        let model = Model::new(identity_of(&embedder)?, store)?;
        if model.row() != row {
            return Err(format!("another one is now in {}", dir.display()));
        }
        Ok(Space::new(model, embedder))
    }

    /// Reads the vectors that were written since the last time, or all of them `anew` once
    /// some were removed.
    fn read(&self, store: &Store, anew: bool) -> Result<(), String> {
        let mut vectors = self.vectors.write().map_err(poisoned)?;
        if anew {
            *vectors = Vectors::new(self.embedder.dim());
            self.last.store(0, Ordering::SeqCst);
        }
        let last = store.vectors_after(self.model.row(), self.last.load(Ordering::SeqCst), |row| vectors.push(row))?;
        self.last.store(last, Ordering::SeqCst);
        *self.usual.write().map_err(poisoned)? = store.usual(self.model.row())?;
        Ok(())
    }
}

/// The database, and how far it was read.
struct Source {
    store: Store,
    version: Option<i64>,
    rev: u64,
}

impl From<Store> for Source {
    fn from(store: Store) -> Self {
        Source { store, version: None, rev: 0 }
    }
}

/// The notes at one moment. Never changed once a search may hold them: others take their
/// place.
struct Notes {
    by_path: BTreeMap<String, Arc<Held>>,
    /// How they are cut.
    sizes: Sizes,
    /// Made by the first search that needs them.
    texts: OnceLock<Texts>,
}

/// What a search needs of all the notes together.
struct Texts {
    words: Words,
    /// By the path of a note, those it replaced: a line each.
    replaced: HashMap<String, String>,
}

/// A question asked again without the note it belongs to: where that is, and what it says.
type Alone<'a> = (&'a String, &'a str);

/// A note in memory.
struct Held {
    id: Uuid,
    note: Note,
    /// The name and the description, which precede the text of each part.
    opening: String,
    parts: Vec<Part>,
    /// The questions written with the note.
    asks: Vec<Text>,
}

/// A passage, a stretch of the body of its note, and the questions generated for it.
struct Part {
    hash: u128,
    start: usize,
    stop: usize,
    /// The hashes its questions are filed under.
    asked: Vec<u128>,
    questions: Vec<Text>,
    /// Shorter stretches of it, embedded as well.
    pieces: Vec<Piece>,
}

struct Text {
    hash: u128,
    text: String,
}

/// A text without a vector.
struct Missing {
    /// The note it comes from; none for a query that was learned.
    path: Option<String>,
    name: Name,
    /// As the model reads it.
    text: String,
}

/// What an embedding pass did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Pass {
    pub notes: usize,
    pub texts: usize,
    /// Texts longer than the window of the model.
    pub truncated: usize,
    /// Another process has this model read the notes: what it does not have yet is not here.
    pub elsewhere: bool,
}

/// A passage ready to be read, as `answer` and `context` return it.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct Passage {
    pub path: String,
    pub name: String,
    pub description: String,
    pub score: f32,
    /// The meaning alone; 0 before the note is embedded.
    pub cosine: f32,
    /// Whether it is worth saying to somebody who did not ask.
    pub level: Level,
    /// What that comes from: the share of the questions this memory has no answer to that this
    /// one beats, from 0 to 1. Nothing for a memory too small to say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub share: Option<f32>,
    pub ordinal: usize,
    pub verified: Option<String>,
    /// What this note replaced, and why it was left. A path already tried and abandoned
    /// is what someone about to propose it again has to know.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replaced: Option<String>,
    pub text: String,
}

/// A note the search found, with the passage to put forward.
pub struct Found {
    pub path: String,
    pub score: f32,
    pub cosine: f32,
    pub level: Level,
    pub share: Option<f32>,
    pub ordinal: usize,
    piece: Option<usize>,
    held: Arc<Held>,
}

/// A note as the ranking sees it.
struct Hit<'a> {
    path: &'a str,
    held: &'a Arc<Held>,
    /// The place of its first passage among those of all the notes.
    at: usize,
    score: f32,
    common: Common,
}

/// A question, once it was read.
struct Question {
    /// A vector and terms for each wording.
    wordings: Vec<(Vec<f32>, Terms)>,
    /// The words it shares with each passage of the memory, in order.
    shared: Vec<f32>,
}

/// A question next to the vectors it is compared with.
struct Compared<'a> {
    question: &'a Question,
    vectors: &'a Vectors,
    /// What each of them has of the terms, in the best of the wordings.
    terms: Vec<f32>,
}

impl Text {
    fn new(text: String) -> Self {
        Text { hash: text_hash(&text), text }
    }
}

impl Part {
    /// The names of what leads to this passage as a whole: its own text, and its questions.
    fn names(&self) -> impl Iterator<Item = Name> + '_ {
        std::iter::once(self.hash).chain(self.questions.iter().map(|q| q.hash)).map(|hash| (false, hash))
    }

    /// The same, and those of its pieces.
    fn all_names(&self) -> impl Iterator<Item = Name> + '_ {
        self.names().chain(self.pieces.iter().map(|piece| (false, piece.hash)))
    }
}

impl Held {
    fn new(Entry { id, note, .. }: Entry, passages: Vec<store::Passage>) -> Self {
        let opening = context(note.field("name").unwrap_or_default(), note.field("description").unwrap_or_default());
        let parts = passages.into_iter().map(|p| Part {
            hash: p.hash,
            start: p.start,
            stop: p.stop,
            asked: p.asked,
            questions: p.questions.into_iter().map(Text::new).collect(),
            pieces: p.pieces,
        });
        Held { id, opening, parts: parts.collect(), asks: note.asks().into_iter().map(|q| Text::new(q.to_string())).collect(), note }
    }

    /// Its passages, if they were of another size.
    fn cut_for(&self, sizes: Sizes) -> Vec<Part> {
        let part = |(chunk, asked): (chunking::Chunk, Vec<u128>)| {
            let hash = text_hash(&(self.opening.clone() + &chunk.text));
            let same = self.parts.iter().filter(|p| p.asked.iter().any(|one| asked.contains(one)));
            let questions = same.flat_map(|p| &p.questions).map(|q| Text { hash: q.hash, text: q.text.clone() }).collect();
            // Its pieces are read once it has taken its place, see `fill`.
            Part { hash, start: chunk.start, stop: chunk.start + chunk.text.len(), asked, questions, pieces: Vec::new() }
        };
        store::cut_with_questions(&self.opening, self.note.body(), sizes).into_iter().map(part).collect()
    }

    fn text(&self, part: &Part) -> &str {
        self.note.body().get(part.start..part.stop).unwrap_or_default()
    }

    /// The text of a passage, about `size` characters of it: those around one of its pieces if
    /// that is what was found. The piece finds the note, what is around it answers.
    fn passage(&self, ordinal: usize, piece: Option<usize>, size: usize) -> Option<String> {
        let part = self.parts.get(ordinal)?;
        let found = piece.and_then(|piece| part.pieces.get(piece)).map_or(part.start..part.start, |piece| piece.start..piece.stop);
        Some(excerpt(self.note.body(), part.start..part.stop, found, size))
    }

    fn field(&self, key: &str) -> &str {
        self.note.field(key).unwrap_or_default()
    }

    /// The same, for the pieces of its passages.
    fn short_texts(&self) -> impl Iterator<Item = (Name, &str, &str)> {
        let pieces = self.parts.iter().flat_map(|p| &p.pieces);
        pieces.map(|p| ((false, p.hash), self.opening.as_str(), self.note.body().get(p.start..p.stop).unwrap_or_default()))
    }

    /// What somebody would ask that this note answers: written with it, or generated for its
    /// passages.
    fn questions(&self) -> impl Iterator<Item = &Text> {
        self.asks.iter().chain(self.parts.iter().flat_map(|p| &p.questions))
    }

    /// Every text that has a vector when the note is cut in these parts, in two halves: what
    /// precedes it, and itself. The pieces come after all of them, see `short_texts`.
    fn texts<'a>(&'a self, parts: &'a [Part]) -> impl Iterator<Item = (Name, &'a str, &'a str)> {
        let own = parts.iter().map(|p| ((false, p.hash), self.opening.as_str(), self.text(p)));
        let questions = parts.iter().flat_map(|p| &p.questions).map(|q| ((false, q.hash), "", q.text.as_str()));
        own.chain(questions).chain(self.asks.iter().map(|q| ((false, q.hash), "", q.text.as_str())))
    }
}

impl<'a> Compared<'a> {
    fn new(question: &'a Question, vectors: &'a Vectors) -> Self {
        let best = |a: Vec<f32>, b: Vec<f32>| a.into_iter().zip(b).map(|(a, b)| a.max(b)).collect();
        let terms = question.wordings.iter().map(|(_, terms)| vectors.sharing(terms)).reduce(best).unwrap_or_default();
        Compared { question, vectors, terms }
    }

    /// The best cosine and the best of the terms, among these texts that have a vector.
    fn nearest(&self, names: impl IntoIterator<Item = Name>) -> Option<(f32, f32)> {
        let rows = names.into_iter().filter_map(|name| self.vectors.row(name));
        let near = rows.flat_map(|row| self.question.wordings.iter().map(move |(w, _)| (self.vectors.at(row).with(w), self.terms[row])));
        near.reduce(|a, b| (a.0.max(b.0), a.1.max(b.1)))
    }

    /// Every note next to the question, with the place of its first passage.
    fn notes<'n>(&self, notes: &'n Notes) -> Vec<(&'n String, &'n Arc<Held>, usize, Common)> {
        let mut at = 0;
        let beside = |(path, held): (&'n String, &'n Arc<Held>)| {
            let mut common = Common::default();
            for (part, &words) in held.parts.iter().zip(&self.question.shared[at..]) {
                common.passage(self.nearest(part.all_names()), self.vectors.row((false, part.hash)).is_some(), words);
            }
            common.meaning(self.nearest(held.asks.iter().map(|q| (false, q.hash))));
            let first = at;
            at += held.parts.len();
            (path, held, first, common)
        };
        notes.by_path.iter().map(beside).collect()
    }

    /// The passage of a note to put forward: the best one on all sides, and which of its
    /// pieces when it is the piece that is close. A question written with the note stands for
    /// the passage closest to it.
    fn passage(&self, hit: &Hit, scale: Scale) -> (usize, Option<usize>) {
        let parts = &hit.held.parts;
        let near = |names: &mut dyn Iterator<Item = Name>| self.nearest(names).map(|(cosine, terms)| cosine + scale.terms * terms);
        // One that has no vector yet counts by its words, see `Common::score`.
        let guess = |i: usize| self.question.shared[hit.at + i] * scale.guess;
        let of_parts = parts.iter().enumerate().map(|(i, p)| (i, None, near(&mut p.names()).unwrap_or_else(|| guess(i))));
        let of_pieces = parts.iter().enumerate().flat_map(|(i, p)| {
            let near = &near;
            p.pieces.iter().enumerate().filter_map(move |(n, piece)| Some((i, Some(n), near(&mut std::iter::once((false, piece.hash)))?)))
        });
        let of_asks = hit.held.asks.iter().filter_map(|ask| {
            let v = self.vectors.get((false, ask.hash))?;
            let to_ask = |p: &Part| self.vectors.get((false, p.hash)).map(|passage| v.cosine(passage));
            let (i, _) = parts.iter().enumerate().filter_map(|(i, p)| Some((i, to_ask(p)?))).max_by(|a, b| a.1.total_cmp(&b.1))?;
            Some((i, None, near(&mut std::iter::once((false, ask.hash)))?))
        });
        let mut best = (f32::MIN, (0, None));
        // The pieces last: on a tie the whole passage says more.
        for (i, piece, close) in of_parts.chain(of_asks).chain(of_pieces) {
            let all = close + scale.words * self.question.shared[hit.at + i];
            if all > best.0 {
                best = (all, (i, piece));
            }
        }
        best.1
    }
}

/// The best of some notes, on each side.
fn numbers<'a>(notes: impl Iterator<Item = &'a Common>) -> Numbers {
    notes.fold([0.0; 3], |n, c| [n[0].max(c.cosine.unwrap_or(0.0)), n[1].max(c.terms), n[2].max(c.words)])
}

impl Notes {
    fn passages(&self) -> impl Iterator<Item = (&str, &Held, &Part)> {
        self.by_path.iter().flat_map(|(path, held)| held.parts.iter().map(move |p| (path.as_str(), &**held, p)))
    }

    /// The projects that have notes, `family/project`, each once.
    fn projects(&self) -> Vec<&str> {
        // The paths are sorted: those of a project follow each other.
        let mut projects: Vec<&str> = self.by_path.keys().filter_map(|path| path.rsplit_once('/')).map(|(project, _)| project).collect();
        projects.dedup();
        projects
    }

    /// The questions of these notes, each with the note it must be asked without, and what they
    /// are. The same ones for the same notes, and from all of them when there are too many.
    /// `None` for too few notes.
    fn without_answer(&self) -> Option<(Vec<Alone<'_>>, Asked)> {
        let active = || self.by_path.iter().filter(|(_, held)| held.note.is_active());
        let mut asked: Vec<(u128, &String, &str)> = Vec::new();
        let with_some = active().filter(|(_, held)| held.questions().next().is_some()).count();
        let kind = if with_some >= silence::ENOUGH {
            active().for_each(|(path, held)| asked.extend(held.questions().map(|q| (q.hash, path, q.text.as_str()))));
            Asked::Questions
        } else {
            let of = active().map(|(path, held)| (path, held.field("description"))).filter(|(_, text)| !text.is_empty());
            asked.extend(of.map(|(path, text)| (text_hash(text), path, text)));
            Asked::Descriptions
        };
        asked.sort_unstable();
        asked.truncate(silence::MOST);
        (asked.len() >= silence::ENOUGH).then(|| (asked.into_iter().map(|(_, path, text)| (path, text)).collect(), kind))
    }

    fn texts(&self) -> &Texts {
        self.texts.get_or_init(|| {
            let mut replaced = HashMap::<String, String>::new();
            for (old, held) in &self.by_path {
                let Some(by) = held.note.field("superseded_by") else { continue };
                if let Some(now) = successor(old, by, self.by_path.keys().map(String::as_str)) {
                    replaced.entry(now.to_string()).or_default().push_str(&one_line(Path::new(old), &held.note));
                }
            }
            Texts { words: Words::new(self.passages().map(|(_, held, p)| held.opening.clone() + held.text(p))), replaced }
        })
    }
}

/// A request being answered, until it is dropped.
struct Asking<'a>(&'a AtomicUsize);

impl Drop for Asking<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Engine {
    /// Opens the memory of `base` for a model: reads the notes, and the vectors at hand.
    /// The models themselves are opened by the first text they read.
    pub fn open(base: &Path, model: &Path, mut store: Store) -> Result<Self, String> {
        let own = Embedder::load(model)?;
        let asked = Model::new(identity_of(&own)?, &mut store)?;
        // Another one has vectors here, and is still the one that made them.
        let answering = store.answering()?.filter(|(row, _)| *row != asked.row());
        let (space, wanted) = match answering.and_then(|(row, dir)| Space::open(row, &dir, &mut store).ok()) {
            Some(space) => (space, Some(Arc::new(asked))),
            None => (Space::new(asked, own), None),
        };
        let engine = Engine {
            base: base.to_path_buf(),
            space: RwLock::new(Arc::new(space)),
            wanted: RwLock::new(wanted),
            source: Mutex::new(Some(store.into())),
            notes: RwLock::new(Arc::new(Notes { by_path: BTreeMap::new(), sizes: 0.into(), texts: OnceLock::new() })),
            learned: RwLock::default(),
            folders: RwLock::default(),
            embedding: Mutex::default(),
            decided: AtomicBool::new(false),
            behind: RwLock::default(),
            desk: Mutex::default(),
            asking: AtomicUsize::new(0),
            searched: Mutex::default(),
            given_up: Mutex::default(),
        };
        engine.read_notes()?;
        Ok(engine)
    }

    /// A derived file, its directory made if it was removed.
    fn state_file(&self, name: &str) -> PathBuf {
        let dir = crate::paths::state_dir(&self.base);
        let _ = crate::paths::own_dir(&dir);
        dir.join(name)
    }

    fn notes(&self) -> Result<Arc<Notes>, String> {
        self.notes.read().map(|n| Arc::clone(&n)).map_err(poisoned)
    }

    fn learned(&self) -> Result<Arc<Vec<Pair>>, String> {
        self.learned.read().map(|l| Arc::clone(&l)).map_err(poisoned)
    }

    fn space(&self) -> Result<Arc<Space>, String> {
        self.space.read().map(|s| Arc::clone(&s)).map_err(poisoned)
    }

    /// The model this process still has to get ready.
    fn wanted(&self) -> Result<Option<Arc<Model>>, String> {
        self.wanted.read().map(|w| w.clone()).map_err(poisoned)
    }

    /// Keeps the new model waiting until the request is answered. It says that somebody is
    /// there, not that somebody came: whoever came just before `fill` looked is seen too.
    fn asking(&self) -> Asking<'_> {
        self.asking.fetch_add(1, Ordering::SeqCst);
        Asking(&self.asking)
    }

    /// The model that answers, and the right to have it read a question: the one that is
    /// being filled is not in memory then.
    fn at_desk(&self) -> Result<(Arc<Space>, MutexGuard<'_, ()>), String> {
        let desk = self.desk.lock().map_err(poisoned)?;
        // Not before: the other one may have taken its place meanwhile.
        Ok((self.space()?, desk))
    }

    /// Puts a model in the place of the one that answered.
    fn put_in_place(&self, space: Space) -> Result<(), String> {
        let mut wanted = self.wanted.write().map_err(poisoned)?;
        if wanted.as_ref().is_some_and(|w| w.identity == space.model.identity) {
            *wanted = None;
        }
        self.space()?.embedder.close();
        *self.space.write().map_err(poisoned)? = Arc::new(space);
        Ok(())
    }

    /// Goes on with the model that answers now, when another process has changed it.
    fn follow(&self, store: &mut Store) -> Result<(), String> {
        let ours = self.space()?.model.row();
        // Before its first pass this process has not said yet that its own model answers.
        let settled = self.wanted()?.is_some() || self.decided.load(Ordering::SeqCst);
        let mut behind = None;
        if let Some((row, dir)) = store.answering()?.filter(|(row, _)| settled && *row != ours) {
            match Space::open(row, &dir, store) {
                Ok(space) => self.put_in_place(space)?,
                Err(e) => {
                    behind = Some(format!(
                        "another process has the memory read by another model, which cannot be opened here ({e}): what was written since is only found by its words. `kept init` brings it back, `kept models use` picks another"
                    ));
                }
            }
        }
        *self.behind.write().map_err(poisoned)? = behind;
        Ok(())
    }

    /// How many notes there are, archived ones included.
    pub fn count(&self) -> Result<usize, String> {
        Ok(self.notes()?.by_path.len())
    }

    pub fn vectors(&self) -> Result<usize, String> {
        self.space()?.vectors.read().map(|v| v.len()).map_err(poisoned)
    }

    /// Whether texts are being embedded: leaving now would throw work away.
    pub fn is_embedding(&self) -> bool {
        self.embedding.try_lock().is_err()
    }

    /// Held while something is done for someone, so that the mark in the menu bar moves.
    pub fn working(&self) -> Working {
        Working::start(self.state_file("tray.sock"))
    }

    /// Brings the notes in memory level with the database. When nobody has written since the
    /// last time, it reads nothing.
    pub fn read_notes(&self) -> Result<(), String> {
        let mut place = self.source.lock().map_err(poisoned)?;
        if let Some(source) = &*place {
            if !source.store.is_current()? {
                // Closed before the new one is opened: both would share the same journal.
                *place = None;
            }
        }
        let source = match &mut *place {
            Some(source) => source,
            none => {
                let mut store = self.open_store()?;
                // Another database: the models have other rows, or none.
                self.space()?.model.find_row(&mut store)?;
                if let Some(wanted) = self.wanted()? {
                    wanted.find_row(&mut store)?;
                }
                self.decided.store(false, Ordering::SeqCst);
                none.insert(store.into())
            }
        };
        // Asked before the notes: what is written in between is read twice, never missed.
        let version = Some(source.store.data_version()?);
        if source.version == version {
            return Ok(());
        }
        self.follow(&mut source.store)?;
        self.space()?.read(&source.store, source.version.is_none())?;
        let changed = source.store.passages_since(source.rev)?;
        let learned = source.store.feedback()?.into_iter().map(|p| Pair { path: file_of(&p.path), ..p }).collect();
        // From another database nothing is kept.
        let mut by_path = if source.rev == 0 { BTreeMap::new() } else { self.notes()?.by_path.clone() };
        let rev = changed.iter().map(|(entry, _)| entry.rev).max();
        // A note that was moved is no longer where it was.
        let moved: HashSet<Uuid> = changed.iter().map(|(entry, _)| entry.id).collect();
        by_path.retain(|_, held: &mut Arc<Held>| !moved.contains(&held.id));
        for (entry, passages) in changed {
            if entry.status != Status::Deleted {
                by_path.insert(file_of(&entry.key), Arc::new(Held::new(entry, passages)));
            }
        }
        if rev.is_some() || source.rev == 0 {
            *self.notes.write().map_err(poisoned)? = Arc::new(Notes { by_path, sizes: source.store.sizes()?, texts: OnceLock::new() });
        }
        *self.learned.write().map_err(poisoned)? = Arc::new(learned);
        *self.folders.write().map_err(poisoned)? = Arc::new(source.store.folders()?);
        (source.version, source.rev) = (version, rev.unwrap_or(source.rev));
        Ok(())
    }

    /// A connection of its own, for what a search must not wait for.
    fn open_store(&self) -> Result<Store, String> {
        Store::existing(&self.base)?.ok_or_else(|| format!("{} is no longer there", Store::path(&self.base).display()))
    }

    /// The texts of these notes cut in passages of this size, and the queries that were
    /// learned, that `have` does not know, as `embedder` reads them: `STEP` of them at most.
    fn missing(&self, notes: &Notes, sizes: Sizes, embedder: &Embedder, pieces: bool, have: impl Fn(Name) -> bool) -> Result<Vec<Missing>, String> {
        let read = |path: Option<&String>, name: Name, text: &str| {
            let text = if name.0 { embedder.query_text(text) } else { embedder.document_text(text) };
            Missing { path: path.cloned(), name, text }
        };
        let mut out = Vec::new();
        for (path, held) in &notes.by_path {
            // One note at a time: two copies of the memory would not be worth a step.
            let other = (sizes != notes.sizes).then(|| held.cut_for(sizes));
            let absent = held.texts(other.as_deref().unwrap_or(&held.parts)).filter(|(name, ..)| !have(*name));
            out.extend(absent.take(STEP - out.len()).map(|(name, before, text)| read(Some(path), name, &format!("{before}{text}"))));
            if out.len() == STEP {
                return Ok(out);
            }
        }
        let learned = self.learned()?;
        let queries = learned.iter().map(|p| ((true, text_hash(&p.query)), &p.query)).filter(|(name, _)| !have(*name));
        out.extend(queries.take(STEP - out.len()).map(|(name, query)| read(None, name, query)));
        // The `pieces` once every note has its passages: the memory answers well long before the
        // last of them. Those of notes cut for another model are not known here.
        for (path, held) in notes.by_path.iter().filter(|_| pieces && sizes == notes.sizes) {
            if out.len() == STEP {
                break;
            }
            let absent = held.short_texts().filter(|(name, ..)| !have(*name));
            out.extend(absent.take(STEP - out.len()).map(|(name, before, text)| read(Some(path), name, &format!("{before}{text}"))));
        }
        Ok(out)
    }

    /// Embeds what has no vector yet, a few texts at a time: a search that comes meanwhile
    /// has the vectors already made, and an interruption loses little. One pass at a time.
    /// Most of them find nothing to do, and do not touch the disk.
    pub fn embed(&self) -> Result<Pass, String> {
        let _one = self.embedding.lock().map_err(poisoned)?;
        if self.wanted()?.is_none() && !self.decided.load(Ordering::SeqCst) {
            self.decide()?;
        }
        let (mut pass, mut notes) = (Pass::default(), BTreeSet::new());
        // A text that was read once is not read again: it may be gone since.
        let mut tried = HashSet::new();
        // The right to have a model read, and for which one.
        let mut reader = None;
        loop {
            // Again each time: another model may answer since.
            let space = self.space()?;
            let row = space.model.row();
            let missing = {
                let vectors = space.vectors.read().map_err(poisoned)?;
                let level = self.notes()?;
                self.missing(&level, level.sizes, &space.embedder, true, |name| vectors.get(name).is_some() || tried.contains(&(row, name)))?
            };
            if missing.is_empty() {
                pass.notes = notes.len();
                return Ok(pass);
            }
            if reader.as_ref().is_none_or(|(of, _)| *of != row) {
                let Some(right) = self.reader(row)? else {
                    (pass.notes, pass.elsewhere) = (notes.len(), true);
                    return Ok(pass);
                };
                reader = Some((row, right));
                // Whoever had it before may have read these.
                self.read_notes()?;
                continue;
            }
            let packed = self.read_texts(&space.embedder, &missing, &mut pass)?;
            Store::loose(&self.base)?.put_vectors(row, &packed)?;
            tried.extend(packed.into_iter().map(|(name, ..)| (row, name)));
            notes.extend(missing.into_iter().filter_map(|m| m.path));
            self.read_notes()?;
        }
    }

    /// Says that the model of this process answers, once in its life, and has the notes cut
    /// for it.
    fn decide(&self) -> Result<(), String> {
        let space = self.space()?;
        let mut store = Store::loose(&self.base)?;
        let (row, sizes) = (space.model.row(), space.embedder.sizes());
        if store.answering()?.map(|(answering, _)| answering) != Some(row) || store.sizes()? != sizes {
            store.answer_with(row, sizes)?;
            self.read_notes()?;
        }
        self.decided.store(true, Ordering::SeqCst);
        Ok(())
    }

    /// The right to have a model read the notes, `None` when another process has it: each of
    /// them would read everything, at the same time, for the same vectors. The system takes it
    /// back from a process that dies. One for each model: while a new one is on its way, the
    /// one that answers still reads what is written meanwhile.
    fn reader(&self, model: i64) -> Result<Option<std::fs::File>, String> {
        let lock = std::fs::File::create(self.state_file(&format!("reading-{model}.lock"))).map_err(|e| format!("lock: {e}"))?;
        Ok(match lock.try_lock() {
            Err(std::fs::TryLockError::WouldBlock) => None,
            // On a disk that has no locks, as before: everyone reads.
            _ => Some(lock),
        })
    }

    /// Has a model read texts, and counts them.
    fn read_texts(&self, embedder: &Embedder, texts: &[Missing], pass: &mut Pass) -> Result<Vec<(Name, Packed, Sparse)>, String> {
        let _working = self.working();
        // For the tests: what happens during a reading needs one that lasts, on any machine.
        let pause = Duration::from_millis(number("KEPT_READ_PAUSE", 0.0) as u64);
        let read = |m: &Missing| {
            let read = embedder.encode_checked(&m.text)?;
            std::thread::sleep(pause);
            pass.truncated += usize::from(read.truncated);
            pass.texts += usize::from(m.path.is_some());
            Ok((m.name, pack(&read.vector), Sparse::of(read.terms)))
        };
        texts.iter().map(read).collect()
    }

    /// Has the model this process was asked for make the vectors it lacks, while the one
    /// before still answers, and gives it its place when it has them all, but for the short
    /// pieces, which `embed` makes next: it already finds more than the other. It stops as soon as
    /// something is asked for: what it made stays, and the next call goes on from there.
    pub fn fill(&self) -> Result<Pass, String> {
        let _one = self.embedding.lock().map_err(poisoned)?;
        let mut pass = Pass::default();
        let Some(wanted) = self.wanted()? else { return Ok(pass) };
        let Some(_right) = self.reader(wanted.row())? else { return Ok(Pass { elsewhere: true, ..pass }) };
        // Whoever had it before may have put this model in place.
        self.read_notes()?;
        if self.wanted()?.is_none_or(|now| now.row() != wanted.row()) {
            return Ok(pass);
        }
        let next = Embedder::load(&wanted.identity.dir)?;
        let sizes = next.sizes();
        let mut store = Store::loose(&self.base)?;
        {
            let _desk = self.desk.lock().map_err(poisoned)?;
            // What a request under way still uses is not closed: it would be opened twice.
            if self.asking.load(Ordering::SeqCst) > 0 {
                return Ok(pass);
            }
            // It is not needed until somebody asks, and opens again in a moment.
            self.space()?.embedder.close();
            let complete = self.fill_with(&next, wanted.row(), sizes, &mut store, &mut pass);
            if !matches!(complete, Ok(true)) {
                next.close();
                return complete.map(|_| pass);
            }
        }
        let space = Space::new(Model::new(wanted.identity.clone(), &mut store)?, next);
        space.read(&store, false)?;
        store.answer_with(space.model.row(), sizes)?;
        self.put_in_place(space)?;
        self.decided.store(true, Ordering::SeqCst);
        self.read_notes()?;
        Ok(pass)
    }

    /// Whether everything is there.
    fn fill_with(&self, next: &Embedder, row: i64, sizes: Sizes, store: &mut Store, pass: &mut Pass) -> Result<bool, String> {
        let mut have = store.embedded(row)?;
        let mut notes = BTreeSet::new();
        loop {
            self.read_notes()?;
            let missing = self.missing(&*self.notes()?, sizes, next, true, |name| have.contains(&name))?;
            if missing.is_empty() {
                return Ok(true);
            }
            let mut packed = Vec::new();
            for one in &missing {
                if self.asking.load(Ordering::SeqCst) > 0 {
                    break;
                }
                packed.extend(self.read_texts(next, std::slice::from_ref(one), pass)?);
            }
            store.put_vectors(row, &packed)?;
            have.extend(packed.iter().map(|(name, ..)| *name));
            notes.extend(missing.into_iter().take(packed.len()).filter_map(|m| m.path));
            pass.notes = notes.len();
            if self.asking.load(Ordering::SeqCst) > 0 {
                return Ok(false);
            }
        }
    }

    /// Drops the vectors of the texts that are gone, and returns how many. They are never
    /// found, so this can wait for a quiet moment.
    pub fn sweep(&self) -> Result<usize, String> {
        let _alone = self.embedding.lock().map_err(poisoned)?;
        let space = self.space()?;
        let mut store = Store::loose(&self.base)?;
        let removed = store.sweep_vectors(space.model.row())?;
        // Not only what was removed here: an erase by another process took some too.
        let there = store.models()?.into_iter().find(|m| m.id == space.model.row()).map_or(0, |m| m.vectors);
        if there != self.vectors()? {
            space.read(&store, true)?;
        }
        Ok(removed)
    }

    /// Whether a passage waits for the model. The pieces are not one: they only find better.
    fn lacks_a_passage(&self) -> Result<bool, String> {
        let (space, notes) = (self.space()?, self.notes()?);
        let vectors = space.vectors.read().map_err(poisoned)?;
        self.missing(&notes, notes.sizes, &space.embedder, false, |name| vectors.row(name).is_some()).map(|missing| !missing.is_empty())
    }

    /// Brings the notes level before an answer, then their vectors, and waits `wait` at most
    /// for those of the passages: the pass goes on without whoever asked. `Duration::MAX`
    /// waits for all of them, for a process that stops then. Returns what the answer has to
    /// say about notes it may have missed.
    pub fn refresh(self: &Arc<Self>, mut wait: Duration) -> Result<Option<String>, String> {
        let _asking = self.asking();
        // Says when the notes are level, then what the pass did.
        let start = || {
            let (tell, told) = std::sync::mpsc::channel();
            let engine = Arc::clone(self);
            std::thread::spawn(move || {
                let read = engine.read_notes();
                let go_on = read.is_ok();
                let _ = tell.send(read.map(|_| None));
                if go_on {
                    let _ = tell.send(engine.embed().map(Some));
                }
            });
            told
        };
        let mut told = start();
        let stopped = || "the search stopped on an internal error".to_string();
        match told.recv_timeout(READ_WAIT) {
            Ok(read) => read.map(|_| ())?,
            Err(RecvTimeoutError::Timeout) => return Ok(Some("the database is busy: what was just written may be missing".to_string())),
            Err(RecvTimeoutError::Disconnected) => return Err(stopped()),
        }
        let started = Instant::now();
        // No pass would change it.
        if let Some(why) = self.behind.read().map_err(poisoned)?.clone() {
            return Ok(Some(why));
        }
        let behind = || Ok(Some("notes changed a moment ago are still being indexed".to_string()));
        loop {
            // Looked at, and not waited for: the pass may have pieces to read for minutes, and
            // takes the passages that come meanwhile first.
            if wait < Duration::MAX && !self.lacks_a_passage()? {
                return Ok(None);
            }
            // The very first pass has nothing to answer from: its first step is waited for.
            let over = |wait: Duration| Ok::<_, String>(started.elapsed() >= wait && self.vectors()? > 0);
            match told.recv_timeout(Duration::from_millis(20).min(wait.max(Duration::from_millis(1)))) {
                Ok(Ok(None)) => {}
                // Another process reads, and has what was just written in a moment. The end is
                // not waited for, whoever asks. If it dies the next pass is ours.
                Ok(Ok(Some(pass))) if pass.elsewhere => {
                    wait = wait.min(READ_WAIT);
                    if over(wait)? {
                        return behind();
                    }
                    std::thread::sleep(Duration::from_millis(100));
                    told = start();
                }
                Ok(Ok(Some(_))) => return Ok(None),
                Ok(Err(e)) => return Ok(Some(format!("the index could not be brought level: {e}"))),
                Err(RecvTimeoutError::Disconnected) => return Err(stopped()),
                Err(RecvTimeoutError::Timeout) if over(wait)? => return behind(),
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
    }

    /// Asks the questions command about the passages that have none, `most` at most, and
    /// returns how many questions it wrote. Remote calls: nothing waits for them, neither a
    /// search nor the end of the process beyond the call under way. One process at a time, a
    /// passage is not paid twice.
    pub fn write_questions(&self, most: usize) -> Result<usize, String> {
        let Some(command) = std::env::var("KEPT_QUESTIONS_CMD").ok().filter(|c| !c.trim().is_empty()) else { return Ok(0) };
        let lock = std::fs::File::create(self.state_file("questions.lock")).map_err(|e| format!("lock: {e}"))?;
        if lock.try_lock().is_err() {
            return Ok(0);
        }
        self.read_notes()?;
        let notes = self.notes()?;
        let given_up = self.given_up.lock().map_err(poisoned)?.clone();
        let mut asked = HashSet::new();
        let without = notes.passages().filter(|(.., p)| p.questions.is_empty() && !given_up.contains(&p.asked[0]) && asked.insert(p.asked[0]));
        let pending: Vec<(Uuid, u128, String)> = without.map(|(_, held, p)| (held.id, p.asked[0], held.opening.clone() + held.text(p))).take(most).collect();
        if pending.is_empty() {
            return Ok(0);
        }
        let mut store = self.open_store()?;
        let mut written = 0;
        // Saved after each batch: a whole memory is an hour of calls and must survive an
        // interruption.
        for batch in pending.chunks(8) {
            let texts: Vec<String> = batch.iter().map(|(.., text)| text.clone()).collect();
            let mut writes = Vec::new();
            for ((note, hash, _), result) in batch.iter().zip(crate::questions::generate_many(&command, &texts, 4)) {
                match result {
                    Ok(items) => {
                        written += items.len();
                        writes.push((*note, Kind::Questions { hash: *hash, items }));
                    }
                    Err(e) => {
                        eprintln!("kept: {e}");
                        self.given_up.lock().map_err(poisoned)?.insert(*hash);
                    }
                }
            }
            if !writes.is_empty() {
                store.append(&writes, None)?;
            }
        }
        Ok(written)
    }

    /// Reads a question, which holds one wording or several separated by `OTHER`.
    fn read_question(&self, notes: &Notes, space: &Space, query: &str) -> Result<Question, String> {
        // The words take a while to gather the first time, and so does the model to open.
        let (words, wordings) = std::thread::scope(|scope| {
            let words = scope.spawn(|| &notes.texts().words);
            let read = |q: &str| space.embedder.encode_query(q).map(|read| (read.vector, read.terms));
            let wordings: Result<Vec<_>, String> = query.split(OTHER).map(read).collect();
            (words.join(), wordings)
        });
        let words = words.map_err(|_| "the search by words stopped".to_string())?;
        // Each wording on its own: a passage in one language has none of the words of the other.
        let best = |a: Vec<f32>, b: Vec<f32>| a.into_iter().zip(b).map(|(a, b)| a.max(b)).collect();
        Ok(Question { wordings: wordings?, shared: query.split(OTHER).map(|q| words.scores(q)).reduce(best).unwrap_or_default() })
    }

    /// The notes by meaning, by terms, by words, by what was learned and by where the question
    /// comes from, best first, and what each side weighed.
    fn hits<'a>(&self, notes: &'a Notes, space: &Space, compared: &Compared, from: &Place) -> Result<(Vec<Hit<'a>>, Scale), String> {
        let seen = compared.notes(notes);
        let most = |of: fn(&Common) -> f32| seen.iter().map(|(.., common)| of(common)).fold(f32::MIN_POSITIVE, f32::max);
        let terms = TERMS / most(|c| c.terms);
        let top = seen.iter().filter_map(|(.., common)| common.close(terms)).reduce(f32::max).unwrap_or(1.0);
        let words = number("KEPT_WORDS", if space.embedder.finds_terms() { WORDS } else { WORDS_ALONE });
        let scale = Scale { terms, words, guess: top / most(|c| c.words) };
        let hit = |(path, held, at, common): (&'a String, &'a Arc<Held>, usize, Common)| Some(Hit { path, held, at, score: common.score(scale)?, common });
        let mut hits: Vec<Hit> = seen.into_iter().filter_map(hit).collect();
        // It only moves the order: whether something answers is not a matter of where one is.
        if let Some((project, _)) = from.project(&*self.folders.read().map_err(poisoned)?, &notes.projects()) {
            let (own, family) = (format!("{project}/"), format!("{}/", project.split('/').next().unwrap_or_default()));
            let (project, relative) = space.embedder.closeness().open;
            for h in hits.iter_mut().filter(|h| h.path.starts_with(&family)) {
                h.score += relative + if h.path.starts_with(&own) { project } else { 0.0 };
            }
        }
        // On a tie the path decides, so the output is reproducible.
        let sort = |hits: &mut Vec<Hit>| hits.sort_unstable_by(|a, b| b.score.total_cmp(&a.score).then_with(|| a.path.cmp(b.path)));
        sort(&mut hits);
        if std::env::var("KEPT_LEARN").map_or(true, |v| v != "0") {
            let close: HashMap<String, f32> = hits.iter().take(50).map(|h| (h.path.to_string(), h.common.cosine.unwrap_or(0.0))).collect();
            let similarity = |q: &str| Some(compared.vectors.get((true, text_hash(q)))?.with(&compared.question.wordings.first()?.0));
            let model = space.embedder.closeness();
            let bonus = within_window(learned_bonus(&self.learned()?, now_secs() / 86_400, model, similarity), &close, model);
            if !bonus.is_empty() {
                hits.iter_mut().for_each(|h| h.score += bonus.get(h.path).copied().unwrap_or(0.0));
                sort(&mut hits);
            }
        }
        Ok((hits, scale))
    }

    /// Whether what these numbers say is worth saying, and the share it comes from.
    fn level(&self, space: &Space, numbers: Numbers) -> Result<(Level, Option<f32>), String> {
        let usual = space.usual.read().map_err(poisoned)?;
        let share = usual.as_ref().map(|usual| usual.share(numbers));
        Ok(match (usual.as_ref(), share) {
            (Some(usual), Some(at)) => (usual.level(at), share),
            _ if numbers[0] >= space.embedder.closeness().answer => (Level::Answers, None),
            _ => (Level::Nothing, None),
        })
    }

    /// Asks the memory its own questions again, each without its note, when a tenth of the
    /// notes changed since the last time: see `silence`. Each one takes its turn among those
    /// that somebody waits for. Returns how many were asked.
    pub fn learn_usual(&self) -> Result<usize, String> {
        self.read_notes()?;
        // A model on its way will have other numbers.
        if self.wanted()?.is_some() {
            return Ok(0);
        }
        let rev = self.source.lock().map_err(poisoned)?.as_ref().map_or(0, |source| source.rev);
        let (notes, space) = (self.notes()?, self.space()?);
        let store = Store::loose(&self.base)?;
        // Nor when another process is still reading: what is close would not all be there.
        let unread = |vectors: &Vectors| self.missing(&notes, notes.sizes, &space.embedder, true, |name| vectors.row(name).is_some());
        if !store.usual_is_old(space.model.row())? || !unread(&*space.vectors.read().map_err(poisoned)?)?.is_empty() {
            return Ok(0);
        }
        let Some((questions, asked)) = notes.without_answer() else { return Ok(0) };
        let mut cases = Vec::with_capacity(questions.len());
        for (own, text) in &questions {
            let (now, desk) = self.at_desk()?;
            if !Arc::ptr_eq(&now, &space) {
                return Ok(0);
            }
            let question = self.read_question(&notes, &space, text)?;
            drop(desk);
            let vectors = space.vectors.read().map_err(poisoned)?;
            let beside = Compared::new(&question, &vectors).notes(&notes);
            let others = beside.iter().filter(|(path, held, ..)| path != own && held.note.is_active());
            cases.push(numbers(others.map(|(.., common)| common)));
        }
        store.put_usual(space.model.row(), rev, &Usual::new(&cases, asked))?;
        self.read_notes()?;
        Ok(cases.len())
    }

    /// Gives back what only the reading of the notes needs.
    pub fn rest(&self) -> Result<(), String> {
        self.space().map(|space| space.embedder.rest())
    }

    /// The notes that answer a query asked `from` somewhere, best first, `want` of them if there
    /// are, and how many archived notes were passed over.
    pub fn find(&self, query: &str, with_archives: bool, want: usize, from: &Place) -> Result<(Vec<Found>, usize), String> {
        let _asking = self.asking();
        let notes = self.notes()?;
        if notes.passages().next().is_none() {
            return Err(format!("no indexable note under {}", self.base.display()));
        }
        let (space, desk) = self.at_desk()?;
        let question = self.read_question(&notes, &space, query)?;
        drop(desk);
        let (mut found, mut hidden) = (Vec::<Found>::new(), 0);
        let vectors = space.vectors.read().map_err(poisoned)?;
        let compared = Compared::new(&question, &vectors);
        let (hits, scale) = self.hits(&notes, &space, &compared, from)?;
        for hit in hits.iter().take(40) {
            if found.len() == want {
                break;
            }
            let mut shown = hit;
            if !with_archives && !hit.held.note.is_active() {
                hidden += 1;
                // It is no longer true, and the question is about it: the note that took
                // its place answers, and says what it replaced.
                let Some(now) = successor(hit.path, hit.held.field("superseded_by"), hits.iter().map(|h| h.path)) else { continue };
                let Some(now) = hits.iter().find(|h| h.path == now && h.held.note.is_active()) else { continue };
                shown = now;
            }
            if found.iter().all(|f| f.path != shown.path) {
                let (ordinal, piece) = compared.passage(shown, scale);
                // The first one speaks for the memory, which was asked whether it knows: for all
                // that can be shown, and for the note it took the place of, if it did. The
                // others have to be worth it by themselves.
                let own = std::iter::once(&hit.common);
                let shown_too = hits.iter().filter(|h| found.is_empty() && (with_archives || h.held.note.is_active())).map(|h| &h.common);
                let (level, share) = self.level(&space, numbers(own.chain(shown_too)))?;
                found.push(Found {
                    path: shown.path.to_string(),
                    score: hit.score,
                    cosine: hit.common.cosine.unwrap_or(0.0),
                    level,
                    share,
                    ordinal,
                    piece,
                    held: Arc::clone(shown.held),
                });
            }
        }
        let first = query.split(OTHER).next().unwrap_or(query);
        self.searched.lock().map_err(poisoned)?.push((now_secs(), first.to_string(), found.iter().take(5).map(|f| f.held.id).collect()));
        Ok((found, hidden))
    }

    /// Writes down what was searched for. After the answer: nobody waits for it, and a
    /// memory that cannot be written to still answers.
    pub fn write_searches(&self) -> Result<(), String> {
        let searched = std::mem::take(&mut *self.searched.lock().map_err(poisoned)?);
        if searched.is_empty() {
            return Ok(());
        }
        let _working = self.working();
        Store::loose(&self.base)?.put_searches(&searched)
    }

    pub fn search(&self, query: &str, with_archives: bool, from: &Place) -> Result<String, String> {
        let (found, hidden) = self.find(query, with_archives, 5, from)?;
        let hopeless = found.first().is_some_and(|f| f.level < Level::Related);
        let mut out = String::new();
        for f in found.iter().take(5) {
            let note = &f.held.note;
            let state = if note.is_active() { "" } else { " [archived]" };
            let verified = note.field("verified").map(|d| format!(" verified {d}")).unwrap_or_default();
            out.push_str(&format!("{:.3}  {}{state}{verified}\n       {}\n", f.score, f.path, note.field("description").unwrap_or("(no description)")));
            if let Some(text) = f.held.passage(f.ordinal, f.piece, 180) {
                out.push_str(&format!("       \"{}\"\n", text.trim().replace('\n', " ")));
            }
        }
        if hopeless {
            out.push_str(HOPELESS);
        }
        if hidden > 0 {
            out.push_str(&format!("({hidden} archived note(s) hidden, `--archives` shows them)\n"));
        }
        Ok(out)
    }

    /// The `n` best passages, bounded to `max_chars` in total.
    /// Each has `each` characters at most.
    pub fn answer(&self, query: &str, n: usize, max_chars: usize, each: usize, from: &Place) -> Result<Vec<Passage>, String> {
        let mut out = Vec::new();
        let mut used = 0usize;
        let notes = self.notes()?;
        for f in self.find(query, false, n, from)?.0 {
            if out.len() == n {
                break;
            }
            let room = max_chars.saturating_sub(used);
            if room < 200 {
                break;
            }
            let Some(text) = f.held.passage(f.ordinal, f.piece, room.min(each)) else { continue };
            used += text.chars().count();
            out.push(Passage {
                name: f.held.field("name").to_string(),
                description: f.held.field("description").to_string(),
                replaced: notes.texts().replaced.get(&f.path).cloned(),
                path: f.path,
                score: f.score,
                cosine: f.cosine,
                level: f.level,
                share: f.share,
                ordinal: f.ordinal,
                verified: f.held.note.field("verified").map(str::to_string),
                text,
            });
        }
        Ok(out)
    }

    /// The notes worth reading with the one at `path`, closest first, by their closest passages.
    pub fn near(&self, path: &str) -> Result<Vec<(String, f32)>, String> {
        let (notes, space) = (self.notes()?, self.space()?);
        let vectors = space.vectors.read().map_err(poisoned)?;
        let of = |held: &Held| held.parts.iter().filter_map(|p| vectors.get((false, p.hash))).collect::<Vec<Vector>>();
        let ours = notes.by_path.get(path).map(|held| of(held)).unwrap_or_default();
        let closest = |held: &Held| of(held).into_iter().flat_map(|v| ours.iter().map(move |o| o.cosine(v))).reduce(f32::max);
        let others = notes.by_path.iter().filter(|(other, _)| *other != path);
        let enough = space.embedder.closeness().lesson;
        let mut found: Vec<(String, f32)> = others.filter_map(|(other, held)| Some((other.clone(), closest(held).filter(|c| *c >= enough)?))).collect();
        found.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        Ok(found)
    }

    /// The active note closest to a text, among those that are embedded.
    pub fn nearest_active(&self, text: &str) -> Result<Option<(String, f32)>, String> {
        let _asking = self.asking();
        if self.vectors()? == 0 {
            return Ok(None);
        }
        let (space, desk) = self.at_desk()?;
        let vector = space.embedder.encode(&space.embedder.document_text(text))?;
        drop(desk);
        let notes = self.notes()?;
        let vectors = space.vectors.read().map_err(poisoned)?;
        let active = notes.passages().filter(|(_, held, _)| held.note.is_active());
        let close = active.filter_map(|(path, _, p)| Some((path, vectors.get((false, p.hash))?.with(&vector))));
        Ok(close.max_by(|a, b| a.1.total_cmp(&b.1)).map(|(path, close)| (path.to_string(), close)))
    }

    /// The cosine from which two notes say the same, for the model that answers.
    pub fn duplicate(&self) -> Result<f32, String> {
        self.space().map(|space| number("KEPT_DUP", space.embedder.closeness().duplicate))
    }

    /// Pairs of active notes with two passages above `threshold`, closest first, and how
    /// many passages were compared: an empty result can be told from notes not embedded.
    pub fn duplicates(&self, threshold: f32) -> Result<(usize, Vec<crate::duplicates::Pair>), String> {
        let (notes, space) = (self.notes()?, self.space()?);
        let vectors = space.vectors.read().map_err(poisoned)?;
        let active = notes.passages().filter(|(_, held, _)| held.note.is_active());
        let chunks: Vec<(&str, Vector)> = active.filter_map(|(path, _, p)| Some((path, vectors.get((false, p.hash))?))).collect();
        Ok((chunks.len(), crate::duplicates::near_duplicates(&chunks, threshold)))
    }
}

/// What tells the model of a directory from any other.
pub fn identity(dir: &Path) -> Result<Identity, String> {
    identity_of(&Embedder::load(dir)?)
}

fn identity_of(embedder: &Embedder) -> Result<Identity, String> {
    let dir = embedder.dir();
    let said = |e: std::io::Error| format!("{}: {e}: run `kept init`", dir.display());
    // Two names for the weights: ours, and the one of the exports on Hugging Face. And the
    // two graphs of the model that is ours.
    let files = ["model.onnx", "model.onnx.data", "model.onnx_data", models::NOTES, models::QUESTIONS].map(|name| dir.join(name));
    let (mut size, mut sample) = (0, Vec::new());
    for file in files.iter().filter(|f| f.exists()) {
        let (file, length) = std::fs::File::open(file).and_then(|f| f.metadata().map(|m| (f, m.len()))).map_err(said)?;
        size += length;
        // A few stretches of the file: a model trained again has the same size, and other
        // weights everywhere.
        for n in 0..16 {
            let mut stretch = [0; 4096];
            let read = std::os::unix::fs::FileExt::read_at(&file, &mut stretch, length / 16 * n).map_err(said)?;
            sample.extend_from_slice(&stretch[..read]);
        }
    }
    let pooling = embedder.pooling().map_or("none".into(), |pooling| format!("{pooling:?}").to_lowercase());
    // Empty when the model has no prefixes, as 0.7 wrote it.
    let prompts = match embedder.prompts() {
        p if p.query.is_empty() && p.document.is_empty() => String::new(),
        p => format!("{}|{}", p.query, p.document),
    };
    let before = weights(&format!("onnx-{size}"), &pooling, &prompts);
    Ok(Identity {
        name: dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        weights: format!("{before} {:032x}", fnv(&sample)),
        before,
        dim: embedder.dim(),
        dir: dir.to_path_buf(),
    })
}

fn number(key: &str, default: f32) -> f32 {
    std::env::var(key).ok().and_then(|v| v.parse().ok()).unwrap_or(default)
}

fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// The note among `paths` that took the place of `old`: `by` is what it says of it. The one
/// of its project when several share the name, since that is where `supersede` writes.
pub fn successor<'a>(old: &str, by: &str, paths: impl Iterator<Item = &'a str>) -> Option<&'a str> {
    let project = |path: &str| path.rsplit_once('/').map(|(p, _)| p.to_string());
    let wanted = crate::check::link_key(by);
    let mut named: Vec<&str> = paths.filter(|p| *p != old && link_to(p) == wanted).collect();
    match named.iter().position(|p| project(p) == project(old)) {
        Some(i) => Some(named.swap_remove(i)),
        None => (named.len() == 1).then(|| named[0]),
    }
}

/// What other notes link to a note by: its file name.
pub fn link_to(path: &str) -> String {
    crate::check::link_key(&Path::new(path).file_stem().unwrap_or_default().to_string_lossy())
}

/// What a note says, for a list.
pub fn one_line(file: &Path, note: &Note) -> String {
    format!("- {}: {}\n", crate::hot::display_name(file, note), note.field("description").unwrap_or_default())
}

/// Held while the warm process works, so that the mark in the menu bar moves. The word
/// goes to a socket nobody may be listening to, and costs a few microseconds.
pub struct Working {
    tray: PathBuf,
}

/// How many of them are held in this process.
pub static AT_WORK: AtomicUsize = AtomicUsize::new(0);

impl Working {
    fn start(tray: PathBuf) -> Self {
        let working = Working { tray };
        if AT_WORK.fetch_add(1, Ordering::SeqCst) == 0 {
            working.say(b"busy");
        }
        working
    }

    fn say(&self, word: &[u8]) {
        if let Ok(s) = std::os::unix::net::UnixDatagram::unbound() {
            let _ = s.set_nonblocking(true);
            let _ = s.send_to(word, &self.tray);
        }
    }
}

impl Drop for Working {
    fn drop(&mut self) {
        if AT_WORK.fetch_sub(1, Ordering::SeqCst) == 1 {
            self.say(b"rest");
        }
    }
}

fn poisoned<T>(_: T) -> String {
    "poisoned lock".to_string()
}
