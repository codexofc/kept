//! The tokenizer of the Gemma family, which is the one of our model: BPE over characters,
//! with a byte fallback.
//!
//! Its `tokenizer.json` weighs 32 MB, more than the time and the memory a short query
//! deserves. It is read once and rewritten as `tokenizer.bin`: the merges sorted for a
//! lookup in place, so later starts map the file and parse nothing. A parity test
//! against the reference crate enforces identical ids.

use memmap2::Mmap;
use std::collections::BinaryHeap;
use std::path::Path;

/// Signature of `tokenizer.bin`; the digit is its version.
const MAGIC: &[u8; 8] = b"KEPTTOK1";
/// The character that stands for a space.
const SPACE: char = '\u{2581}';

/// Layout after the magic, all little-endian `u32`: the source length, `chars`, `ids`,
/// `merges`, `bos`, `eos`, the byte length of the added tokens; then 256 byte ids,
/// `chars` pairs (character, id) sorted, `ids + 1` offsets into the merges, `merges`
/// triples (right, rank, result) grouped by left and sorted by right, and the added
/// tokens as JSON.
pub struct Gemma {
    file: Mmap,
    chars: usize,
    chars_at: usize,
    offsets_at: usize,
    merges_at: usize,
    ids: usize,
    bos: u32,
    eos: u32,
    added: Vec<Added>,
    /// The first bytes of the added tokens, to look for them only where one may start.
    added_starts: [bool; 256],
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Added {
    content: String,
    id: u32,
    lstrip: bool,
}

const HEADER: usize = 8 + 7 * 4;

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

impl std::fmt::Debug for Gemma {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Gemma").field("ids", &self.ids).finish_non_exhaustive()
    }
}

impl Gemma {
    /// Opens `tokenizer.bin`, made from `tokenizer.json` when it is absent or stale.
    pub fn from_dir(dir: &Path) -> Result<Self, String> {
        let (json, bin) = (dir.join("tokenizer.json"), dir.join("tokenizer.bin"));
        let source = std::fs::metadata(&json).map(|m| m.len() as u32).ok();
        if let Ok(t) = Self::open(&bin, source) {
            return Ok(t);
        }
        let raw = std::fs::read_to_string(&json).map_err(|e| format!("{}: {e}", json.display()))?;
        // Written aside then renamed: another process may be opening it.
        let aside = dir.join(format!("tokenizer.bin.{}", std::process::id()));
        std::fs::write(&aside, compile(&raw)?).map_err(|e| format!("{}: {e}", aside.display()))?;
        std::fs::rename(&aside, &bin).map_err(|e| format!("{}: {e}", bin.display()))?;
        Self::open(&bin, source)
    }

    fn open(path: &Path, source: Option<u32>) -> Result<Self, String> {
        let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
        // SAFETY: the file is only ever replaced by a rename, never written in place.
        let file = unsafe { Mmap::map(&file).map_err(|e| e.to_string())? };
        if file.len() < HEADER || &file[..8] != MAGIC {
            return Err("not a compiled tokenizer".into());
        }
        let head = |i: usize| u32_at(&file, 8 + 4 * i) as usize;
        if source.is_some_and(|len| len as usize != head(0)) {
            return Err("made from another tokenizer.json".into());
        }
        let (chars, ids, merges, added_len) = (head(1), head(2), head(3), head(6));
        let chars_at = HEADER + 256 * 4;
        let offsets_at = chars_at + chars * 8;
        let merges_at = offsets_at + (ids + 1) * 4;
        let added_at = merges_at + merges * 12;
        if file.len() != added_at + added_len {
            return Err("truncated tokenizer".into());
        }
        let added: Vec<Added> = serde_json::from_slice(&file[added_at..]).map_err(|e| e.to_string())?;
        let mut added_starts = [false; 256];
        for a in &added {
            added_starts[a.content.as_bytes()[0] as usize] = true;
        }
        let (bos, eos) = (head(4) as u32, head(5) as u32);
        Ok(Gemma { file, chars, chars_at, offsets_at, merges_at, ids, bos, eos, added, added_starts })
    }

    /// `<bos> text <eos>`, cut at `max` tokens, and whether something was cut.
    pub fn encode_one(&self, text: &str, max: usize) -> (Vec<u32>, bool) {
        let mut out = vec![self.bos];
        // One more than there is room for, to know that there was more.
        self.encode_into(text, max.saturating_sub(1), &mut out);
        let truncated = out.len() > max.saturating_sub(1);
        out.truncate(max.saturating_sub(1));
        out.push(self.eos);
        (out, truncated)
    }

