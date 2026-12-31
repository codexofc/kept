//! The engine on a database of its own, with the real model: what is embedded and what is
//! not, and what happens when the ground moves under it. Needs the model, skips itself
//! without it.
mod common;
mod model;

use common::write;
use kept::embedder::Embedder;
use kept::engine::{Engine, Pass};
use kept::place::Place;
use kept::silence::Level;
use kept::store::event::{Content, Kind, Status};
use kept::store::Store;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

struct Memory(PathBuf);

impl Drop for Memory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const DATABASES: &str = "fam/proj/databases";
const ORCHARD: &str = "fam/proj/orchard";
const SECTIONS: [&str; 3] = [
    "## Trees\n\nForty apple trees, planted in rows of eight.",
    "## Water\n\nA pump sends it to the roots at five in the morning.",
    "## Harvest\n\nEverything is picked in the second week of september.",
];

/// A memory of two notes, three passages and one, nothing embedded yet.
fn memory(name: &str) -> Option<Memory> {
    if !kept::install::has_model(&kept::paths::model_dir()) {
        model::absent("the model in use");
        return None;
    }
    let root = std::env::temp_dir().join(format!("kept-engine-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let m = Memory(root);
    Store::open(&m.0).unwrap();
    m.put(DATABASES, "Every agent of the staging has its own database, isolated from the others.", "");
    m.put(ORCHARD, &SECTIONS.join("\n\n"), "");
    Some(m)
}

/// A model of one graph, that finds no terms and is told its window by a file.
fn plain() -> PathBuf {
    let used = kept::paths::model_dir();
    if used.join("model.onnx").exists() {
        return used;
    }
    kept::paths::model_dir_of(kept::paths::FORMER_MODEL_REPO)
}

fn has_plain() -> bool {
    let there = kept::install::has_model(&plain());
    if !there {
        model::absent("a model of one graph");
    }
    there
}

/// How many texts the notes are found by.
fn texts(m: &Memory) -> usize {
    let raw = rusqlite::Connection::open(Store::path(&m.0)).unwrap();
    raw.query_row("select count(*) from (select distinct query, hash from texts)", [], |r| r.get::<_, i64>(0)).unwrap() as usize
}

impl Memory {
    fn write(&self, key: &str, kind: Kind) {
        write(&mut Store::open(&self.0).unwrap(), &[(key.to_string(), kind)], None).unwrap();
    }

    fn put(&self, key: &str, body: &str, asks: &str) {
        let mut content = Content { description: "what to know of it".into(), kind: "project".into(), body: body.into(), ..Content::default() };
        content.asks = kept::store::event::questions(asks);
        self.write(key, Kind::Put(content));
    }

    fn engine(&self) -> Arc<Engine> {
        self.engine_with(&kept::paths::model_dir())
    }

    fn engine_with(&self, model: &Path) -> Arc<Engine> {
        Arc::new(Engine::open(&self.0, model, Store::open(&self.0).unwrap()).unwrap())
    }

    /// The model of `plain` under another name, with a window of its own: a model like any
    /// other, and no second one to install.
    fn another_model(&self, window: usize) -> PathBuf {
        let (dir, from) = (self.0.join("models/another"), plain());
        std::fs::create_dir_all(&dir).unwrap();
        for file in std::fs::read_dir(from).unwrap().map(|f| f.unwrap().path()) {
            std::os::unix::fs::symlink(&file, dir.join(file.file_name().unwrap())).unwrap();
        }
        let window_of = dir.join("sentence_bert_config.json");
        let _ = std::fs::remove_file(&window_of);
        std::fs::write(window_of, format!(r#"{{"max_seq_length": {window}}}"#)).unwrap();
        dir
    }

    /// The models that have vectors, how many, and which one answers.
    fn models(&self) -> Vec<(String, usize, bool)> {
        Store::open(&self.0).unwrap().models().unwrap().into_iter().map(|m| (m.name, m.vectors, m.answers)).collect()
    }
}

/// What a pass embeds after the notes were read again: notes, then texts.
fn embedded(engine: &Engine) -> (usize, usize) {
    engine.read_notes().unwrap();
    let Pass { notes, texts, truncated, .. } = engine.embed().unwrap();
    assert_eq!(truncated, 0);
    (notes, texts)
}

/// The first note found, and its passage.
fn first(engine: &Engine, query: &str) -> (String, usize) {
    engine.find(query, false, 5, &Place::default()).unwrap().0.into_iter().map(|f| (f.path, f.ordinal)).next().expect("something")
}

const QUERY: &str = "how are the databases isolated between the agents";

#[test]
fn appending_embeds_only_the_new_text() {
    let Some(m) = memory("append") else { return };
    let engine = m.engine();
    assert_eq!(embedded(&engine), (2, 4));
    assert_eq!(embedded(&engine), (0, 0));
    m.write(ORCHARD, Kind::Append { text: "## Fences\n\nThe deer come in from the north side.".into(), verified: "2026-01-02".into() });
    assert_eq!(embedded(&engine), (1, 1), "the paragraph that was added");
    assert_eq!(first(&engine, "where do the deer come from"), ("fam/proj/orchard.md".into(), 3));
    m.write(ORCHARD, Kind::Set { field: kept::store::event::Field::Verified, value: "2026-01-03".into() });
    assert_eq!(embedded(&engine), (0, 0), "a date is not a text");

    // Moved to another project: it is no longer where it was, and its texts are the same.
    m.write(ORCHARD, Kind::Move { to: "fam/farm/orchard".into() });
    assert_eq!((embedded(&engine), engine.count().unwrap()), ((0, 0), 2), "a note that moved keeps its vectors");
    assert_eq!(first(&engine, "where do the deer come from"), ("fam/farm/orchard.md".into(), 3));

    // What is gone for good leaves the cache, and the next process embeds nothing.
    m.put(DATABASES, "One server for everyone, since the spring.", "");
    assert_eq!(embedded(&engine), (1, 1));
    assert_eq!((engine.vectors(), engine.sweep(), engine.sweep(), engine.vectors()), (Ok(6), Ok(1), Ok(0), Ok(5)));
    assert_eq!(embedded(&m.engine()), (0, 0));
}

#[test]
fn a_question_written_with_a_note_leads_to_the_passage_that_answers() {
    let Some(m) = memory("asks") else { return };
    let engine = m.engine();
    assert_eq!(embedded(&engine), (2, 4));
    // Alone, the question looks for the trees. The one written with the note knows better.
    let query = "how do the apple trees drink";
    assert_eq!(first(&engine, query), ("fam/proj/orchard.md".into(), 0));
    let asks = "how do the apple trees drink the water that the pump sends in the morning | quand cueille-t-on les pommes";
    m.put(ORCHARD, &SECTIONS.join("\n\n"), asks);
    assert_eq!(embedded(&engine), (1, 2), "only the questions");
    assert_eq!(first(&engine, query), ("fam/proj/orchard.md".into(), 1));
    // The passages move, the questions follow.
    m.put(ORCHARD, &format!("## Before\n\nIt was a field of wheat.\n\n{}", SECTIONS.join("\n\n")), asks);
    assert_eq!(embedded(&engine), (1, 1), "only the passage");
    assert_eq!(first(&engine, query), ("fam/proj/orchard.md".into(), 2));
    m.put(ORCHARD, "", asks);
    assert_eq!(embedded(&engine), (0, 0));
    assert_eq!(first(&engine, query).0, "fam/proj/orchard.md", "a note without a text is still found by what it answers");
}

#[test]
fn a_vector_that_is_gone_or_of_other_weights_is_made_again() {
    let Some(m) = memory("made-again") else { return };
    assert_eq!(embedded(&m.engine()), (2, 4));
    assert_eq!(embedded(&m.engine()), (0, 0), "the next process has them");
    let raw = rusqlite::Connection::open(Store::path(&m.0)).unwrap();
    raw.execute_batch("delete from vectors where rowid in (select rowid from vectors limit 1)").unwrap();
    assert_eq!(embedded(&m.engine()), (1, 1));
    // Of another size than its model says: it is not read, and the right one takes its place.
    raw.execute_batch("update vectors set v = x'0102' where id = (select max(id) from vectors)").unwrap();
    let engine = m.engine();
    assert_eq!((engine.vectors(), embedded(&engine), engine.vectors()), (Ok(3), (1, 1), Ok(4)));
    assert_eq!(embedded(&m.engine()), (0, 0));
    // The same name and the same size, trained again: only its weights tell.
    raw.execute_batch("update models set weights = 'others'; update vectors set v = zeroblob(length(v))").unwrap();
    let engine = m.engine();
    assert_eq!((embedded(&engine), first(&engine, QUERY).0.as_str()), ((2, 4), "fam/proj/databases.md"));

    // Erased by another process, with the last vectors that were made; then others follow.
    m.put("fam/proj/secret", "Nobody should read this.", "");
    assert_eq!(embedded(&engine), (1, 1));
    m.write("fam/proj/secret", Kind::Erase);
    m.put("fam/proj/after", "Written once it was gone.", "");
    assert_eq!((embedded(&engine), embedded(&engine)), ((1, 1), (0, 0)), "read once, and known from then on");
    m.write("fam/proj/after", Kind::Erase);
    engine.sweep().unwrap();

    // While someone else is writing, for longer than anyone waits: said, and the answer comes
    // from the words.
    m.put("fam/proj/bread", "The dough rests for a night before it is baked.", "");
    raw.execute_batch("begin immediate").unwrap();
    let said = engine.refresh(Duration::from_millis(300)).unwrap().expect("a notice");
    assert!(said.contains("still being indexed"), "{said}");
    assert_eq!(first(&engine, "how long does the dough rest").0, "fam/proj/bread.md");
    raw.execute_batch("rollback").unwrap();
    assert_eq!((engine.refresh(Duration::MAX), engine.vectors()), (Ok(None), Ok(5)));
}

/// The words are gathered from the notes in memory: what an open engine says must be what
/// one that has just read the database says, whatever happened to it.
#[test]
fn the_words_follow_every_change() {
    let Some(m) = memory("words") else { return };
    let engine = m.engine();
    let queries = ["where are the apple trees planted", "pumpSchedule", "isolated databases\u{1f}bases isolées", "deer"];
    let says = |engine: &Arc<Engine>| {
        assert_eq!(engine.refresh(Duration::MAX), Ok(None));
        queries.map(|q| engine.find(q, false, 5, &Place::default()).unwrap().0.into_iter().map(|f| (f.path, f.ordinal, f.score)).collect::<Vec<_>>())
    };
    let same = |what: &str| {
        let said = says(&engine);
        assert_eq!(said, says(&m.engine()), "{what}");
        said
    };
    let before = same("at first");
    m.write(ORCHARD, Kind::Append { text: "## Fences\n\nThe deer come in, see `pump_schedule`.".into(), verified: "2026-01-02".into() });
    let appended = same("after an append");
    assert!(before.iter().zip(&appended).all(|(a, b)| a != b), "every score depends on all the passages");
    m.write(ORCHARD, Kind::Move { to: "other/garden/apples".into() });
    let moved = same("after a move");
    assert!(moved != appended && moved[3][0].0 == "other/garden/apples.md", "{moved:?}");
    // The copy of the day holds the first note only: the one the first write found.
    let day = kept::store::backup::copies(&m.0).unwrap().remove(0);
    kept::store::backup::restore(&m.0, &day).unwrap();
    let restored = same("after a restore");
    assert!(restored != moved && restored != before, "{restored:?}");
}

/// A note that is no longer true and was replaced by nothing is not shown. It must not lend its
/// closeness to whatever is shown instead: the prompt hook would put a cake in front of an
/// agent that asked about a key.
#[test]
fn an_archived_note_does_not_speak_for_another() {
    let Some(m) = memory("archived") else { return };
    m.put("fam/proj/deploy-key", "The deploy key is rotated every ninety days, by hand, from the settings of the forge.", "");
    m.put("fam/proj/cake", "Three eggs, two hundred grams of flour, one lemon. Forty minutes in the oven.", "");
    let question = "how often is the deploy key rotated";
    let engine = m.engine();
    embedded(&engine);
    assert_eq!((first(&engine, question).0.as_str(), level(&engine, question)), ("fam/proj/deploy-key.md", Level::Answers));
    let archive = |replaced_by: Option<&str>| {
        let by = replaced_by.map(|key| common::at(&Store::open(&m.0).unwrap(), key).unwrap());
        m.write("fam/proj/deploy-key", Kind::Status(Status::Archived { by }));
        embedded(&engine);
    };
    archive(None);
    assert_ne!(first(&engine, question).0, "fam/proj/deploy-key.md");
    assert_eq!(level(&engine, question), Level::Nothing, "nothing that can be shown answers");
    // The one that took its place is found through it, as close as it was.
    m.put("fam/proj/keyless", "The forge gives each run a token of its own. Nothing to renew.", "");
    archive(Some("fam/proj/keyless"));
    assert_eq!((first(&engine, question).0.as_str(), level(&engine, question)), ("fam/proj/keyless.md", Level::Answers));
}

/// Another process has put a model in place that is not on this machine any more, or not whole.
/// This one goes on with what it has, which is not what the memory holds: it says so.
#[test]
fn a_model_that_took_the_place_and_cannot_be_opened_is_said() {
    let Some(m) = memory("gone-model").filter(|_| has_plain()) else { return };
    let before = m.engine_with(&plain());
    embedded(&before);
    let model = m.another_model(160);
    let other = m.engine_with(&model);
    other.fill().unwrap();
    std::fs::remove_dir_all(&model).unwrap();
    let said = before.refresh(Duration::from_secs(3)).unwrap().expect("a notice");
    assert!(said.contains("another") && said.contains("cannot be opened"), "{said}");
    assert_eq!(first(&before, QUERY).0, "fam/proj/databases.md");
    assert!(before.refresh(Duration::MAX).unwrap().is_some(), "as long as it lasts");
    // Once it is there again, it is followed, and there is nothing to say.
    m.another_model(160);
    m.put("fam/proj/bread", "The dough rests for a night before it is baked.", "");
    assert_eq!(before.refresh(Duration::MAX), Ok(None));
    assert_eq!(first(&before, "how long does the dough rest").0, "fam/proj/bread.md");
}

/// The piece finds the note, the passage answers: what is shown is never the piece alone.
#[test]
fn what_is_shown_is_the_passage_around_what_was_found() {
    let Some(m) = memory("shown") else { return };
    let rule = "A customer sees the state of the delivery and its number, never the price that the carrier asked for, nor its name.";
    let detail =
        "The forklift of the third dock is under repair until the end of the month, so the pallets of that side are moved by hand and it takes twice the time.";
    m.put("fam/proj/customers", &format!("{} {rule}\n\n{detail}", "What is written here holds for every page of the portal. ".repeat(6)), "");
    let engine = m.engine();
    embedded(&engine);
    let answer = |each: usize| engine.answer("is the forklift of the third dock under repair", 1, 5_000, each, &Place::default()).unwrap().remove(0).text;
    let whole = answer(5_000);
    assert!(whole.starts_with("What is written here") && whole.contains(rule) && whole.ends_with("twice the time."), "{whole}");
    let short = answer(250);
    // A model that reads no pieces has nothing to say of where: from the beginning, then.
    let expected = if Embedder::load(&kept::paths::model_dir()).unwrap().finds_terms() { "forklift" } else { "What is written here" };
    assert!(short.contains(expected) && short.chars().count() <= 250, "{short}");
}

fn level(engine: &Engine, query: &str) -> Level {
    engine.find(query, false, 5, &Place::default()).unwrap().0[0].level
}

/// Notes on things that have nothing in common, with a question for each.
const THINGS: [(&str, &str, &str); 20] = [
    ("bees", "The hives are opened on warm days only.", "when are the hives opened"),
    ("boiler", "The pressure of the boiler is set to one bar and a half.", "what pressure for the boiler"),
    ("passport", "It is renewed at the town hall, six months before a trip.", "where to renew a passport"),
    ("piano", "The tuner comes every spring.", "who tunes the piano"),
    ("bread", "The dough rests for a night before it is baked.", "how long does the dough rest"),
    ("chess", "The club meets on Thursdays in the library.", "where does the chess club meet"),
    ("roof", "Three tiles were replaced after the storm of march.", "which tiles were replaced"),
    ("vaccines", "The dog gets his rabies shot in october.", "when is the dog vaccinated"),
    ("tax", "The yearly declaration is due at the end of may.", "deadline of the tax declaration"),
    ("bicycle", "The chain is oiled every five hundred kilometres.", "how often to oil the chain"),
    ("telescope", "Saturn is best seen in september this year.", "best month to see saturn"),
    ("wine", "The cellar stays at twelve degrees.", "temperature of the cellar"),
    ("choir", "The altos rehearse one hour before the others.", "rehearsal time of the altos"),
    ("swimming", "The pool closes in august for cleaning.", "is the pool open in august"),
    ("garden", "The tomatoes are planted after the last frost.", "when to plant tomatoes"),
    ("train", "The first one to the coast leaves at six.", "first train to the coast"),
    ("camera", "The battery of the old camera is no longer made.", "battery for the old camera"),
    ("knots", "A bowline does not slip under load.", "which knot does not slip"),
    ("coffee", "The beans are ground just before brewing.", "when to grind the beans"),
    ("snow", "The chains are in the boot of the car.", "where are the snow chains"),
];

/// The pieces of the passages only find better: nobody waits for them, and a note written
/// meanwhile passes before them.
#[test]
fn a_search_waits_for_the_passages_and_not_for_their_pieces() {
    // More of them until the pieces outlast the searches: how fast the machine is says how many.
    for parts in [60, 240] {
        let Some(m) = memory("pieces") else { return };
        let part = |i: usize| {
            (0..4).map(|n| format!("In part {i}, step {n}: the line stops, is cleaned and starts again. ").repeat(5)).collect::<Vec<_>>().join("\n\n")
        };
        m.put("fam/proj/assembly", &(0..parts).map(|i| format!("## Part {i}\n\n{}", part(i))).collect::<Vec<_>>().join("\n\n"), "");
        let engine = m.engine();
        engine.refresh(Duration::ZERO).unwrap();
        while engine.refresh(Duration::ZERO).unwrap().is_some() {
            std::thread::sleep(Duration::from_millis(50));
        }
        if !Embedder::load(&kept::paths::model_dir()).unwrap().finds_terms() {
            eprintln!("skipped: this model reads no pieces");
            return;
        }
        assert_eq!(engine.refresh(Duration::from_secs(600)), Ok(None));
        m.put("fam/proj/bread", "The dough rests for a night before it is baked.", "");
        assert_eq!(engine.refresh(Duration::from_secs(600)), Ok(None));
        assert_eq!(first(&engine, "how long does the dough rest").0, "fam/proj/bread.md");
        let on_their_way = engine.vectors().unwrap() < texts(&m);
        // Who asks for the end has it.
        assert_eq!((engine.refresh(Duration::MAX), engine.vectors()), (Ok(None), Ok(texts(&m))));
        if on_their_way {
            return;
        }
    }
    panic!("the searches waited for the pieces");
}

fn usual(m: &Memory) -> serde_json::Value {
    let raw = rusqlite::Connection::open(Store::path(&m.0)).unwrap();
    let found: String = raw.query_row("select ifnull((select v from meta where k = 'usual'), 'null')", [], |r| r.get(0)).unwrap();
    serde_json::from_str(&found).unwrap()
}

#[test]
fn a_memory_finds_what_is_usual_in_it_and_again_once_a_tenth_changed() {
    let Some(m) = memory("usual") else { return };
    let engine = m.engine();
    embedded(&engine);
    assert_eq!((engine.learn_usual(), usual(&m)), (Ok(0), serde_json::Value::Null), "two notes say nothing of what is usual");
    let nowhere = "why does the compiler refuse this bound";
    assert_eq!(level(&engine, nowhere), Level::Nothing);

    let put = |(name, body, asks): &(&str, &str, &str)| m.put(&format!("life/home/{name}"), body, asks);
    THINGS[..17].iter().for_each(put);
    embedded(&engine);
    assert_eq!((engine.learn_usual(), engine.learn_usual()), (Ok(17), Ok(0)), "once");
    // Asked again without their notes, they found nothing as close as their own.
    let found = usual(&m);
    let own = engine.find(THINGS[4].2, false, 5, &Place::default()).unwrap().0.remove(0);
    assert!(f64::from(own.cosine) > found["usual"]["mean"][0].as_f64().unwrap() + 0.1, "{found} {}", own.cosine);
    assert_eq!((own.path.as_str(), own.level), ("life/home/bread.md", Level::Answers));
    // The name of a note at most: among so few, it is closer than one or two of them.
    assert!(level(&engine, nowhere) < Level::Related);

    // Another process has it as it is, and finds the same when it has to look for it.
    let other = m.engine();
    assert_eq!((other.learn_usual(), level(&other, THINGS[4].2)), (Ok(0), Level::Answers));
    rusqlite::Connection::open(Store::path(&m.0)).unwrap().execute_batch("delete from meta where k = 'usual'").unwrap();
    assert_eq!((other.learn_usual(), usual(&m)), (Ok(17), found.clone()));

    put(&THINGS[17]);
    embedded(&engine);
    assert_eq!((engine.learn_usual(), usual(&m)), (Ok(0), found.clone()), "one note of twenty is not a tenth");
    THINGS[18..].iter().for_each(put);
    embedded(&engine);
    assert_eq!(engine.learn_usual(), Ok(20));
    assert_ne!(usual(&m)["usual"], found["usual"]);
}

#[test]
fn the_descriptions_do_when_too_few_notes_have_questions() {
    let Some(m) = memory("described") else { return };
    for (name, body, _) in THINGS {
        let content = Content { description: body.into(), kind: "project".into(), body: body.into(), ..Content::default() };
        m.write(&format!("life/home/{name}"), Kind::Put(content));
    }
    let engine = m.engine();
    embedded(&engine);
    assert_eq!(engine.learn_usual(), Ok(THINGS.len() + 2));
    assert_eq!(engine.find("when does the tuner of the piano come", false, 5, &Place::default()).unwrap().0[0].level, Level::Answers);
}

/// The vectors that are not of the size of their model, and those of each model.
fn sizes(m: &Memory) -> (i64, Vec<(String, usize, bool)>) {
    let raw = rusqlite::Connection::open(Store::path(&m.0)).unwrap();
    let wrong = "select count(*) from vectors v join models m on m.id = v.model_id where length(v.v) != m.dim";
    (raw.query_row(wrong, [], |r| r.get(0)).unwrap(), m.models())
}

/// Has this model take the place of the one that answers, while somebody asks all the time.
fn switch(m: &Memory, engine: &Arc<Engine>) {
    let before = m.models().into_iter().find(|(.., answers)| *answers).unwrap();
    let done = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            while !done.load(std::sync::atomic::Ordering::SeqCst) {
                engine.refresh(Duration::ZERO).unwrap();
                assert_eq!(first(engine, QUERY).0, "fam/proj/databases.md");
                let (wrong, _) = sizes(m);
                assert_eq!(wrong, 0);
            }
        });
        let filled = (0..3).map(|_| engine.fill()).collect::<Result<Vec<_>, _>>();
        // Said before anything can fail, or the other thread would never end.
        done.store(true, std::sync::atomic::Ordering::SeqCst);
        filled.unwrap();
    });
    // Nobody asks: it goes to the end, and the vectors of the other one go.
    engine.fill().unwrap();
    let (wrong, models) = sizes(m);
    assert_eq!((wrong, models.len(), models[0].2, engine.vectors()), (0, 1, true, Ok(models[0].1)), "{models:?}");
    assert_ne!(models[0].0, before.0);
    // It took the place with the passages. Their pieces follow, for a model that reads them.
    engine.embed().unwrap();
    assert_eq!((embedded(engine), engine.fill().unwrap(), engine.vectors()), ((0, 0), Pass::default(), Ok(texts(m))), "nothing is missing");
}

