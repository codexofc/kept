//! What the maintenance commands say about the notes: they print what is found here.

use crate::store::event::{name_of, Event, Field, Kind, Status};
use crate::store::{Change, Entry};
use std::collections::BTreeMap;
use std::path::Path;

/// The path a note is printed as.
pub fn file_of(key: &str) -> String {
    format!("{key}.md")
}

/// The number of notes of each project, by family then project.
pub fn projects(notes: &[Entry]) -> BTreeMap<(&str, &str), usize> {
    let mut out = BTreeMap::new();
    for e in notes {
        let mut parts = e.key.splitn(3, '/');
        if let (Some(family), Some(project), Some(_)) = (parts.next(), parts.next(), parts.next()) {
            *out.entry((family, project)).or_default() += 1;
        }
    }
    out
}

/// The `.md` files under the root, which nothing reads once the notes are in the database.
pub fn stray_files(root: &Path) -> Vec<String> {
    crate::hot::notes_of(root).iter().map(|f| crate::paths::relative(f, root)).collect()
}

/// What deserves a review, by path.
#[derive(Default)]
pub struct Review {
    /// Active project notes not verified for more than sixty days, with their age.
    pub stale: Vec<(i64, String)>,
    /// Active notes past two thousand tokens: a journal that took the place of a note.
    pub long: Vec<(usize, String)>,
    /// Active notes without a verification date.
    pub undated: Vec<String>,
    /// Active notes without the questions they answer.
    pub unasked: Vec<String>,
}

/// `today` as `YYYY-MM-DD`.
pub fn review(notes: &[Entry], today: &str) -> Review {
    let today = days_from_ymd(today).unwrap_or(0);
    let mut out = Review::default();
    for e in notes.iter().filter(|e| e.note.is_active()) {
        let path = file_of(&e.key);
        match e.note.field("verified") {
            None => out.undated.push(path.clone()),
            Some(v) if e.note.field("type").unwrap_or("project") == "project" => {
                if let Some(age) = days_from_ymd(v).map(|days| today - days).filter(|&age| age > 60) {
                    out.stale.push((age, path.clone()));
                }
            }
            Some(_) => {}
        }
        if e.note.asks().is_empty() {
            out.unasked.push(path.clone());
        }
        let tokens = e.note.body().chars().count() / 4;
        if tokens > 2000 {
            out.long.push((tokens, path));
        }
    }
    out.stale.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    out.long.sort_by_key(|(tokens, _)| std::cmp::Reverse(*tokens));
    out
}

/// What to say of a memory whose last copy is more than two days older than its last change.
pub fn late_copy(last_copy: Option<&str>, last_change: Option<u64>) -> Option<String> {
    let change = crate::hot::ymd(last_change?);
    let Some(copy) = last_copy else { return Some("no copy of the memory in backups/, `kept status` says why".into()) };
    let late = days_from_ymd(&change)? - days_from_ymd(copy.get(..10)?)?;
    (late > 2).then(|| format!("the last copy is of {copy}, the last change of {change}: `kept status` says why"))
}

/// Civil days since the epoch for a `YYYY-MM-DD` date, without a dependency.
fn days_from_ymd(date: &str) -> Option<i64> {
    let mut it = date.split('-');
    let (y, m, d): (i64, i64, i64) = (it.next()?.parse().ok()?, it.next()?.parse().ok()?, it.next()?.parse().ok()?);
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146_097 + doe - 719_468)
}

/// One line per project, day, verb and note, in the order things happened.
pub fn written(changes: &[Change]) -> BTreeMap<String, Vec<String>> {
    let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for c in changes {
        let verb = match c.kind {
            Kind::Erase | Kind::Status(Status::Deleted) => "deleted",
            Kind::Put(_) if c.first => "added",
            _ => "modified",
        };
        let project = c.key.rsplit_once('/').map_or("", |(project, _)| project);
        let line = format!("{}  {verb:<9} {}", crate::hot::ymd(c.at), file_of(name_of(&c.key)));
        let lines = out.entry(project.to_string()).or_default();
        if !lines.contains(&line) {
            lines.push(line);
        }
    }
    out
}

/// What a write did to its note.
fn done(kind: &Kind) -> &'static str {
    match kind {
        Kind::Move { .. } => "moved",
        Kind::Put(_) => "written",
        Kind::Append { .. } => "completed",
        Kind::Status(Status::Active) => "restored",
        Kind::Status(Status::Archived { .. }) => "archived",
        Kind::Status(Status::Deleted) => "deleted",
        Kind::Set { field: Field::Verified, .. } => "verified",
        Kind::Set { .. } => "described",
        Kind::Relink { .. } => "relinked",
        Kind::Erase => "erased",
        // Not writes to the note.
        Kind::Learn { .. } => "confirmed",
        Kind::Questions { .. } => "questioned",
    }
}

/// What the writes did to their note, newest first, one line each.
pub fn provenance(changes: &[Change]) -> Vec<String> {
    changes.iter().rev().map(|c| format!("{}  {}", crate::hot::ymd(c.at), done(&c.kind))).collect()
}

/// Everything written to a note, newest first, with the texts: the versions nobody has
/// settled are said, and what was there before can be taken back.
pub fn history(events: &[Event]) -> String {
    let state = crate::store::fold::fold(events);
    let mut out = String::new();
    for (i, e) in events.iter().enumerate().rev() {
        let text = match &e.kind {
            Kind::Move { to } => Some(file_of(to)),
            Kind::Put(content) => Some(content.body.clone()),
            Kind::Append { text, .. } => Some(text.clone()),
            Kind::Learn { .. } | Kind::Questions { .. } => continue,
            _ => None,
        };
        let rival = if state.versions.len() > 1 && state.versions.contains(&i) { ", in conflict" } else { "" };
        out.push_str(&format!("## {} {}{rival}\n\n", crate::hot::ymd(e.at), done(&e.kind)));
        if let Kind::Put(content) = &e.kind {
            out.push_str(&format!("{}\n\n", content.description));
        }
        if let Some(text) = text {
            out.push_str(&format!("{}\n\n", text.trim_end()));
        }
    }
    out
}
