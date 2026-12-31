//! `kept`: local memory for coding agents.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use kept::chunking::{budget_for, split};
use kept::embedder::Embedder;
use kept::engine::{link_to, one_line, successor, Engine, Passage, AT_WORK, HOPELESS, OTHER};
use kept::lifecycle::{self, NewNote};
use kept::paths;
use kept::place::{Opened, Place};
use kept::silence::Level;
use kept::store::{event, Entry, Store};
use kept::upkeep;

#[cfg(feature = "tray")]
mod tray;

const USAGE: &str = "\
kept, local memory for coding agents

Wherever a note is named, --project <family/project> says which one when several have that name.

Setup
  kept init             guided setup: notes directory, model, integrations, first note
  kept init <dir> [--model <alias|hf-repo>] [--no-download]
                          the same without questions, for scripts. The model is
                          kept-embedding-v1, `kept models` lists the others
  kept setup [<tool>|all]
                          wire a tool: claude-code, codex, opencode, gemini, cursor,
                          windsurf, kandev (guided without argument)
  kept config [set <KEY> <VALUE>|unset <KEY>|root <dir>|edit|path]
                          the settings kept in ~/.kept/env (guided without argument)
  kept models [use <alias|repo>]
                          the models known to work, and the one in use

Search and read
  kept search <words> [--archives]    five notes at most
  kept answer <question> [-n 3] [--json]   the best passages, bounded
  kept context <topic> [--out <file>]  a brief for an agent
  kept read <name> [--rev]
                          print a whole note, with its revision for `kept edit`

