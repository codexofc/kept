//! What happens to a note. A note is its UUID; its place, its text and its status are what
//! its events say of it. Every write is an event, and an event never changes: the
//! state of a note is computed from its events, so two machines that hold the same
//! events hold the same note.

use crate::note::Note;
use rusqlite::types::{Assign, FromSql, FromSqlResult, ToSql, ValueRef};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::collections::BTreeMap;

/// What a device, a note and an event are called on every machine: a UUIDv7, which sorts by
/// the time it was made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Uuid(pub u128);

impl Uuid {
    pub fn now() -> Uuid {
        let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
        let mut random = [0u8; 16];
        // SAFETY: the buffer is as long as said, and shorter than the 256 bytes it may give.
        let drawn = unsafe { libc::getentropy(random.as_mut_ptr().cast(), random.len()) };
        assert_eq!(drawn, 0, "the system gives no random numbers");
        let random = u128::from_be_bytes(random);
        // 48 bits of time, the version, 12 random bits, the variant, 62 random bits.
        Uuid((ms & 0xffff_ffff_ffff) << 80 | 0x7 << 76 | (random >> 64 & 0xfff) << 64 | 0b10 << 62 | random & (u128::MAX >> 66))
    }
}

impl std::fmt::Display for Uuid {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let hex = format!("{:032x}", self.0);
        write!(f, "{}-{}-{}-{}-{}", &hex[..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..])
    }
}

impl std::str::FromStr for Uuid {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        let hex = text.replace('-', "");
        let read = if hex.len() == 32 { u128::from_str_radix(&hex, 16).ok() } else { None };
        read.map(Uuid).ok_or_else(|| format!("`{text}` is not a UUID"))
    }
}

impl Serialize for Uuid {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Uuid {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        String::deserialize(d)?.parse().map_err(serde::de::Error::custom)
    }
}

impl ToSql for Uuid {
    fn to_sql(&self, to: Assign) -> rusqlite::Result<()> {
        self.0.to_be_bytes().to_sql(to)
    }
}

impl FromSql for Uuid {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        <[u8; 16]>::column_result(value).map(|bytes| Uuid(u128::from_be_bytes(bytes)))
    }
}

/// The last event known from each device.
pub type Seen = BTreeMap<Uuid, u64>;

/// A version as a word that a command prints and takes back, see `Store::seen_at`.
pub fn revision(seen: &Seen) -> String {
    seen.iter().map(|(device, seq)| format!("{device}:{seq}")).collect::<Vec<_>>().join(",")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Active,
    /// Out of the default search, with the note that replaced it if it is known.
    Archived {
        by: Option<Uuid>,
    },
    Deleted,
}

/// A header field that is written on its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Field {
    Verified,
    Source,
    DependsOn,
    /// The questions the note answers, see `Note::asks`.
    Asks,
}

/// The content of a note, without its status.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Content {
    pub description: String,
    /// `type` in the header.
    pub kind: String,
    pub body: String,
    pub verified: Option<String>,
    pub source: Option<String>,
    /// The tool and its version the note was checked with, `tool 1.2`.
    pub depends_on: Option<String>,
    /// See `Note::asks`.
    #[serde(default)]
    pub asks: Vec<String>,
    /// Header fields that have no place above, kept as they came: those this version does
    /// not know, a name that is not the one of its place, a type or a status of another
    /// kind, a replacement that is nowhere.
    pub extra: BTreeMap<String, String>,
}

/// The questions a header holds, separated by ` | `.
pub fn questions(field: &str) -> Vec<String> {
    field.split(" | ").map(str::trim).filter(|q| !q.is_empty()).map(str::to_string).collect()
}

/// The last part of a place, which is the name of the note.
pub fn name_of(key: &str) -> &str {
    key.rsplit('/').next().unwrap_or(key)
}

