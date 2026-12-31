//! The merge rule: what a note becomes when several machines wrote it without seeing
//! each other. No machine and no database here, only events.
use kept::store::event::{Content, Event, Kind, Seen, Status, Uuid};
use kept::store::fold::{fold, names, State};
use std::collections::{BTreeMap, BTreeSet};

/// The machine of this letter.
fn device(name: &str) -> Uuid {
    Uuid(name.bytes().next().unwrap().into())
}

fn seen(of: &[(&str, u64)]) -> Seen {
    of.iter().map(|(d, s)| (device(d), *s)).collect()
}

fn ev(from: &str, seq: u64, hlc: u64, kind: Kind, known: &[(&str, u64)]) -> Event {
    Event { device: device(from), seq, uuid: Uuid::default(), hlc, at: 0, note: Uuid(1), kind, seen: seen(known) }
}

fn to(place: &str) -> Kind {
    Kind::Move { to: place.into() }
}

fn put(body: &str) -> Kind {
    Kind::Put(Content { body: body.into(), kind: "project".into(), ..Content::default() })
}

fn append(text: &str) -> Kind {
    Kind::Append { text: text.into(), verified: "2026-01-02".into() }
}

fn body(s: &State) -> &str {
    &s.note.as_ref().expect("a note").body
}

const ARCHIVED: Status = Status::Archived { by: None };

#[test]
fn two_appends_are_both_kept() {
    let s = fold(&[ev("a", 1, 1, put("start"), &[]), ev("b", 1, 6, append("from B"), &[("a", 1)]), ev("a", 2, 5, append("from A"), &[("a", 1)])]);
    assert_eq!(body(&s), "start\n\nfrom A\n\nfrom B");
    assert_eq!(s.note.unwrap().verified.as_deref(), Some("2026-01-02"));
    assert!(!s.conflict);
}

#[test]
fn an_append_survives_a_rewrite_that_had_not_seen_it() {
    let start = ev("a", 1, 1, put("start"), &[]);
    let added = ev("b", 1, 5, append("added"), &[("a", 1)]);
    let s = fold(&[start.clone(), added.clone(), ev("a", 2, 9, put("rewritten"), &[("a", 1)])]);
    assert_eq!((body(&s), s.conflict), ("rewritten\n\nadded", false));
    let s = fold(&[start, added, ev("a", 2, 9, put("rewritten"), &[("a", 1), ("b", 1)])]);
    assert_eq!(body(&s), "rewritten", "an author who saw the paragraph chose to drop it");
}

#[test]
fn of_two_rewrites_the_latest_shows_and_the_note_is_in_conflict() {
    let mut events = vec![ev("a", 1, 1, put("start"), &[]), ev("a", 2, 5, put("A"), &[("a", 1)]), ev("b", 1, 6, put("B"), &[("a", 1)])];
    let s = fold(&events);
    assert_eq!((body(&s), s.conflict), ("B", true));
    assert_eq!(s.versions, vec![2, 1], "the one shown, then the other");
    events.push(ev("a", 3, 7, put("both"), &[("a", 2), ("b", 1)]));
    let s = fold(&events);
    assert_eq!((body(&s), s.conflict), ("both", false));
}

#[test]
fn two_identical_rewrites_are_not_a_conflict() {
    let s = fold(&[ev("a", 1, 5, put("same"), &[]), ev("b", 1, 6, put("same"), &[])]);
    assert_eq!((body(&s), s.conflict), ("same", false));
}

#[test]
fn a_rewrite_that_saw_the_other_wins_whatever_the_clock() {
    let s = fold(&[ev("a", 1, 172_800, put("from a clock two days ahead"), &[]), ev("b", 1, 1, put("corrected"), &[("a", 1)])]);
    assert_eq!((body(&s), s.conflict), ("corrected", false));
}

