//! The merge rule. The state of a note is a function of the set of its events, so it
//! does not depend on the order they arrived in, nor on which machine computes it.
//!
//! The principle: a write that had seen another one overrides it; two writes that had
//! not seen each other never cancel each other silently.

use super::event::{Content, Event, Field, Kind, Status, Uuid};
use std::collections::BTreeSet;

#[derive(Debug, Clone)]
pub struct State {
    /// `None` when the note was erased or has not arrived yet.
    pub note: Option<Content>,
    /// Where it was asked to stand, `None` before that has arrived. Others may have asked for
    /// the same place, see `names`.
    pub place: Option<String>,
    pub status: Status,
    pub conflict: bool,
    /// The rewrites nobody has settled, as indexes into the events, the one shown first.
    pub versions: Vec<usize>,
    /// The events an erase empties.
    pub erased: Vec<usize>,
}

/// The events of `of` that no other event of `of` had seen.
fn latest<'a>(of: &[(usize, &'a Event)]) -> Vec<(usize, &'a Event)> {
    of.iter().filter(|(i, e)| !of.iter().any(|(j, other)| i != j && other.saw(e))).copied().collect()
}

fn order(e: &Event) -> (u64, Uuid, u64) {
    (e.hlc, e.device, e.seq)
}

pub fn fold(events: &[Event]) -> State {
    let erases: Vec<&Event> = events.iter().filter(|e| e.kind == Kind::Erase).collect();
    // Not its place: a note that is gone still has to be named.
    let kept = |e: &Event| matches!(e.kind, Kind::Erase | Kind::Move { .. });
    let is_erased = |e: &Event| !kept(e) && erases.iter().any(|x| !e.saw(x));
    let erased = (0..events.len()).filter(|&i| is_erased(&events[i])).collect();
    let live: Vec<(usize, &Event)> = events.iter().enumerate().filter(|(_, e)| e.kind != Kind::Erase && !is_erased(e)).collect();

    // The place: the last move, and a disagreement if another one had not seen it.
    let moves: Vec<(usize, &Event)> = live.iter().filter(|(_, e)| matches!(e.kind, Kind::Move { .. })).copied().collect();
    let moves = latest(&moves);
    let place = moves.iter().map(|(_, e)| *e).max_by_key(|e| order(e));
    let two_places = moves.iter().any(|(_, e)| Some(&e.kind) != place.map(|p| &p.kind));
    let place = place.and_then(|e| if let Kind::Move { to } = &e.kind { Some(to.clone()) } else { None });

    // The text: a rewrite that saw another beats it, whatever their clocks.
    let puts: Vec<(usize, &Event)> = live.iter().filter(|(_, e)| matches!(e.kind, Kind::Put(_))).copied().collect();
    let mut versions = latest(&puts);
    versions.sort_by_key(|(_, e)| std::cmp::Reverse(order(e)));
    let Some(&(_, shown)) = versions.first() else {
        return State { note: None, place, status: Status::Active, conflict: false, versions: Vec::new(), erased };
    };
    let Kind::Put(content) = &shown.kind else { unreachable!("filtered above") };
    let mut note = content.clone();
    let mut conflict = two_places || versions.iter().any(|(_, e)| e.kind != shown.kind);

    // What the rewrite had not seen goes on top of it.
    let mut unseen: Vec<&Event> = live.iter().map(|(_, e)| *e).filter(|e| !shown.saw(e)).collect();
    unseen.sort_by_key(|e| order(e));
    for e in unseen {
        match &e.kind {
            Kind::Append { text, verified } => {
                let end = if note.body.ends_with('\n') { "\n" } else { "" };
                note.body = format!("{}\n\n{}{end}", note.body.trim_end_matches('\n'), text.trim());
                note.verified = note.verified.max(Some(verified.clone()));
            }
            Kind::Relink { from, to } => note.body = crate::lifecycle::relink(&note.body, from, to).0,
            Kind::Set { field: Field::Verified, value } => note.verified = note.verified.max(Some(value.clone())),
            Kind::Set { field: Field::Source, value } => note.source = Some(value.clone()),
            Kind::Set { field: Field::DependsOn, value } => note.depends_on = Some(value.clone()),
            Kind::Set { field: Field::Asks, value } => note.asks = super::event::questions(value),
            Kind::Move { .. } | Kind::Put(_) | Kind::Status(_) | Kind::Erase | Kind::Learn { .. } | Kind::Questions { .. } => {}
        }
    }

    // The status: hiding a note only applies when nobody was changing it meanwhile.
    let statuses: Vec<(usize, &Event)> = live.iter().filter(|(_, e)| matches!(e.kind, Kind::Status(_))).copied().collect();
    let last: Vec<(&Event, &Status)> =
        latest(&statuses).into_iter().filter_map(|(_, e)| if let Kind::Status(s) = &e.kind { Some((e, s)) } else { None }).collect();
    let hides: Vec<&(&Event, &Status)> = last.iter().filter(|(_, s)| **s != Status::Active).collect();
    let changed_meanwhile =
        hides.iter().any(|(h, _)| live.iter().any(|(_, c)| matches!(c.kind, Kind::Put(_) | Kind::Append { .. } | Kind::Move { .. }) && !h.saw(c) && !c.saw(h)));
    let mut status = Status::Active;
    if hides.len() < last.len() {
        // Someone brought it back: a disagreement only if another hides it.
        conflict |= !hides.is_empty();
    } else if changed_meanwhile {
        conflict = true;
    } else if let Some((_, s)) = hides.iter().max_by_key(|(e, s)| (**s != Status::Deleted, order(e))) {
        status = **s;
    }
    State { note: Some(note), place, status, conflict, versions: versions.into_iter().map(|(i, _)| i).collect(), erased }
}

/// The name each note of a project gets, from the ones they ask for, in the same order. Two
/// machines may have created or moved two notes under one name: both stay, the oldest has the
/// name and the others the first number that nobody asks for. A function of the set, so it is
/// the same on every machine.
pub fn names(asked: &[(Uuid, &str)]) -> Vec<String> {
    let mut taken: BTreeSet<String> = asked.iter().map(|(_, name)| name.to_string()).collect();
    let mut first = BTreeSet::new();
    let mut by_age: Vec<usize> = (0..asked.len()).collect();
    by_age.sort_by_key(|&i| asked[i].0);
    let mut out = vec![String::new(); asked.len()];
    for i in by_age {
        let name = asked[i].1;
        out[i] = if first.insert(name) {
            name.to_string()
        } else {
            (2..).map(|n| format!("{name}-{n}")).find(|free| taken.insert(free.clone())).expect("numbers do not end")
        };
    }
    out
}
