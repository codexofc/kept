//! Model loading and encoding.
//!
//! No download, at build time or at run time: the model directory is given, or
//! loading fails naming the missing file. The weights are 8 bits on the linear layers
//! and 4 on the word table, the activations stay in full precision: cosine 0.999 with
//! the original on real paragraphs.

use crate::chunking::{budget_for, Sizes, SHORT};
use crate::model::ModelConfig;
use crate::models::Prompts;
use crate::pooling::{pool, Pooling};
use crate::runtime::{Model, Output};
use crate::sparse::Terms;
use crate::tokenizer::AnyTokenizer;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

/// What a model makes of a text.
#[derive(Debug, Clone, PartialEq)]
pub struct Encoded {
    /// Normalised.
    pub vector: Vec<f32>,
    /// Empty for a model that finds none.
    pub terms: Terms,
    /// Whether the text was cut by the window.
    pub truncated: bool,
}

/// What is close, as a cosine: each model spreads its vectors in its own way.
#[derive(Debug)]
pub struct Closeness {
    /// A question and the note that answers it, in a memory too small to say what is usual.
    pub answer: f32,
    /// Two notes that are worth reading together.
    pub lesson: f32,
    /// Two notes that say the same.
    pub duplicate: f32,
    /// Two wordings of one question.
    pub same_question: f32,
    /// How far from the closest note of a question another one may still be the right one.
    pub window: f32,
    /// What a note gains when its project is open, then when it is only of its family. The
    /// notes of the project have both.
    pub open: (f32, f32),
}

/// Set on granite, but for what an open project brings: that is the share of the window it has
/// with ours, and is not measured.
const OTHERS: Closeness = Closeness { answer: 0.68, lesson: 0.70, duplicate: 0.90, same_question: 0.85, window: 0.10, open: (0.03, 0.02) };
/// Those of `kept-embedding-v1` were set on a real memory of a thousand notes. Its pairs were
/// read one by one for the duplicates: two notes that say the same are above 0.88, and those
/// that have to live side by side below 0.82. A note refused for nothing costs more than one
/// written twice. The others let through as many pairs, or as many questions, as granite.
const OURS: Closeness = Closeness { answer: 0.40, lesson: 0.31, duplicate: 0.86, same_question: 0.75, window: 0.19, open: (0.06, 0.04) };

/// A graph and its session, opened by the first text: a pass that finds nothing to embed,
/// which is most of them, reads two small files and no model.
struct Graph {
    file: PathBuf,
    outputs: &'static [&'static str],
    /// See `Model::open`.
    bounded: bool,
    session: Mutex<Option<Arc<Model>>>,
}

impl Graph {
    fn new(file: PathBuf, outputs: &'static [&'static str], bounded: bool) -> Self {
        Graph { file, outputs, bounded, session: Mutex::default() }
    }

    fn run(&self, ids: &[u32], urgent: bool) -> Result<Vec<Output>, String> {
        let mut session = self.session.lock().map_err(|_| "the model stopped on an earlier error".to_string())?;
        let open = match &*session {
            Some(open) => Arc::clone(open),
            None => Arc::clone(session.insert(Arc::new(Model::open(&self.file, self.bounded)?))),
        };
        drop(session);
        open.run(ids, self.outputs, urgent)
    }

    fn close(&self) {
        if let Ok(mut session) = self.session.lock() {
            *session = None;
        }
    }
}

pub struct Embedder {
    dir: PathBuf,
    /// What reads the notes, and the questions too when the model has one graph.
    notes: Graph,
    /// Ours has two, over the same weights: each session costs 75 MB, and a search only needs
    /// this one.
    questions: Option<Graph>,
    tokenizer: OnceLock<Result<AnyTokenizer, String>>,
    /// `None` for a model that gives the vector of the text itself.
    pooling: Option<Pooling>,
    config: ModelConfig,
    prompts: Prompts,
}