#[test]
fn hiding_a_note_does_not_hide_a_change_it_had_not_seen() {
    for hide in [ARCHIVED, Status::Deleted] {
        for change in [append("added"), put("rewritten")] {
            let s = fold(&[ev("a", 1, 1, put("start"), &[]), ev("b", 1, 5, change, &[("a", 1)]), ev("a", 2, 9, Kind::Status(hide), &[("a", 1)])]);
            assert_eq!((&s.status, s.conflict), (&Status::Active, true));
        }
        let s = fold(&[ev("a", 1, 1, put("start"), &[]), ev("a", 2, 9, Kind::Status(hide), &[("a", 1)])]);
        assert_eq!((&s.status, s.conflict), (&hide, false), "it saw everything, it applies");
    }
}

#[test]
fn a_note_brought_back_stays_back() {
    let s = fold(&[
        ev("a", 1, 1, put("start"), &[]),
        ev("a", 2, 10, Kind::Status(ARCHIVED), &[("a", 1)]),
        ev("a", 3, 12, Kind::Status(Status::Active), &[("a", 2)]),
        ev("b", 1, 20, put("edited elsewhere"), &[("a", 1)]),
    ]);
    assert_eq!((body(&s), &s.status, s.conflict), ("edited elsewhere", &Status::Active, false));
}

#[test]
fn an_erase_empties_what_had_not_seen_it_even_when_it_comes_later() {
    let events = [ev("a", 1, 1, put("secret"), &[]), ev("a", 2, 30, Kind::Erase, &[("a", 1)]), ev("b", 1, 40, put("secret and more"), &[("a", 1)])];
    let s = fold(&events);
    assert!(s.note.is_none());
    assert_eq!(s.erased, vec![0, 2]);
}

#[test]
fn a_note_written_after_an_erase_is_a_new_note() {
    let s = fold(&[ev("a", 1, 1, put("secret"), &[]), ev("a", 2, 30, Kind::Erase, &[("a", 1)]), ev("a", 3, 31, put("clean"), &[("a", 2)])]);
    assert_eq!((body(&s), &s.status, s.conflict), ("clean", &Status::Active, false));
}

#[test]
fn a_note_stands_where_it_was_last_moved() {
    let start = [ev("a", 1, 1, to("f/p/old"), &[]), ev("a", 2, 2, put("text"), &[("a", 1)])];
    let s = fold(&[&start[..], &[ev("b", 1, 9, to("f/p/new"), &[("a", 2)]), ev("a", 3, 20, put("rewritten"), &[("a", 2)])]].concat());
    assert_eq!((s.place.as_deref(), body(&s), s.conflict), (Some("f/p/new"), "rewritten", false), "a text and a place are two things");

    let two = [&start[..], &[ev("a", 3, 5, to("f/p/one"), &[("a", 2)]), ev("b", 1, 6, to("f/p/two"), &[("a", 2)])]].concat();
    let s = fold(&two);
    assert_eq!((s.place.as_deref(), s.conflict), (Some("f/p/two"), true), "two moves apart: the latest shows, and it is said");
    let s = fold(&[&two[..], &[ev("a", 4, 7, to("f/p/one"), &[("a", 3), ("b", 1)])]].concat());
    assert_eq!((s.place.as_deref(), s.conflict), (Some("f/p/one"), false));
    let same = fold(&[&start[..], &[ev("a", 3, 5, to("f/p/one"), &[("a", 2)]), ev("b", 1, 6, to("f/p/one"), &[("a", 2)])]].concat());
    assert!(!same.conflict, "the same idea twice");
}

#[test]
fn deleting_a_note_someone_was_moving_leaves_it_in_sight() {
    let start = [ev("a", 1, 1, to("f/p/n"), &[]), ev("a", 2, 2, put("text"), &[("a", 1)])];
    let s = fold(&[&start[..], &[ev("a", 3, 5, Kind::Status(Status::Deleted), &[("a", 2)]), ev("b", 1, 6, to("f/q/n"), &[("a", 2)])]].concat());
    assert_eq!((&s.status, s.conflict, s.place.as_deref()), (&Status::Active, true, Some("f/q/n")));
}

#[test]
fn an_erased_note_still_has_a_place() {
    let s = fold(&[ev("a", 1, 1, to("f/p/n"), &[]), ev("a", 2, 2, put("secret"), &[("a", 1)]), ev("a", 3, 3, Kind::Erase, &[("a", 2)])]);
    assert!(s.note.is_none());
    assert_eq!((s.place.as_deref(), s.erased), (Some("f/p/n"), vec![1]), "it is named, to say that it is gone");
}

