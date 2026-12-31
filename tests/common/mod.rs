//! What several tests need: notes called by their place, as a person does.
use kept::store::event::{Kind, Seen};
use kept::store::{Store, Uuid};
use std::collections::HashMap;

/// The note that is at a place, or was the last to be deleted there.
pub fn at(store: &Store, key: &str) -> Option<Uuid> {
    let (project, name) = key.rsplit_once('/')?;
    store.find_deleted(name, Some(project)).ok().map(|e| e.id)
}

/// Writes to the notes at these places, which are created there if there is none.
pub fn write(store: &mut Store, writes: &[(String, Kind)], seen: Option<&Seen>) -> Result<(), String> {
    let (mut notes, mut out) = (HashMap::new(), Vec::new());
    for (key, kind) in writes {
        let note = *notes.entry(key).or_insert_with(|| {
            at(store, key).unwrap_or_else(|| {
                let note = Uuid::now();
                out.push((note, Kind::Move { to: key.clone() }));
                note
            })
        });
        out.push((note, kind.clone()));
    }
    store.append(&out, seen)
}