impl std::fmt::Debug for Embedder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Embedder").field("pooling", &self.pooling).finish_non_exhaustive()
    }
}

impl Embedder {
    /// Loads a model from a local directory. Configuration and pooling are read
    /// before the weights, so an incomplete directory names what is missing.
    pub fn load(dir: &Path) -> Result<Self, String> {
        let there = |file: &str| dir.join(file).exists();
        if there(crate::models::QUESTIONS) || there(crate::models::NOTES) {
            return Self::load_ours(dir);
        }
        let config = read_text(dir, "config.json")?;
        let mut config = ModelConfig::parse(&config)?;
        // sentence-transformers caps the sequence below the position table.
        if let Ok(sbert) = std::fs::read_to_string(dir.join("sentence_bert_config.json")) {
            if let Some(n) = serde_json::from_str::<serde_json::Value>(&sbert).ok().and_then(|v| v["max_seq_length"].as_u64()) {
                config.max_tokens = config.max_tokens.min(n as usize);
            }
        }
        let pooling = read_text(dir, "1_Pooling/config.json")?;
        let pooling = Some(Pooling::from_config(&pooling)?);

        if !there("sentencepiece.bpe.model") && !there("tokenizer.json") {
            return Err(format!("neither sentencepiece.bpe.model nor tokenizer.json in {}", dir.display()));
        }
        let weights = crate::models::weights(dir);
        if !weights.exists() {
            return Err(format!("model.onnx missing from {}: run `kept init`", dir.display()));
        }

        let prompts = crate::models::prompts_for(dir);
        let notes = Graph::new(weights, &["last_hidden_state"], false);
        Ok(Embedder { dir: dir.to_path_buf(), notes, questions: None, tokenizer: OnceLock::new(), pooling, config, prompts })
    }

    /// `kept-embedding-v1`, which is two graphs and says nothing else of itself.
    fn load_ours(dir: &Path) -> Result<Self, String> {
        for file in [crate::models::NOTES, crate::models::QUESTIONS] {
            if !dir.join(file).exists() {
                return Err(format!("{file} missing from {}: run `kept init`", dir.display()));
            }
        }
        if !dir.join("tokenizer.bin").exists() && !dir.join("tokenizer.json").exists() {
            return Err(format!("tokenizer.json missing from {}: run `kept init`", dir.display()));
        }
        Ok(Embedder {
            dir: dir.to_path_buf(),
            notes: Graph::new(dir.join(crate::models::NOTES), &["dense", "terms"], true),
            questions: Some(Graph::new(dir.join(crate::models::QUESTIONS), &["dense", "question_terms"], true)),
            tokenizer: OnceLock::new(),
            pooling: None,
            config: ModelConfig::ours(),
            prompts: Prompts::default(),
        })
    }

    /// Gives the memory of the model back once the texts being read are. The next one opens
    /// it again, in a fifth of a second.
    pub fn close(&self) {
        self.rest();
        self.questions.as_ref().unwrap_or(&self.notes).close();
    }

    /// Gives back what only the notes need.
    pub fn rest(&self) {
        if self.questions.is_some() {
            self.notes.close();
        }
    }

    /// How the notes are cut for it.
    pub fn sizes(&self) -> Sizes {
        Sizes { long: budget_for(self.window()), short: self.finds_terms().then_some(SHORT) }
    }

