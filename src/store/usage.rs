//! What was searched for and read on this machine, and what is learned from it.
//!
//! None of this is an event: it belongs to one machine and never travels. It is written
//! after the answer, on the connection of `Store::loose`, stays ninety days, and goes with
//! the note it leads to when that one is erased.

use super::{key, params, text_hash, Store, Uuid};
use crate::feedback::Pair;
use std::collections::HashMap;

/// How long searches and reads stay, in seconds.
pub(crate) const KEPT: u64 = 90 * 86_400;
/// A note read this long after a search, in seconds, was what the search was about.
const AFTER: u64 = 600;

/// A search as it is written down: when, what for, and the notes it showed.
pub type Searched = (u64, String, Vec<Uuid>);

impl Store {
    pub fn put_searches(&mut self, searches: &[Searched]) -> Result<(), String> {
        self.transaction(|store| searches.iter().try_for_each(|search| store.put_search(search)))
    }

    pub(crate) fn put_search(&self, (at, query, shown): &Searched) -> Result<(), String> {
        let shown = serde_json::to_string(shown).map_err(|e| e.to_string())?;
        // The rows of the notes, not their identities: they are a third as long.
        let row = "insert into searches select ?1, ?2, json_group_array(id) from notes where uuid in (select unhex(value, '-') from json_each(?3))";
        self.run(row, params![at, query.trim(), shown]).map(|_| ())
    }

    /// A note of this project, `family/project`, was written from this folder.
    pub fn wrote_from(&self, root: &str, project: &str) -> Result<(), String> {
        let latest = "insert into folders values (?1, ?2) on conflict do update set project = excluded.project where project != excluded.project";
        self.run(latest, [root, project]).map(|_| ())
    }

    /// The folders notes were written from, with the project of the last one.
    pub fn folders(&self) -> Result<HashMap<String, String>, String> {
        self.rows("select root, project from folders", [], |r| Ok((r.get(0)?, r.get(1)?)))
    }

    /// What was searched for last, each query once.
    pub fn searched(&self, most: usize) -> Result<Vec<String>, String> {
        self.rows("select query from searches where query != '' group by query order by max(at) desc, query limit ?1", [most], |r| r.get(0))
    }

    pub fn put_read(&mut self, at: u64, note: Uuid) -> Result<(), String> {
        self.transaction(|store| store.read_at(at, note))
    }

    pub(crate) fn read_at(&self, at: u64, note: Uuid) -> Result<(), String> {
        self.run("insert into reads select ?1, id from notes where uuid = ?2", params![at, note]).map(|_| ())
    }

    /// The places of the notes read last, the most recent first.
    pub fn last_read(&self, count: usize) -> Result<Vec<String>, String> {
        self.rows(
            "select p.family, p.name, n.name from (select note_id, at from reads order by at desc limit 200) r
             join notes n on n.id = r.note_id join projects p on p.id = n.project_id
             where n.status != 'deleted' group by n.id order by max(r.at) desc, n.id desc limit ?1",
            [count],
            |r| Ok(key(r.get(0)?, r.get(1)?, r.get(2)?)),
        )
    }

    /// Learns from the reads made since the last time: a note that was read just after a
    /// search that did not show it answers that search. The last search before the read is
    /// the one that counts. Returns how many pairs are new, or of a new day.
    pub fn learn_from_reads(&mut self) -> Result<usize, String> {
        self.transaction(|store| {
            // A pair somebody made this forget is not learned again from the same read.
            let missed: Vec<(i64, String, u64)> = store.rows(
                "select r.note_id, s.query, r.at / 86400 from reads r join notes n on n.id = r.note_id and n.status != 'deleted'
                 join searches s on s.rowid = (select rowid from searches where at between r.at - ?1 and r.at order by at desc, rowid desc limit 1)
                 where r.at > (select cast(v as int) from meta where k = 'learned') and s.query != ''
                   and not exists (select 1 from json_each(s.shown) where value = r.note_id) order by r.at",
                [AFTER],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )?;
            let mut learned = 0;
            for (note, query, day) in missed {
                learned += store.run(
                    "insert into feedback values (?1, ?2, ?3, 'missed', 1, ?4)
                     on conflict (note_id, query) do update set count = count + 1, last_day = excluded.last_day where last_day < excluded.last_day",
                    params![note, query, text_hash(&query).to_be_bytes(), day],
                )?;
            }
            store.learned_until("select ifnull(max(at), 0) from reads")?;
            Ok(learned)
        })
    }

    /// Up to when the reads were learned from.
    pub(crate) fn learned_until(&self, at: &str) -> Result<(), String> {
        self.run(&format!("update meta set v = max(cast(v as int), ({at})) where k = 'learned'"), []).map(|_| ())
    }

    /// What was learned from usage. `path` is the place of the note.
    pub fn feedback(&self) -> Result<Vec<Pair>, String> {
        self.rows(
            "select f.query, p.family, p.name, n.name, f.source, f.count, f.last_day
             from feedback f join notes n on n.id = f.note_id join projects p on p.id = n.project_id order by p.family, p.name, n.name, f.query",
            [],
            |r| Ok(Pair { query: r.get(0)?, path: key(r.get(1)?, r.get(2)?, r.get(3)?), source: r.get(4)?, count: r.get(5)?, last_day: r.get(6)? }),
        )
    }

    /// Sets a pair as it is, with no event: what was deduced from reads stays on its machine.
    pub(crate) fn put_feedback(&self, note: Uuid, p: &Pair) -> Result<(), String> {
        self.run(
            "insert into feedback select id, ?2, ?3, ?4, ?5, ?6 from notes where uuid = ?1
             on conflict (note_id, query) do update set source = excluded.source, count = excluded.count, last_day = excluded.last_day",
            params![note, p.query, text_hash(&p.query).to_be_bytes(), p.source, p.count, p.last_day],
        )
        .map(|_| ())
    }

    /// Forgets what was learned from a query on this machine, and returns from how many pairs.
    pub fn forget(&mut self, query: &str) -> Result<usize, String> {
        self.transaction(|store| store.run("delete from feedback where hash = ?1 and query = ?2", params![text_hash(query).to_be_bytes(), query]))
    }

    /// Forgets how a note was searched for: the searches that showed it, those that led to it,
    /// and when it was read.
    pub(super) fn forget_usage(&self, note: i64) -> Result<(), String> {
        self.run("delete from feedback where note_id = ?1", [note])?;
        self.run(
            "delete from searches where exists (select 1 from json_each(shown) where value = ?1)
                or exists (select 1 from reads r where r.note_id = ?1 and r.at between searches.at and searches.at + ?2)",
            params![note, AFTER],
        )?;
        self.run("delete from reads where note_id = ?1", [note]).map(|_| ())
    }

    /// Forgets what is older than ninety days.
    pub(super) fn forget_old_usage(&self) -> Result<(), String> {
        for table in ["searches", "reads"] {
            self.run(&format!("delete from {table} where at < unixepoch() - ?1"), [KEPT])?;
        }
        Ok(())
    }
}