fn given(asked: &[(u128, &str)]) -> Vec<String> {
    names(&asked.iter().map(|(id, name)| (Uuid(*id), *name)).collect::<Vec<_>>())
}

#[test]
fn of_two_notes_of_one_name_the_oldest_keeps_it() {
    assert_eq!(given(&[(9, "a"), (3, "a"), (5, "b"), (7, "a")]), ["a-3", "a", "b", "a-2"]);
    assert_eq!(given(&[(1, "a"), (2, "a"), (3, "a-2")]), ["a", "a-3", "a-2"], "a name someone asked for is not given to another");
    assert_eq!(given(&[(1, "a"), (2, "a"), (3, "a-2"), (4, "a-2")]), ["a", "a-3", "a-2", "a-2-2"]);
    assert!(given(&[]).is_empty());
}

// ------------------------------------------------------------------ random histories

struct Rng(u64);

impl Rng {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % n
    }
}

/// A machine: the events it holds, its clock, and how wrong that clock is.
struct Machine {
    name: Uuid,
    events: Vec<Event>,
    skew: i64,
}

impl Machine {
    fn known(&self) -> Seen {
        let mut out = Seen::new();
        for e in &self.events {
            let last = out.entry(e.device).or_insert(0);
            *last = (*last).max(e.seq);
        }
        out
    }

    fn write(&mut self, now: i64, kind: Kind, from: Option<Seen>) {
        self.write_to(Uuid(1), now, kind, from);
    }

    fn write_to(&mut self, note: Uuid, now: i64, kind: Kind, from: Option<Seen>) {
        let known = self.known();
        let seq = known.get(&self.name).unwrap_or(&0) + 1;
        let hlc = self.events.iter().map(|e| e.hlc + 1).max().unwrap_or(1).max((now + self.skew) as u64);
        self.events.push(Event { device: self.name, seq, uuid: Uuid::default(), hlc, at: 0, note, kind, seen: from.unwrap_or(known) });
    }
}

fn sync(machines: &mut [Machine], a: usize, b: usize) {
    let mut all = machines[a].events.clone();
    for e in &machines[b].events {
        if !all.iter().any(|x| x.device == e.device && x.seq == e.seq) {
            all.push(e.clone());
        }
    }
    machines[a].events = all.clone();
    machines[b].events = all;
}

fn words(text: &str) -> BTreeSet<&str> {
    text.split_whitespace().collect()
}

/// A text nobody dropped, or a move nobody undid, that does not show, and that nothing
/// announces.
fn lost(events: &[Event], s: &State) -> Option<usize> {
    if s.conflict {
        return None;
    }
    let shown = s.note.as_ref().map(|n| words(&n.body)).unwrap_or_default();
    (0..events.len()).find(|&i| {
        let e = &events[i];
        let live = s.status == Status::Active;
        let visible = match &e.kind {
            Kind::Put(Content { body: text, .. }) | Kind::Append { text, .. } => live && words(text).is_subset(&shown),
            Kind::Move { to } => s.note.is_none() || live && s.place.as_ref() == Some(to),
            _ => return false,
        };
        let undoes =
            |p: &Event| matches!(p.kind, Kind::Move { .. }) == matches!(e.kind, Kind::Move { .. }) && matches!(p.kind, Kind::Put(_) | Kind::Move { .. });
        let dropped = events.iter().enumerate().any(|(j, p)| j != i && undoes(p) && p.saw(e));
        let hidden =
            s.status != Status::Active && events.iter().any(|h| matches!(&h.kind, Kind::Status(st) if *st != Status::Active) && (h.saw(e) || e.saw(h)));
        !(s.erased.contains(&i) || visible || dropped || hidden)
    })
}

