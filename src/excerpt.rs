//! What is shown of a passage.
//!
//! An agent acts on what it is given, so what is left out must not change what the rest says:
//!
//! - whole sentences, those around what was found. The end of a line is not one: the sentence
//!   goes on with the next line;
//! - a block of code whole, or by whole commands when it is too long, and always closed. A
//!   passage may begin or end inside one: the block is still taken from where it opens;
//! - what introduces a block, a list or an item comes with it, whatever the room and wherever
//!   the passage was cut: "never run this on the production database:";
//! - so does the heading of the passage;
//! - `…` on a line of its own wherever something is missing.

use std::ops::Range;

const CUT: &str = "…";
/// One mark at each end, with its line.
const MARKS: usize = 4;

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Text,
    Item,
    Row,
    Heading,
    Code,
}

/// A paragraph, an item of a list, a row of a table, a heading or a block of code, with the
/// blank lines that follow. They cover the note.
struct Block {
    range: Range<usize>,
    kind: Kind,
    indent: usize,
    /// The one that introduces it.
    lead: Option<usize>,
}

/// About `size` characters of the passage at `passage` in the body of its note, around `found`.
/// Only what introduces them may come on top.
pub fn excerpt(body: &str, passage: Range<usize>, found: Range<usize>, size: usize) -> String {
    let blocks = blocks(body);
    let parts: Vec<(usize, Range<usize>)> = blocks.iter().enumerate().flat_map(|(n, block)| sentences(body, block).into_iter().map(move |s| (n, s))).collect();
    if parts.is_empty() {
        return String::new();
    }
    let part_at = |place: usize| parts.partition_point(|(_, part)| part.start <= place).saturating_sub(1);
    let width = |n: usize| body[parts[n].1.clone()].chars().count();
    let (first, end) = (part_at(passage.start), part_at(passage.end.saturating_sub(1)) + 1);
    let whole = parts[first].1.start..parts[end - 1].1.end;

    let mut from = first;
    let mut shown = (whole.clone(), body[whole.clone()].to_string());
    if shown.1.trim_end().chars().count() > size {
        let room = size.saturating_sub(MARKS);
        from = part_at(found.start).clamp(first, end - 1);
        let mut to = from + 1;
        let (block, part) = &parts[from];
        let mut used = width(from);
        shown = if used <= room {
            // What was found, then what follows it, then what precedes it.
            while to < end && used + width(to) <= room {
                used += width(to);
                to += 1;
            }
            while from > first && used + width(from - 1) <= room {
                from -= 1;
                used += width(from);
            }
            let range = parts[from].1.start..parts[to - 1].1.end;
            (range.clone(), body[range].to_string())
        } else if blocks[*block].kind == Kind::Code {
            (part.clone(), commands(body, part.clone(), found, room))
        } else {
            let range = words(body, part.clone(), found, room);
            (range.clone(), body[range].to_string())
        };
    }

    // What introduces the first block, what introduces that, and the heading.
    let mut pieces = vec![shown];
    let (mut block, mut used) = (parts[from].0, 0);
    while let Some(lead) = blocks[block].lead.filter(|_| used <= size) {
        let last = parts.partition_point(|(n, _)| *n <= lead) - 1;
        let mut start = last;
        used += width(last);
        while start > 0 && parts[start - 1].0 == lead && used + width(start - 1) <= size {
            start -= 1;
            used += width(start);
        }
        let range = parts[start].1.start..parts[last].1.end;
        let range = if width(last) > size { words(body, range.clone(), range.start..range.start, size) } else { range };
        pieces.push((range.clone(), body[range].to_string()));
        block = lead;
    }
    if let Some(heading) = (parts[first].0..block).rev().find(|n| blocks[*n].kind == Kind::Heading) {
        let range = blocks[heading].range.clone();
        pieces.push((range.clone(), body[range].to_string()));
    }

    let (mut out, mut at) = (String::new(), whole.start);
    let cut = |out: &mut String| {
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        out.push_str(CUT);
    };
    for (range, text) in pieces.into_iter().rev() {
        if range.start > at {
            cut(&mut out);
            out.push('\n');
        }
        out.push_str(&text);
        at = range.end;
    }
    if !body[at..whole.end.max(at)].trim().is_empty() {
        out.truncate(out.trim_end().len());
        cut(&mut out);
    }
    out
}

fn blocks(body: &str) -> Vec<Block> {
    let mut out: Vec<Block> = Vec::new();
    // The marks of the block of code this line is in, and whether it follows a blank line.
    let (mut code, mut apart) = (None::<&str>, true);
    let mut at = 0;
    for line in body.split_inclusive('\n') {
        let (range, text) = (at..at + line.len(), line.trim());
        at = range.end;
        if let (Some(mark), Some(last)) = (code, out.last_mut()) {
            last.range.end = range.end;
            if text.starts_with(mark) && text.trim_start_matches(&mark[..1]).is_empty() {
                (code, apart) = (None, true);
            }
            continue;
        }
        let kind = kind(text);
        let goes_on = kind == Kind::Text && !apart && out.last().is_some_and(|last| matches!(last.kind, Kind::Text | Kind::Item));
        if text.is_empty() || goes_on {
            apart = text.is_empty();
            if let Some(last) = out.last_mut() {
                last.range.end = range.end;
            }
            continue;
        }
        (code, apart) = (marks(text), false);
        let indent = line.len() - line.trim_start().len();
        let lead = lead(body, &out, kind, indent);
        out.push(Block { range: if out.is_empty() { 0..range.end } else { range }, kind, indent, lead });
    }
    out
}

