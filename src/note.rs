//! A note: its frontmatter and its body.
//!
//! The frontmatter is the contract of the memory. It carries what decides freshness
//! (`verified`), visibility (`status`) and relevance (`description`).

use std::collections::BTreeMap;

/// Frontmatter fields and body of a note. Owned strings: a note outlives the buffer
/// it was parsed from.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Note {
    fields: BTreeMap<String, String>,
    body: String,
}

impl Note {
    pub fn new(fields: BTreeMap<String, String>, body: String) -> Self {
        Note { fields, body }
    }

    /// Parses a note. A file without frontmatter is still a note, with no fields:
    /// refusing it would make it invisible, which is worse.
    pub fn parse(raw: &str) -> Self {
        let (header, body) = split_header(raw);
        let mut fields = BTreeMap::new();
        for line in header.lines() {
            // A key without a value is not a field.
            let Some((key, value)) = parse_field(line).filter(|(_, value)| !value.is_empty()) else {
                continue;
            };
            // A root-level field wins over a nested homonym.
            let root = !line.starts_with([' ', '\t']);
            if root || !fields.contains_key(&key) {
                fields.insert(key, value);
            }
        }
        Note { fields, body: body.trim_start_matches('\n').to_string() }
    }

    /// The lines of the header that `parse` leaves out although they say something: an item
    /// of a list, a comment, a folded text, a field given twice.
    pub fn unread(raw: &str) -> Vec<&str> {
        let note = Self::parse(raw);
        let read = |line: &str| match parse_field(line) {
            Some((key, value)) => value.is_empty() || note.field(&key) == Some(&value),
            None => line.trim().is_empty(),
        };
        split_header(raw).0.lines().filter(|line| !read(line)).collect()
    }

    /// The note as a file, which `parse` reads back the same.
    pub fn render(&self) -> String {
        let known = ORDER.iter().filter_map(|key| self.fields.get_key_value(*key));
        let others = self.fields.iter().filter(|(key, _)| !ORDER.contains(&key.as_str()));
        let header: String = known.chain(others).map(|(key, value)| format!("{key}: {}\n", quote(value))).collect();
        format!("---\n{header}---\n\n{}", self.body)
    }

    pub fn field(&self, key: &str) -> Option<&str> {
        self.fields.get(key).map(String::as_str)
    }

    pub fn fields(&self) -> &BTreeMap<String, String> {
        &self.fields
    }

    /// The same note, with this field if it did not have it.
    pub fn or(mut self, key: &str, value: &str) -> Self {
        self.fields.entry(key.to_string()).or_insert_with(|| value.to_string());
        self
    }

    pub fn body(&self) -> &str {
        &self.body
    }

    /// The questions somebody who forgot the note would ask about its subject. Whoever wrote
    /// it gave them, in the field `asks`, separated by ` | `.
    pub fn asks(&self) -> Vec<&str> {
        self.field("asks").unwrap_or_default().split(" | ").map(str::trim).filter(|q| !q.is_empty()).collect()
    }

    /// A note without `status` is active.
    pub fn is_active(&self) -> bool {
        self.field("status") != Some("archived")
    }
}

/// The fields kept writes, in the order of a file. The others come after them.
const ORDER: [&str; 8] = ["name", "description", "type", "status", "verified", "depends_on", "superseded_by", "source"];

/// The header, empty when there is none, and what follows it.
fn split_header(raw: &str) -> (&str, &str) {
    raw.strip_prefix("---\n").and_then(|rest| rest.split_once("\n---")).unwrap_or(("", raw))
}

/// Reads one `key: value` line. Nested lines are read too, flattened to one level,
/// so a `type` under a `metadata:` block is still found.
fn parse_field(line: &str) -> Option<(String, String)> {
    if line.trim_start().starts_with('#') {
        return None;
    }
    let (key, value) = line.split_once(':')?;
    let key = key.trim();
    if key.is_empty() || !key.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '-') {
        return None;
    }
    Some((key.to_string(), unquote(value.trim())))
}

/// A value without the quotes around it. Two quoted words at the two ends are not that:
/// inside, a quote is escaped.
fn unquote(value: &str) -> String {
    for (mark, escaped) in [("\"", "\\\""), ("'", "''")] {
        if let Some(inside) = value.strip_prefix(mark).and_then(|v| v.strip_suffix(mark)) {
            if !inside.replace(escaped, "").contains(mark) {
                return inside.replace(escaped, mark);
            }
        }
    }
    value.to_string()
}

/// A value as the header holds it: on one line, quoted when a YAML reader or `parse` would
/// take it for something else.
pub fn quote(value: &str) -> String {
    let v = value.replace(['\n', '\r'], " ");
    let taken = v.contains(": ") || v.ends_with(':') || v.starts_with('#') || (v.starts_with('[') && !v.starts_with("[["));
    if taken || unquote(v.trim()) != v {
        format!("\"{}\"", v.replace('"', "\\\""))
    } else {
        v
    }
}
