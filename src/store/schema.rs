//! The tables, and how a database of an older version becomes one of this version.
//!
//! Every thing is a row with an identity. The integers are local, for the joins; what
//! travels between machines is a UUID. `events` is the truth, and everything that comes
//! from it can be made again. `feedback` that was deduced, `searches`, `reads`, `folders`,
//! `models` and `vectors` belong to this machine.
//!
//! - A note is its `uuid`. `project_id` and `name` say where it stands. `asked` is the name
//!   it was given by whoever moved it there, which another note may have had first: see
//!   `fold::names`. `slug` and `title_slug` are what a link or a command may call it, its
//!   name and the `name` field of its header when that is another one.
//! - A passage is a position in the body of its note, in bytes. `hash` is the one of the text
//!   that is embedded: the name and the description of the note, then the passage. A `short`
//!   one is a piece of another, there for the models that read both. `asked` is the hash its
//!   questions are filed under: its own, or for a passage that took in the list of links after
//!   it, the one of the text before the links. `links` is then the hash of these.
//! - A link is what the text says. `to_id` is made again each time a name changes, so it does
//!   not depend on the order in which notes arrive.
//! - A folder is where notes were written from, and the project of the last one.
//! - A vector belongs to a text, whoever has it. `query` is 1 when the model read it as a
//!   question somebody asks: some models put another prefix before those, or find other
//!   terms in them. The questions of a note are read as the rest of the note. `(query,
//!   hash)` is in `texts` as long as somebody needs the vector. Its `id` is never used
//!   again, even once it is gone: who has read up to one of them only has to read those
//!   that follow.
//! - The questions of a passage stay when it is gone: it may be cut that way again. Nobody
//!   finds them in the meantime, so they are not in `texts`.
//! - `chain` is the hash of the previous one of the same device and of `uuid`: two copies of
//!   a database that went their own way differ by it. `payload` is empty once erased.

use rusqlite::{Connection, TransactionBehavior};