Write
  kept write <family/project> <name> --type <t> --description <d> [--asks \"<question> | <question>\"]
                          [--depends-on <x>] [--source <s>] [--force]
                          write a note, body on standard input
  kept asks <name> \"<question>\" [\"<question>\"]
                          the questions somebody who forgot the note would ask, one per language
  kept asks --from <file>
                          the same for the notes that have none, JSON lines {\"path\": …, \"q\": […]}
  kept append <name>    add a paragraph (standard input), verified today
  kept verify <name>    mark the note verified today
  kept supersede <old> <new> --type <t> --description <d> [--asks \"<question> | <question>\"]
                          replace: new note, old one archived, links rewritten
  kept edit <name> [--rev <revision>]
                          rewrite a note in $EDITOR, or from standard input with the revision
                          `kept read <name> --rev` gave; what was added since stays
  kept delete <name> [--erase]
                          hide a note, its history stays. --erase empties both for good, and
                          the copies of the database, but not exports nor other notes
  kept history <name>   everything written to a note, and the versions in conflict
  kept move <name> <family/project>[/<new name>]
                          put a note elsewhere, or give it another name; links follow
  kept link <a> <b>     cross-reference two notes
  kept learn [<query> <name>] [--show] [--forget <query>]
                          usage feedback: explicit, or derived from reads the search had missed

Files
  kept import [folder]  bring markdown notes into the database, those of the root by default
  kept export <folder>  write every note as a markdown file
  kept restore [<date>] the dated copies of the database, or put one back

Maintenance
  kept index            embed changed notes, update the index and the MEMORY.md files
  kept regen [project]  regenerate the MEMORY.md files
  kept check            validate frontmatters, links, bounds, truncation, duplicates
  kept secrets [dir]    exit 1 if a note looks like it contains a secret, or an .md under a folder
  kept curation         report of what deserves a review
  kept since [days]     what was written, per project, 7 days by default
  kept why <name>       provenance: frontmatter, history, citing notes
  kept list             families, projects and note counts

Integration
  kept hook [--tools]   prompt hook of an agent: JSON on stdin, on stdout a passage and the names of
                          other notes, or nothing (--tools: the agent has the MCP tools)
  kept mcp              MCP server over stdio (search, read, answer, write, append, link, learn)
  kept serve            warm process on a Unix socket, exits after KEPT_IDLE s (60, or never)
  kept stop | status    stop or inspect the warm process (`status --short`: one line for a prompt)
  kept tray [install|uninstall]
                          the mark in the menu bar or system tray, lit while the warm process runs
  kept version

Environment
  KEPT_ROOT             notes directory (default: the one written by `kept init`, else ~/kept)
  KEPT_MODEL            model directory (default ~/.kept/models/kept-embedding-v1)
  KEPT_IDLE             seconds without a request before the warm process exits, or never (60)
  KEPT_NO_DAEMON        never start the warm process
  KEPT_NO_HOOK          the prompt hook says nothing
  KEPT_HOOK_CHARS       characters of the passage the hook gives, what introduces it aside (700)
  KEPT_HOOK_LEN         the hook ignores a message shorter than this (30)
  KEPT_ANSWER_CHARS     characters `kept answer` prints at most (1800)
  KEPT_OPEN_PROJECT     0 ignores the project of the folder you work in (1)
  KEPT_LEARN            0 ignores what was learned from use (1)
  KEPT_WORDS            how much the words count next to the meaning (0.05, other models 0.15)
  KEPT_DUP              closeness from which a new note is a duplicate (0.86, other models 0.90)
  KEPT_QUESTIONS_CMD    command writing the questions a paragraph answers (prompt on stdin, one per line)
  KEPT_QUESTIONS_BATCH  paragraphs sent per pass (index: unlimited, warm process: 4)
  ORT_DYLIB_PATH        another ONNX Runtime library (default the one under ~/.kept/lib)
";

fn main() -> ExitCode {
    // A closed pipe downstream (`kept list | head`) ends the process quietly.
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let started = std::time::Instant::now();
    // `kept index --help` must not index: someone who asks what a command does is not
    // running it.
    if args.is_empty() || args[0] == "help" || args.iter().take(2).any(|a| a == "--help" || a == "-h") {
        if ui::tty() {
            ui::logo(env!("CARGO_PKG_VERSION"));
        }
        print!("{}", ui::help(USAGE));
        return ExitCode::SUCCESS;
    }
    load_env_file();
    let outcome = match args.first().map(String::as_str) {
        Some("init") if args.len() == 1 && ui::tty() => run_wizard(),
        Some("init") => run_init(&args),
        Some("setup") if args.len() > 1 => run_setup(&args[1]),
        Some("setup") if ui::tty() => run_wizard(),
        Some("config") => run_config(&args),
        Some("models") => run_models(&args),
        Some("index") => run_index(),
        Some("search") if args.len() > 1 => run_search(&args),
        Some("answer") if args.len() > 1 => run_answer(&args),
        Some("context") if args.len() > 1 => run_context(&args),
        Some("read") if args.len() > 1 => run_read(&args),
        Some("write") if args.len() > 2 => run_write(&args),
        Some("append") if args.len() > 1 => run_append(&args),
        Some("verify") if args.len() > 1 => run_verify(&args),
        Some("supersede") if args.len() > 2 => run_supersede(&args),
        Some("link") if args.len() > 2 => link_notes(&args[1], &args[2], flag_value(&args, "--project")).map(|t| println!("{t}")),
        Some("move") if args.len() > 2 => run_move(&args),
        Some("asks") if args.len() > 2 => run_asks(&args),
        Some("edit") if args.len() > 1 => run_edit(&args),
        Some("delete") if args.len() > 1 => run_delete(&args),
        Some("history") if args.len() > 1 => run_history(&args),
        Some("learn") => run_learn(&args),
        Some("import") => run_import(args.get(1).map(PathBuf::from)),
        Some("restore") => run_restore(args.get(1).map(String::as_str)),
        Some("export") if args.len() > 1 => run_export(Path::new(&args[1])),
        Some("regen") => run_regen(args.get(1).map(String::as_str)),
        Some("check") => run_check(),
        Some("secrets") => run_secrets(args.get(1).map(PathBuf::from)),
        Some("curation") => run_curation(),
        Some("since") => run_since(args.get(1).map(String::as_str).unwrap_or("7")),
        Some("why") if args.len() > 1 => run_why(&args[1], flag_value(&args, "--project")),
        Some("list") => run_list(),
        Some("hook") => run_hook(args.iter().any(|a| a == "--tools")),
        Some("mcp") => run_mcp(),
        Some("serve") => run_serve(),
        Some("stop") => {
            stop();
            Ok(())
        }
        Some("status") => run_status(args.get(1).is_some_and(|a| a == "--short")),
        Some("tray") => run_tray(args.get(1).map(String::as_str)),
        Some("version") | Some("--version") | Some("-V") => {
            println!("kept {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        _ => {
            eprint!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    log_usage(&args, started, outcome.is_ok());
    match outcome {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("kept: {e}");
            ExitCode::FAILURE
        }
    }
}

// ----------------------------------------------------------------------------- paths

fn root() -> PathBuf {
    paths::root()
}

fn model_dir() -> PathBuf {
    paths::model_dir()
}

/// The memory. One that is still a folder of notes has to be imported first.
fn store() -> Result<kept::store::Store, String> {
    kept::store::Store::existing(&root())?.ok_or_else(|| "this memory has no database yet: run `kept import`".to_string())
}

fn engine() -> Result<Arc<Engine>, String> {
    Engine::open(&root(), &model_dir(), store()?).map(Arc::new)
}

/// A derived file under `<root>/.kept/`, the directory created on first use.
fn state_file(name: &str) -> PathBuf {
    let dir = paths::state_dir(&root());
    let _ = paths::own_dir(&dir);
    dir.join(name)
}

/// Asks the warm process to leave, if there is one.
fn stop() {
    use std::io::Write;
    if let Ok(mut st) = std::os::unix::net::UnixStream::connect(socket_path()) {
        let _ = st.write_all(b"stop\n");
    }
}

fn socket_path() -> PathBuf {
    state_file("kept.sock")
}

/// Seconds since the epoch, without a dependency.
fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn today() -> String {
    kept::hot::ymd(now_secs())
}

fn flag_value<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
    args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1)).map(String::as_str)
}

/// The words of a command that are neither flags nor their values.
fn positional_query(args: &[String], valued_flags: &[&str]) -> String {
    let mut words = Vec::new();
    let mut skip = false;
    for a in &args[1..] {
        if skip {
            skip = false;
            continue;
        }
        if valued_flags.contains(&a.as_str()) {
            skip = true;
            continue;
        }
        if a.starts_with("--") {
            continue;
        }
        words.push(a.as_str());
    }
    words.join(" ")
}

/// One line per call, to decide on real cadence whether the warm process is worth it.
fn log_usage(args: &[String], started: std::time::Instant, ok: bool) {
    use std::io::Write;
    let Some(command) = args.first() else { return };
    if matches!(command.as_str(), "mcp" | "serve") {
        return;
    }
    let line = format!("{}\t{command}\t{}ms\t{}\n", now_secs(), started.elapsed().as_millis(), if ok { "ok" } else { "error" });
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(state_file("usage.log")) {
        let _ = f.write_all(line.as_bytes());
    }
}

// ----------------------------------------------------------------------------- index

/// How many paragraphs a pass may send to the questions command. `kept index`
/// has no limit; the warm process takes a few per cycle so a search never waits.
fn questions_budget(default: usize) -> usize {
    std::env::var("KEPT_QUESTIONS_BATCH").ok().and_then(|v| v.parse().ok()).unwrap_or(default)
}

/// How much of the notes the model in use has read.
fn share_read(store: &Store) -> Result<f32, String> {
    let dir = model_dir();
    let known = store.models()?.into_iter().find(|m| m.dir == dir);
    known.map_or(Ok(0.0), |m| store.share_read(&m))
}

fn run_index() -> Result<(), String> {
    let started = std::time::Instant::now();
    let engine = engine()?;
    let questions = engine.write_questions(questions_budget(usize::MAX))?;
    engine.read_notes()?;
    let (mut embedded, mut texts, mut truncated, mut said) = (0, 0, 0, None);
    loop {
        // Another model than before makes its vectors first: they are the ones that will answer.
        let (filled, pass) = (engine.fill()?, engine.embed()?);
        embedded += filled.notes.max(pass.notes);
        (texts, truncated) = (texts + filled.texts + pass.texts, truncated + filled.truncated + pass.truncated);
        if !filled.elsewhere && !pass.elsewhere {
            break;
        }
        // One process reads at a time. Followed to its end, and taken over from if it dies.
        let tenths = (10.0 * share_read(&store()?)?) as usize;
        if said != Some(tenths) {
            eprintln!("another process is reading the notes, {} % so far: this one waits for it", 10 * tenths);
            said = Some(tenths);
        }
        std::thread::sleep(Duration::from_millis(500));
        engine.read_notes()?;
    }
    let removed = engine.sweep()?;
    engine.learn_usual()?;
    kept::hot::refresh(&mut store()?, &root(), None)?;
    let notes = engine.count()?;
    println!(
        "{notes} notes, {} embedded as {} chunks, {} unchanged, {removed} chunks removed, {questions} questions generated, in {:.1} s",
        embedded,
        texts,
        notes.saturating_sub(embedded),
        started.elapsed().as_secs_f32()
    );
    if truncated > 0 {
        println!("{} of {} chunks exceed the model window: paragraphs longer than the budget, kept whole then cut by the model", truncated, texts);
    }
    Ok(())
}

// ----------------------------------------------------------------------------- engine

/// The name of a note and its description, which is where a decision is summed up.
fn titled(p: &Passage) -> String {
    [p.name.as_str(), p.description.as_str()].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(": ")
}

fn with_its_title(p: &Passage, score: &str) -> String {
    let v = p.verified.as_deref().map(|d| format!(", verified {d}")).unwrap_or_default();
    let replaced = p.replaced.as_ref().map(|replaced| format!("It replaced, read it for the reason:\n{replaced}\n")).unwrap_or_default();
    format!("## {} ({}{v}{score})\n\n{}\n\n{replaced}", titled(p), p.path, p.text.trim())
}

fn render_passages(query: &str, passages: &[Passage], json: bool) -> String {
    if json {
        return serde_json::to_string_pretty(passages).unwrap_or_default() + "\n";
    }
    let mut out = format!("# What the memory says about: {}\n\n", query.split(OTHER).next().unwrap_or(query));
    for p in passages {
        out.push_str(&with_its_title(p, &format!(", {:.2}", p.score)));
    }
    if passages.is_empty() {
        out.push_str("(nothing close)\n");
    } else if passages[0].level < Level::Related {
        out.push_str(HOPELESS);
    }
    out
}

// ----------------------------------------------------------------------------- warm process

/// How long a command waits for the warm process before doing the work itself.
const CALL_WAIT: Duration = Duration::from_secs(60);
/// How long the prompt hook may hold a message.
const HOOK_WAIT: Duration = Duration::from_secs(5);
/// How long an answer waits for notes that just changed to be embedded.
const FRESH_WAIT: Duration = Duration::from_secs(3);

/// The program itself. On Linux the path of a running program that was replaced ends with
/// ` (deleted)`: the new one is where the old one was.
fn exe() -> Option<PathBuf> {
    let path = std::env::current_exe().ok()?;
    match path.to_str().and_then(|p| p.strip_suffix(" (deleted)")) {
        Some(replaced) => Some(PathBuf::from(replaced)),
        None => Some(path),
    }
}

/// Modification time of the program: a warm process older than the one that asks steps
/// aside for it. The other way round it answers, so two copies installed side by side
/// settle on the newest instead of stopping each other in turn.
fn exe_stamp() -> String {
    let modified = exe().and_then(|p| std::fs::metadata(p).ok()).and_then(|m| m.modified().ok());
    modified.and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs().to_string()).unwrap_or_default()
}

fn older_than(server: &str, client: &str) -> bool {
    let time = |stamp: &str| stamp.parse::<u64>().unwrap_or(0);
    time(server) < time(client)
}

/// What came back from the warm process.
enum Reply {
    Answer(String),
    /// It did the work and says why there is no answer.
    Refused(String),
    /// Nobody listens, or an older version that is leaving.
    Nobody,
}

fn ask_daemon(request: &str, within: Duration) -> Reply {
    use std::io::{Read, Write};
    let exchange = || -> std::io::Result<String> {
        let mut stream = std::os::unix::net::UnixStream::connect(socket_path())?;
        stream.set_read_timeout(Some(within))?;
        stream.write_all(request.as_bytes())?;
        stream.shutdown(std::net::Shutdown::Write)?;
        let mut reply = String::new();
        stream.read_to_string(&mut reply)?;
        Ok(reply)
    };
    match exchange().as_deref().unwrap_or_default().split_once('\n') {
        Some(("ok", body)) => Reply::Answer(body.to_string()),
        Some(("error", why)) => Reply::Refused(why.trim_end().to_string()),
        _ => Reply::Nobody,
    }
}

/// A process this one started. A long-lived parent, the MCP server or the menu bar, has
/// to collect it when it leaves, or it stays in the table of processes.
struct Started(Option<std::process::Child>);

impl Started {
    /// Whether it left, and well.
    fn left(&mut self) -> Option<bool> {
        self.0.as_mut().and_then(|c| c.try_wait().ok().flatten()).map(|status| status.success())
    }
}

impl Drop for Started {
    fn drop(&mut self) {
        if let Some(mut child) = self.0.take() {
            std::thread::spawn(move || child.wait());
        }
    }
}

/// Asks the warm process, starting it if it must, and waits for it. Doing its work here
/// instead would open the model twice, and embed twice a memory that is not indexed yet.
/// `None` when it did not answer within the time given, or must not be used.
fn ask_warm(request: &str, within: Duration) -> Option<Result<String, String>> {
    if std::env::var_os("KEPT_NO_DAEMON").is_some() {
        return None;
    }
    let started = std::time::Instant::now();
    let mut ours = Started(None);
    let mut starts = 0;
    loop {
        let left = within.checked_sub(started.elapsed()).filter(|d| !d.is_zero())?;
        match ask_daemon(request, left) {
            Reply::Answer(text) => return Some(Ok(text)),
            Reply::Refused(why) => return Some(Err(why)),
            // It is there and slow: another one would be started for nobody.
            Reply::Nobody if started.elapsed() >= within => return None,
            Reply::Nobody => match ours.left() {
                // It could not start: the caller does the work, and says what is wrong.
                Some(false) => return None,
                // It left without serving, for one that was there and is gone as well, or
                // was never started. Not for ever.
                Some(true) | None if ours.0.is_none() || ours.left().is_some() => {
                    if starts == 3 {
                        return None;
                    }
                    starts += 1;
                    ours = Started(Some(spawn_daemon()?));
                }
                _ => {}
            },
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn search_request(query: &str, with_archives: bool, from: &Place) -> String {
    format!("search\t{}\t{}\t{}\t{}\n", exe_stamp(), u8::from(with_archives), from.line(), query.replace(['\n', '\t'], " "))
}

/// `each` is for the prompt hook, which does not wait: how much of a passage it shows.
fn answer_request(query: &str, n: usize, max_chars: usize, json: bool, each: Option<usize>, from: &Place) -> String {
    let now = each.map(|each| format!(":now:{each}")).unwrap_or_default();
    format!("answer\t{}\t{n}:{max_chars}:{}{now}\t{}\t{}\n", exe_stamp(), u8::from(json), from.line(), query.replace(['\n', '\t'], " "))
}

/// The place of a folder, unless the setting says that it does not count.
fn place_of(folder: Option<PathBuf>) -> Place {
    let wanted = std::env::var("KEPT_OPEN_PROJECT").map_or(true, |v| v != "0");
    folder.filter(|_| wanted).map(|folder| Place::of(&folder)).unwrap_or_default()
}

/// Where the command was run, or where the MCP server was started.
fn here() -> Place {
    place_of(std::env::current_dir().ok())
}

/// Remembers that a note was written from here, for the questions that will come from here.
/// Not from the home folder, where one starts anything, nor for a note of the whole family.
fn remember_place(store: &Store, path: &str) {
    let from = here();
    let Some((project, _)) = path.rsplit_once('/').filter(|(project, _)| project.rsplit('/').next() != Some(kept::hot::COMMON)) else { return };
    let home = paths::home().canonicalize().unwrap_or_default();
    if !from.root.is_empty() && Path::new(&from.root) != home {
        // Without it the note is as well written, and found.
        let _ = store.wrote_from(&from.root, project);
    }
}

/// The passages for the prompt hook. It sits in front of a person: the warm process
/// answers from the vectors at hand, and past `HOOK_WAIT` the hook says nothing rather
/// than hold the message.
fn hook_answer(query: &str, n: usize, each: usize, from: &Place) -> Option<String> {
    if let Some(reply) = ask_warm(&answer_request(query, n, n * each, true, Some(each), from), HOOK_WAIT) {
        return reply.ok();
    }
    std::env::var_os("KEPT_NO_DAEMON")?;
    // Without a warm process the hook only has the vectors at hand: embedding a memory here
    // would hold the message for as long as it takes.
    let engine = engine().ok()?;
    let found = engine.answer(query, n, n * each, each, from).ok()?;
    let _ = engine.write_searches();
    Some(render_passages(query, &found, true))
}

fn spawn_daemon() -> Option<std::process::Child> {
    let null = std::process::Stdio::null;
    std::process::Command::new(exe()?).arg("serve").stdin(null()).stdout(null()).stderr(null()).spawn().ok()
}

/// Default of `KEPT_IDLE`. The model opens in a fifth of a second, so a process that
/// waits longer than this costs more than it saves.
const IDLE: u64 = 60;
/// How long after the last request the housekeeping pass runs.
const SETTLE: Duration = Duration::from_secs(2);

/// Seconds without a request before the warm process exits. `never` or `0` keeps it
/// resident, anything unreadable falls back to the default.
fn idle_limit(raw: Option<&str>) -> Option<u64> {
    match raw.map(str::trim) {
        Some("never") | Some("0") => None,
        Some(v) => Some(v.parse().unwrap_or(IDLE)),
        None => Some(IDLE),
    }
}

/// Has the system take back what is freed. The models take and leave a hundred megabytes
/// from one text to the next, and the allocators keep it: on macOS 330 MB after a few
/// searches, against 230, and on Linux 540 while a new model makes its vectors, against 260.
fn give_memory_back() {
    // It reads this once, before `main`: the process starts again in its own place.
    #[cfg(target_os = "macos")]
    if std::env::var_os("MallocSpaceEfficient").is_none() {
        if let Some(exe) = exe() {
            let mut again = std::process::Command::new(exe);
            again.args(std::env::args_os().skip(1)).env("MallocSpaceEfficient", "1");
            // Returns only when it fails: then it goes on as it is.
            let _ = std::os::unix::process::CommandExt::exec(&mut again);
        }
    }
    // One heap for all the threads instead of one each, of which none gives anything back.
    // Said before there is any thread.
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    unsafe {
        libc::mallopt(libc::M_ARENA_MAX, 1);
    }
}

/// Warm process: model and index stay loaded, requests arrive on a Unix socket, the
/// process exits after KEPT_IDLE seconds without a request. Each connection is served in its
/// own thread; `kept::engine` says what they share.
fn run_serve() -> Result<(), String> {
    use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
    give_memory_back();
    // One warm process per root: a second one would take the socket of the first and
    // embed the same notes again next to it. The lock goes with the process.
    let lock = std::fs::File::create(state_file("kept.lock")).map_err(|e| format!("lock: {e}"))?;
    let mut tries = 0;
    while unsafe { libc::flock(std::os::fd::AsRawFd::as_raw_fd(&lock), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        // The one that holds it may be an older version about to exit.
        tries += 1;
        if tries > 20 {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let path = socket_path();
    let _ = std::fs::remove_file(&path);
    let listener = std::os::unix::net::UnixListener::bind(&path).map_err(|e| format!("socket {}: {e}", path.display()))?;
    let inode = || std::fs::metadata(&path).ok().map(|m| std::os::unix::fs::MetadataExt::ino(&m));
    let ours = inode();
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    let idle_limit = idle_limit(std::env::var("KEPT_IDLE").ok().as_deref());
    let engine = engine()?;
    let stamp = exe_stamp();
    let started = std::time::Instant::now();
    let served = Arc::new(AtomicUsize::new(0));
    let refreshed = Arc::new(AtomicUsize::new(0));
    let stop = Arc::new(AtomicBool::new(false));
    let last_refresh = Arc::new(AtomicU64::new(0));
    let leave = idle_limit.map(|s| Duration::from_secs(s.max(1)));
    // A search counts as activity, a look at the status does not: the menu bar asks for
    // it every few seconds and would keep the process alive.
    let (mut last_accept, mut last_request) = (std::time::Instant::now(), std::time::Instant::now());
    let (mut settled, mut to_settle) = (0, false);
    let mut chores: Option<std::thread::JoinHandle<()>> = None;
    // Nothing is on a timer: a process nobody talks to does not wake up.
    loop {
        let wait = if to_settle { Some(SETTLE.saturating_sub(last_accept.elapsed())) } else { leave.map(|d| d.saturating_sub(last_request.elapsed())) };
        if !readable_within(&listener, wait)? {
            if to_settle && last_accept.elapsed() >= SETTLE {
                to_settle = false;
                let now = served.load(Ordering::Relaxed);
                if now != settled && chores.as_ref().is_some_and(|c| !c.is_finished()) {
                    // The pass before may have minutes of notes to read: another one would only do
                    // the same next to it.
                    (to_settle, last_accept) = (true, std::time::Instant::now());
                } else if now != settled {
                    // Learning and questions, once after a burst of requests.
                    (settled, last_request) = (now, last_accept);
                    let (engine, refreshed, last_refresh) = (Arc::clone(&engine), Arc::clone(&refreshed), Arc::clone(&last_refresh));
                    chores = Some(std::thread::spawn(move || {
                        let _ = housekeeping(&engine);
                        last_refresh.store(started.elapsed().as_secs(), Ordering::Relaxed);
                        refreshed.fetch_add(1, Ordering::Relaxed);
                    }));
                }
            } else if !to_settle && leave.is_some_and(|d| last_request.elapsed() >= d) {
                if !engine.is_embedding() {
                    break;
                }
                // Notes are being embedded: leaving now would throw the work away.
                last_request = std::time::Instant::now();
            }
            continue;
        }
        if stop.load(Ordering::Relaxed) {
            break;
        }
        let stream = match listener.accept() {
            Ok((stream, _)) => stream,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => continue,
            Err(e) => return Err(format!("accept: {e}")),
        };
        (last_accept, to_settle) = (std::time::Instant::now(), true);
        let _ = stream.set_nonblocking(false);
        let (engine, stamp, served, refreshed, stop) = (Arc::clone(&engine), stamp.clone(), Arc::clone(&served), Arc::clone(&refreshed), Arc::clone(&stop));
        let uptime = started.elapsed().as_secs();
        let since_refresh = uptime.saturating_sub(last_refresh.load(Ordering::Relaxed));
        std::thread::spawn(move || {
            let answered = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                serve_one(&stream, &engine, &stamp, &served, &refreshed, &stop, uptime, since_refresh);
            }));
            if answered.is_err() {
                // Whoever waits is told, and the next call gets a sound process.
                let _ = std::io::Write::write_all(&mut &stream, b"error\nthe search stopped on an internal error\n");
                stop.store(true, Ordering::Relaxed);
            }
            if stop.load(Ordering::Relaxed) {
                // The loop sleeps on the socket: this wakes it.
                let _ = std::os::unix::net::UnixStream::connect(socket_path());
            }
        });
    }
    // A socket made meanwhile by another process, after the state was deleted, is not ours.
    if inode() == ours {
        let _ = std::fs::remove_file(&path);
    }
    // The answers under way are given before the library is unloaded under them.
    let asked = std::time::Instant::now();
    while AT_WORK.load(Ordering::SeqCst) > 0 && asked.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}

/// What the warm process does once nobody asks for anything: learns from what was read,
/// embeds what is left, has a few questions written, gets a new model ready, and finds what
/// is usual here.
fn housekeeping(engine: &Engine) -> Result<(), String> {
    let learned = store().and_then(|mut store| store.learn_from_reads());
    engine.read_notes()?;
    engine.embed()?;
    if engine.write_questions(questions_budget(4))? > 0 {
        engine.read_notes()?;
        engine.embed()?;
    }
    if engine.fill()?.texts > 0 {
        engine.embed()?;
    }
    engine.sweep()?;
    engine.learn_usual()?;
    engine.rest()?;
    learned.map(|_| ())
}

/// Sleeps until a connection arrives or `wait` has passed; `None` waits for ever.
fn readable_within(listener: &std::os::unix::net::UnixListener, wait: Option<Duration>) -> Result<bool, String> {
    let mut on = libc::pollfd { fd: std::os::fd::AsRawFd::as_raw_fd(listener), events: libc::POLLIN, revents: 0 };
    let timeout = wait.map_or(-1, |d| d.as_millis().min(i32::MAX as u128 - 1) as i32 + 1);
    match unsafe { libc::poll(&mut on, 1, timeout) } {
        -1 => match std::io::Error::last_os_error() {
            e if e.kind() == std::io::ErrorKind::Interrupted => Ok(false),
            e => Err(format!("poll: {e}")),
        },
        n => Ok(n > 0),
    }
}

/// One connection: a request line, a reply, then the socket closes.
#[allow(clippy::too_many_arguments)]
fn serve_one(
    stream: &std::os::unix::net::UnixStream,
    engine: &Arc<Engine>,
    stamp: &str,
    served: &std::sync::atomic::AtomicUsize,
    refreshed: &std::sync::atomic::AtomicUsize,
    stop: &std::sync::atomic::AtomicBool,
    uptime: u64,
    since_refresh: u64,
) {
    use std::io::{BufRead, Write};
    use std::sync::atomic::Ordering;
    let mut reader = std::io::BufReader::new(stream);
    let mut line = String::new();
    if reader.read_line(&mut line).is_err() {
        return;
    }
    let mut w = stream;
    let fields: Vec<&str> = line.trim_end_matches('\n').splitn(5, '\t').collect();
    // An older client does not say where it is.
    let from = |rest: &[&str]| rest.first().map(|line| Place::from_line(line)).unwrap_or_default();
    let reply = match fields.as_slice() {
        ["search", client_stamp, archives, rest @ .., query] if !older_than(stamp, client_stamp) => {
            let _working = engine.working();
            served.fetch_add(1, Ordering::Relaxed);
            match fresh_search(engine, query, *archives == "1", FRESH_WAIT, &from(rest)) {
                Ok(text) => format!("ok\n{text}"),
                Err(e) => format!("error\n{e}\n"),
            }
        }
        ["answer", client_stamp, params, rest @ .., query] if !older_than(stamp, client_stamp) => {
            let _working = engine.working();
            served.fetch_add(1, Ordering::Relaxed);
            let mut p = params.split(':');
            let n: usize = p.next().and_then(|v| v.parse().ok()).unwrap_or(3);
            let max_chars: usize = p.next().and_then(|v| v.parse().ok()).unwrap_or(1800);
            let json = p.next() == Some("1");
            let wait = if p.next() == Some("now") { Duration::ZERO } else { FRESH_WAIT };
            let each = p.next().and_then(|v| v.parse().ok()).unwrap_or(max_chars);
            match fresh_answer(engine, query, n, (max_chars, each), json, wait, &from(rest)) {
                Ok(text) => format!("ok\n{text}"),
                Err(e) => format!("error\n{e}\n"),
            }
        }
        ["near", path] => {
            let _working = engine.working();
            match engine.near(path) {
                Ok(near) => format!("ok\n{}", near.iter().map(|(p, c)| format!("{p}\t{c}\n")).collect::<String>()),
                Err(e) => format!("error\n{e}\n"),
            }
        }
        ["search", ..] | ["answer", ..] => {
            // The client is another version: step aside, it will do the work itself
            // and start an up-to-date process.
            let _ = w.write_all(b"stale\n");
            stop.store(true, Ordering::Relaxed);
            return;
        }
        ["stop", ..] => {
            let _ = w.write_all(b"ok\n");
            stop.store(true, Ordering::Relaxed);
            return;
        }
        ["status", ..] => {
            let entries = engine.vectors().unwrap_or(0);
            format!(
                "ok\npid\t{}\nuptime_s\t{uptime}\nrequests\t{}\nrefreshes\t{}\nrss_kb\t{}\nvectors\t{entries}\nlast_refresh_s\t{since_refresh}\nidle\t{}\n",
                std::process::id(),
                served.load(Ordering::Relaxed),
                refreshed.load(Ordering::Relaxed),
                rss_kb(),
                idle_limit(std::env::var("KEPT_IDLE").ok().as_deref()).map_or("never".to_string(), |s| format!("{s} s"))
            )
        }
        _ => "error\nunknown request\n".to_string(),
    };
    let _ = w.write_all(reply.as_bytes());
    // Whoever asked has its answer, and does not wait for what follows.
    let _ = stream.shutdown(std::net::Shutdown::Both);
    if let Err(e) = engine.write_searches() {
        eprintln!("kept: {e}");
    }
}

/// Resident memory of the current process in kB, via `ps`: portable between macOS
/// and Linux without a dependency.
fn rss_kb() -> u64 {
    std::process::Command::new("ps")
        .args(["-o", "rss=", "-p", &std::process::id().to_string()])
        .output()
        .ok()
        .and_then(|o| String::from_utf8_lossy(&o.stdout).trim().parse().ok())
        .unwrap_or(0)
}

/// `kept tray`: the menu bar item, when the binary was built with the feature.
#[cfg(feature = "tray")]
fn run_tray(arg: Option<&str>) -> Result<(), String> {
    match arg {
        None => tray::run(),
        Some("install") => tray::install(),
        Some("uninstall") => tray::uninstall(),
        Some(other) => Err(format!("unknown tray command `{other}`: install, uninstall, or nothing to run it")),
    }
}

#[cfg(not(feature = "tray"))]
fn run_tray(_arg: Option<&str>) -> Result<(), String> {
    Err("this binary was built without the tray: cargo install kept --features tray".to_string())
}

/// `kept status`: the warm process, the root, the index and the usage cadence.
/// `short` prints one line when the process runs and nothing otherwise, for a
/// shell prompt or a status bar.
fn run_status(short: bool) -> Result<(), String> {
    use std::io::{Read, Write};
    match std::os::unix::net::UnixStream::connect(socket_path()) {
        Ok(mut s) => {
            let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
            let _ = s.write_all(b"status\n");
            let _ = s.shutdown(std::net::Shutdown::Write);
            let mut reply = String::new();
            let _ = s.read_to_string(&mut reply);
            if short {
                let field = |k: &str| reply.lines().find_map(|l| l.strip_prefix(k).and_then(|r| r.strip_prefix('\t'))).unwrap_or("0");
                let up = field("uptime_s").parse::<u64>().unwrap_or(0);
                println!(
                    "kept \u{25cf} up {}h{:02} {} requests {} MB",
                    up / 3600,
                    (up % 3600) / 60,
                    field("requests"),
                    field("rss_kb").parse::<u64>().unwrap_or(0) / 1024
                );
                return Ok(());
            }
            println!("warm process: running");
            for line in reply.lines().skip(1) {
                if let Some((k, v)) = line.split_once('\t') {
                    let v = if k == "rss_kb" { format!("{} MB", v.parse::<u64>().unwrap_or(0) / 1024) } else { v.to_string() };
                    println!("  {k:<16} {v}");
                }
            }
        }
        Err(_) if short => return Ok(()),
        Err(_) => println!("warm process: none (the next search starts one)"),
    }
    println!("root: {}", root().display());
    println!("model: {}", model_dir().display());
    if model_dir() == paths::model_dir_of(paths::FORMER_MODEL_REPO) && std::env::var_os("KEPT_MODEL").is_none() {
        println!("  `kept init` brings the one that took its place, {}", paths::DEFAULT_MODEL_REPO);
    }
    let wanted = model_dir().file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let store = store()?;
    let models = store.models()?;
    match models.iter().find(|m| m.answers) {
        Some(m) => {
            println!("index: {} vectors of {}", m.vectors, m.name);
            let read = store.share_read(m)?;
            if read < 1.0 {
                println!("  {:.0} % of the notes are read. It answers already, and finds more as it goes", (100.0 * read).floor());
            }
        }
        None => println!("index: none"),
    }
    for m in models.iter().filter(|m| !m.answers && m.name == wanted) {
        println!(
            "  {} has read {:.0} % of the notes. It answers once it has read them all, the other one until then",
            m.name,
            (100.0 * store.share_read(m)?).floor()
        );
    }
    if let Ok(log) = std::fs::read(state_file("usage.log")) {
        let log = String::from_utf8_lossy(&log);
        let now = now_secs();
        let (mut total, mut day) = (0usize, 0usize);
        let mut durations: Vec<u64> = Vec::new();
        for line in log.lines() {
            let f: Vec<&str> = line.split('\t').collect();
            if f.len() < 3 || f[1] != "search" {
                continue;
            }
            total += 1;
            if f[0].parse::<u64>().is_ok_and(|t| now.saturating_sub(t) < 86_400) {
                day += 1;
            }
            if let Some(ms) = f[2].strip_suffix("ms").and_then(|v| v.parse().ok()) {
                durations.push(ms);
            }
        }
        durations.sort_unstable();
        let median = durations.get(durations.len() / 2).copied().unwrap_or(0);
        println!("searches: {total} total, {day} in 24 h, median {median} ms");
    }
    let last = kept::store::backup::copies(&root())?.pop().unwrap_or("none".into());
    let failed = kept::store::backup::failed_today(&root()).map(|why| format!(" (today's failed: {why})"));
    println!("last copy: {last}{}", failed.unwrap_or_default());
    for key in store.conflicts()? {
        println!("conflict: {}", upkeep::file_of(&key));
    }
    for path in upkeep::stray_files(&root()) {
        println!("stray file: {path} ({})", kept::check::STRAY);
    }
    Ok(())
}

// ----------------------------------------------------------------------------- search

/// A search once the notes are level, with what it may have missed.
fn fresh_search(engine: &Arc<Engine>, query: &str, with_archives: bool, wait: Duration, from: &Place) -> Result<String, String> {
    let behind = engine.refresh(wait)?.map(|why| format!("({why})\n")).unwrap_or_default();
    engine.search(query, with_archives, from).map(|text| text + &behind)
}

/// The same for passages. JSON is for programs: it only holds what was found.
fn fresh_answer(
    engine: &Arc<Engine>,
    query: &str,
    n: usize,
    (max_chars, each): (usize, usize),
    json: bool,
    wait: Duration,
    from: &Place,
) -> Result<String, String> {
    let behind = engine.refresh(wait)?.filter(|_| !json).map(|why| format!("({why})\n")).unwrap_or_default();
    engine.answer(query, n, max_chars, each, from).map(|passages| render_passages(query, &passages, json) + &behind)
}

/// The search text, from the warm process when there is one, else computed here.
fn search_text(query: &str, with_archives: bool) -> Result<String, String> {
    if let Some(what) = kept::install::missing(&model_dir()) {
        return lexical_search(query).map(|t| format!("(words only: {what} is missing, `kept init` installs it)\n{t}"));
    }
    let from = here();
    if let Some(reply) = ask_warm(&search_request(query, with_archives, &from), CALL_WAIT) {
        return reply;
    }
    let engine = engine()?;
    let text = fresh_search(&engine, query, with_archives, Duration::MAX, &from)?;
    let _ = engine.write_searches();
    Ok(text)
}

fn run_search(args: &[String]) -> Result<(), String> {
    let with_archives = args.iter().any(|a| a == "--archives");
    let query = args[1..].iter().filter(|a| *a != "--archives").cloned().collect::<Vec<_>>().join(" ");
    print!("{}", search_text(&query, with_archives)?);
    Ok(())
}

/// Without a model: one line per note touched, and the mode announced.
fn lexical_search(query: &str) -> Result<String, String> {
    let words: Vec<String> = query.replace(OTHER, " ").split_whitespace().map(|w| w.to_lowercase()).filter(|w| w.len() >= 3).collect();
    let mut out = String::new();
    let mut hits = 0;
    for entry in store()?.all()? {
        let note = &entry.note;
        if let Some((i, l)) = note.body().lines().enumerate().find(|(_, l)| {
            let low = l.to_lowercase();
            words.iter().any(|w| low.contains(w))
        }) {
            out.push_str(&format!(
                "{}:{}\t{}\t{}\n",
                upkeep::file_of(&entry.key),
                i + 1,
                note.field("name").unwrap_or_default(),
                l.trim().chars().take(110).collect::<String>()
            ));
            hits += 1;
        }
    }
    if hits > 15 {
        out.push_str(&format!("# {hits} notes touched, the query is too broad to be useful\n"));
    }
    Ok(out)
}

fn answer_text(query: &str, n: usize, max_chars: usize, json: bool) -> Result<String, String> {
    if let Some(what) = kept::install::missing(&model_dir()) {
        return Err(format!("{what} is missing, `kept init` installs it. Until then `kept search` looks for the words"));
    }
    let from = here();
    if let Some(reply) = ask_warm(&answer_request(query, n, max_chars, json, None, &from), CALL_WAIT) {
        return reply;
    }
    let engine = engine()?;
    let text = fresh_answer(&engine, query, n, (max_chars, max_chars), json, Duration::MAX, &from)?;
    let _ = engine.write_searches();
    Ok(text)
}

fn run_answer(args: &[String]) -> Result<(), String> {
    let n: usize = flag_value(args, "-n").and_then(|v| v.parse().ok()).unwrap_or(3);
    let json = args.iter().any(|a| a == "--json");
    let max_chars: usize = std::env::var("KEPT_ANSWER_CHARS").ok().and_then(|v| v.parse().ok()).unwrap_or(1800);
    let query = positional_query(args, &["-n"]);
    if query.is_empty() {
        return Err("missing question".into());
    }
    print!("{}", answer_text(&query, n, max_chars, json)?);
    Ok(())
}

fn run_context(args: &[String]) -> Result<(), String> {
    let out_path = flag_value(args, "--out").map(PathBuf::from);
    let query = positional_query(args, &["--out"]);
    if query.is_empty() {
        return Err("missing topic".into());
    }
    let text = answer_text(&query, 5, 4000, false)?;
    match out_path {
        Some(p) => {
            paths::own_file(&p, &text).map_err(|e| format!("{}: {e}", p.display()))?;
            println!("written: {}", p.display());
        }
        None => print!("{text}"),
    }
    Ok(())
}

// ----------------------------------------------------------------------------- read and write

/// What `read` puts before a note, and `edit` takes away.
const REVISION: &str = "revision: ";
const CONFLICT: &str = "in conflict: ";

/// The line that says two machines disagree about a note, nothing otherwise.
fn conflict_of(entry: &Entry) -> String {
    kept::check::settle(entry).map(|how| format!("{CONFLICT}{how}\n")).unwrap_or_default()
}

/// A read that follows a search is usage feedback (see `learn`). A memory that cannot be
/// written to is still read.
fn log_read(entry: &Entry) {
    let _ = Store::loose(&root()).and_then(|mut store| store.put_read(now_secs(), entry.id));
}

fn run_read(args: &[String]) -> Result<(), String> {
    let store = store()?;
    let mut entry = store.find(&args[1], flag_value(args, "--project"))?;
    if args.iter().any(|a| a == "--rev") {
        let (now, seen) = store.at_revision(entry.id)?.ok_or_else(|| format!("not found: {}", args[1]))?;
        println!("{REVISION}{}", event::revision(&seen));
        entry = now;
    }
    print!("{}{}", conflict_of(&entry), entry.note.render());
    log_read(&entry);
    Ok(())
}

/// What an agent gets of a note in one call, in characters.
const PART: usize = 6_000;

/// A note for an agent: whole when it is short, else one part and the headings of the
/// others, so that the next call asks for the right one. One note in five is longer than
/// this, and they weigh more than all the others together.
fn read_part(name: &str, project: Option<&str>, part: usize) -> Result<String, String> {
    let store = store()?;
    let entry = store.find(name, project)?;
    log_read(&entry);
    let (conflict, text) = (conflict_of(&entry), entry.note.render());
    let parts = parts_of(&text);
    if parts.len() == 1 {
        return Ok(format!("{conflict}{}\n{}", text.trim_end(), around(&entry, &store.all()?)));
    }
    let Some(wanted) = parts.get(part.max(1) - 1) else { return Err(format!("{name} has {} parts", parts.len())) };
    let mut out = format!("{conflict}{}\n\n--- part {} of {}. The others:\n", wanted.trim_end(), part.max(1), parts.len());
    for (i, p) in parts.iter().enumerate().filter(|(i, _)| i + 1 != part.max(1)) {
        let headings: Vec<String> = p.lines().filter(|l| l.starts_with('#')).map(|l| l.trim_start_matches('#').trim().chars().take(70).collect()).collect();
        let about = if headings.is_empty() { p.trim().chars().take(100).collect::<String>().replace('\n', " ") } else { headings.join(" · ") };
        out.push_str(&format!("{}: {about}\n", i + 1));
    }
    if part <= 1 {
        out.push_str(&around(&entry, &store.all()?));
    }
    Ok(out)
}

/// What is around a note, one line each: those it replaced, those it cites, and the
/// lessons closest to it in meaning. A bare `[[name]]` tells an agent nothing, and the
/// pitfall that matters is often in a note that this one does not know of. On 104 notes
/// whose author cites a lesson, the four closest hold it 91 times in a hundred.
fn around(entry: &Entry, notes: &[Entry]) -> String {
    const LESSONS: usize = 4;
    let mut wanted: Vec<String> = Vec::new();
    for link in entry.note.render().split("[[").skip(1).filter_map(|rest| rest.split_once("]]")).map(|(link, _)| link) {
        let key = kept::check::link_key(link.split(['|', '#']).next().unwrap_or("").trim());
        if !key.is_empty() && !wanted.contains(&key) {
            wanted.push(key);
        }
    }
    let ours = upkeep::file_of(&entry.key);
    // Only from a warm process: it holds the vectors, and a read must not wait for them.
    let near: std::collections::HashMap<String, usize> = match ask_daemon(&format!("near\t{ours}\n"), Duration::from_millis(500)) {
        Reply::Answer(list) => list.lines().filter_map(|l| l.split_once('\t')).enumerate().map(|(rank, (path, _))| (path.to_string(), rank)).collect(),
        _ => Default::default(),
    };
    let (mut replaced, mut cited, mut lessons) = (Vec::new(), Vec::new(), Vec::new());
    let paths: Vec<String> = notes.iter().map(|e| upkeep::file_of(&e.key)).collect();
    for (Entry { note, .. }, theirs) in notes.iter().zip(&paths).filter(|(_, theirs)| **theirs != ours) {
        let line = one_line(Path::new(theirs), note);
        if note.field("superseded_by").and_then(|by| successor(theirs, by, paths.iter().map(String::as_str))) == Some(ours.as_str()) {
            replaced.push((0, line));
        } else if !note.is_active() {
            continue;
        } else if let Some(rank) = wanted.iter().position(|w| *w == link_to(theirs)) {
            cited.push((rank, line));
        } else if let Some(rank) = near.get(theirs).filter(|_| note.field("type") == Some("feedback")) {
            lessons.push((*rank, line));
        }
    }
    let mut out = String::new();
    for (title, mut lines, most) in [
        ("it replaced, read it for the reason", replaced, 3),
        ("notes it cites, read those that bear on the task", cited, 8),
        ("lessons close to it, read those that bear on the task", lessons, LESSONS),
    ] {
        lines.sort();
        if !lines.is_empty() {
            out.push_str(&format!("\n--- {title}:\n{}", lines.into_iter().take(most).map(|(_, line)| line).collect::<String>()));
        }
    }
    out
}

/// Cuts between paragraphs, before a heading when one is near. A paragraph longer than a
/// part, a log or a long list, is cut between its lines, and a line between its characters.
fn parts_of(text: &str) -> Vec<String> {
    // A last part barely over the limit is not worth a second call.
    if text.chars().count() <= PART + PART / 4 {
        return vec![text.to_string()];
    }
    let mut parts = vec![String::new()];
    let mut size = 0;
    // The frontmatter alone answers nobody: what follows goes with it.
    let header = if text.starts_with("---\n") { text.split_inclusive("\n\n").next().map_or(0, |h| h.chars().count()) } else { 0 };
    let holds_text = |parts: &[String], size: usize| size > 0 && (parts.len() > 1 || size > header);
    for paragraph in text.split_inclusive("\n\n") {
        let long = paragraph.chars().count();
        if holds_text(&parts, size) && (size + long > PART || (paragraph.starts_with('#') && size > PART / 2)) {
            parts.push(String::new());
            size = 0;
        }
        if long <= PART {
            parts.last_mut().expect("never empty").push_str(paragraph);
            size += long;
            continue;
        }
        for line in paragraph.split_inclusive('\n') {
            let line: Vec<char> = line.chars().collect();
            for piece in line.chunks(PART) {
                if holds_text(&parts, size) && size + piece.len() > PART {
                    parts.push(String::new());
                    size = 0;
                }
                parts.last_mut().expect("never empty").extend(piece);
                size += piece.len();
            }
        }
    }
    parts
}

fn read_stdin() -> Result<String, String> {
    use std::io::Read;
    let mut text = String::new();
    std::io::stdin().read_to_string(&mut text).map_err(|e| e.to_string())?;
    if text.trim().is_empty() {
        return Err("nothing on standard input, the body is required".into());
    }
    Ok(text)
}

/// The active note that already says a text, if one does.
fn duplicate_of(text: &str) -> Result<Option<(String, f32)>, String> {
    if kept::install::missing(&model_dir()).is_some() {
        return Ok(None);
    }
    let engine = engine()?;
    let same = engine.duplicate()?;
    Ok(engine.nearest_active(text)?.filter(|(_, close)| *close >= same))
}

/// The cosine from which two notes say the same, how many passages were compared, and the
/// pairs above it.
fn duplicates() -> Result<(f32, usize, Vec<kept::duplicates::Pair>), String> {
    let engine = engine()?;
    let threshold = engine.duplicate()?;
    engine.duplicates(threshold).map(|(compared, pairs)| (threshold, compared, pairs))
}

/// Brings level the hot indexes that show a note, or all of them. What they show is written
/// by then: what goes wrong here is said, and does not make the write look refused.
fn reindex(store: &mut Store, key: Option<&str>) {
    let project = key.and_then(|key| key.match_indices('/').nth(1).map(|(end, _)| &key[..end]));
    match kept::hot::refresh(store, &root(), project) {
        Ok(sizes) => {
            for (project, size) in sizes.iter().filter(|(_, size)| *size > kept::hot::BOUND) {
                eprintln!("warning: the hot index of {project} exceeds the bound ({size} bytes)");
            }
        }
        Err(e) => eprintln!("kept: written, but not the hot index: {e}"),
    }
}

/// Writes a new note, unless an active one already says the same. `force` skips that
/// question. Returns the path it is printed as.
fn create_note(n: &NewNote, force: bool) -> Result<String, String> {
    let mut store = store()?;
    // Before the model is opened for the question that follows.
    lifecycle::check_new(&store, n)?;
    if !force {
        if let Some((near, score)) = duplicate_of(&format!("{}\n{}\n\n{}", n.name, n.description, n.body))? {
            return Err(format!("an active note already says this at {score:.2} cosine: {near}. `kept append` to complete it, `kept supersede` to replace it, --force to override"));
        }
    }
    let key = lifecycle::create(&mut store, n, &today())?;
    reindex(&mut store, Some(&key));
    Ok(upkeep::file_of(&key))
}

/// A new note from the flags of `write` and `supersede`.
fn new_note<'a>(args: &'a [String], project: &'a str, name: &'a str, body: &'a str) -> Result<NewNote<'a>, String> {
    Ok(NewNote {
        project,
        name,
        kind: flag_value(args, "--type").ok_or("--type is required")?,
        description: flag_value(args, "--description").ok_or("--description is required")?,
        asks: flag_value(args, "--asks"),
        depends_on: flag_value(args, "--depends-on"),
        source: flag_value(args, "--source"),
        body,
    })
}

/// The same, from somewhere: the next questions from there look at its project first.
fn write_note(n: &NewNote, force: bool) -> Result<String, String> {
    let path = create_note(n, force)?;
    remember_place(&store()?, &path);
    Ok(path)
}

fn run_write(args: &[String]) -> Result<(), String> {
    let body = read_stdin()?;
    println!("written: {}", write_note(&new_note(args, &args[1], &args[2], &body)?, args.iter().any(|a| a == "--force"))?);
    Ok(())
}

/// Appends a paragraph to a note and marks it verified today.
fn append_note(name: &str, project: Option<&str>, paragraph: &str) -> Result<String, String> {
    let mut store = store()?;
    let key = lifecycle::append(&mut store, name, project, paragraph, &today())?;
    reindex(&mut store, Some(&key));
    Ok(upkeep::file_of(&key))
}

fn run_append(args: &[String]) -> Result<(), String> {
    println!("completed: {}", append_note(&args[1], flag_value(args, "--project"), &read_stdin()?)?);
    Ok(())
}

fn run_verify(args: &[String]) -> Result<(), String> {
    let mut store = store()?;
    let key = lifecycle::verify(&mut store, &args[1], flag_value(args, "--project"), &today())?;
    println!("verified today: {}", upkeep::file_of(&key));
    reindex(&mut store, Some(&key));
    Ok(())
}

/// Replaces a note: the new one is written in the old one's project, the old one is
/// archived with `superseded_by`, and every link to it is rewritten.
fn run_supersede(args: &[String]) -> Result<(), String> {
    let mut store = store()?;
    let project = flag_value(args, "--project");
    let old = store.find(&args[1], project)?.key;
    let home = old.rsplit_once('/').map(|(p, _)| p).ok_or("note outside a project")?;
    let body = read_stdin()?;
    let (old, new, links) = lifecycle::supersede(&mut store, &args[1], project, &new_note(args, home, &args[2], &body)?, &today())?;
    println!("replaced: {} -> {} ({links} link(s) rewritten)", upkeep::file_of(&old), upkeep::file_of(&new));
    remember_place(&store, &upkeep::file_of(&new));
    run_regen(None)
}

/// Moves a note to another project, or to another name.
fn run_move(args: &[String]) -> Result<(), String> {
    let mut store = store()?;
    let (old, new, links) = lifecycle::relocate(&mut store, &args[1], flag_value(args, "--project"), &args[2])?;
    println!("moved: {} -> {} ({links} link(s) rewritten)", upkeep::file_of(&old), upkeep::file_of(&new));
    reindex(&mut store, Some(&old));
    reindex(&mut store, Some(&new));
    Ok(())
}

/// A cross-reference in both directions.
fn link_notes(a: &str, b: &str, project: Option<&str>) -> Result<String, String> {
    let (a, b) = lifecycle::link(&mut store()?, a, b, project)?;
    Ok(format!("linked: {} and {}", upkeep::file_of(&a), upkeep::file_of(&b)))
}

/// Gives their questions to the notes that have none, from a file of JSON lines
/// `{"path": "family/project/name.md", "q": ["…", "…"]}`.
fn ask_from(file: &str) -> Result<(), String> {
    #[derive(serde::Deserialize)]
    struct Line {
        path: String,
        q: Vec<String>,
    }
    let text = std::fs::read_to_string(file).map_err(|e| format!("{file}: {e}"))?;
    let lines = text.lines().enumerate().filter(|(_, l)| !l.trim().is_empty());
    let read = |(n, l): (usize, &str)| serde_json::from_str(l).map(|Line { path, q }| (path, q)).map_err(|e| format!("{file}, line {}: {e}", n + 1));
    let asked = lifecycle::ask_all(&mut store()?, &lines.map(read).collect::<Result<Vec<_>, _>>()?)?;
    println!("{} note(s) given questions, {} had some, {} unknown", asked.set, asked.skipped, asked.unknown.len());
    for path in &asked.unknown {
        println!("  {path}");
    }
    Ok(())
}

fn run_asks(args: &[String]) -> Result<(), String> {
    if let Some(file) = flag_value(args, "--from") {
        return ask_from(file);
    }
    let questions: Vec<&str> = args[2..].iter().map(String::as_str).take_while(|a| !a.starts_with("--")).collect();
    let key = lifecycle::ask(&mut store()?, &args[1], flag_value(args, "--project"), &questions)?;
    println!("{} question(s) for {}", questions.len(), upkeep::file_of(&key));
    Ok(())
}

/// What `read` printed before the note is not part of it.
fn without_remarks(mut text: &str) -> &str {
    while let Some((_, rest)) = text.split_once('\n').filter(|(line, _)| [REVISION, CONFLICT].iter().any(|remark| line.starts_with(remark))) {
        text = rest;
    }
    text
}

/// Rewrites a note in an editor, or from standard input. The author says which version he
/// started from, so that what came meanwhile is kept.
fn run_edit(args: &[String]) -> Result<(), String> {
    use std::io::IsTerminal;
    let mut store = store()?;
    let (name, project) = (&args[1], flag_value(args, "--project"));
    let (key, written) = if let Some(revision) = flag_value(args, "--rev") {
        let seen = store.seen_at(revision)?;
        lifecycle::edit(&mut store, name, project, without_remarks(&read_stdin()?), &seen)?
    } else if !std::io::stdin().is_terminal() {
        return Err(format!(
            "an edit on standard input needs the version it starts from: `kept read {name} --rev` gives it, `kept edit {name} --rev <revision>` takes it"
        ));
    } else {
        let (entry, seen) = store.at_revision(store.find(name, project)?.id)?.ok_or_else(|| format!("not found: {name}"))?;
        let file = state_file(&paths::edit_file(event::name_of(&entry.key)));
        let failed = |e: std::io::Error| format!("{}: {e}", file.display());
        paths::own_file(&file, &entry.note.render()).map_err(failed)?;
        let editor = ["VISUAL", "EDITOR"].iter().find_map(|v| std::env::var(v).ok().filter(|e| !e.trim().is_empty())).unwrap_or_else(|| "vi".into());
        // Through the shell: an editor often comes with its options.
        let left = std::process::Command::new("sh").args(["-c", &format!("{editor} \"$1\""), "kept"]).arg(&file).status();
        let outcome = match left {
            Ok(status) if status.success() => {
                std::fs::read_to_string(&file).map_err(failed).and_then(|text| lifecycle::edit(&mut store, name, project, &text, &seen))
            }
            Ok(status) => Err(format!("`{editor}` left with {status}, nothing was written")),
            Err(e) => Err(format!("`{editor}`: {e}")),
        };
        // An hour of writing is not thrown away for a missing field.
        let outcome = outcome.map_err(|e| format!("{e}. Your text is in {}", file.display()))?;
        let _ = std::fs::remove_file(&file);
        outcome
    };
    println!("{}: {}", if written { "edited" } else { "unchanged" }, upkeep::file_of(&key));
    reindex(&mut store, Some(&key));
    Ok(())
}

fn run_delete(args: &[String]) -> Result<(), String> {
    let mut store = store()?;
    let (name, project) = (&args[1], flag_value(args, "--project"));
    if args.iter().any(|a| a == "--erase") {
        let key = store.find_deleted(name, project)?.key;
        let erased = lifecycle::erase(&mut store, name, project);
        // Whatever happened to the copies, the index must not show it any more.
        reindex(&mut store, Some(&key));
        let (key, others) = erased?;
        println!("erased: {}", upkeep::file_of(&key));
        if others > 0 {
            println!("and {others} older note(s) that were deleted and had this name");
        }
        // Nobody can look inside, and somebody may still want what is left of them.
        for file in kept::store::backup::damaged(&root()) {
            println!("{file}, a damaged database that a restore set aside, may still hold the text: delete it once you no longer need it");
        }
    } else {
        let citing = store.citing(store.find(name, project)?.id)?;
        let key = lifecycle::delete(&mut store, name, project)?;
        println!("deleted: {}, `kept history {name}` still shows it", upkeep::file_of(&key));
        if !citing.is_empty() {
            println!("still cited by {}", citing.iter().map(|e| upkeep::file_of(&e.key)).collect::<Vec<_>>().join(", "));
        }
        reindex(&mut store, Some(&key));
    }
    Ok(())
}

fn run_history(args: &[String]) -> Result<(), String> {
    let store = store()?;
    let entry = store.find_deleted(&args[1], flag_value(args, "--project"))?;
    print!("# {}\n\n{}", upkeep::file_of(&entry.key), upkeep::history(&store.history(entry.id)?));
    Ok(())
}

// ----------------------------------------------------------------------------- learning

/// Records an explicit pair.
fn learn_pair(query: &str, name: &str, project: Option<&str>) -> Result<String, String> {
    let query = query.trim();
    if query.is_empty() {
        return Err("missing query".into());
    }
    lifecycle::refuse_secrets(query)?;
    let mut store = store()?;
    let Entry { id, key, .. } = store.find(name, project)?;
    let learned = |p: &kept::feedback::Pair| p.query == query && p.path == key && p.source == "explicit" && p.last_day == now_secs() / 86_400;
    if store.feedback()?.iter().any(learned) {
        return Ok("already learned today".into());
    }
    store.append(&[(id, event::Kind::Learn { query: query.to_string() })], None)?;
    Ok(format!("learned: \"{query}\" -> {}", upkeep::file_of(&key)))
}

fn run_learn(args: &[String]) -> Result<(), String> {
    let today = now_secs() / 86_400;
    if args.iter().any(|a| a == "--show") {
        let mut pairs = store()?.feedback()?;
        pairs.sort_by_key(|p| std::cmp::Reverse(p.last_day));
        println!("{} learned pair(s)", pairs.len());
        for p in pairs {
            println!(
                "  {:<8} x{:<2} weight {:.2}  \"{}\" -> {}",
                p.source,
                p.count,
                kept::feedback::decay(p.last_day, today),
                p.query,
                upkeep::file_of(&p.path)
            );
        }
        return Ok(());
    }
    if let Some(q) = flag_value(args, "--forget") {
        let n = store()?.forget(q.trim())?;
        println!("{n} pair(s) forgotten");
        return Ok(());
    }
    if args.len() >= 3 {
        println!("{}", learn_pair(&args[1], &args[2], flag_value(args, "--project"))?);
        return Ok(());
    }
    let n = store()?.learn_from_reads()?;
    println!("{n} pair(s) learned from what was read, {} in total", store()?.feedback()?.len());
    Ok(())
}

// ----------------------------------------------------------------------------- maintenance

fn run_regen(project: Option<&str>) -> Result<(), String> {
    let mut over = 0;
    for (p, size) in kept::hot::refresh(&mut store()?, &root(), project)? {
        if size == 0 {
            return Err(format!("no note in {p}"));
        }
        let state = if size <= kept::hot::BOUND { "OK  " } else { "OVER" };
        println!("{state}\t{p}\t{size} bytes");
        over += usize::from(size > kept::hot::BOUND);
    }
    if over > 0 {
        return Err(format!("{over} index(es) above the bound despite compaction"));
    }
    Ok(())
}

fn run_import(from: Option<PathBuf>) -> Result<(), String> {
    let root = root();
    // One of the version before reads the files that are about to move.
    stop();
    // The size of the chunks follows the model, the usual one when there is none yet.
    let sizes = Embedder::load(&model_dir()).map_or_else(|_| budget_for(kept::models::KNOWN[0].window).into(), |e| e.sizes());
    let report = kept::transfer::import(&root, from.as_deref().unwrap_or(&root), sizes)?;
    println!("{} note(s) added, {} already there, {} different", report.added, report.identical, report.different.len());
    println!("{} passage(s) with their questions, {} confirmation(s)", report.questions, report.learned);
    if !report.aside.is_empty() {
        println!("left aside, since it makes no sense: {}", report.aside.join(", "));
    }
    reindex(&mut store()?, None);
    if from.is_none() {
        println!("the files are in {}", root.join(paths::ORIGINALS).display());
    }
    if !report.different.is_empty() {
        println!("different, left as they are in the database and in the folder:\n  {}", report.different.join("\n  "));
    }
    for (file, now) in &report.moved {
        println!("{file} is left where it is: this name was the one of a note that is now {now}. Give the file another name to have it taken in");
    }
    Ok(())
}

/// Lists the copies of the database, or puts one back.
fn run_restore(when: Option<&str>) -> Result<(), String> {
    use kept::store::backup;
    let root = root();
    let Some(when) = when else {
        for when in backup::copies(&root)? {
            match backup::sound(&root, &when) {
                Ok(copy) => println!("{when}  {} note(s)", copy.notes),
                Err(e) => println!("{when}  {e}"),
            }
        }
        return Ok(());
    };
    let before = store().and_then(|store| store.all()).map(|notes| kept::hot::projects(&notes)).unwrap_or_default();
    let restored = backup::restore(&root, when)?;
    println!("restored: the memory of {when}, {} note(s)", restored.notes);
    if let Some(saved) = restored.saved {
        println!("what it replaced is the copy {saved}: `kept restore {saved}` takes it back");
    }
    if let Some(aside) = restored.aside {
        println!("what was there is damaged, and was set aside as it is: {aside}");
    }
    // It has the notes of before in memory.
    stop();
    let mut store = store()?;
    reindex(&mut store, None);
    // The projects that are gone have an index too.
    let now = kept::hot::projects(&store.all()?);
    for project in before.iter().filter(|p| !now.contains(p)) {
        reindex(&mut store, Some(&format!("{project}/")));
    }
    Ok(())
}

fn run_export(dir: &Path) -> Result<(), String> {
    println!("{} note(s) written under {}", kept::transfer::export(&store()?, dir)?, dir.display());
    Ok(())
}

fn run_list() -> Result<(), String> {
    let notes = store()?.all()?;
    let mut current_family = "";
    for ((family, project), count) in upkeep::projects(&notes) {
        if family != current_family {
            println!("{family}");
            current_family = family;
        }
        println!("  {family}/{project}\t{count} note(s)");
    }
    Ok(())
}

fn run_secrets(dir: Option<PathBuf>) -> Result<(), String> {
    let hits = match dir {
        Some(dir) => kept::secrets::scan_dir(&dir),
        None => kept::secrets::scan_notes(&store()?.all()?),
    };
    for h in &hits {
        println!("  {}:{}  {}", h.path, h.line, h.kind);
    }
    if hits.is_empty() {
        Ok(())
    } else {
        Err(format!("{} probable secret(s), see above", hits.len()))
    }
}

fn run_check() -> Result<(), String> {
    let store = store()?;
    let notes = store.all()?;
    let mut findings = kept::check::check_notes(&notes, &upkeep::stray_files(&root()));
    let last_copy = kept::store::backup::copies(&root())?.pop();
    findings.extend(upkeep::late_copy(last_copy.as_deref(), store.last_change()?).map(|late| kept::check::Finding::new("kept.db", late)));
    for p in kept::hot::projects(&notes) {
        let size = kept::hot::render(&notes, &p).len();
        if size > kept::hot::BOUND {
            findings.push(kept::check::Finding::new(
                &format!("{p}/MEMORY.md"),
                format!("index at {size} bytes, above the {} byte bound despite compaction", kept::hot::BOUND),
            ));
        }
    }

    // Truncation needs the model, so it is optional: `check` stays useful on a
    // machine without one.
    let mut truncated = Vec::new();
    if let Ok(embedder) = Embedder::load(&model_dir()) {
        let budget = budget_for(embedder.window());
        for e in &notes {
            let (path, note) = (upkeep::file_of(&e.key), &e.note);
            let name = note.field("name").unwrap_or_default();
            let description = note.field("description").unwrap_or_default();
            let cut =
                split(note.body(), budget).iter().filter(|c| embedder.would_truncate(&embedder.document_text(&c.with_context(name, description)))).count();
            if cut > 0 {
                truncated.push(format!("{path} ({cut} paragraph(s))"));
            }
        }
    }

    for f in &findings {
        println!("{}\t{}", f.path, f.message);
    }
    if !truncated.is_empty() {
        println!("\n{} of {} notes have a paragraph longer than the model window, cut at encoding:", truncated.len(), notes.len());
        for p in truncated.iter().take(10) {
            println!("  {p}");
        }
        if truncated.len() > 10 {
            println!("  ... and {} more", truncated.len() - 10);
        }
    }
    // Near-duplicates, from the vectors at hand.
    match duplicates() {
        Err(e) => println!("\nDuplicates: not checked, {e}"),
        Ok((threshold, compared, pairs)) => {
            println!("\nDuplicates: {compared} chunks of active notes compared, {} pair(s) above {threshold:.2}.", pairs.len());
            for (score, a, b) in pairs.iter().take(30) {
                println!("  {score:.3}  {a}  <->  {b}");
            }
            if pairs.len() > 30 {
                println!("  ... and {} more", pairs.len() - 30);
            }
        }
    }
    println!("\n{} note(s) checked, {} problem(s).", notes.len(), findings.len());
    if findings.is_empty() {
        Ok(())
    } else {
        Err(format!("{} problem(s), see above", findings.len()))
    }
}

/// A markdown list of what deserves a review, without the model and without a
/// decision: stale project notes, long notes, near-duplicates, undated notes,
/// hot indexes that mask notes.
fn run_curation() -> Result<(), String> {
    let notes = store()?.all()?;
    let today = today();
    let upkeep::Review { stale, long, undated, unasked } = upkeep::review(&notes, &today);

    println!("# Curation, {today}\n");
    println!("This report lists candidates, it decides nothing. Tick what was handled.\n");
    println!("## Active project notes not verified for more than sixty days ({})\n", stale.len());
    println!("Re-verify (`kept verify`) or replace (`kept supersede`).\n");
    for (age, rel) in &stale {
        println!("- [ ] `{rel}` ({age} days)");
    }
    println!("\n## Notes longer than two thousand tokens ({})\n", long.len());
    println!("A journal that took the place of a note: split into facts, or archive.\n");
    for (tokens, rel) in &long {
        println!("- [ ] `{rel}` (~{tokens} tokens)");
    }
    println!("\n## Active notes without a verification date ({})\n", undated.len());
    for rel in &undated {
        println!("- [ ] `{rel}`");
    }
    println!("\n## Active notes without the questions they answer ({})\n", unasked.len());
    println!("Two questions somebody who forgot the note would ask, in plain words, one in English and one in your other language, make it easier to find: `kept asks <name> \"<question>\" \"<question>\"`.\n");
    for rel in unasked.iter().take(10) {
        println!("- [ ] `{rel}`");
    }
    if let Ok((threshold, _, pairs)) = duplicates() {
        println!("\n## Pairs of active notes above {threshold:.2} cosine ({})\n", pairs.len());
        println!("Merge, or cross-reference if they are two angles of one topic.\n");
        for (s, a, b) in pairs.iter().take(30) {
            println!("- [ ] {s:.3} `{a}` and `{b}`");
        }
    }
    let mut masked_total = 0usize;
    let mut masked_lines = Vec::new();
    for p in kept::hot::projects(&notes) {
        let text = kept::hot::render(&notes, &p);
        if let Some(line) = text.lines().find(|l| l.contains("left out of the hot index")) {
            let n: usize = line.trim_start_matches("- ").split(' ').next().and_then(|v| v.parse().ok()).unwrap_or(0);
            masked_total += n;
            masked_lines.push(format!("- `{p}`: {n} notes left out of the hot index"));
        }
    }
    println!("\n## Hot indexes that leave notes out ({masked_total} in total)\n");
    for l in &masked_lines {
        println!("{l}");
    }
    Ok(())
}

/// What changed in the memory, per project, read from the events.
fn run_since(days: &str) -> Result<(), String> {
    let store = store()?;
    let days: u32 = days.parse().map_err(|_| "expected a number of days".to_string())?;
    let by_project = upkeep::written(&store.changes_since(now_secs().saturating_sub(u64::from(days) * 86_400))?);
    if by_project.is_empty() {
        println!("nothing changed in the last {days} day(s)");
    }
    for (project, lines) in &by_project {
        println!("{project}");
        for l in lines {
            println!("  {l}");
        }
    }
    Ok(())
}

/// Provenance of a note: frontmatter, events, citing notes.
fn run_why(name: &str, project: Option<&str>) -> Result<(), String> {
    let store = store()?;
    let entry = store.find(name, project)?;
    println!("{}", upkeep::file_of(&entry.key));
    for k in ["name", "type", "status", "verified", "depends_on", "superseded_by", "source"] {
        if let Some(v) = entry.note.field(k) {
            println!("  {k:<14} {v}");
        }
    }
    let notes = store.all()?;
    let projects = kept::hot::projects(&notes);
    if let Some((project, why)) = here().project(&store.folders()?, &projects.iter().map(String::as_str).collect::<Vec<_>>()) {
        let why = match why {
            Opened::Written => "a note of it was the last one written from this folder",
            Opened::SameName => "it has the name of this folder",
            Opened::SameRemote => "it has the name of the remote of this folder",
        };
        println!("\nopen project: {project}, {why}. Its notes come a little higher here, then those of its family");
    }
    let history = upkeep::provenance(&store.changes_of(entry.id)?);
    println!("\nhistory ({} event(s))", history.len());
    for l in history.iter().take(12) {
        println!("  {l}");
    }
    let citing = store.citing(entry.id)?;
    println!("\ncited by {} note(s)", citing.len());
    for c in citing {
        println!("  {}", upkeep::file_of(&c.key));
    }
    Ok(())
}

// ----------------------------------------------------------------------------- integrations

/// What a conversation was already told: giving the same passage again would cost its tokens
/// and say nothing new.
struct Shown {
    file: Option<PathBuf>,
    keys: std::collections::HashSet<String>,
}

impl Shown {
    fn of(session: &str) -> Self {
        // The name comes from outside: only what a session id is made of.
        let safe = !session.is_empty() && session.len() <= 64 && session.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
        let file = safe.then(|| state_file("sessions").join(session));
        let told = file.as_ref().and_then(|f| std::fs::read(f).ok()).unwrap_or_default();
        let keys = String::from_utf8_lossy(&told).lines().map(str::to_string).collect();
        Shown { file, keys }
    }

    fn key(p: &Passage) -> String {
        format!("{}#{}", p.path, p.ordinal)
    }

    /// A note that was named, without a passage.
    fn mention(p: &Passage) -> String {
        format!("{}?", p.path)
    }

    fn has(&self, p: &Passage) -> bool {
        self.keys.contains(&Self::key(p))
    }

    /// Whether the note was named, or given in part.
    fn knows(&self, p: &Passage) -> bool {
        let of = format!("{}#", p.path);
        self.keys.contains(&Self::mention(p)) || self.keys.iter().any(|key| key.starts_with(&of))
    }

    fn forget(&self) {
        if let Some(f) = &self.file {
            let _ = std::fs::remove_file(f);
        }
    }

    fn add(&mut self, keys: impl IntoIterator<Item = String>) {
        let Some(file) = &self.file else { return };
        let Some(dir) = file.parent() else { return };
        if self.keys.is_empty() {
            let _ = paths::own_dir(dir);
            // A new conversation sweeps those nobody wrote to for two days.
            for old in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                let age = old.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
                if age.is_some_and(|a| a.as_secs() > 2 * 86_400) {
                    let _ = std::fs::remove_file(old.path());
                }
            }
        }
        self.keys.extend(keys);
        let mut lines: Vec<&str> = self.keys.iter().map(String::as_str).collect();
        lines.sort_unstable();
        let _ = std::fs::write(file, lines.join("\n") + "\n");
    }
}

/// What is put in front of an agent without having been asked for, in its frame. A note may
/// hold the words that open or close it, on purpose or not: what follows them would no longer
/// be read as a passage of the memory. They lose the sign that makes a tag of them.
fn framed(context: &str) -> String {
    static TAG: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r"(?i)<([\s/\p{Cf}]*working-memory)").expect("a fixed expression"));
    format!("<working-memory>\n{}</working-memory>\n", TAG.replace_all(context, "\u{2039}$1"))
}

/// The prompt hook of an agent (`UserPromptSubmit` in Claude Code and Codex, `BeforeAgent`
/// in Gemini CLI): reads the hook JSON on stdin, prints the passages close to the prompt as
/// context, or the names of notes that may be related. Silent when there is nothing to
/// say, see `kept::silence`. `KEPT_HOOK_CHARS` (700) bounds each passage, `KEPT_HOOK_LEN`
/// (30) ignores shorter prompts.
fn run_hook(tools: bool) -> Result<(), String> {
    // A questions command that is itself an agent would ask us about its own prompts.
    if std::env::var_os("KEPT_NO_HOOK").is_some() {
        return Ok(());
    }
    use std::io::Read;
    let mut input = String::new();
    let _ = std::io::stdin().read_to_string(&mut input);
    let value: serde_json::Value = serde_json::from_str(&input).unwrap_or(serde_json::Value::Null);
    // Gemini CLI reads JSON only, and what it is given lasts for that turn alone: a passage
    // shown before is gone, so nothing is remembered.
    let gemini = value["hook_event_name"] == "BeforeAgent";
    let say = |context: String| match (gemini, framed(&context)) {
        (true, context) => println!("{}", serde_json::json!({"hookSpecificOutput": {"hookEventName": "BeforeAgent", "additionalContext": context}})),
        (false, context) => print!("{context}"),
    };
    let mut shown = Shown::of(value["session_id"].as_str().filter(|_| !gemini).unwrap_or(""));
    if value["hook_event_name"] == "SessionStart" {
        // The conversation was compacted or cleared: what it was shown is gone.
        shown.forget();
        return Ok(());
    }
    let prompt = value["prompt"].as_str().unwrap_or("").trim();
    let min_len: usize = std::env::var("KEPT_HOOK_LEN").ok().and_then(|v| v.parse().ok()).unwrap_or(30);
    // A background task that ends is a prompt for the tool, not a question.
    if prompt.chars().count() < min_len || prompt.starts_with(['/', '!']) || prompt.starts_with("<task-notification") {
        return Ok(());
    }
    let max_chars: usize = std::env::var("KEPT_HOOK_CHARS").ok().and_then(|v| v.parse().ok()).unwrap_or(700);
    // A long prompt is summarised by its first lines: the model reads 512 tokens.
    let query: String = prompt.lines().take(12).collect::<Vec<_>>().join(" ").chars().take(1200).collect();
    if let Some(what) = kept::install::missing(&model_dir()) {
        // Said once a day: a memory that went silent after an update would look empty.
        let said = state_file("init-asked");
        if !std::fs::metadata(&said).and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|d| d.as_secs() < 86_400)) {
            let _ = std::fs::write(&said, "");
            say(format!("The memory cannot be searched: {what} is missing. Tell the user to run `kept init` once in a terminal.\n"));
        }
        return Ok(());
    }
    if !kept::store::Store::path(&root()).exists() {
        // Said once in a conversation, for the same reason.
        const TOLD: &str = "no database";
        let mut told = Shown::of(value["session_id"].as_str().unwrap_or(""));
        if let (Err(why), false) = (store(), told.keys.contains(TOLD)) {
            say(format!("The memory cannot be searched: {why}. Tell the user to do it once in a terminal.\n"));
            told.add([TOLD.to_string()]);
        }
        return Ok(());
    }
    // Only what the agent says of it: a hook may be run from anywhere.
    let from = place_of(value["cwd"].as_str().map(PathBuf::from));
    let Some(json) = hook_answer(&query, 5, max_chars, &from) else { return Ok(()) };
    let mut passages: Vec<Passage> = serde_json::from_str(&json).unwrap_or_default();
    // With the plugin the agent has the tools: naming the command would send it to the
    // terminal, where every call asks for a permission.
    let how = if tools { "with the memory `read` tool" } else { "with `kept read <name>`" };
    // One passage, of the closest note that answers and was not given yet, then the names of
    // others: what was decided is most often in the description, for a tenth of the words.
    let given = passages.iter().position(|p| p.level == Level::Answers && !shown.has(p)).map(|at| passages.remove(at));
    passages.retain(|p| p.level != Level::Nothing && !shown.knows(p));
    passages.truncate(if given.is_some() { 2 } else { 3 });
    let mut context = match &given {
        Some(p) => {
            let of = format!("From the user's memory, picked for this message. Before relying on a passage, read its whole note {how}.\n\n");
            of + &with_its_title(p, "")
        }
        None if passages.is_empty() => return Ok(()),
        None => String::new(),
    };
    if !passages.is_empty() {
        context += &format!("Notes of the user's memory that may be related, read one {how} if it is:\n");
        passages.iter().for_each(|p| context += &format!("- {}\n", titled(p)));
    }
    say(context);
    shown.add(given.iter().map(Shown::key).chain(passages.iter().map(Shown::mention)));
    Ok(())
}