#[test]
fn a_search_never_waits_for_the_new_model_to_be_ready() {
    // More of them until the search comes in the middle.
    for parts in [100, 400] {
        let Some(m) = memory("yield") else { return };
        let part = |i: usize| format!("## Part {i}\n\nThe part {i} of the line stops, is cleaned and starts again. ").repeat(3);
        m.put("fam/proj/assembly", &(0..parts).map(part).collect::<Vec<_>>().join("\n\n"), "");
        embedded(&m.engine_with(&plain()));
        let engine = m.engine_with(&m.another_model(160));
        let answering = || m.models().into_iter().filter(|(.., answers)| *answers).map(|(name, ..)| name).collect::<Vec<_>>();
        let before = answering();
        engine.refresh(Duration::MAX).unwrap();
        let in_the_middle = std::thread::scope(|scope| {
            let filling = scope.spawn(|| engine.fill());
            // It has the desk since its first vectors at least.
            while !filling.is_finished() && (m.models().len() < 2 || m.models().iter().any(|(_, vectors, _)| *vectors == 0)) {
                std::thread::sleep(Duration::from_millis(1));
            }
            // As a search does: it waits for the new notes, then it asks.
            assert_eq!(engine.refresh(Duration::MAX), Ok(None));
            assert_eq!(first(&engine, QUERY).0, "fam/proj/databases.md");
            assert!(filling.join().unwrap().unwrap().texts > 0);
            answering() == before
        });
        if in_the_middle {
            let left = engine.fill().unwrap();
            assert!(left.texts > 0 && answering() != before, "{left:?}");
            return;
        }
    }
    panic!("the search waited for the new model");
}