    pub fn closeness(&self) -> &'static Closeness {
        if self.finds_terms() {
            &OURS
        } else {
            &OTHERS
        }
    }

    /// Whether it finds the terms of a text next to its vector.
    pub fn finds_terms(&self) -> bool {
        self.questions.is_some()
    }

    /// Where the model is.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Truncation happens inside the tokenizer, markers included.
    fn tokenizer(&self) -> Result<&AnyTokenizer, String> {
        self.tokenizer.get_or_init(|| AnyTokenizer::from_model_dir(&self.dir, self.config.max_tokens, self.config.vocab_size)).as_ref().map_err(Clone::clone)
    }

    /// The prefixes this model expects; empty for most.
    pub fn prompts(&self) -> &Prompts {
        &self.prompts
    }

    /// A document text as the model wants to see it.
    pub fn document_text(&self, text: &str) -> String {
        format!("{}{text}", self.prompts.document)
    }

    /// A query text as the model wants to see it.
    pub fn query_text(&self, text: &str) -> String {
        format!("{}{text}", self.prompts.query)
    }

    /// Encodes a query, prefix included. Somebody waits for it: it passes before the
    /// notes being embedded.
    pub fn encode_query(&self, text: &str) -> Result<Encoded, String> {
        self.encode_one(&self.query_text(text), self.questions.as_ref().unwrap_or(&self.notes), true)
    }

    pub fn dim(&self) -> usize {
        self.config.hidden_size
    }

    /// The model window in tokens. Chunk size derives from it.
    pub fn window(&self) -> usize {
        self.config.max_tokens
    }

    pub fn pooling(&self) -> Option<Pooling> {
        self.pooling
    }

    /// Whether this text gets cut by the model window.
    pub fn would_truncate(&self, text: &str) -> bool {
        self.tokenizer().is_ok_and(|t| t.encode(text).truncated)
    }

    /// Token count of the text, markers included, after truncation.
    pub fn token_count(&self, text: &str) -> usize {
        self.tokenizer().map_or(0, |t| t.encode(text).ids.len())
    }

    /// Encodes a text into a normalised vector, so the cosine reduces to a dot
    /// product at search time. Both graphs give the same one: it comes from the one that is
    /// open most of the time.
    pub fn encode(&self, text: &str) -> Result<Vec<f32>, String> {
        self.encode_one(text, self.questions.as_ref().unwrap_or(&self.notes), false).map(|e| e.vector)
    }

    /// Encodes a text of a note.
    pub fn encode_checked(&self, text: &str) -> Result<Encoded, String> {
        self.encode_one(text, &self.notes, false)
    }

    fn encode_one(&self, text: &str, graph: &Graph, urgent: bool) -> Result<Encoded, String> {
        let enc = self.tokenizer()?.encode(text);
        let mut outputs = graph.run(&enc.ids, urgent)?.into_iter();
        let (Some(hidden), terms) = (outputs.next(), outputs.next()) else { return Err("the model returned nothing".into()) };
        if hidden.dim != self.config.hidden_size {
            return Err(format!("the model returns {} dimensions, {} expected", hidden.dim, self.config.hidden_size));
        }
        let v = self.pooling.map_or_else(|| hidden.data.clone(), |how| pool(&hidden.data, hidden.dim, how));

        // A NaN must never reach the index: it compares with nothing, and hides the text.
        let terms = terms.map(|t| t.data).unwrap_or_default();
        if v.iter().chain(&terms).any(|x| !x.is_finite()) {
            return Err(format!("non-finite vector for a text of {} characters, encoding refused", text.chars().count()));
        }
        let number = |(term, weight): (usize, f32)| Some((u16::try_from(term).ok()?, weight));
        let terms = terms.into_iter().enumerate().filter(|(_, weight)| *weight > 0.0).filter_map(number).collect();
        let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
        let vector = if norm == 0.0 { v } else { v.into_iter().map(|x| x / norm).collect() };
        Ok(Encoded { vector, terms, truncated: enc.truncated })
    }

    /// Encodes several texts, in order, with the truncation flag of each. The runtime
    /// spreads each text over its threads, so there is nothing to gain in sharing the
    /// texts out as well.
    pub fn encode_many(&self, texts: &[String]) -> Result<Vec<Encoded>, String> {
        texts.iter().map(|t| self.encode_checked(t)).collect()
    }
}

fn read_text(dir: &Path, name: &str) -> Result<String, String> {
    std::fs::read_to_string(dir.join(name)).map_err(|_| format!("{name} missing from {}", dir.display()))
}