/// MCP server over stdio: one JSON-RPC message per line. Tools reuse the CLI code.
fn run_mcp() -> Result<(), String> {
    use std::io::{BufRead, Write};
    let stdin = std::io::stdin();
    let mut out = std::io::stdout().lock();
    let mut reply = |v: serde_json::Value| {
        let _ = writeln!(out, "{v}");
        let _ = out.flush();
    };
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let Ok(msg) = serde_json::from_str::<serde_json::Value>(&line) else { continue };
        let id = msg.get("id").cloned();
        let method = msg["method"].as_str().unwrap_or("");
        let Some(id) = id else { continue }; // a notification needs no reply
        let result = match method {
            // The messages used here are the same in every version of the protocol so far.
            "initialize" => Ok(serde_json::json!({
                "protocolVersion": msg["params"]["protocolVersion"].as_str().unwrap_or("2024-11-05"),
                "capabilities": {"tools": {}},
                "instructions": INSTRUCTIONS,
                "serverInfo": {"name": "kept", "version": env!("CARGO_PKG_VERSION")}
            })),
            "ping" => Ok(serde_json::json!({})),
            "tools/list" => Ok(serde_json::json!({"tools": mcp_tools()})),
            "tools/call" => {
                let name = msg["params"]["name"].as_str().unwrap_or("");
                let args = msg["params"]["arguments"].clone();
                Ok(match mcp_call(name, &args) {
                    Ok(text) => serde_json::json!({"content": [{"type": "text", "text": text}]}),
                    Err(e) => serde_json::json!({"content": [{"type": "text", "text": e}], "isError": true}),
                })
            }
            other => Err(format!("method not found: {other}")),
        };
        match result {
            Ok(r) => reply(serde_json::json!({"jsonrpc": "2.0", "id": id, "result": r})),
            Err(e) => reply(serde_json::json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": e}})),
        }
    }
    Ok(())
}

