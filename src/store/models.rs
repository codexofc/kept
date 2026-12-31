//! The models and the vectors they made.
//!
//! A vector is there or it is not: it belongs to a text and to a model, so it can be neither
//! late nor of another model. One model `answers` at a time, the one whose vectors are read
//! by the searches and for which the notes are cut. Another one fills its own next to it,
//! and takes its place in one transaction, which also removes the first one: see `engine`.
//!
//! All this can be made again. It is written on the connection of `Store::loose`, which does
//! not wait for the disk; it never travels, and a restore leaves it alone.

use super::{file_id, params, Store};
use crate::chunking::Sizes;
use crate::silence::Usual;
use crate::sparse::Sparse;
use crate::vectors::{Name, Packed, Row};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// How long a model that never came to answer stays with what it has read, in days.
const UNUSED: u64 = 30;

/// A model as it is told from the others.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    pub name: String,
    /// Everything besides the name that changes a vector.
    pub weights: String,
    /// The same as 0.7 said it. The vectors it made are taken over under this one.
    pub before: String,
    pub dim: usize,
    pub dir: PathBuf,
}

/// A model that has vectors here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Known {
    pub id: i64,
    pub name: String,
    pub dir: PathBuf,
    pub vectors: usize,
    pub answers: bool,
}

/// The weights of a model in one word, with the rest of what changes a vector.
pub fn weights(fingerprint: &str, pooling: &str, prompts: &str) -> String {
    format!("{fingerprint} {pooling} {prompts}")
}

fn today() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() / 86_400)
}

impl Store {
    /// Another connection to the same database, for what may be lost: vectors, searches,
    /// reads. A power cut takes the last ones, never what another connection had written.
    pub fn loose(root: &Path) -> Result<Store, String> {
        let path = Self::path(root);
        file_id(&path)?;
        let store = Self::at(&path)?;
        store.conn.execute_batch("pragma synchronous = normal").map_err(super::sql)?;
        Ok(store)
    }

    /// The row of a model that is in use today, made if it is new.
    pub fn model(&mut self, model: &Identity) -> Result<i64, String> {
        // Without the lock most of the time: a search does not wait for a writer.
        match self.row_of_model(model)? {
            Some((id, true)) => Ok(id),
            // Then under it, from the start: several processes open a new model at once.
            _ => self.transaction(|store| {
                let (dir, today) = (model.dir.to_string_lossy(), today());
                if let Some((id, _)) = store.row_of_model(model)? {
                    store.run("update models set weights = ?2, dir = ?3, used_day = ?4 where id = ?1", params![id, model.weights, dir, today])?;
                    return Ok(id);
                }
                let row = params![model.name, model.weights, dir, model.dim, today];
                store.one("insert into models (name, weights, dir, dim, used_day) values (?1, ?2, ?3, ?4, ?5) returning id", row, |r| r.get(0))
            }),
        }
    }

