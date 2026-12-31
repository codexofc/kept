//! The search by words, next to the search by meaning.
//!
//! A vector knows what a paragraph is about, and misses the exact name it contains: an
//! error code, a function, a product. BM25 knows only that. Kept in memory and made again
//! when the notes change, it takes a few tens of milliseconds for a thousand notes and
//! needs no table of its own.
//!
//! What is compared is not quite the word: a name such as `retryCount` is also its parts, a
//! long word is its first letters, whatever its ending, and the words that say nothing of a
//! subject are left out.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;
use unicode_normalization::UnicodeNormalization;

/// The usual constants of BM25: how fast a repeated word stops counting, and how much a
/// long passage is held against it.
const REPEAT: f32 = 1.2;
const LENGTH: f32 = 0.75;

/// How many letters of a word are compared: its endings differ from a note to a question.
const STEM: usize = 5;
/// English and French words that are in every subject, without their accents.
const SMALL: &str = "\
    a about ai all also an and any are as at au aussi aux avec avez avoir avons be by can \
    car ce ces cette combien comme comment could dans de des do does dois doit donc du elle \
    en est et etait etre faire fait faut for from had has have here how i if il in into is \
    it its je just la le les leur leurs ma mais me meme mes moins mon more my ne no nos not \
    notre nous of on only ont or other ou our out par pas peut peux plus pour pourquoi quand \
    que quel quelle quelles quels qui quoi sa se ses should si so some son sont sur ta tes \
    than that the their them then there they this to ton tous tout toute toutes tres tu un \
    une up us very vos votre vous was we were what when where which why will with would y \
    you";
static SMALL_WORDS: LazyLock<HashSet<&str>> = LazyLock::new(|| SMALL.split(' ').collect());

#[derive(Default)]
pub struct Words {
    /// How many terms each passage holds.
    lengths: Vec<f32>,
    /// Term to the passages that hold it, by their place, with how many times.
    found_in: HashMap<String, Vec<(u32, u16)>>,
}

/// Cut at everything but letters, digits and underscores.
fn cut(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !c.is_alphanumeric() && c != '_').filter(|w| !w.is_empty())
}

/// Without accents.
fn bare(word: &str) -> Cow<'_, str> {
    if word.is_ascii() {
        return Cow::Borrowed(word);
    }
    Cow::Owned(word.nfd().filter(|c| !unicode_normalization::char::is_combining_mark(*c)).collect())
}

fn lower(word: &str) -> String {
    word.chars().flat_map(char::to_lowercase).collect()
}

/// The parts of a name: `HTTPServer2` gives `HTTP`, `Server` and `2`.
fn parts(name: &str) -> Vec<&str> {
    let letters: Vec<(usize, char)> = name.char_indices().collect();
    let (mut out, mut start) = (Vec::new(), 0);
    for (i, &(at, c)) in letters.iter().enumerate().skip(1) {
        let before = letters[i - 1].1;
        let opens_a_word = c.is_uppercase() && (!before.is_uppercase() || letters.get(i + 1).is_some_and(|(_, next)| next.is_lowercase()));
        if c == '_' || before == '_' || c.is_numeric() != before.is_numeric() || opens_a_word {
            out.push(&name[start..at]);
            start = at;
        }
    }
    out.push(&name[start..]);
    out.retain(|part| !part.starts_with('_'));
    out
}

/// What a text is compared by.
pub fn terms(text: &str) -> impl Iterator<Item = String> + '_ {
    cut(text).flat_map(terms_of)
}

/// The terms of one word.
fn terms_of(word: &str) -> Vec<String> {
    let word = bare(word);
    let mut out = vec![lower(&word)];
    if word.contains('_') || word.contains(char::is_uppercase) {
        let parts = parts(&word);
        // One part alone is the word again, but for `_name`.
        if parts.len() > 1 || word.contains('_') {
            out.extend(parts.into_iter().map(lower));
        }
    }
    // Before they are cut: a long word may begin as a small one.
    out.retain(|w| !SMALL_WORDS.contains(w.as_str()));
    for w in &mut out {
        if let Some((end, _)) = w.char_indices().nth(STEM).filter(|_| w.chars().all(char::is_alphabetic)) {
            w.truncate(end);
        }
    }
    out
}

/// How rare a term is when `held` passages of `total` have it.
fn rare(total: f32, held: usize) -> f32 {
    let held = held as f32;
    (1.0 + (total - held + 0.5) / (held + 0.5)).ln()
}

impl Words {
    /// A text says the same words again and again: each one is read once, and what follows
    /// counts numbers.
    pub fn new(passages: impl IntoIterator<Item = impl AsRef<str>>) -> Self {
        let mut lengths = Vec::new();
        let (mut numbers, mut read) = (HashMap::<String, u32>::new(), HashMap::<String, Vec<u32>>::new());
        let mut found_in = Vec::<Vec<(u32, u16)>>::new();
        let mut found = Vec::new();
        for text in passages {
            let id = lengths.len() as u32;
            found.clear();
            for w in cut(text.as_ref()) {
                if !read.contains_key(w) {
                    let number = |term| {
                        let next = numbers.len() as u32;
                        *numbers.entry(term).or_insert(next)
                    };
                    read.insert(w.to_string(), terms_of(w).into_iter().map(number).collect());
                }
                found.extend_from_slice(&read[w]);
            }
            lengths.push(found.len() as f32);
            found.sort_unstable();
            found_in.resize_with(numbers.len(), Vec::new);
            for same in found.chunk_by(|a, b| a == b) {
                found_in[same[0] as usize].push((id, u16::try_from(same.len()).unwrap_or(u16::MAX)));
            }
        }
        let found_in = numbers.into_iter().map(|(term, n)| (term, std::mem::take(&mut found_in[n as usize]))).collect();
        Words { lengths, found_in }
    }

    /// What each passage shares with a query, in the order they were given: what it scores
    /// over what the terms of the query are worth. 0 when it has none of them, about 1 when it
    /// has them all, more when it repeats them. Two queries can be compared: the best passage
    /// for a query nobody answers is not worth the best one for another.
    pub fn scores(&self, query: &str) -> Vec<f32> {
        let total = self.lengths.len() as f32;
        let mean = (self.lengths.iter().sum::<f32>() / total.max(1.0)).max(1.0);
        let mut scores = vec![0.0f32; self.lengths.len()];
        let mut asked: Vec<String> = terms(query).collect();
        asked.sort_unstable();
        asked.dedup();
        let mut worth = 0.0;
        for term in &asked {
            let Some(found) = self.found_in.get(term) else {
                // Nobody knows what it is worth: half of the rarest there can be.
                worth += rare(total, 0) / 2.0;
                continue;
            };
            let value = rare(total, found.len());
            worth += value;
            for &(id, count) in found {
                let count = f32::from(count);
                let long = 1.0 - LENGTH + LENGTH * self.lengths[id as usize] / mean;
                scores[id as usize] += value * count * (REPEAT + 1.0) / (count + REPEAT * long);
            }
        }
        if worth > 0.0 {
            scores.iter_mut().for_each(|s| *s /= worth);
        }
        scores
    }
}
