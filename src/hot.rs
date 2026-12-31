//! The hot index: one generated `MEMORY.md` per project.
//!
//! It is the file a session loads at start, so it is bounded: past `BOUND` bytes it
//! dilutes attention instead of guiding it. When it overflows, notes leave from the
//! oldest verified to the newest until it fits, project notes first, then references,
//! then ways of working, and one line says how many are missing. Notes about the user
//! and the shared notes of the family never leave.
//!
//! A project named `common` inside a family is listed in the hot index of every
//! sibling project.

use crate::note::Note;
use crate::store::{Entry, Store};
use std::path::{Path, PathBuf};

/// Past this size the index loaded at every session dilutes attention.
pub const BOUND: usize = 17408;

/// Name of the project shared by a whole family.
pub const COMMON: &str = "common";

/// Loading order: durable knowledge first, ongoing projects last.
const STRATA: [(&str, &str); 4] = [("reference", "Durable knowledge"), ("feedback", "Ways of working"), ("user", "About the user"), ("project", "Projects")];

/// Order in which the types leave an overflowing index; the others never leave.
const LEAVING: [&str; 3] = ["project", "reference", "feedback"];

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Line {
    name: String,
    description: String,
    date: String,
}

/// Whether a directory can hold notes: not a hidden one, nor the files an import replaced.
fn holds_notes(dir: &Path) -> bool {
    !dir.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.') || n == crate::paths::ORIGINALS)
}

/// The markdown files of notes under a directory, sorted, indexes excluded.
pub fn notes_of(dir: &Path) -> Vec<PathBuf> {
    find_notes(dir).0
}

/// The same, and what could not be listed.
pub fn find_notes(dir: &Path) -> (Vec<PathBuf>, Vec<String>) {
    let (mut out, mut unlisted) = (Vec::new(), Vec::new());
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let listing = match std::fs::read_dir(&d) {
            Ok(listing) => listing,
            Err(e) => {
                unlisted.push(format!("{}: {e}", d.display()));
                continue;
            }
        };
        for e in listing {
            let p = match e {
                Ok(e) => e.path(),
                Err(e) => {
                    unlisted.push(format!("{}: {e}", d.display()));
                    continue;
                }
            };
            if p.is_dir() {
                if holds_notes(&p) {
                    stack.push(p);
                }
            } else if p.extension().is_some_and(|x| x == "md") && p.file_name().is_some_and(|n| !n.to_string_lossy().starts_with("MEMORY")) {
                out.push(p);
            }
        }
    }
    out.sort();
    (out, unlisted)
}

/// The projects, as `family/project`, sorted.
pub fn projects(notes: &[Entry]) -> Vec<String> {
    crate::upkeep::projects(notes).into_keys().map(|(family, project)| format!("{family}/{project}")).collect()
}

pub fn display_name(path: &Path, note: &Note) -> String {
    note.field("name").map(str::to_string).unwrap_or_else(|| path.file_stem().unwrap_or_default().to_string_lossy().into_owned())
}

/// Civil date (UTC) of a timestamp, without a dependency (Howard Hinnant's algorithm).
pub fn ymd(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}")
}

/// The notes of a project, whatever their status.
fn of<'a>(notes: &'a [Entry], project: &str) -> impl Iterator<Item = &'a Entry> {
    let under = format!("{project}/");
    notes.iter().filter(move |e| e.key.starts_with(&under))
}

fn line(l: &Line) -> String {
    if l.description.is_empty() {
        format!("- {}", l.name)
    } else {
        format!("- {}: {}", l.name, l.description)
    }
}

fn line_of(note: &Note) -> Line {
    let of = |key| note.field(key).unwrap_or_default().trim().to_string();
    // Without a date, a note is among the first to leave.
    let date = note.field("verified").or_else(|| note.field("modified")).unwrap_or_default().to_string();
    Line { name: of("name"), description: of("description"), date }
}