/// Three machines write one note at random and meet now and then. `serial` makes them
/// meet after every write, which must never raise a conflict.
fn history(seed: u64, serial: bool) -> Vec<Event> {
    let mut r = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let mut m: Vec<Machine> =
        ["a", "b", "c"].into_iter().map(|name| Machine { name: device(name), events: Vec::new(), skew: [0, 0, 3, 48, -48][r.below(5) as usize] }).collect();
    m[0].write(100, to("f/p/n"), None);
    m[0].write(100, put("w0"), None);
    for other in 1..3 {
        sync(&mut m, 0, other);
    }
    for t in 1..(3 + r.below(11)) as i64 {
        let who = r.below(3) as usize;
        let state = fold(&m[who].events);
        let now = 100 + t;
        let text = state.note.as_ref().map(|n| n.body.clone()).unwrap_or_default();
        let kept: Vec<&str> = text.split("\n\n").filter(|w| !w.is_empty() && r.below(5) > 0).collect();
        let rewritten = format!("{}\n\nw{t}", kept.join("\n\n")).trim_start().to_string();
        match r.below(18) {
            16 | 17 if state.note.is_some() => m[who].write(now, to(&format!("f/p/n{t}")), None),
            10 if state.note.is_some() => m[who].write(now, Kind::Erase, None),
            4..=8 if state.note.is_some() => m[who].write(now, append(&format!("w{t}")), None),
            9 | 11 if state.note.is_some() => m[who].write(now, Kind::Status(ARCHIVED), None),
            12 if state.note.is_some() => m[who].write(now, Kind::Status(Status::Deleted), None),
            13 if state.note.is_some() => m[who].write(now, Kind::Status(Status::Active), None),
            // An editor is open, a paragraph arrives, the editor saves.
            14 | 15 if state.note.is_some() && !serial => {
                let from = m[who].known();
                m[who].write(now, append(&format!("late{t}")), None);
                m[who].write(now, put(&rewritten), Some(from));
            }
            _ => {
                m[who].write(now, put(&rewritten), None);
                if state.conflict || state.status != Status::Active {
                    m[who].write(now, Kind::Status(Status::Active), None);
                }
            }
        }
        if serial {
            for _ in 0..2 {
                sync(&mut m, 0, 1);
                sync(&mut m, 1, 2);
                sync(&mut m, 0, 2);
            }
            let s = fold(&m[who].events);
            assert!(!s.conflict, "seed {seed}: a conflict without any parallel write");
        } else if r.below(3) == 0 {
            let other = (who + 1 + r.below(2) as usize) % 3;
            sync(&mut m, who, other);
        }
    }
    for _ in 0..2 {
        sync(&mut m, 0, 1);
        sync(&mut m, 1, 2);
        sync(&mut m, 0, 2);
    }
    m.swap_remove(0).events
}

#[test]
fn random_histories_never_lose_anything_silently() {
    let mut conflicts = 0;
    for seed in 1..=5_000u64 {
        history(seed, true);
        let mut events = history(seed, false);
        let s = fold(&events);
        if let Some(i) = lost(&events, &s) {
            panic!("seed {seed}: {:?} vanished without a word\n{events:#?}\n{s:#?}", events[i]);
        }
        let expected = (s.note.clone(), s.status, s.conflict, s.place.clone());
        let mut r = Rng(seed);
        for _ in 0..3 {
            for i in (1..events.len()).rev() {
                events.swap(i, r.below(i as u64 + 1) as usize);
            }
            let again = fold(&events);
            assert_eq!((again.note, again.status, again.conflict, again.place), expected, "seed {seed}: the order of arrival changed the note");
        }
        if s.conflict {
            conflicts += 1;
            let mut one = Machine { name: device("b"), events, skew: 0 };
            one.write(200, put("settled"), None);
            one.write(200, to("f/p/settled"), None);
            one.write(200, Kind::Status(Status::Active), None);
            let s = fold(&one.events);
            assert_eq!((body(&s), &s.status, s.conflict), ("settled", &Status::Active, false), "seed {seed}: an edit settles a conflict");
        }
    }
    assert!(conflicts > 500, "only {conflicts} conflicts: the histories do not cross enough to prove anything");
}