/// What a client knows of the memory before any call: when it is worth a look, and how to
/// read little. It is in every session, so every word counts.
const INSTRUCTIONS: &str = "The user's own memory: durable facts, decisions and pitfalls from past work, across projects. \
Look here before rediscovering something the user may already have settled: `answer` for a question, `search` to see which notes exist, `read` for the whole note before relying on it. \
One call is usually enough: when it says that nothing answers, stop looking. Skip it for general knowledge and for what the open files show. \
Keep what will still be true next month with `write` or `append`, one fact per note, never a secret.";

fn mcp_tools() -> serde_json::Value {
    use serde_json::json;
    let s = |d: &str| json!({"type": "string", "description": d});
    let project = s("family/project, only when two notes share the name");
    let other = s("The same question in the other language of the user's notes (English if it is in French, French if in English…), or in other words.");
    let object = |properties: serde_json::Value, required: &[&str]| json!({"type": "object", "properties": properties, "required": required});
    let reads = json!({"readOnlyHint": true, "openWorldHint": false});
    let writes = json!({"readOnlyHint": false, "destructiveHint": false, "openWorldHint": false});
    json!([
        // The two that nearly every use needs are there from the start, the others are
        // found when they are needed.
        {"name": "answer", "description": "Passages of the user's memory that answer a question about past work: decisions, conventions, pitfalls, how something is set up. Any language, by meaning. Says when nothing answers.",
         "annotations": reads, "_meta": {"anthropic/alwaysLoad": true},
         "inputSchema": object(json!({"question": s("The question, in full"), "other": other.clone(), "n": {"type": "integer", "description": "Passages, default 3"}}), &["question"])},
        {"name": "search", "description": "Notes of the user's memory on a subject: up to five, with path, description and the passage that matched. To see what exists; `answer` gives the fact itself.",
         "annotations": reads,
         "inputSchema": object(json!({"query": s("Subject or question"), "other": other, "archives": {"type": "boolean", "description": "Include replaced notes"}}), &["query"])},
        {"name": "read", "description": "A note of the memory by name. A long one comes in parts, with the headings of the others.",
         "annotations": reads, "_meta": {"anthropic/alwaysLoad": true},
         "inputSchema": object(json!({"name": s("Note name"), "part": {"type": "integer", "description": "Part, default 1"}, "project": project}), &["name"])},
        {"name": "write", "description": "Keep a new durable fact in the memory. Refuses secrets, and a note that says what an active one already says.",
         "annotations": writes,
         "inputSchema": object(json!({"project": s("family/project"), "name": s("kebab-case name"), "type": {"type": "string", "enum": ["user", "feedback", "project", "reference"]}, "description": s("One line: what it says, not what it is about"), "body": s("Markdown, one idea per paragraph"), "depends_on": s("Pinned tool version, e.g. `tool 1.2`"), "source": s("Ticket or merge request"), "asks": {"type": "array", "items": {"type": "string"}, "description": "Two questions somebody who forgot this note would ask about its subject, one in English and one in the user's other language, in plain everyday words, without its title or jargon. They make it findable later."}, "force": {"type": "boolean", "description": "Write even if a close note exists"}}), &["project", "name", "type", "description", "body"])},
        {"name": "append", "description": "Complete a note of the memory with a paragraph, and mark it verified today.",
         "annotations": writes,
         "inputSchema": object(json!({"name": s("Note name"), "text": s("Paragraph"), "project": project}), &["name", "text"])},
        {"name": "link", "description": "Cross-reference two notes of the memory, both ways.",
         "annotations": writes,
         "inputSchema": object(json!({"a": s("Note name"), "b": s("Note name"), "project": project}), &["a", "b"])},
        {"name": "learn", "description": "Tell the memory that a note was the right answer to a question, so that it comes first next time.",
         "annotations": writes,
         "inputSchema": object(json!({"query": s("The question"), "name": s("Note name"), "project": project}), &["query", "name"])}
    ])
}