/// The marks that open a block of code. Three of them on both sides of a word are not.
fn marks(text: &str) -> Option<&str> {
    ['`', '~'].into_iter().find_map(|mark| {
        let rest = text.trim_start_matches(mark);
        let count = text.len() - rest.len();
        (count >= 3 && !(mark == '`' && rest.contains(mark))).then(|| &text[..count])
    })
}

fn kind(text: &str) -> Kind {
    match text {
        _ if marks(text).is_some() => Kind::Code,
        _ if text.starts_with('#') && text.trim_start_matches('#').starts_with(' ') => Kind::Heading,
        _ if text.starts_with('|') => Kind::Row,
        _ if bullet(text) > 0 => Kind::Item,
        _ => Kind::Text,
    }
}

/// The length of what makes an item of a line, none when it is not one.
fn bullet(text: &str) -> usize {
    let digits = text.len() - text.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let dots: &[&str] = if digits > 0 { &[". ", ") "] } else { &["- ", "* ", "+ "] };
    if dots.iter().any(|dot| text[digits..].starts_with(dot)) {
        digits + 2
    } else {
        0
    }
}

/// What introduces the block that comes after these.
fn lead(body: &str, before: &[Block], kind: Kind, indent: usize) -> Option<usize> {
    let last = before.len().checked_sub(1)?;
    let announces = |n: usize| {
        let text = body[before[n].range.clone()].trim_end_matches(|c: char| c.is_whitespace() || "*_`".contains(c));
        (before[n].kind != Kind::Code && text.ends_with(':')).then_some(n)
    };
    match kind {
        Kind::Heading => None,
        // Whatever comes before it, a warning does not always end with a colon.
        Kind::Code | Kind::Row if before[last].kind == kind => before[last].lead,
        Kind::Code => Some(last),
        Kind::Text | Kind::Row if indent == 0 => announces(last),
        // The item it is under, else what introduces the list.
        _ => {
            for (n, block) in before.iter().enumerate().rev() {
                match block.kind {
                    Kind::Item if block.indent < indent => return Some(n),
                    Kind::Item if block.indent == indent => return block.lead,
                    Kind::Item | Kind::Code => {}
                    _ if block.indent > 0 => {}
                    _ => return announces(n),
                }
            }
            None
        }
    }
}

/// The sentences of a text or of an item, the whole of any other block.
fn sentences(body: &str, block: &Block) -> Vec<Range<usize>> {
    let Range { mut start, end } = block.range;
    let text = &body[start..end];
    let place = start;
    let (mut out, mut ended) = (Vec::new(), false);
    let whole = !matches!(block.kind, Kind::Text | Kind::Item);
    let first = text.len() - text.trim_start().len() + bullet(text.trim());
    for (at, c) in text.char_indices().filter(|(at, _)| !whole && *at >= first) {
        // After "e.g." it goes on.
        if ended && !c.is_whitespace() {
            if !c.is_lowercase() {
                out.push(start..place + at);
                start = place + at;
            }
            ended = false;
        }
        ended = ended || (matches!(c, '.' | '!' | '?') && text[at + c.len_utf8()..].starts_with(char::is_whitespace));
    }
    out.push(start..end);
    out
}

/// The part of a sentence that is too long: its beginning if that shows what was found, else
/// from there.
fn words(body: &str, part: Range<usize>, found: Range<usize>, room: usize) -> Range<usize> {
    let mut start = part.start;
    if found.start > start && found.start < part.end && body[start..found.end.min(part.end)].chars().count() > room {
        start = body[start..found.start].rfind(char::is_whitespace).map_or(found.start, |at| body.ceil_char_boundary(start + at + 1));
    }
    let Some((end, _)) = body[start..part.end].char_indices().nth(room) else { return start..part.end };
    let end = body[start..start + end].rfind(char::is_whitespace).filter(|at| *at > end / 2).unwrap_or(end);
    start..start + end
}

/// The part of a block of code that is too long: whole commands, between its two marks.
fn commands(body: &str, part: Range<usize>, found: Range<usize>, room: usize) -> String {
    let mut lines: Vec<&str> = body[part.clone()].trim_end().split_inclusive('\n').collect();
    let open = lines.remove(0);
    let mark = marks(open.trim()).unwrap_or("```");
    let close = lines.pop_if(|last| last.trim().starts_with(mark) && last.trim().trim_start_matches(&mark[..1]).is_empty()).unwrap_or(mark);
    let mut at = part.start + open.len();
    // A command that goes on with the next line is one, with the blank lines that follow.
    let mut out: Vec<Range<usize>> = Vec::new();
    let mut goes_on = false;
    for line in lines {
        let end = at + line.len();
        match out.last_mut() {
            Some(command) if goes_on || line.trim().is_empty() => command.end = end,
            _ => out.push(at..end),
        }
        goes_on = line.trim_end().ends_with('\\');
        at = end;
    }
    let room = room.saturating_sub(open.chars().count() + close.chars().count() + MARKS);
    let width = |n: usize| body[out[n].clone()].chars().count();

    let mut text = open.to_string();
    if !out.is_empty() {
        let mut from = out.partition_point(|command| command.start <= found.start).saturating_sub(1);
        let (mut to, mut used) = (from + 1, width(from));
        while to < out.len() && used + width(to) <= room {
            used += width(to);
            to += 1;
        }
        while from > 0 && used + width(from - 1) <= room {
            from -= 1;
            used += width(from);
        }
        let shown = out[from].start..out[to - 1].end;
        let shown = if used > room { words(body, shown, found, room) } else { shown };
        if shown.start > out[0].start {
            text += CUT;
            text += "\n";
        }
        text += body[shown.clone()].trim_end();
        text += "\n";
        if shown.end < out[out.len() - 1].end {
            text += CUT;
            text += "\n";
        }
    }
    text + close + "\n"
}