/// The notes a machine shows: by note, the name it was given and whether it is in conflict.
fn shown(events: &[Event]) -> BTreeMap<Uuid, (String, bool)> {
    let mut of_note = BTreeMap::<Uuid, Vec<Event>>::new();
    for e in events {
        of_note.entry(e.note).or_default().push(e.clone());
    }
    let states: Vec<(Uuid, State)> = of_note.into_iter().map(|(note, events)| (note, fold(&events))).collect();
    let live: Vec<&(Uuid, State)> = states.iter().filter(|(_, s)| s.note.is_some() && s.status != Status::Deleted).collect();
    let asked: Vec<(Uuid, &str)> = live.iter().map(|(note, s)| (*note, s.place.as_deref().unwrap())).collect();
    names(&asked).into_iter().zip(&live).map(|(name, (note, s))| (*note, (name.clone(), s.conflict || Some(name) != s.place))).collect()
}

/// Three machines create notes of the same few names, move them, delete them, and meet now
/// and then. Nobody takes a name that is taken where he is.
#[test]
fn random_creations_and_moves_never_hide_a_note_behind_another() {
    let (mut displaced, mut moved) = (0, 0);
    for seed in 1..=3_000u64 {
        let mut r = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        let mut m: Vec<Machine> =
            ["a", "b", "c"].into_iter().map(|name| Machine { name: device(name), events: Vec::new(), skew: [0, 0, 3, 48, -48][r.below(5) as usize] }).collect();
        let serial = seed % 4 == 0;
        let (mut created, mut deleted) = (BTreeSet::new(), BTreeSet::new());
        for t in 1..(4 + r.below(12)) as i64 {
            let who = r.below(3) as usize;
            let (now, notes) = (100 + t, shown(&m[who].events));
            let name = ["x", "x-2", "y"][r.below(3) as usize];
            let free = notes.values().all(|(taken, _)| taken != name);
            let one = notes.keys().nth(r.below(notes.len().max(1) as u64) as usize).copied();
            match (r.below(6), one) {
                (0..=2, _) | (_, None) if free => {
                    let note = Uuid(((now + m[who].skew) as u128) << 16 | u128::from(r.below(1 << 16)));
                    m[who].write_to(note, now, to(name), None);
                    m[who].write_to(note, now, put(&format!("w{t}")), None);
                    created.insert(note);
                }
                (3 | 4, Some(note)) if free => {
                    m[who].write_to(note, now, to(name), None);
                    moved += 1;
                }
                (5, Some(note)) => {
                    m[who].write_to(note, now, Kind::Status(Status::Deleted), None);
                    deleted.insert(note);
                }
                _ => {}
            }
            if serial || r.below(3) == 0 {
                for _ in 0..if serial { 2 } else { 0 } {
                    sync(&mut m, 0, 1);
                    sync(&mut m, 1, 2);
                    sync(&mut m, 0, 2);
                }
                sync(&mut m, who, (who + 1) % 3);
            }
        }
        for _ in 0..2 {
            sync(&mut m, 0, 1);
            sync(&mut m, 1, 2);
            sync(&mut m, 0, 2);
        }
        let mut events = m.swap_remove(0).events;
        let all = shown(&events);
        for _ in 0..3 {
            for i in (1..events.len()).rev() {
                events.swap(i, r.below(i as u64 + 1) as usize);
            }
            assert_eq!(shown(&events), all, "seed {seed}: the order of arrival changed a name");
        }
        let taken: BTreeSet<&String> = all.values().map(|(name, _)| name).collect();
        assert_eq!(taken.len(), all.len(), "seed {seed}: two notes under one name: {all:?}");
        assert!(created.iter().all(|note| all.contains_key(note) || deleted.contains(note)), "seed {seed}: a note is gone and nobody deleted it");
        let said = all.values().filter(|(_, conflict)| *conflict).count();
        assert!(!serial || said == 0, "seed {seed}: a conflict without any parallel write");
        displaced += all.values().filter(|(name, _)| !["x", "x-2", "y"].contains(&name.as_str())).count();
    }
    assert!(displaced > 300 && moved > 2_000, "{displaced} displaced, {moved} moves: the histories do not cross enough to prove anything");
}