/// The index text of a project (`family/project`), compacted under the bound.
pub fn render(notes: &[Entry], project: &str) -> String {
    let mut by_type: std::collections::BTreeMap<String, Vec<Line>> = Default::default();
    let mut archived = 0usize;
    for Entry { note, .. } in of(notes, project) {
        if note.is_active() {
            by_type.entry(note.field("type").unwrap_or("project").to_string()).or_default().push(line_of(note));
        } else {
            archived += 1;
        }
    }
    let known: Vec<&str> = STRATA.iter().map(|(t, _)| *t).collect();
    let mut strata: Vec<(String, String)> = STRATA.iter().map(|(t, l)| (t.to_string(), l.to_string())).collect();
    for t in by_type.keys() {
        if !known.contains(&t.as_str()) {
            strata.push((t.clone(), t.clone()));
        }
    }

    // Shared section of the family, for projects other than the shared one.
    let (family, project_name) = project.split_once('/').unwrap_or((project, ""));
    let mut common_lines: Vec<String> = Vec::new();
    if !project_name.is_empty() && project_name != COMMON {
        common_lines.extend(of(notes, &format!("{family}/{COMMON}")).filter(|e| e.note.is_active()).map(|e| line(&line_of(&e.note))));
        common_lines.sort();
    }

    let render_with = |masked: &std::collections::BTreeSet<Line>| -> String {
        let mut out = vec![format!("# Memory index, {project}"), String::new(), "Read a note: `kept read <name>`".to_string(), String::new()];
        for (t, label) in &strata {
            let Some(entries) = by_type.get(t) else { continue };
            let mut visible: Vec<&Line> = entries.iter().filter(|e| !masked.contains(e)).collect();
            visible.sort();
            if visible.is_empty() {
                continue;
            }
            out.push(format!("## {label}"));
            out.push(String::new());
            for e in visible {
                out.push(line(e));
            }
            out.push(String::new());
        }
        if !common_lines.is_empty() {
            out.push(format!("## Shared by {family}"));
            out.push(String::new());
            out.extend(common_lines.iter().cloned());
            out.push(String::new());
        }
        if !masked.is_empty() {
            out.push(format!("- {} older notes left out of the hot index, `kept search` finds them", masked.len()));
            out.push(String::new());
        }
        if archived > 0 {
            out.push(format!("<!-- {archived} archived note(s), outside the index, reachable with kept search --archives -->"));
        }
        let mut text = out.join("\n");
        while text.ends_with('\n') {
            text.pop();
        }
        text.push('\n');
        text
    };

    // Compaction: type by type, from the oldest to the newest.
    let mut candidates: Vec<Line> = Vec::new();
    for t in LEAVING {
        let mut entries = by_type.get(t).cloned().unwrap_or_default();
        entries.sort_by(|a, b| (&a.date, &a.name).cmp(&(&b.date, &b.name)));
        candidates.extend(entries);
    }
    let mut masked = std::collections::BTreeSet::new();
    let mut text = render_with(&masked);
    while text.len() > BOUND && masked.len() < candidates.len() {
        masked.insert(candidates[masked.len()].clone());
        text = render_with(&masked);
    }
    text
}

/// Writes the `MEMORY.md` of all the projects, or those that show the notes of one: itself,
/// and its whole family when it is the shared one. Returns them with their sizes in bytes.
///
/// Under the lock of the writers: of two processes that have just written a note, the last
/// one to write the index has seen both notes.
pub fn refresh(store: &mut Store, root: &Path, only: Option<&str>) -> Result<Vec<(String, usize)>, String> {
    store.transaction(|store| {
        let notes = store.all()?;
        let mut projects = projects(&notes);
        if let Some(only) = only {
            let family = only.strip_suffix(COMMON).filter(|family| family.ends_with('/'));
            projects.retain(|p| family.is_some_and(|family| p.starts_with(family)));
            if !projects.iter().any(|p| p == only) {
                projects.push(only.to_string());
            }
        }
        projects.into_iter().map(|p| write(root, &notes, &p).map(|size| (p, size))).collect()
    })
}

/// Writes one index if it changed. A project without notes has none to write, unless one is
/// there to be corrected.
fn write(root: &Path, notes: &[Entry], project: &str) -> Result<usize, String> {
    let path = root.join(project).join("MEMORY.md");
    let previous = std::fs::read_to_string(&path).ok();
    if previous.is_none() && of(notes, project).next().is_none() {
        return Ok(0);
    }
    let text = render(notes, project);
    let open_to_others = || std::fs::metadata(&path).is_ok_and(|m| std::os::unix::fs::PermissionsExt::mode(&m.permissions()) & 0o077 != 0);
    if previous.as_deref() != Some(text.as_str()) || open_to_others() {
        let written = crate::paths::own_dir(&root.join(project)).and_then(|_| crate::paths::own_file(&path, &text));
        written.map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(text.len())
}