/// A question and its other wording, as the engine takes them.
fn wordings(question: &str, other: Option<&str>) -> String {
    let clean = |s: &str| s.replace(OTHER, " ");
    other.map_or_else(|| clean(question), |o| format!("{}{OTHER}{}", clean(question), clean(o)))
}

fn mcp_call(name: &str, a: &serde_json::Value) -> Result<String, String> {
    let str_arg = |k: &str| a[k].as_str().map(str::trim).filter(|s| !s.is_empty());
    let need = |k: &str| str_arg(k).ok_or_else(|| format!("missing argument `{k}`"));
    match name {
        "search" => search_text(&wordings(need("query")?, str_arg("other")), a["archives"].as_bool().unwrap_or(false)),
        "answer" => answer_text(&wordings(need("question")?, str_arg("other")), a["n"].as_u64().unwrap_or(3) as usize, 1800, false),
        "read" => read_part(need("name")?, str_arg("project"), a["part"].as_u64().unwrap_or(1) as usize),
        "write" => {
            let asks: Vec<&str> = a["asks"].as_array().into_iter().flatten().filter_map(serde_json::Value::as_str).collect();
            let asks = asks.join(" | ");
            let note = NewNote {
                project: need("project")?,
                name: need("name")?,
                kind: need("type")?,
                description: need("description")?,
                asks: Some(asks.as_str()).filter(|q| !q.is_empty()),
                depends_on: str_arg("depends_on"),
                source: str_arg("source"),
                body: need("body")?,
            };
            write_note(&note, a["force"].as_bool().unwrap_or(false)).map(|rel| format!("written: {rel}"))
        }
        "append" => append_note(need("name")?, str_arg("project"), need("text")?).map(|rel| format!("completed: {rel}")),
        "link" => link_notes(need("a")?, need("b")?, str_arg("project")),
        "learn" => learn_pair(need("query")?, need("name")?, str_arg("project")),
        other => Err(format!("unknown tool: {other}")),
    }
}