    /// The ids of a text, without markers.
    pub fn encode(&self, text: &str) -> Vec<u32> {
        let mut out = Vec::new();
        self.encode_into(text, usize::MAX, &mut out);
        out
    }

    /// Appends the ids of a text, and stops once `enough` were added: a passage of a
    /// hundred kilobytes costs what the window shows of it.
    fn encode_into(&self, text: &str, enough: usize, out: &mut Vec<u32>) {
        let stop = out.len().saturating_add(enough);
        let mut rest = text;
        while !rest.is_empty() && out.len() < stop {
            // The added tokens are cut out of the raw text, the leftmost first, the
            // longest on a tie.
            let next = rest
                .char_indices()
                .filter(|&(at, _)| self.added_starts[rest.as_bytes()[at] as usize])
                .find_map(|(at, _)| self.added.iter().filter(|a| rest[at..].starts_with(&a.content)).max_by_key(|a| a.content.len()).map(|a| (at, a)));
            let (before, after) = match next {
                Some((at, a)) => (&rest[..at], &rest[at + a.content.len()..]),
                None => (rest, ""),
            };
            self.encode_plain(if next.is_some_and(|(_, a)| a.lstrip) { before.trim_end() } else { before }, stop, out);
            out.extend(next.map(|(_, a)| a.id));
            rest = after;
        }
    }

    /// A space opens a word and belongs to it; the first word gets one it did not have.
    fn encode_plain(&self, text: &str, stop: usize, out: &mut Vec<u32>) {
        if text.is_empty() {
            return;
        }
        let mut word = String::new();
        if !text.starts_with([' ', SPACE]) {
            word.push(SPACE);
        }
        for c in text.chars() {
            let c = if c == ' ' { SPACE } else { c };
            if c == SPACE && !word.is_empty() {
                self.encode_word(&word, out);
                if out.len() >= stop {
                    return;
                }
                word.clear();
            }
            word.push(c);
        }
        self.encode_word(&word, out);
    }

    fn char_id(&self, c: char) -> Option<u32> {
        let (mut low, mut high) = (0, self.chars);
        while low < high {
            let mid = (low + high) / 2;
            let at = self.chars_at + mid * 8;
            match u32_at(&self.file, at).cmp(&(c as u32)) {
                std::cmp::Ordering::Equal => return Some(u32_at(&self.file, at + 4)),
                std::cmp::Ordering::Less => low = mid + 1,
                std::cmp::Ordering::Greater => high = mid,
            }
        }
        None
    }

    /// The rank and the result of merging two symbols.
    fn merge(&self, left: u32, right: u32) -> Option<(u32, u32)> {
        let offset = |i: usize| u32_at(&self.file, self.offsets_at + 4 * i) as usize;
        let (mut low, mut high) = (offset(left as usize), offset(left as usize + 1));
        while low < high {
            let mid = (low + high) / 2;
            let at = self.merges_at + mid * 12;
            match u32_at(&self.file, at).cmp(&right) {
                std::cmp::Ordering::Equal => return Some((u32_at(&self.file, at + 4), u32_at(&self.file, at + 8))),
                std::cmp::Ordering::Less => low = mid + 1,
                std::cmp::Ordering::Greater => high = mid,
            }
        }
        None
    }

    /// Merges by rank, lowest first, leftmost on a tie. The symbols are a linked list
    /// and the candidates a heap, so a word of a hundred thousand characters stays
    /// affordable.
    fn encode_word(&self, word: &str, out: &mut Vec<u32>) {
        const GONE: u32 = u32::MAX;
        let mut ids: Vec<u32> = Vec::with_capacity(word.len());
        for c in word.chars() {
            match self.char_id(c) {
                Some(id) => ids.push(id),
                None => ids.extend(c.encode_utf8(&mut [0; 4]).bytes().map(|b| u32_at(&self.file, HEADER + 4 * b as usize))),
            }
        }
        let n = ids.len();
        let (mut next, mut previous): (Vec<usize>, Vec<usize>) = ((1..=n).collect(), (0..n).map(|i| i.wrapping_sub(1)).collect());
        let mut heap = BinaryHeap::new();
        let candidate =
            |ids: &[u32], left: usize, right: usize| self.merge(ids[left], ids[right]).map(|(rank, result)| std::cmp::Reverse((rank, left, right, result)));
        heap.extend((1..n).filter_map(|i| candidate(&ids, i - 1, i)));
        while let Some(std::cmp::Reverse((rank, left, right, result))) = heap.pop() {
            // Stale when one side was merged meanwhile.
            if ids[left] == GONE || next[left] != right || self.merge(ids[left], ids[right]) != Some((rank, result)) {
                continue;
            }
            ids[left] = result;
            ids[right] = GONE;
            next[left] = next[right];
            if next[left] < n {
                previous[next[left]] = left;
                heap.extend(candidate(&ids, left, next[left]));
            }
            if previous[left] < n {
                heap.extend(candidate(&ids, previous[left], left));
            }
        }
        out.extend(ids.into_iter().filter(|&id| id != GONE));
    }
}

