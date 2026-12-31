//! Corpus validation.
//!
//! Every frontmatter field has a reader here.

use crate::note::Note;
use crate::store::event::name_of;
use crate::store::Entry;
use crate::upkeep::file_of;
use std::collections::{BTreeMap, BTreeSet};

/// Recognised note types. They decide the stratum of the hot index.
pub const TYPES: [&str; 4] = ["user", "feedback", "project", "reference"];

/// A problem found on a note.
#[derive(Debug, Clone)]
pub struct Finding {
    pub path: String,
    pub message: String,
}

impl Finding {
    pub fn new(path: &str, message: impl Into<String>) -> Self {
        Finding { path: path.to_string(), message: message.into() }
    }
}

/// Checks that only need one note.
pub fn check_note(path: &str, note: &Note) -> Vec<Finding> {
    let mut out = Vec::new();

    // Naming: the last part of the path in lowercase ASCII, digits and dashes, without a
    // type prefix. A name that drifts ends up linked under two spellings and searched
    // under three.
    let stem = path.rsplit('/').next().unwrap_or(path);
    let stem = stem.strip_suffix(".md").unwrap_or(stem);
    let kebab = !stem.is_empty()
        && stem.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && !stem.starts_with('-')
        && !stem.ends_with('-')
        && !stem.contains("--");
    if !kebab {
        out.push(Finding::new(path, "name outside the convention: lowercase ASCII, digits and dashes only"));
    }
    if ["project-", "feedback-", "reference-", "user-"].iter().any(|p| stem.starts_with(p)) {
        out.push(Finding::new(path, "type prefix in the name: the type belongs in the frontmatter"));
    }

    // The description decides relevance in the hot index.
    if note.field("description").is_none() {
        out.push(Finding::new(path, "missing `description` field"));
    }

    if let Some(kind) = note.field("type") {
        if !TYPES.contains(&kind) {
            out.push(Finding::new(path, format!("unknown type `{kind}`, expected one of {TYPES:?}")));
        }
    }

    // Facts are replaced, never lost: an archived note names its successor.
    if note.field("status") == Some("archived") && note.field("superseded_by").is_none() {
        out.push(Finding::new(path, "archived without `superseded_by`: the fact leaves the index with no successor"));
    }

    out
}

/// Everything `kept check` can say of the notes without a model. `strays` are the files
/// nothing reads.
pub fn check_notes(notes: &[Entry], strays: &[String]) -> Vec<Finding> {
    let corpus: Vec<(String, Note)> = notes.iter().map(|e| (file_of(&e.key), e.note.clone())).collect();
    let mut out: Vec<Finding> = corpus.iter().flat_map(|(path, note)| check_note(path, note)).collect();
    out.extend(check_corpus(&corpus));
    for (path, note) in &corpus {
        if let Some(status) = note.field("status") {
            if !["active", "archived"].contains(&status) {
                out.push(Finding::new(path, format!("unknown status `{status}`, expected active or archived")));
            }
        }
        for pin in note.field("depends_on").unwrap_or_default().split(',') {
            if let Some((tool, pinned)) = pin.trim().split_once(' ') {
                let pinned = pinned.trim().trim_end_matches(".x");
                if let Some(current) = installed_version(tool).filter(|current| !current.starts_with(pinned)) {
                    out.push(Finding::new(path, format!("pinned on {tool} {pinned}, installed {current}, re-verify")));
                }
            }
        }
    }
    out.extend(notes.iter().filter_map(|e| Some(Finding::new(&file_of(&e.key), format!("in conflict: {}", settle(e)?)))));
    out.extend(strays.iter().map(|path| Finding::new(path, STRAY)));
    out
}

/// What two machines disagree about in a note, and how to settle it.
pub fn settle(e: &Entry) -> Option<String> {
    let name = name_of(&e.key);
    if let Some(asked) = &e.asked {
        return Some(format!("another note is {asked}.md, `kept move {name} <family/project>/<name>` gives this one a name of its own"));
    }
    e.conflict.then(|| format!("it was changed twice apart, `kept history {name}` shows both, `kept edit {name}` settles it"))
}

/// What is said of a file nothing reads.
pub const STRAY: &str = "not read: `kept import` takes it in";

/// Installed version of a tool, to compare with pinned `depends_on` fields.
fn installed_version(tool: &str) -> Option<String> {
    let out = std::process::Command::new(tool).arg("--version").output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let mut it = text.split(|c: char| !(c.is_ascii_digit() || c == '.')).filter(|s| s.contains('.') && s.chars().next().is_some_and(|c| c.is_ascii_digit()));
    it.next().map(|s| s.trim_matches('.').to_string())
}

/// Checks that need the whole corpus.
pub fn check_corpus(notes: &[(String, Note)]) -> Vec<Finding> {
    let mut out = Vec::new();

    // The name is the target of `[[links]]`, so two homonyms make every link to it
    // ambiguous.
    let mut by_name: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (path, note) in notes {
        if let Some(name) = note.field("name") {
            by_name.entry(name).or_default().push(path);
        }
    }
    for (name, paths) in &by_name {
        if paths.len() > 1 {
            out.push(Finding::new(paths[0], format!("name `{name}` shared with {}", paths[1..].join(", "))));
        }
    }

    // A link may target the `name` field or the file stem, with `_` or `-`, in any
    // case: they are the same notes.
    let mut known: BTreeSet<String> = BTreeSet::new();
    for (path, note) in notes {
        if let Some(name) = note.field("name") {
            known.insert(link_key(name));
        }
        let stem = path.rsplit('/').next().unwrap_or(path);
        known.insert(link_key(stem.strip_suffix(".md").unwrap_or(stem)));
    }
    for (path, note) in notes {
        for target in wiki_links(note.body()) {
            if !known.contains(&link_key(target)) {
                out.push(Finding::new(path, format!("dangling link: [[{target}]]")));
            }
        }
    }
    out
}

/// Comparable form of a note name: lowercase letters and digits only.
pub fn link_key(name: &str) -> String {
    name.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// Targets of `[[name]]`, `[[name|alias]]` and `[[name#section]]` links.
pub(crate) fn wiki_links(body: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = body;
    while let Some(open) = rest.find("[[") {
        let after = &rest[open + 2..];
        match after.find("]]") {
            Some(close) => {
                let raw = &after[..close];
                out.push(raw.split(['|', '#']).next().unwrap_or(raw).trim());
                rest = &after[close + 2..];
            }
            None => break,
        }
    }
    out
}