/// Reads a JSON file as an object, or an empty object when absent.
fn read_json_object(path: &Path) -> Result<serde_json::Map<String, serde_json::Value>, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => serde_json::from_str::<serde_json::Value>(&text)
            .map_err(|e| format!("{}: {e}", path.display()))?
            .as_object()
            .cloned()
            .ok_or_else(|| format!("{} is not a JSON object", path.display())),
        Err(_) => Ok(serde_json::Map::new()),
    }
}

fn write_json_object(path: &Path, obj: &serde_json::Map<String, serde_json::Value>) -> Result<(), String> {
    install(path, &(serde_json::to_string_pretty(obj).map_err(|e| e.to_string())? + "\n"))
}

/// Writes a file, keeping a copy of the one it changes. Nothing to do the second time.
fn install(path: &Path, text: &str) -> Result<(), String> {
    if let Ok(old) = std::fs::read(path) {
        if old == text.as_bytes() {
            return Ok(());
        }
        let mut backup = path.as_os_str().to_owned();
        backup.push(format!(".bak.{}", now_secs()));
        std::fs::copy(path, backup).map_err(|e| format!("backup: {e}"))?;
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    std::fs::write(path, text).map_err(|e| format!("{}: {e}", path.display()))
}

/// The skill of the Claude Code plugin, where Codex, Gemini CLI, Cursor and opencode all
/// look for one. Its name is that of its directory, and Claude's names for the tools go.
fn install_skill(home: &Path, tool: &str) -> Result<(), String> {
    let path = home.join(".agents/skills/kept-memory/SKILL.md");
    let skill: String =
        include_str!("../plugins/kept/skills/memory/SKILL.md").split_inclusive('\n').filter(|line| !line.starts_with("allowed-tools:")).collect();
    install(&path, &skill.replacen("name: memory", "name: kept-memory", 1))?;
    println!("{tool}: skill in {}", path.display());
    Ok(())
}

/// Leaves what finds this program from an agent with a shorter `PATH`, as the plugin of
/// Claude Code does, and says what a hook runs.
fn install_finder(home: &Path, exe: &str) -> Result<String, String> {
    let script = home.join(".kept/kept.sh");
    install(&script, include_str!("../plugins/kept/kept.sh"))?;
    if !link_program(home, exe) {
        return Err(format!("{}: the link to the program could not be made", home.join(".kept/bin").display()));
    }
    Ok(format!("sh \"{}\" hook --tools", script.display()))
}

/// Adds a group of hooks to an event of a settings file, unless one of ours is there.
fn add_hook(settings: &mut serde_json::Map<String, serde_json::Value>, event: &str, group: serde_json::Value) -> Result<bool, String> {
    let hooks = settings.entry("hooks").or_insert_with(|| serde_json::json!({}));
    let list = hooks.as_object_mut().ok_or("`hooks` is not an object")?.entry(event).or_insert_with(|| serde_json::json!([]));
    let text = list.to_string();
    if text.contains("kept") && text.contains(" hook") {
        return Ok(false);
    }
    list.as_array_mut().ok_or_else(|| format!("`{event}` is not an array"))?.push(group);
    Ok(true)
}

/// A tool that can host kept: how to detect it and how to wire it.
struct Tool {
    id: &'static str,
    name: &'static str,
    /// Binary in PATH, or configuration directory under HOME.
    binary: &'static str,
    dir: &'static str,
}

const TOOLS: [Tool; 7] = [
    Tool { id: "claude-code", name: "Claude Code", binary: "claude", dir: ".claude" },
    Tool { id: "codex", name: "Codex CLI", binary: "codex", dir: ".codex" },
    Tool { id: "opencode", name: "opencode", binary: "opencode", dir: ".config/opencode" },
    Tool { id: "gemini", name: "Gemini CLI", binary: "gemini", dir: ".gemini" },
    Tool { id: "cursor", name: "Cursor", binary: "cursor", dir: ".cursor" },
    Tool { id: "windsurf", name: "Windsurf", binary: "windsurf", dir: ".codeium/windsurf" },
    Tool { id: "kandev", name: "Kandev", binary: "kandev", dir: ".kandev" },
];

impl Tool {
    fn detected(&self) -> bool {
        in_path(self.binary) || paths::home().join(self.dir).is_dir()
    }
}

fn detected_tools() -> Vec<&'static Tool> {
    TOOLS.iter().filter(|t| t.detected()).collect()
}

/// Adds `kept` to a `mcpServers` map in a JSON file, creating the file if needed.
fn add_mcp_server_json(path: &Path, key: &str, exe: &str) -> Result<(), String> {
    let mut config = read_json_object(path)?;
    let servers = config.entry(key).or_insert_with(|| serde_json::json!({}));
    servers
        .as_object_mut()
        .ok_or_else(|| format!("`{key}` is not an object in {}", path.display()))?
        .insert("kept".into(), serde_json::json!({"command": exe, "args": ["mcp"]}));
    write_json_object(path, &config)
}

/// Leaves a link to this program where the plugin looks last, for a machine where it is
/// neither on the `PATH` nor in a usual place. Without one of them the plugin is mute.
fn link_program(home: &Path, exe: &str) -> bool {
    let dir = home.join(".kept/bin");
    let link = dir.join("kept");
    // Its own link must not become a link to itself.
    if Path::new(exe) == link {
        return true;
    }
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::remove_file(&link);
    std::os::unix::fs::symlink(exe, &link).is_ok()
}

/// Takes out of Claude Code's settings the hook that `kept setup` once wrote there, and
/// nothing else. Whether there was one.
fn remove_hook(settings: &mut serde_json::Map<String, serde_json::Value>) -> bool {
    let ours = |hook: &serde_json::Value| {
        let command = hook["command"].as_str().unwrap_or_default();
        command.strip_suffix(" hook").is_some_and(|exe| exe.trim_matches('"').rsplit('/').next() == Some("kept"))
    };
    let Some(groups) = settings.get_mut("hooks").and_then(|h| h.get_mut("UserPromptSubmit")).and_then(|l| l.as_array_mut()) else { return false };
    let mut removed = false;
    groups.retain_mut(|group| {
        let Some(hooks) = group.get_mut("hooks").and_then(|h| h.as_array_mut()) else { return true };
        let before = hooks.len();
        hooks.retain(|hook| !ours(hook));
        removed |= hooks.len() < before;
        before == 0 || !hooks.is_empty()
    });
    removed
}