impl Content {
    /// What the events of a note hold, from its header and its body. `replaced_by` is the
    /// note its `superseded_by` stands for, if there is one.
    pub fn of(name: &str, note: &Note, replaced_by: Option<Uuid>) -> (Content, Status) {
        let mut extra = note.fields().clone();
        let known = |k: &str, v: &str| match k {
            "name" => v == name,
            "status" => v == "active" || v == "archived",
            "superseded_by" => !note.is_active() && replaced_by.is_some(),
            _ => false,
        };
        extra.retain(|k, v| !known(k, v));
        let content = Content {
            description: extra.remove("description").unwrap_or_default(),
            kind: if note.field("type").is_some_and(|t| crate::check::TYPES.contains(&t)) { extra.remove("type").unwrap_or_default() } else { String::new() },
            verified: extra.remove("verified"),
            source: extra.remove("source"),
            depends_on: extra.remove("depends_on"),
            asks: extra.remove("asks").map(|q| questions(&q)).unwrap_or_default(),
            body: note.body().to_string(),
            extra,
        };
        (content, if note.is_active() { Status::Active } else { Status::Archived { by: replaced_by } })
    }

    /// The reverse of `of`, `replaced_by` being the name of that note. A note always comes out
    /// with a name and a status.
    pub fn note(&self, name: &str, status: &Status, replaced_by: Option<&str>) -> Note {
        let mut fields = self.extra.clone();
        let mut set = |k: &str, v: Option<&str>| {
            if let Some(v) = v.filter(|v| !v.is_empty()) {
                fields.insert(k.to_string(), v.to_string());
            }
        };
        set("description", Some(&self.description));
        set("type", Some(&self.kind));
        set("verified", self.verified.as_deref());
        set("source", self.source.as_deref());
        set("depends_on", self.depends_on.as_deref());
        set("asks", Some(&self.asks.join(" | ")));
        if let Status::Archived { .. } = status {
            set("status", Some("archived"));
            set("superseded_by", replaced_by.map(|name| format!("[[{name}]]")).as_deref());
        }
        Note::new(fields, self.body.clone()).or("name", name).or("status", "active")
    }
}

/// Stored as its name and the rest, in two columns.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "payload", rename_all = "snake_case")]
pub enum Kind {
    /// Where the note stands, `family/project/name`. The first event of every note.
    Move {
        to: String,
    },
    /// The whole note, written or rewritten.
    Put(Content),
    /// A paragraph at the end, which also verifies the note.
    Append {
        text: String,
        verified: String,
    },
    Status(Status),
    Set {
        field: Field,
        value: String,
    },
    /// `[[from]]` becomes `[[to]]`.
    Relink {
        from: String,
        to: String,
    },
    /// Empties every event of the note that had not seen this one.
    Erase,
    /// The note is the right answer to this query.
    Learn {
        query: String,
    },
    /// Questions a paragraph answers, by the hash of the paragraph.
    Questions {
        #[serde(with = "hex")]
        hash: u128,
        items: Vec<String>,
    },
}

#[derive(Debug, Clone)]
pub struct Event {
    pub device: Uuid,
    pub seq: u64,
    pub uuid: Uuid,
    /// Hybrid clock: later than everything its device had seen.
    pub hlc: u64,
    /// Seconds since the epoch, for display only.
    pub at: u64,
    pub note: Uuid,
    pub kind: Kind,
    /// The version the author started from, not what the machine held when saving: a
    /// paragraph that arrived while an editor was open has not been seen.
    pub seen: Seen,
}

impl Event {
    pub fn saw(&self, other: &Event) -> bool {
        self.seen.get(&other.device).is_some_and(|&seq| seq >= other.seq)
    }
}

/// JSON has no number this long.
mod hex {
    use serde::{de::Error, Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(hash: &u128, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(&format_args!("{hash:032x}"))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<u128, D::Error> {
        u128::from_str_radix(&String::deserialize(d)?, 16).map_err(D::Error::custom)
    }
}