    /// The row of a model if it has one, and whether nothing in it is to be changed.
    fn row_of_model(&self, model: &Identity) -> Result<Option<(i64, bool)>, String> {
        let known: Vec<_> = self.rows(
            "select id, weights = ?2 and dir = ?4 and used_day = ?5 from models where name = ?1 and weights in (?2, ?3) order by weights = ?2 desc limit 1",
            params![model.name, model.weights, model.before, model.dir.to_string_lossy(), today()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        Ok(known.into_iter().next())
    }

    /// The models that have vectors, and how many.
    pub fn models(&self) -> Result<Vec<Known>, String> {
        self.rows(
            "select id, name, dir, (select count(*) from vectors where model_id = models.id), id = ifnull((select cast(v as int) from meta where k = 'model'), 0)
             from models order by id",
            [],
            |r| Ok(Known { id: r.get(0)?, name: r.get(1)?, dir: PathBuf::from(r.get::<_, String>(2)?), vectors: r.get(3)?, answers: r.get(4)? }),
        )
    }

    /// How much of the memory a model has read, from 0 to 1. For the one that answers, of all
    /// the texts; for one that is on its way, of the passages, after which it answers.
    pub fn share_read(&self, model: &Known) -> Result<f32, String> {
        let (read, all): (i64, i64) = if model.answers {
            let texts = "select count(v.id), count(*) from (select distinct query, hash from texts) t left join vectors v on v.model_id = ?1 and v.query = t.query and v.hash = t.hash";
            self.one(texts, [model.id], |r| Ok((r.get(0)?, r.get(1)?)))?
        } else {
            let passages = "select (select count(*) from vectors where model_id = ?1), (select count(distinct hash) from passages where not short) + (select count(distinct hash) from asks)";
            self.one(passages, [model.id], |r| Ok((r.get(0)?, r.get(1)?)))?
        };
        Ok(if all == 0 { 1.0 } else { (read as f32 / all as f32).min(1.0) })
    }

    /// The model that answers, `None` for a memory that no model has read yet.
    pub fn answering(&self) -> Result<Option<(i64, PathBuf)>, String> {
        let model = "select id, dir from models where id = (select cast(v as int) from meta where k = 'model')";
        self.rows(model, [], |r| Ok((r.get(0)?, PathBuf::from(r.get::<_, String>(1)?)))).map(|found: Vec<_>| found.into_iter().next())
    }

    /// From now on this model answers, and the notes are cut in the sizes it reads. The one
    /// that answered before goes, with its vectors.
    pub fn answer_with(&mut self, model: i64, sizes: impl Into<Sizes>) -> Result<(), String> {
        let sizes = sizes.into();
        self.transaction(|store| {
            store.run("delete from models where id = (select cast(v as int) from meta where k = 'model') and id != ?1", [model])?;
            store.cut_all(sizes)?;
            store.run("insert or replace into meta values ('model', ?1)", [model]).map(|_| ())
        })
    }

    /// What `silence` found usual in this memory for a model, `None` as long as it has not.
    pub fn usual(&self, model: i64) -> Result<Option<Usual>, String> {
        let found: Vec<String> = self.rows("select v ->> '$.usual' from meta where k = 'usual' and v ->> '$.model' = ?1", [model], |r| r.get(0))?;
        Ok(found.first().and_then(|json| serde_json::from_str(json).ok()))
    }

    /// Whether that is still to be found, or a tenth of the notes changed since it was.
    pub fn usual_is_old(&self, model: i64) -> Result<bool, String> {
        self.one(
            "select not exists (select 1 from meta where k = 'usual' and v ->> '$.model' = ?1 and
                 10 * (select count(*) from notes where rev > v ->> '$.rev') < (select count(*) from notes where status != 'deleted'))",
            [model],
            |r| r.get(0),
        )
    }

    /// `rev` is how far the notes were read.
    pub fn put_usual(&self, model: i64, rev: u64, usual: &Usual) -> Result<(), String> {
        let usual = serde_json::json!({"model": model, "rev": rev, "usual": usual}).to_string();
        self.run("insert or replace into meta values ('usual', ?1)", [usual]).map(|_| ())
    }

    /// Gives `each` the vectors a model has made after `last`, and returns the last one.
    pub fn vectors_after(&self, model: i64, mut last: i64, mut each: impl FnMut(&Row)) -> Result<i64, String> {
        let after = "select id, query, hash, scale, v, terms_scale, terms from vectors where id > ?2 and model_id = ?1 order by id";
        self.rows::<(), Vec<()>>(after, [model, last], |r| {
            last = r.get(0)?;
            let name = (r.get(1)?, u128::from_be_bytes(r.get(2)?));
            each(&Row { name, scale: r.get(3)?, v: r.get_ref(4)?.as_blob()?, terms_scale: r.get(5)?, terms: r.get_ref(6)?.as_blob()? });
            Ok(())
        })?;
        Ok(last)
    }

    /// What a model has made a vector of.
    pub fn embedded(&self, model: i64) -> Result<HashSet<Name>, String> {
        self.rows("select query, hash from vectors where model_id = ?1", [model], |r| Ok((r.get(0)?, u128::from_be_bytes(r.get(1)?))))
    }

    /// Writes vectors, over those that have the same name. Nothing for a model that is gone
    /// since: another one answers.
    pub fn put_vectors(&mut self, model: i64, vectors: &[(Name, Packed, Sparse)]) -> Result<(), String> {
        self.transaction(|store| {
            for ((query, hash), (scale, v), sparse) in vectors {
                let bytes: Vec<u8> = v.iter().map(|&x| x as u8).collect();
                let row = params![model, query, hash.to_be_bytes(), scale, bytes, sparse.scale, sparse.bytes()];
                let put = "insert or replace into vectors (model_id, query, hash, scale, v, terms_scale, terms) select id, ?2, ?3, ?4, ?5, ?6, ?7 from models where id = ?1";
                store.run(put, row)?;
            }
            Ok(())
        })
    }

    /// Removes the vectors of the texts nobody has any more.
    pub(crate) fn sweep(&self) -> Result<usize, String> {
        self.run("delete from vectors where not exists (select 1 from texts t where t.query = vectors.query and t.hash = vectors.hash)", [])
    }

    /// The same for one model, when nothing else is being done, and returns how many. Those of
    /// a model that is still being filled may be of notes cut in another way.
    pub fn sweep_vectors(&mut self, model: i64) -> Result<usize, String> {
        let gone = "delete from vectors where model_id = ?1 and not exists (select 1 from texts t where t.query = vectors.query and t.hash = vectors.hash)";
        self.transaction(|store| store.run(gone, [model]))
    }

    /// Forgets the models that nobody has used for a month, with their vectors.
    pub(super) fn forget_models(&self) -> Result<(), String> {
        let unused = "delete from models where used_day < ?1 and id != ifnull((select cast(v as int) from meta where k = 'model'), 0)";
        self.run(unused, [today().saturating_sub(UNUSED)]).map(|_| ())
    }
}