/// Wires the MCP server into a tool's configuration, with the hook and the skill where the
/// tool takes them. Idempotent.
fn run_setup(tool: &str) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?.to_string_lossy().into_owned();
    let home = paths::home();
    match tool {
        "all" => {
            let found = detected_tools();
            if found.is_empty() {
                println!("no supported tool detected on this machine");
            }
            for t in found {
                run_setup(t.id)?;
            }
            Ok(())
        }
        "claude-code" => {
            let path = home.join(".claude/settings.json");
            let claude = |args: &[&str]| std::process::Command::new("claude").args(args).output().is_ok_and(|o| o.status.success());
            // Already known is a failure of the first one, and the second says the rest.
            claude(&["plugin", "marketplace", "add", "codexofc/kept"]);
            if claude(&["plugin", "install", "kept@kept", "--scope", "user"]) && link_program(&home, &exe) {
                println!("Claude Code: plugin installed, with its tools, its hook and its skill");
                // Read after the installation, which writes to the same file. What an older
                // version wired by hand would give every message its passages twice.
                let mut settings = read_json_object(&path)?;
                if remove_hook(&mut settings) {
                    write_json_object(&path, &settings)?;
                    println!("Claude Code: the hook of the older version is removed from {}", path.display());
                }
                let older = std::process::Command::new("claude").args(["mcp", "get", "kept"]).output().ok().filter(|o| o.status.success());
                if older.as_ref().is_some_and(|o| String::from_utf8_lossy(&o.stdout).contains("KEPT_")) {
                    println!("Claude Code: the MCP server `kept` registered by hand has settings of its own, it stays. Give them to `kept config set`, then: claude mcp remove --scope user kept");
                } else if older.is_some() && claude(&["mcp", "remove", "--scope", "user", "kept"]) {
                    println!("Claude Code: the MCP server of the older version is removed");
                }
                println!("Claude Code: to let it read your notes without asking each time, allow `mcp__plugin_kept_memory` in /permissions");
                return Ok(());
            }
            println!("Claude Code: the plugin could not be installed, the hook and the server are wired by hand");
            let mut settings = read_json_object(&path)?;
            let hook = serde_json::json!({"hooks": [{"type": "command", "command": format!("{exe} hook"), "timeout": 15}]});
            if add_hook(&mut settings, "UserPromptSubmit", hook)? {
                write_json_object(&path, &settings)?;
                println!("Claude Code: hook added to {}", path.display());
            } else {
                println!("Claude Code: hook already present in {}", path.display());
            }
            let registered = std::process::Command::new("claude").args(["mcp", "get", "kept"]).output().is_ok_and(|o| o.status.success());
            if registered {
                println!("Claude Code: MCP server already registered");
            } else {
                match std::process::Command::new("claude").args(["mcp", "add", "--scope", "user", "kept", "--", &exe, "mcp"]).output() {
                    Ok(o) if o.status.success() => println!("Claude Code: MCP server registered"),
                    _ => println!("Claude Code: register the MCP server yourself:\n  claude mcp add --scope user kept -- {exe} mcp"),
                }
            }
            Ok(())
        }
        "codex" => {
            let path = home.join(".codex/config.toml");
            let existing = std::fs::read_to_string(&path).unwrap_or_default();
            if existing.contains("[mcp_servers.kept]") {
                println!("Codex CLI: MCP server already present in {}", path.display());
            } else {
                let gap = if existing.is_empty() || existing.ends_with('\n') { "\n" } else { "\n\n" };
                install(&path, &format!("{existing}{gap}[mcp_servers.kept]\ncommand = \"{exe}\"\nargs = [\"mcp\"]\n"))?;
                println!("Codex CLI: MCP server added to {}", path.display());
            }
            let path = home.join(".codex/hooks.json");
            let hooks = serde_json::json!([{"type": "command", "command": install_finder(&home, &exe)?, "timeout": 10}]);
            let mut settings = read_json_object(&path)?;
            let prompt = add_hook(&mut settings, "UserPromptSubmit", serde_json::json!({"hooks": hooks}))?;
            let compact = add_hook(&mut settings, "SessionStart", serde_json::json!({"matcher": "compact|clear", "hooks": hooks}))?;
            if prompt || compact {
                write_json_object(&path, &settings)?;
                println!("Codex CLI: hook added to {}. Codex runs it once you have trusted it: /hooks", path.display());
            }
            install_skill(&home, "Codex CLI")
        }
        "opencode" => {
            let config_home = std::env::var_os("XDG_CONFIG_HOME").filter(|d| !d.is_empty()).map_or_else(|| home.join(".config"), PathBuf::from);
            let dir = config_home.join("opencode");
            let path = dir.join("opencode.json");
            let mut config = read_json_object(&path)?;
            let mcp = config.entry("mcp").or_insert_with(|| serde_json::json!({}));
            // opencode 2 keeps its servers one level down, and still reads the older form.
            let nested = mcp["servers"].is_object();
            let servers = if nested { &mut mcp["servers"] } else { mcp };
            let servers = servers.as_object_mut().ok_or("`mcp` is not an object")?;
            // What the user added to the entry stays.
            let entry = servers.entry("kept").or_insert_with(|| if nested { serde_json::json!({}) } else { serde_json::json!({"enabled": true}) });
            let entry = entry.as_object_mut().ok_or("`mcp.kept` is not an object")?;
            entry.insert("type".into(), "local".into());
            entry.insert("command".into(), serde_json::json!([exe, "mcp"]));
            write_json_object(&path, &config)?;
            println!("opencode: MCP server in {}", path.display());
            install_finder(&home, &exe)?;
            let plugin = dir.join("plugins/kept.js");
            install(&plugin, include_str!("../plugins/kept/opencode.js"))?;
            println!("opencode: hook in {}", plugin.display());
            install_skill(&home, "opencode")
        }
        "gemini" => {
            let path = home.join(".gemini/settings.json");
            add_mcp_server_json(&path, "mcpServers", &exe)?;
            println!("Gemini CLI: MCP server added to {}", path.display());
            let command = install_finder(&home, &exe)?;
            let mut settings = read_json_object(&path)?;
            // In milliseconds here.
            let hook = serde_json::json!({"hooks": [{"name": "kept", "type": "command", "command": command, "timeout": 10000}]});
            if add_hook(&mut settings, "BeforeAgent", hook)? {
                write_json_object(&path, &settings)?;
                println!("Gemini CLI: hook added to {}", path.display());
            }
            install_skill(&home, "Gemini CLI")
        }
        "cursor" => {
            let path = home.join(".cursor/mcp.json");
            add_mcp_server_json(&path, "mcpServers", &exe)?;
            println!("Cursor: MCP server added to {}", path.display());
            install_skill(&home, "Cursor")
        }
        "windsurf" => {
            let path = home.join(".codeium/windsurf/mcp_config.json");
            add_mcp_server_json(&path, "mcpServers", &exe)?;
            println!("Windsurf: MCP server added to {}", path.display());
            Ok(())
        }
        "kandev" => {
            println!("Kandev: cards run Claude Code and opencode with your user configuration, so those setups apply inside cards.");
            println!("For Kandev's own MCP settings (Settings > MCP, or the `update_mcp_config` tool), add:");
            println!("{}", serde_json::to_string_pretty(&serde_json::json!({"kept": {"type": "stdio", "command": exe, "args": ["mcp"]}})).unwrap_or_default());
            Ok(())
        }
        other => Err(format!("unknown tool `{other}`, expected one of {} or all", TOOLS.iter().map(|t| t.id).collect::<Vec<_>>().join(", "))),
    }
}

/// Creates the notes directory, remembers it, and downloads the model.
fn run_init(args: &[String]) -> Result<(), String> {
    let dir = args.get(1).filter(|a| !a.starts_with("--")).map(|a| expand_home(a)).unwrap_or_else(root);
    let dir = if dir.is_absolute() { dir } else { std::env::current_dir().map_err(|e| e.to_string())?.join(dir) };
    remember_root(&dir)?;
    println!("root: {} (remembered in {})", dir.display(), paths::config_dir().join("root").display());
    if args.iter().any(|a| a == "--no-download") {
        return Ok(());
    }
    let model = match flag_value(args, "--model") {
        Some(asked) => {
            let repo = kept::models::find(asked).map_or(asked, |k| k.repo);
            let dir = paths::model_dir_of(repo);
            let default = repo == paths::DEFAULT_MODEL_REPO;
            save_env_value("KEPT_MODEL", &if default { String::new() } else { dir.display().to_string() })?;
            download_model(repo, &dir)?;
            dir
        }
        None => {
            // The model that was chosen, whatever it is: another one written in its directory
            // would answer with the vectors of the first. Who has chosen none gets the default,
            // which may be newer than the one still in use.
            let dir = std::env::var("KEPT_MODEL").map_or_else(|_| paths::model_dir_of(paths::DEFAULT_MODEL_REPO), PathBuf::from);
            complete_model(&dir)?;
            dir
        }
    };
    println!("model: {}", model.display());
    println!(
        "next: {}",
        if store().is_ok() {
            "`kept write` for a first note, then `kept index`"
        } else {
            "`kept import` brings the notes of this folder in, then `kept index`"
        }
    );
    Ok(())
}

/// Brings the files of the model in use level with this version.
fn complete_model(dir: &Path) -> Result<(), String> {
    let name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    match kept::models::find(&name) {
        Some(known) => download_model(known.repo, dir),
        None if kept::models::weights(dir).exists() => {
            let say = |line: &str| ui::done(line);
            kept::install::runtime(&say)
        }
        None => Err(format!(
            "{} has no model.onnx and is not in the catalogue: choose a model with `kept init --model <alias>` (`kept models` lists them)",
            dir.display()
        )),
    }
}

/// Creates the root and its state directory, and writes the pointer. The memory that was there
/// before is not lost, but nothing finds it any more: it is said.
fn remember_root(dir: &Path) -> Result<(), String> {
    paths::own_dir(&paths::state_dir(dir)).map_err(|e| format!("{}: {e}", dir.display()))?;
    std::fs::create_dir_all(paths::config_dir()).map_err(|e| e.to_string())?;
    let pointer = paths::config_dir().join("root");
    let before = std::fs::read_to_string(&pointer).unwrap_or_default();
    std::fs::write(&pointer, format!("{}\n", dir.display())).map_err(|e| e.to_string())?;
    let before = Path::new(before.trim());
    let same = before == dir || before.canonicalize().is_ok_and(|b| dir.canonicalize().is_ok_and(|d| b == d));
    if !before.as_os_str().is_empty() && !same {
        // As the shell takes it, spaces and quotes included.
        let quoted = before.display().to_string().replace('\'', r"'\''");
        println!("the notes were in {}: `kept config root '{quoted}'` goes back to them", before.display());
    }
    // A folder of notes waits for `kept import`, which checks each of them.
    if kept::hot::notes_of(dir).is_empty() {
        Store::open(dir)?;
    }
    Ok(())
}

// ----------------------------------------------------------------------------- interactive setup

/// Terminal helpers: colours when both ends are a terminal, plain text otherwise.
mod ui {
    pub fn tty() -> bool {
        // SAFETY: isatty only reads the descriptor's state.
        unsafe { libc::isatty(0) == 1 && libc::isatty(1) == 1 }
    }

    fn wrap(code: &str, s: &str) -> String {
        if tty() {
            format!("\x1b[{code}m{s}\x1b[0m")
        } else {
            s.to_string()
        }
    }

    pub fn accent(s: &str) -> String {
        wrap("38;2;183;65;14", s)
    }

    pub fn bold(s: &str) -> String {
        wrap("1", s)
    }

    pub fn dim(s: &str) -> String {
        wrap("2", s)
    }

    pub fn ok(s: &str) -> String {
        wrap("38;2;61;125;90", s)
    }

    /// The README mark, rasterised at run time from the same arcs as `docs/logo.svg`
    /// into half-block characters, so the terminal and the page show one logo.
    /// The mark of docs/logo.svg: (radius, start angle, end angle, stroke width,
    /// shade) in the SVG's frame, angles in degrees with y pointing down.
    /// The mark of docs/mark.svg: radius, start and end in degrees, width, shade.
    const ARCS: [(f32, f32, f32, f32, u8); 4] =
        [(26.0, -180.0, 25.0, 9.3, 2), (26.0, 155.0, 180.0, 9.3, 2), (49.6, -160.0, -20.0, 9.3, 1), (49.6, 40.0, 140.0, 9.3, 1)];
    const DOT: f32 = 10.5;
    const SPAN: f32 = 124.0;
    pub fn logo(version: &str) {
        let (cols, rows) = (40usize, 17usize);
        let span = SPAN;
        let step = span / cols as f32;
        // Coverage of a pixel at (x, y): the strongest shade it touches, if any.
        let shade_at = |x: f32, y: f32| -> Option<u8> {
            let mut best: Option<u8> = None;
            let mut sub = 0;
            let mut hits = [0u8; 3];
            for i in 0..3 {
                for j in 0..3 {
                    let (px, py) = (x + (i as f32 + 0.5) * step / 3.0, y + (j as f32 + 0.5) * step / 3.0);
                    let r = (px * px + py * py).sqrt();
                    let a = py.atan2(px).to_degrees();
                    if r <= DOT {
                        hits[2] += 1;
                    }
                    for (radius, from, to, width, shade) in ARCS {
                        if (r - radius).abs() <= width / 2.0 && a >= from && a <= to {
                            hits[shade as usize] += 1;
                        }
                    }
                    sub += 1;
                }
            }
            for s in (0..3).rev() {
                if hits[s] * 2 >= sub / 3 {
                    best = Some(s as u8);
                    break;
                }
            }
            best
        };
        let colours = ["38;2;217;165;138", "38;2;207;122;79", "38;2;183;65;14"];
        let paint = |s: &str, shade: u8| if tty() { format!("\x1b[{}m{s}\x1b[0m", colours[shade as usize]) } else { s.to_string() };
        let mut side: Vec<String> = vec![String::new(); rows];
        side[6] = bold("k e p t");
        side[9] = dim("local memory for coding agents");
        side[10] = dim(&format!("v{version}"));
        println!();
        for (row, text) in side.iter().enumerate() {
            let mut line = String::from("  ");
            for col in 0..cols {
                let x = -span / 2.0 + col as f32 * step;
                let y_top = -span / 2.0 + (row * 2) as f32 * step;
                let top = shade_at(x, y_top);
                let bottom = shade_at(x, y_top + step);
                let (glyph, shade) = match (top, bottom) {
                    (Some(a), Some(b)) => ("█", a.max(b)),
                    (Some(a), None) => ("▀", a),
                    (None, Some(b)) => ("▄", b),
                    (None, None) => (" ", 0),
                };
                line.push_str(&if glyph == " " { " ".to_string() } else { paint(glyph, shade) });
            }
            println!("{line}     {text}");
        }
        println!();
    }

    pub fn step(n: usize, total: usize, title: &str) {
        println!("{} {}", dim(&format!("[{n}/{total}]")), bold(title));
    }

    pub fn done(s: &str) {
        println!("  {} {s}", ok("✓"));
    }

    pub fn note(s: &str) {
        println!("  {}", dim(s));
    }

    /// Asks a question with a default, returns the answer or the default.
    pub fn ask(prompt: &str, default: &str) -> String {
        use std::io::Write;
        print!("  {} {prompt} {} ", accent("›"), dim(&format!("[{default}]")));
        let _ = std::io::stdout().flush();
        let mut line = String::new();
        let _ = std::io::stdin().read_line(&mut line);
        let line = line.trim();
        if line.is_empty() {
            default.to_string()
        } else {
            line.to_string()
        }
    }

    /// A numbered list of `(label, value)`. Enter keeps `current`, a number picks an
    /// entry, anything else is taken as a value typed by hand.
    pub fn choose(prompt: &str, options: &[(&str, &str)], current: &str) -> String {
        println!("  {prompt}");
        for (i, (label, value)) in options.iter().enumerate() {
            let mark = if *value == current { accent("\u{25cf}") } else { " ".to_string() };
            println!("    {mark} {} {label}", dim(&format!("{}.", i + 1)));
        }
        let answer = ask("Choice:", current);
        match answer.parse::<usize>() {
            Ok(n) if (1..=options.len()).contains(&n) => options[n - 1].1.to_string(),
            _ => answer,
        }
    }

    pub fn confirm(prompt: &str, default: bool) -> bool {
        let hint = if default { "Y/n" } else { "y/N" };
        let answer = ask(prompt, hint).to_lowercase();
        match answer.as_str() {
            "y" | "yes" | "o" | "oui" => true,
            "n" | "no" | "non" => false,
            _ => default,
        }
    }

    /// The usage text with its section titles in bold.
    pub fn help(usage: &str) -> String {
        usage
            .lines()
            .map(|l| if !l.is_empty() && !l.starts_with(' ') && !l.starts_with("kept,") { bold(l) } else { l.to_string() })
            .collect::<Vec<_>>()
            .join("\n")
            + "\n"
    }
}

/// Values of `~/.kept/env`, one `KEY=VALUE` per line, applied to the environment
/// when the variable is not already set. Written by `kept config`, editable by hand.
fn load_env_file() {
    let Ok(text) = std::fs::read_to_string(paths::config_dir().join("env")) else { return };
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            let (k, v) = (k.trim(), v.trim().trim_matches('"'));
            if !k.is_empty() && std::env::var_os(k).is_none() {
                std::env::set_var(k, v);
            }
        }
    }
}

fn env_file_entries() -> Vec<(String, String)> {
    std::fs::read_to_string(paths::config_dir().join("env"))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| {
            let l = l.trim();
            if l.is_empty() || l.starts_with('#') {
                return None;
            }
            let (k, v) = l.split_once('=')?;
            Some((k.trim().to_string(), v.trim().trim_matches('"').to_string()))
        })
        .collect()
}

fn save_env_value(key: &str, value: &str) -> Result<(), String> {
    let path = paths::config_dir().join("env");
    std::fs::create_dir_all(paths::config_dir()).map_err(|e| e.to_string())?;
    let mut lines: Vec<String> = env_file_entries().into_iter().filter(|(k, _)| k != key).map(|(k, v)| format!("{k}={v}")).collect();
    if !value.is_empty() {
        lines.push(format!("{key}={value}"));
    }
    std::fs::write(&path, lines.join("\n") + "\n").map_err(|e| format!("{}: {e}", path.display()))
}