fn pump(m: &Memory) {
    let about = |year: usize| format!("In {year} the pump, the timer and the pipes were looked at before the first warm week. ").repeat(4);
    m.put("fam/proj/pump", &(2021..2025).map(about).collect::<Vec<_>>().join("\n\n"), "when is the pump looked at");
}

#[test]
fn a_new_model_makes_its_vectors_while_the_one_before_answers() {
    let Some(m) = memory("switch").filter(|_| has_plain()) else { return };
    pump(&m);
    let before = m.engine_with(&plain());
    assert_eq!(embedded(&before), (3, 7));

    // With a shorter window, so that the notes are to be cut in another way.
    let model = m.another_model(160);
    let engine = m.engine_with(&model);
    let budget = || Store::open(&m.0).unwrap().budget().unwrap();
    assert_eq!((embedded(&engine), engine.vectors()), ((0, 0), Ok(7)), "nothing to do for the one that answers");
    // Written meanwhile: it is read by the one that answers, then by the other.
    m.put("fam/proj/bread", "The dough rests for a night before it is baked.", "");
    assert_eq!(embedded(&engine), (1, 1));
    assert_eq!((first(&engine, "how long does the dough rest").0.as_str(), budget()), ("fam/proj/bread.md", 450));
    switch(&m, &engine);
    assert_eq!((first(&engine, "when is the pump looked at").0.as_str(), budget()), ("fam/proj/pump.md", 98));

    // A process that was there since before goes on with the one that answers now.
    assert_eq!((embedded(&before), before.vectors()), ((0, 0), engine.vectors()));
    assert_eq!((first(&before, QUERY).0.as_str(), budget()), ("fam/proj/databases.md", 98));
    assert_eq!(before.fill().unwrap(), Pass::default(), "and does not take its place back");

    // One that starts with the first model again does. The other is gone from the disk.
    std::fs::remove_dir_all(&model).unwrap();
    let back = m.engine_with(&plain());
    assert_eq!((back.fill().unwrap().texts, embedded(&back)), (0, (4, 8)), "it does without the one that is gone");
    assert_eq!((budget(), m.models().len(), first(&back, QUERY).0.as_str()), (450, 1, "fam/proj/databases.md"));
    // Those that were there follow again.
    assert_eq!((embedded(&engine), engine.vectors()), ((0, 0), back.vectors()));
}

