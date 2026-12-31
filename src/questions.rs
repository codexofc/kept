//! Questions indexed next to paragraphs.
//!
//! A query is short and interrogative, a technical paragraph is long and
//! declarative. For each paragraph, an external command (a language model chosen by
//! `KEPT_QUESTIONS_CMD`) writes the questions it answers; they are embedded next to it
//! and lead back to it. They are kept by the hash of the paragraph, so an unchanged
//! paragraph never goes through the model twice. Nothing here knows a model: it runs a
//! command, feeds it the text, and reads what comes back.

pub const MAX_QUESTIONS: usize = 3;

/// The prompt given to the command. Two questions in the language of the excerpt
/// and one in English, because queries come in both.
pub fn prompt(text: &str) -> String {
    format!(
        "Here is an excerpt from personal technical notes. Write exactly three short questions \
         that this excerpt answers, one per line, without numbering, bullets, comments or \
         introduction. The first two in the language of the excerpt, the third in English (all \
         three in English if the excerpt is in English). The questions must be askable by \
         someone looking for this information without knowing the text.\n\n---\n{text}\n---"
    )
}

/// The command output, cleaned: escape codes removed, header or decoration lines
/// dropped, at most `MAX_QUESTIONS` questions of reasonable length.
pub fn parse_output(raw: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for line in strip_ansi(raw).lines() {
        let mut l = line.trim();
        l = l.trim_start_matches(|c: char| c.is_ascii_digit() || matches!(c, '.' | ')' | '-' | '*' | '•' | ' '));
        let l = l.trim().trim_matches('"').trim();
        if l.is_empty() || l.starts_with('>') || l.starts_with('#') || l.starts_with("---") {
            continue;
        }
        let n = l.chars().count();
        if !(8..=220).contains(&n) || out.iter().any(|q| q == l) {
            continue;
        }
        out.push(l.to_string());
        if out.len() == MAX_QUESTIONS {
            break;
        }
    }
    out
}

fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for d in chars.by_ref() {
                    if d.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
            continue;
        }
        out.push(c);
    }
    out
}

/// How long a questions command may take for one paragraph.
const PATIENCE: std::time::Duration = std::time::Duration::from_secs(120);

/// Runs the command with the prompt on standard input and returns the questions.
pub fn generate(cmd: &str, text: &str) -> Result<Vec<String>, String> {
    use std::io::Write;
    let mut child = std::process::Command::new("sh")
        .arg("-c")
        .arg(cmd)
        // When the command is an agent, its own hook must not ask us about this prompt.
        .env("KEPT_NO_HOOK", "1")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| format!("questions command: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        let text = prompt(text);
        // On its own thread: a command that does not read would hold this one.
        std::thread::spawn(move || stdin.write_all(text.as_bytes()));
    }
    let mut stdout = child.stdout.take().ok_or("questions command: no output")?;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut out = Vec::new();
        let _ = std::io::Read::read_to_end(&mut stdout, &mut out);
        let _ = tx.send(out);
    });
    let Ok(out) = rx.recv_timeout(PATIENCE) else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(format!("questions command: no answer after {} s", PATIENCE.as_secs()));
    };
    let status = child.wait().map_err(|e| e.to_string())?;
    if !status.success() {
        return Err(format!("questions command: {status}"));
    }
    let questions = parse_output(&String::from_utf8_lossy(&out));
    if questions.is_empty() {
        return Err("questions command: no readable question in the output".into());
    }
    Ok(questions)
}

/// Several paragraphs at once, `parallel` commands in flight. Model commands spend
/// their time waiting on the network, so four in flight divide the time by four.
pub fn generate_many(cmd: &str, texts: &[String], parallel: usize) -> Vec<Result<Vec<String>, String>> {
    let parallel = parallel.clamp(1, texts.len().max(1));
    let per = texts.len().div_ceil(parallel);
    let parts: Vec<Vec<Result<Vec<String>, String>>> = std::thread::scope(|scope| {
        let handles: Vec<_> = texts.chunks(per).map(|part| scope.spawn(move || part.iter().map(|t| generate(cmd, t)).collect())).collect();
        handles.into_iter().map(|h| h.join().unwrap_or_default()).collect()
    });
    parts.into_iter().flatten().collect()
}