/// The settings the CLI manages, with their meaning and default.
const SETTINGS: [(&str, &str, &str); 7] = [
    ("KEPT_MODEL", "model directory", "~/.kept/models/<model>"),
    ("KEPT_QUESTIONS_CMD", "command writing the questions a paragraph answers", "unset"),
    ("KEPT_QUESTIONS_BATCH", "paragraphs sent to that command per pass", "unlimited / 4"),
    ("KEPT_IDLE", "seconds before the warm process exits, or never", "60"),
    ("KEPT_WORDS", "how much the words count next to the meaning", "0.05"),
    ("KEPT_LEARN", "0 disables the learned bonus", "1"),
    ("KEPT_OPEN_PROJECT", "0 ignores the project of the folder you work in", "1"),
];

/// `kept config`: the root and the settings; `set`, `unset`, `edit`, or an
/// interactive walk through the settings when no argument is given on a terminal.
fn run_config(args: &[String]) -> Result<(), String> {
    match args.get(1).map(String::as_str) {
        Some("set") if args.len() > 3 => {
            save_env_value(&args[2], &args[3])?;
            println!("{}={}", args[2], args[3]);
            Ok(())
        }
        Some("unset") if args.len() > 2 => {
            save_env_value(&args[2], "")?;
            println!("{} unset", args[2]);
            Ok(())
        }
        Some("root") if args.len() > 2 => {
            let dir = expand_home(&args[2]);
            remember_root(&dir)?;
            println!("root: {}", dir.display());
            Ok(())
        }
        Some("edit") => {
            let editor = std::env::var("EDITOR").unwrap_or_else(|_| "vi".into());
            let path = paths::config_dir().join("env");
            std::process::Command::new(editor).arg(&path).status().map_err(|e| e.to_string())?;
            Ok(())
        }
        Some("path") => {
            println!("{}", paths::config_dir().join("env").display());
            Ok(())
        }
        None if ui::tty() => config_wizard(),
        None => {
            print_config();
            Ok(())
        }
        Some(other) => Err(format!("unknown config command `{other}`: set <KEY> <VALUE>, unset <KEY>, root <dir>, edit, path")),
    }
}

fn print_config() {
    let saved: std::collections::HashMap<String, String> = env_file_entries().into_iter().collect();
    println!("root   {}", root().display());
    println!("model  {}", model_dir().display());
    println!("env    {}\n", paths::config_dir().join("env").display());
    for (key, what, default) in SETTINGS {
        let value = saved.get(key).cloned().or_else(|| std::env::var(key).ok());
        match value {
            Some(v) => println!("  {key:<24} {v}"),
            None => println!("  {key:<24} {}", ui::dim(&format!("(default {default})"))),
        }
        println!("  {:<24} {}", "", ui::dim(what));
    }
}

fn config_wizard() -> Result<(), String> {
    ui::logo(env!("CARGO_PKG_VERSION"));
    print_config();
    println!();
    if !ui::confirm("Change a setting?", false) {
        return Ok(());
    }
    let saved: std::collections::HashMap<String, String> = env_file_entries().into_iter().collect();
    for (key, what, default) in SETTINGS {
        let current = saved.get(key).cloned().unwrap_or_default();
        if key == "KEPT_IDLE" {
            let options = [("1 minute", "60"), ("30 minutes", "1800"), ("2 hours", "7200"), ("never: kept stays resident", "never")];
            let value = ui::choose("Warm process: how long to stay up without a request?", &options, if current.is_empty() { default } else { &current });
            if value != current && (value != default || !current.is_empty()) {
                save_env_value(key, &value)?;
                ui::done(&format!("{key} = {value}"));
            }
            if value == "never" {
                ui::note("`kept status --short` prints one line while it runs, for a shell prompt. `kept tray install` puts the mark in the menu bar. `kept stop` ends it.");
            }
            continue;
        }
        let shown = if current.is_empty() { format!("default {default}") } else { current.clone() };
        let answer = ui::ask(&format!("{key} ({what}):"), &shown);
        if answer != shown {
            let value = if answer.eq_ignore_ascii_case("default") || answer.eq_ignore_ascii_case("unset") { "" } else { answer.as_str() };
            save_env_value(key, value)?;
            ui::done(&format!("{key} {}", if value.is_empty() { "reset".to_string() } else { format!("= {value}") }));
        }
    }
    Ok(())
}

fn expand_home(p: &str) -> PathBuf {
    match p.strip_prefix("~/") {
        Some(rest) => paths::home().join(rest),
        None if p == "~" => paths::home(),
        None => PathBuf::from(p),
    }
}

fn in_path(tool: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(tool).is_file()))
}

/// Everything the search needs: the runtime and the model.
fn download_model(repo: &str, model: &Path) -> Result<(), String> {
    let say = |line: &str| ui::done(line);
    kept::install::runtime(&say)?;
    match kept::models::find(repo) {
        Some(known) => kept::install::model(known.files, model, &say),
        None => {
            ui::note(&format!("{repo} is not in the catalogue: its files come unchecked"));
            kept::install::unlisted(repo, model)
        }
    }
}

/// The rank in the catalogue of the model asked for, or `listed`, the one in use. `None` is
/// a model in use that the catalogue does not have.
fn model_choice(answer: &str, listed: Option<usize>) -> Option<usize> {
    answer.trim().parse::<usize>().ok().and_then(|i| i.checked_sub(1)).filter(|i| *i < kept::models::KNOWN.len()).or(listed)
}

/// The guided setup: where the notes live, the model, every tool found on the
/// machine, the optional questions command, a first note. Enter accepts a default.
fn run_wizard() -> Result<(), String> {
    ui::logo(env!("CARGO_PKG_VERSION"));
    let total = 5;

    ui::step(1, total, "Your notes");
    let dir = expand_home(&ui::ask("Directory for your notes:", &root().display().to_string()));
    let dir = if dir.is_absolute() { dir } else { std::env::current_dir().map_err(|e| e.to_string())?.join(dir) };
    remember_root(&dir)?;
    ui::done(&format!("root {} (remembered in ~/.kept/root)", dir.display()));
    println!();

    ui::step(2, total, "The embedding model");
    for (i, m) in kept::models::KNOWN.iter().enumerate() {
        ui::note(&format!(
            "{}  {:<22} {:<9} {:>5}-token window  {:>4} M  {:>5} MB  {}",
            i + 1,
            m.alias,
            m.languages,
            m.window,
            m.params_m,
            m.download_mb,
            m.note
        ));
    }
    // Enter keeps the model in use, so that an update does not change it. So does an answer
    // that is not in the list.
    let in_use = model_dir();
    let folder = in_use.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let listed = kept::models::KNOWN.iter().position(|m| m.repo.ends_with(&format!("/{folder}")) && paths::model_dir_of(m.repo) == in_use);
    if listed.is_none() {
        ui::note(&format!("0  the one in use, {}", in_use.display()));
    }
    let choice = ui::ask("Which model?", &listed.map_or(0, |i| i + 1).to_string());
    let chosen = model_choice(&choice, listed);
    let repo = chosen.map(|i| kept::models::KNOWN[i].repo);
    let model = repo.map_or(in_use, paths::model_dir_of);
    match repo {
        None => {}
        Some(paths::DEFAULT_MODEL_REPO) => save_env_value("KEPT_MODEL", "")?,
        Some(_) => {
            save_env_value("KEPT_MODEL", &model.display().to_string())?;
            std::env::set_var("KEPT_MODEL", &model);
        }
    }
    let repo = repo.unwrap_or(&folder);
    if kept::install::missing(&model).is_none() {
        ui::done(&format!("model present in {}", model.display()));
    } else {
        ui::note(&format!("{repo} (downloaded once into {})", model.display()));
        if ui::confirm("Download it now?", true) {
            complete_model(&model)?;
            ui::done("model ready");
        } else {
            ui::note("skipped: `kept init <dir> --model <repo>` downloads it later; until then search is lexical");
        }
    }
    println!();

    ui::step(3, total, "Tools on this machine");
    let found = detected_tools();
    let mut wired = Vec::new();
    if found.is_empty() {
        ui::note("no supported tool detected (Claude Code, Codex CLI, opencode, Gemini CLI, Cursor, Windsurf, Kandev)");
        ui::note("the CLI and `kept mcp` work on their own; `kept setup <tool>` wires one later");
    }
    for t in found {
        let what = match t.id {
            "claude-code" => "prompt hook + MCP server",
            "kandev" => "print the MCP snippet",
            _ => "MCP server",
        };
        if ui::confirm(&format!("{} found. Wire kept ({what})?", t.name), true) {
            run_setup(t.id)?;
            wired.push(t.name);
        }
    }
    println!();

    ui::step(4, total, "Indexed questions (optional)");
    ui::note("A command that reads a prompt on stdin and prints lines lets kept index, once per paragraph,");
    ui::note("the questions it answers. On the benchmark it lifts buried details from 58 % to 75 %.");
    let suggestion = if in_path("ollama") {
        "ollama run qwen2.5:3b"
    } else if in_path("claude") {
        "claude -p"
    } else if in_path("codex") {
        "codex exec"
    } else if in_path("opencode") {
        "opencode run"
    } else if in_path("gemini") {
        "gemini -p"
    } else {
        ""
    };
    let cmd = ui::ask("Command (Enter or `skip` to skip):", if suggestion.is_empty() { "skip" } else { suggestion });
    let refused = ["skip", "n", "no", "non", "y", "yes", "oui", ""];
    if !refused.contains(&cmd.to_lowercase().as_str()) && cmd.split_whitespace().next().is_some_and(in_path) {
        save_env_value("KEPT_QUESTIONS_CMD", &cmd)?;
        std::env::set_var("KEPT_QUESTIONS_CMD", &cmd);
        ui::done(&format!("KEPT_QUESTIONS_CMD saved in ~/.kept/env: {cmd}"));
    } else if !refused.contains(&cmd.to_lowercase().as_str()) {
        ui::note(&format!(
            "`{}` is not in PATH, skipped; set it later with `kept config set KEPT_QUESTIONS_CMD \"...\"`",
            cmd.split_whitespace().next().unwrap_or("")
        ));
    } else {
        ui::note("skipped");
    }
    println!();

    ui::step(5, total, "First note");
    if !kept::hot::notes_of(&dir).is_empty() && ui::confirm("Bring the markdown notes of this folder into the database?", true) {
        run_import(None)?;
    }
    let empty = store().and_then(|store| store.all()).is_ok_and(|notes| notes.is_empty());
    if empty && ui::confirm("Write an example note showing the format?", true) {
        let body = "One durable fact per note. Its header carries the name, a one-line description, a type (user, feedback, project, reference), a status and the date of the last verification.\n\nParagraphs are the unit of indexing: keep one idea per paragraph. Link related notes with [[wiki-links]]. When a fact becomes false, replace it with `kept supersede`: the old one stays reachable, with the reason.\n\nTry: `kept search \"how do I write a note\"`.\n";
        let example = NewNote {
            project: "getting-started/kept",
            name: "how-to-write-a-note",
            kind: "reference",
            description: "The shape of a note: one fact, a flat header, paragraphs as the unit of search",
            asks: Some("What should I put in my memory, and how?"),
            depends_on: None,
            source: None,
            body,
        };
        create_note(&example, true)?;
        ui::done("getting-started/kept/how-to-write-a-note.md");
    }
    if kept::models::weights(&model_dir()).exists() && ui::confirm("Index now?", true) {
        run_index()?;
    }
    println!();
    println!("  {}", ui::bold("Done."));
    println!("  {}", ui::dim("search   kept search <words>"));
    println!("  {}", ui::dim("write    kept write <family/project> <name> --type <t> --description <d>"));
    println!("  {}", ui::dim("config   kept config          help   kept"));
    if !wired.is_empty() {
        println!("  {}", ui::dim(&format!("wired: {}. Restart those tools to pick up the change.", wired.join(", "))));
    }
    println!();
    Ok(())
}

/// `kept models`: the known models, with the installed ones marked; `use <alias>`
/// selects one (downloading it when needed) and remembers it in `~/.kept/env`.
fn run_models(args: &[String]) -> Result<(), String> {
    match args.get(1).map(String::as_str) {
        Some("use") if args.len() > 2 => {
            let name = &args[2];
            let (repo, dir) = match kept::models::find(name) {
                Some(m) => (m.repo.to_string(), paths::model_dir_of(m.repo)),
                None if name.contains('/') && !Path::new(name).exists() => (name.clone(), paths::model_dir_of(name)),
                None => (String::new(), expand_home(name)),
            };
            if !repo.is_empty() {
                download_model(&repo, &dir)?;
            } else if kept::models::weights(&dir).exists() {
                kept::install::runtime(&|line| ui::done(line))?;
            } else {
                return Err(format!("{} has no model.onnx", dir.display()));
            }
            let default = paths::model_dir_of(paths::DEFAULT_MODEL_REPO);
            let value = if dir == default { String::new() } else { dir.display().to_string() };
            save_env_value("KEPT_MODEL", &value)?;
            stop();
            println!("model: {}\nIt reads the notes in the background, or now with `kept index`. The one before answers until then.", dir.display());
            Ok(())
        }
        Some("use") => Err("usage: kept models use <alias|repository|directory>".into()),
        _ => {
            let current = model_dir();
            println!("{:<22} {:<18} {:<9} {:>6} {:>7} {:>8}", "alias", "family", "languages", "window", "params", "download");
            for m in kept::models::KNOWN.iter() {
                let dir = paths::model_dir_of(m.repo);
                let mark = if dir == current {
                    "current"
                } else if kept::models::weights(&dir).exists() {
                    "installed"
                } else {
                    ""
                };
                println!(
                    "{:<22} {:<18} {:<9} {:>6} {:>5} M {:>5} MB  {} {}",
                    m.alias,
                    m.family,
                    m.languages,
                    m.window,
                    m.params_m,
                    m.download_mb,
                    ui::dim(m.note),
                    ui::ok(mark)
                );
                println!("{:<22} {}", "", ui::dim(&format!("{} ({})", m.repo, m.license)));
            }
            println!("\ncurrent: {}", current.display());
            println!("select: kept models use <alias>   any other checkpoint: kept models use <owner/repo>");
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{idle_limit, model_choice, parts_of, successor, PART};

    #[test]
    fn a_long_note_is_cut_without_losing_a_character() {
        let header = "---\nname: a\ndescription: d\n---\n\n";
        let list = (0..3_000).map(|i| format!("- line {i} of a long list\n")).collect::<String>();
        let sections = (0..40).map(|i| format!("## Part {i}\n\n{}\n\n", "é word ".repeat(120))).collect::<String>();
        for body in [list, "x".repeat(50_000), sections, "short".into()] {
            let text = format!("{header}{body}");
            let parts = parts_of(&text);
            assert_eq!(parts.concat(), text);
            let sizes: Vec<usize> = parts.iter().map(|p| p.chars().count()).collect();
            assert!(sizes.iter().all(|size| *size <= PART + PART / 4), "{sizes:?}");
            assert!(parts[0].trim_end().len() > header.len(), "the first part holds more than the frontmatter");
        }
    }

    #[test]
    fn a_note_is_replaced_by_the_one_of_its_own_project() {
        let paths = ["f/api/deploy.md", "f/web/deploy.md", "f/web/old-ftp.md", "f/api/unique.md"];
        let of = |old: &str, by: &str| successor(old, by, paths.iter().copied());
        assert_eq!(of("f/web/old-ftp.md", "[[deploy]]"), Some("f/web/deploy.md"));
        assert_eq!(of("f/ops/old.md", "[[deploy]]"), None, "two of that name, and none in its project");
        assert_eq!(of("f/web/old-ftp.md", "[[unique]]"), Some("f/api/unique.md"));
        assert_eq!(of("f/web/old-ftp.md", ""), None);
    }

    #[test]
    fn the_model_in_use_stays_unless_another_is_chosen() {
        for answer in ["", "0", "abc", "99"] {
            assert_eq!(model_choice(answer, None), None, "{answer:?}");
            assert_eq!(model_choice(answer, Some(1)), Some(1), "{answer:?}");
        }
        assert_eq!(model_choice(" 1 ", None), Some(0));
    }

    #[test]
    fn the_idle_policy_reads_seconds_never_and_garbage() {
        assert_eq!(idle_limit(None), Some(60));
        assert_eq!(idle_limit(Some("1800")), Some(1800));
        assert_eq!(idle_limit(Some(" never ")), None);
        assert_eq!(idle_limit(Some("0")), None);
        assert_eq!(idle_limit(Some("soon")), Some(60));
    }
}