#[test]
fn a_model_of_another_size_takes_over_and_gives_back() {
    let other = std::env::var("KEPT_TEST_MODEL").map_or_else(|_| kept::paths::alt_model_dir(), PathBuf::from);
    let Some(m) = memory("size").filter(|_| kept::install::has_model(&other)) else {
        model::absent("a second model, `KEPT_TEST_MODEL` names one");
        return;
    };
    pump(&m);
    let first_pass = embedded(&m.engine());
    let all = texts(&m);
    assert_eq!(first_pass, (3, all));
    let dim = |m: &Memory| {
        let raw = rusqlite::Connection::open(Store::path(&m.0)).unwrap();
        raw.query_row("select distinct length(v) from vectors", [], |r| r.get::<_, i64>(0)).unwrap()
    };
    let first_dim = dim(&m);
    switch(&m, &m.engine_with(&other));
    assert_ne!(dim(&m), first_dim, "a second model of the same size proves nothing");
    let raw = rusqlite::Connection::open(Store::path(&m.0)).unwrap();
    assert_eq!(raw.query_row("pragma integrity_check", [], |r| r.get::<_, String>(0)).unwrap(), "ok");
    let back = m.engine();
    switch(&m, &back);
    assert_eq!((dim(&m), back.vectors()), (first_dim, Ok(all)));
}