/// `tokenizer.json` to the layout of `Gemma`. Anything this code does not reproduce is
/// refused: a different id makes a different score without any signal.
fn compile(raw: &str) -> Result<Vec<u8>, String> {
    let json: serde_json::Value = serde_json::from_str(raw).map_err(|e| format!("unreadable tokenizer.json: {e}"))?;
    let model = &json["model"];
    let expected = model["type"] == "BPE"
        && model["byte_fallback"] == true
        && model["ignore_merges"] != true
        && json["normalizer"] == serde_json::json!({"type": "Replace", "pattern": {"String": " "}, "content": SPACE.to_string()})
        && json["pre_tokenizer"] == serde_json::json!({"type": "Metaspace", "replacement": SPACE.to_string(), "prepend_scheme": "always", "split": true});
    if !expected {
        return Err("not a tokenizer of the Gemma family".into());
    }
    let vocab = model["vocab"].as_object().ok_or("missing vocabulary")?;
    let id = |piece: &str| vocab.get(piece).and_then(serde_json::Value::as_u64).map(|v| v as u32).ok_or_else(|| format!("`{piece}` is not in the vocabulary"));
    let ids = vocab.values().filter_map(serde_json::Value::as_u64).max().unwrap_or(0) as usize + 1;

    let mut chars: Vec<(u32, u32)> = Vec::new();
    for (piece, v) in vocab {
        let mut it = piece.chars();
        if let (Some(c), None, Some(v)) = (it.next(), it.next(), v.as_u64()) {
            chars.push((c as u32, v as u32));
        }
    }
    chars.sort_unstable();

    let mut merges: Vec<(u32, u32, u32, u32)> = Vec::new();
    for (rank, m) in model["merges"].as_array().ok_or("missing merges")?.iter().enumerate() {
        let (left, right) = match m {
            serde_json::Value::Array(p) if p.len() == 2 => (p[0].as_str().unwrap_or(""), p[1].as_str().unwrap_or("")),
            serde_json::Value::String(s) => s.split_once(' ').ok_or("malformed merge")?,
            _ => return Err("malformed merge".into()),
        };
        merges.push((id(left)?, id(right)?, rank as u32, id(&format!("{left}{right}"))?));
    }
    merges.sort_unstable();
    merges.dedup_by_key(|m| (m.0, m.1));

    let added = json["added_tokens"].as_array().ok_or("missing added tokens")?;
    let mut specials: Vec<Added> = Vec::new();
    for a in added {
        let (Some(content), Some(id)) = (a["content"].as_str(), a["id"].as_u64()) else { return Err("malformed added token".into()) };
        if content.is_empty() || a["normalized"] == true || a["rstrip"] == true || a["single_word"] == true {
            return Err(format!("unsupported added token `{content}`"));
        }
        specials.push(Added { content: content.into(), id: id as u32, lstrip: a["lstrip"] == true });
    }
    let specials = serde_json::to_vec(&specials).map_err(|e| e.to_string())?;

    let mut out = MAGIC.to_vec();
    let mut put = |v: u32| out.extend_from_slice(&v.to_le_bytes());
    for v in [raw.len(), chars.len(), ids, merges.len()] {
        put(v as u32);
    }
    put(id("<bos>")?);
    put(id("<eos>")?);
    put(specials.len() as u32);
    for b in 0..=255u8 {
        // A byte may have no fallback when its character is in the vocabulary: it never
        // falls back then.
        let known = b.is_ascii() && vocab.contains_key(&(b as char).to_string());
        put(id(&format!("<0x{b:02X}>")).or_else(|e| if known { Ok(u32::MAX) } else { Err(e) })?);
    }
    for (c, v) in chars {
        put(c);
        put(v);
    }
    for left in 0..=ids as u32 {
        put(merges.partition_point(|m| m.0 < left) as u32);
    }
    for (_, right, rank, result) in merges {
        put(right);
        put(rank);
        put(result);
    }
    out.extend_from_slice(&specials);
    Ok(out)
}
