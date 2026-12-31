//! Splitting a note into indexable chunks.
//!
//! One vector for a long note represents its dominant topic, not its details, and
//! the model truncates what exceeds its window. So notes are split along their
//! markdown structure, never in the middle of a paragraph: a halved idea gives two
//! vectors that mean nothing.

use regex::Regex;
use std::sync::LazyLock;

/// A chunk of a note, with its position, so the passage that answered can be shown
/// and not only the note that contains it.
#[derive(Debug, Clone)]
pub struct Chunk {
    pub ordinal: usize,
    pub start: usize,
    pub text: String,
}

impl Chunk {
    /// Prefixes the chunk with the note's name and description. A paragraph that
    /// never names its subject stays findable once it gets its title back.
    pub fn with_context(&self, name: &str, description: &str) -> String {
        context(name, description) + &self.text
    }
}

/// How a note is cut, in tokens, for a model: in passages, and these once more in short
/// pieces. A passage says what is spoken of, a piece finds the detail that is lost in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sizes {
    pub long: usize,
    /// `None` for a model that reads the passages only.
    pub short: Option<usize>,
}

impl From<usize> for Sizes {
    fn from(long: usize) -> Self {
        Sizes { long, short: None }
    }
}

/// Of a short piece: five hundred characters, header not included.
pub const SHORT: usize = 500 / 3;

/// The passages of a note. The last one goes with the one before when all it says is what to
/// read as well, for the models that read pieces: those of the others stay cut as they have
/// always been.
pub fn passages(body: &str, sizes: Sizes) -> Vec<Chunk> {
    let mut out = split(body, sizes.long);
    if sizes.short.is_some() && out.len() > 1 && out.last().is_some_and(|last| LINK.is_match(&last.text) && says_nothing(&last.text)) {
        if let (Some(last), Some(before)) = (out.pop(), out.last_mut()) {
            before.text = body[before.start..last.start + last.text.len()].to_string();
        }
    }
    out
}

/// The pieces of a passage, none when there would be one: it is the passage. One that says
/// nothing by itself goes with the one before, or the next when it comes first.
pub fn pieces(passage: &str, sizes: Sizes) -> Vec<Chunk> {
    let Some(size) = sizes.short else { return Vec::new() };
    let mut out: Vec<Chunk> = Vec::new();
    for piece in split(passage, size) {
        match out.last_mut() {
            Some(before) if says_nothing(&piece.text) || says_nothing(&before.text) => {
                before.text = passage[before.start..piece.start + piece.text.len()].to_string();
            }
            _ => out.push(Chunk { ordinal: out.len(), ..piece }),
        }
    }
    if out.len() == 1 {
        out.clear();
    }
    out
}

/// Under this many characters, once its links and its marks are gone, a text is not worth a
/// row of its own: "Why: a legal risk", or a list of notes to read as well.
const SOMETHING: usize = 80;

/// To another note, or to a page.
static LINK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[\[[^\]]*\]\]|\[[^\]]*\]\([^)]*\)|https?://\S+").expect("a fixed expression"));

fn says_nothing(text: &str) -> bool {
    let words = LINK.replace_all(text, " ");
    let kept = words.split(|c: char| c.is_whitespace() || "#*_`>|~-+=[]()".contains(c)).filter(|word| !word.is_empty());
    // The words with one space between two of them.
    kept.map(|word| word.chars().count() + 1).sum::<usize>() <= SOMETHING
}

/// What precedes the text of every chunk of a note.
pub fn context(name: &str, description: &str) -> String {
    let separator = if description.is_empty() { "" } else { "\n" };
    format!("{name}{separator}{description}\n\n")
}

/// Rough token estimate. The budget is a target, not a hard limit, and running the
/// tokenizer here would cost more than the split itself.
fn estimate_tokens(text: &str) -> usize {
    text.len() / 3 + 1
}

/// Splits a note body into chunks aiming at `budget` tokens. Each one is a slice of the
/// body, from its first block to its last.
pub fn split(body: &str, budget: usize) -> Vec<Chunk> {
    let mut out: Vec<Chunk> = Vec::new();
    for (start, block) in blocks(body) {
        // A heading marks a change of topic, so it always opens a chunk.
        let opens = block.starts_with('#') || out.last().is_none_or(|c| estimate_tokens(&c.text) + estimate_tokens(block) > budget);
        if opens {
            out.push(Chunk { ordinal: out.len(), start, text: block.to_string() });
        } else if let Some(chunk) = out.last_mut() {
            chunk.text = body[chunk.start..start + block.len()].to_string();
        }
    }
    out
}

/// A chunk as 0.7 had it, its paragraphs separated by one blank line whatever the note says.
pub(crate) fn as_before(text: &str) -> String {
    blocks(text).into_iter().map(|(_, block)| block).collect::<Vec<_>>().join("\n\n")
}

/// Blocks separated by a blank line, with their byte offset. A block is never cut,
/// even when it alone exceeds the budget.
fn blocks(body: &str) -> Vec<(usize, &str)> {
    let mut out = Vec::new();
    let mut start = 0usize;
    let bytes = body.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'\n' && i + 1 < bytes.len() && bytes[i + 1] == b'\n' {
            let block = body[start..i].trim();
            if !block.is_empty() {
                out.push((start + leading_ws(&body[start..i]), block));
            }
            i += 2;
            while i < bytes.len() && bytes[i] == b'\n' {
                i += 1;
            }
            start = i;
            continue;
        }
        i += 1;
    }
    let block = body[start..].trim();
    if !block.is_empty() {
        out.push((start + leading_ws(&body[start..]), block));
    }
    out
}

fn leading_ws(s: &str) -> usize {
    s.len() - s.trim_start().len()
}

/// Room left for the context prefix and the sequence markers.
const CONTEXT_RESERVE: usize = 62;

/// Chunk capacity derived from the model window, so the split follows the model.
pub fn budget_for(window: usize) -> usize {
    window.saturating_sub(CONTEXT_RESERVE).max(1)
}