/// One step per version: the first makes version 1, the next one version 2 from it. A step
/// that was released never changes again, a new one is added after it.
pub const STEPS: [&str; 1] = ["
create table meta (k text not null primary key, v text not null) strict;
create table devices (id integer primary key, uuid blob not null unique check (length(uuid) = 16)) strict;
create table projects (id integer primary key, family text not null, name text not null, unique (family, name)) strict;

create table notes (
    id integer primary key,
    uuid blob not null unique check (length(uuid) = 16),
    project_id int not null references projects,
    name text not null, asked text not null, slug text not null, title_slug text,
    type text check (type in ('user', 'feedback', 'project', 'reference')),
    status text not null check (status in ('active', 'archived', 'deleted')),
    description text not null, body text not null, verified text, source text, depends_on text,
    replaced_by int references notes,
    created_at int not null, changed_at int not null,
    conflict int not null check (conflict in (0, 1)), rev int not null, extra text not null check (json_valid(extra))
) strict;
create unique index notes_place on notes (project_id, name) where status != 'deleted';
create index notes_slug on notes (slug);
create index notes_title on notes (title_slug) where title_slug is not null;
create index notes_replaced_by on notes (replaced_by) where replaced_by is not null;
create index notes_conflict on notes (id) where conflict or name != asked;
create index notes_rev on notes (rev);

create table passages (
    note_id int not null references notes on delete cascade, short int not null check (short in (0, 1)), ordinal int not null,
    start int not null, stop int not null check (stop > start), hash blob not null, asked blob not null, links blob,
    primary key (note_id, short, ordinal)
) strict, without rowid;
create index passages_hash on passages (hash);
create index passages_asked on passages (asked);
create index passages_links on passages (links) where links is not null;
create table asks (
    note_id int not null references notes on delete cascade, ordinal int not null, text text not null, hash blob not null,
    primary key (note_id, ordinal)
) strict;
create index asks_hash on asks (hash);
create table links (
    from_id int not null references notes on delete cascade, ordinal int not null,
    target text not null, slug text not null, to_id int references notes on delete set null,
    primary key (from_id, ordinal)
) strict;
create index links_slug on links (slug);
create index links_to on links (to_id);
create table questions (
    passage blob not null, ordinal int not null, text text not null, hash blob not null,
    primary key (passage, ordinal)
) strict;
create index questions_hash on questions (hash);
create table feedback (
    note_id int not null references notes on delete cascade, query text not null, hash blob not null,
    source text not null check (source in ('explicit', 'missed')), count int not null, last_day int not null,
    primary key (note_id, query)
) strict;
create index feedback_hash on feedback (hash);

create table events (
    id integer primary key, device_id int not null references devices, seq int not null,
    uuid blob not null check (length(uuid) = 16), chain blob not null, hlc int not null, at int not null,
    note blob not null check (length(note) = 16), kind text not null, payload text not null, seen text not null,
    unique (device_id, seq)
) strict;
create index events_note on events (note, hlc, device_id, seq);
create index events_hlc on events (hlc, device_id, seq);
create index events_move on events (nullif(payload, '') ->> '$.to') where kind = 'move';

create table models (
    id integer primary key autoincrement, name text not null, weights text not null, dir text not null, dim int not null, used_day int not null,
    unique (name, weights)
) strict;
create table vectors (
    id integer primary key autoincrement,
    model_id int not null references models on delete cascade, query int not null check (query in (0, 1)), hash blob not null,
    scale real not null, v blob not null, terms_scale real not null default 0, terms blob not null default x'',
    unique (model_id, query, hash)
) strict;
create view texts (query, hash) as
    select 0, hash from passages union all
    select 0, hash from questions q where exists (select 1 from passages p where p.asked = q.passage or p.links = q.passage) union all select 0, hash from asks union all select 1, hash from feedback;

create table searches (at int not null, query text not null, shown text not null check (json_valid(shown))) strict;
create index searches_at on searches (at);
create table reads (at int not null, note_id int not null references notes on delete cascade) strict;
create index reads_at on reads (at);
create index reads_note on reads (note_id);
create table folders (root text not null primary key, project text not null) strict, without rowid;

insert into meta values ('rev', '0'), ('budget', '450'), ('short', '0'), ('imported', '0'), ('learned', '0');
"];

/// 0 for a file kept has never written to.
pub fn version(conn: &Connection) -> rusqlite::Result<usize> {
    conn.query_row("pragma user_version", [], |r| r.get(0))
}

/// Takes the steps a database lacks, all of them or none.
pub fn migrate(conn: &mut Connection, steps: &[&str]) -> rusqlite::Result<()> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    // Read under the lock: another process may have done it, or be of a newer version.
    let from = version(&tx)?;
    if from < steps.len() {
        for step in &steps[from..] {
            tx.execute_batch(step)?;
        }
        tx.execute_batch(&format!("pragma user_version = {}", steps.len()))?;
    }
    tx.commit()
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIRST: &str = "create table a (x int) strict; insert into a values (1);";
    const SECOND: &str = "alter table a add column y int not null default 7;";

    fn count(conn: &Connection, query: &str) -> i64 {
        conn.query_row(query, [], |r| r.get(0)).unwrap()
    }

    #[test]
    fn an_older_database_takes_the_steps_it_lacks_and_keeps_its_rows() {
        let mut conn = Connection::open_in_memory().unwrap();
        migrate(&mut conn, &[FIRST]).unwrap();
        conn.execute_batch("insert into a values (2)").unwrap();
        for _ in 0..2 {
            migrate(&mut conn, &[FIRST, SECOND]).unwrap();
            assert_eq!((version(&conn).unwrap(), count(&conn, "select sum(x) + sum(y) from a")), (2, 17));
        }
    }

    #[test]
    fn a_step_that_fails_leaves_the_database_as_it_was() {
        let mut conn = Connection::open_in_memory().unwrap();
        migrate(&mut conn, &[FIRST]).unwrap();
        assert!(migrate(&mut conn, &[FIRST, SECOND, "insert into nowhere values (1)"]).is_err());
        assert_eq!((version(&conn).unwrap(), count(&conn, "select count(*) from pragma_table_info('a')")), (1, 1));
    }

    #[test]
    fn a_newer_database_is_not_taken_back() {
        let mut conn = Connection::open_in_memory().unwrap();
        migrate(&mut conn, &[FIRST, SECOND]).unwrap();
        migrate(&mut conn, &[FIRST]).unwrap();
        assert_eq!(version(&conn).unwrap(), 2);
    }
}