#[test]
fn another_model_cuts_the_notes_once_and_not_back_and_forth() {
    let Some(m) = memory("cut").filter(|_| has_plain()) else { return };
    let about = |year: usize| format!("In {year} the pump, the timer and the pipes were looked at before the first warm week. ").repeat(4);
    m.put("fam/proj/pump", &(2021..2025).map(about).collect::<Vec<_>>().join("\n\n"), "");
    let mut store = Store::open(&m.0).unwrap();
    let count = |store: &Store| store.passages_since(0).unwrap().iter().map(|(_, p)| p.len()).sum::<usize>();
    let (budget, passages) = (store.budget().unwrap(), count(&store));
    // As left by a model with a shorter window.
    store.cut_for(130).unwrap();
    let short = count(&store);
    assert!(short > passages);
    let engine = m.engine_with(&plain());
    assert_eq!(count(&store), short, "opening the memory changes nothing");
    let first_pass = embedded(&engine);
    assert_eq!(first_pass, (3, texts(&m)), "cut for this model before anything is embedded");
    assert_eq!((store.budget(), count(&store)), (Ok(budget), passages));

    // The other model again, in another process. This one follows, and does not insist.
    store.cut_for(130).unwrap();
    assert_eq!(embedded(&engine).0, 1);
    assert_eq!((store.budget(), count(&store)), (Ok(130), short));
    assert_eq!(first(&engine, "when is the pump looked at").0, "fam/proj/pump.md");
}

#[test]
fn a_database_that_moves_under_the_engine_never_gives_a_wrong_answer() {
    let Some(m) = memory("moves") else { return };
    let engine = m.engine();
    assert_eq!(engine.refresh(Duration::MAX), Ok(None));

    // Another process is in the middle of a write: what it has not finished is not there.
    let other = rusqlite::Connection::open(Store::path(&m.0)).unwrap();
    other.execute_batch("begin exclusive; update notes set description = 'half written', rev = rev + 100").unwrap();
    let started = Instant::now();
    assert_eq!(engine.refresh(Duration::MAX), Ok(None));
    assert!(engine.search(QUERY, false, &Place::default()).unwrap().contains("what to know of it"));
    assert!(started.elapsed() < Duration::from_secs(10), "less than who waits for the other to finish: {:?}", started.elapsed());
    other.execute_batch("rollback").unwrap();
    drop(other);

    // Removed: said, for as long as it is gone.
    let (path, aside) = (Store::path(&m.0), m.0.join("aside"));
    std::fs::rename(&path, &aside).unwrap();
    for _ in 0..2 {
        assert!(engine.refresh(Duration::MAX).unwrap_err().contains("no longer there"));
    }
    std::fs::rename(&aside, &path).unwrap();
    assert_eq!(engine.refresh(Duration::MAX), Ok(None));

    // Replaced: the notes and the vectors are those of the new one, whatever their revision.
    let backup = Memory(m.0.with_extension("backup"));
    Store::open(&backup.0).unwrap();
    backup.put(DATABASES, "Every agent of the staging has its own database, isolated from the others.", "");
    backup.put("fam/proj/bread", "The dough rests for a night before it is baked.", "");
    for journal in ["kept.db-wal", "kept.db-shm"] {
        let _ = std::fs::remove_file(m.0.join(journal));
    }
    std::fs::rename(Store::path(&backup.0), &path).unwrap();
    assert_eq!((embedded(&engine), engine.vectors()), ((2, 2), Ok(2)));
    assert_eq!((engine.count(), first(&engine, "how long does the dough rest").0.as_str()), (Ok(2), "fam/proj/bread.md"));
    assert!(!engine.search("apple trees of the orchard", true, &Place::default()).unwrap().contains("orchard.md"), "nothing is left of the old one");
    // Written to since, by another connection: the new journal is the right one.
    m.write("fam/proj/bread", Kind::Append { text: "## Oven\n\nTwo hundred and forty degrees.".into(), verified: "2026-01-02".into() });
    assert_eq!(embedded(&engine), (1, 1));
    assert_eq!(rusqlite::Connection::open(&path).unwrap().query_row("pragma integrity_check", [], |r| r.get::<_, String>(0)).unwrap(), "ok");
}
