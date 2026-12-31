//! Life-cycle commands, end to end, on a temporary root: the compiled binary and two
//! imported notes. No model: the duplicate check is skipped when the weights are absent,
//! which is the intended case here.
use kept::store::Store;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

struct Root(PathBuf);

impl Drop for Root {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Two notes, still in markdown.
fn folder(name: &str) -> Root {
    let r = std::env::temp_dir().join(format!("kept-cli-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&r);
    std::fs::create_dir_all(r.join("fam/proj")).unwrap();
    std::fs::write(
        r.join("fam/proj/alpha.md"),
        "---\nname: alpha\ndescription: the alpha note\ntype: project\nstatus: active\nverified: 2026-01-01\n---\n\nBody of alpha, see [[beta]].\n",
    )
    .unwrap();
    std::fs::write(
        r.join("fam/proj/beta.md"),
        "---\nname: beta\ndescription: the beta note\ntype: reference\nstatus: active\nverified: 2026-01-01\n---\n\nBody of beta.\n",
    )
    .unwrap();
    Root(r)
}

/// The same, imported.
fn root(name: &str) -> Root {
    let r = folder(name);
    kept::transfer::import(&r.0, &r.0, 450).unwrap();
    r
}

fn kept(root: &Path, args: &[&str], stdin: &str) -> (bool, String, String) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_kept"))
        .args(args)
        .env("HOME", root.join("home"))
        .env("KEPT_ROOT", root)
        .env("KEPT_MODEL", root.join("no-model"))
        .env("KEPT_NO_DAEMON", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    use std::io::Write;
    // A command that refuses at once leaves without reading: what it says is what counts.
    let _ = child.stdin.take().unwrap().write_all(stdin.as_bytes());
    let out = child.wait_with_output().unwrap();
    (out.status.success(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
}

/// A note as `kept read` prints it, without counting as a read.
fn read(root: &Path, key: &str) -> String {
    Store::open(root).unwrap().get(key).unwrap().expect("a note").note.render()
}

fn hot(root: &Path) -> String {
    std::fs::read_to_string(root.join("fam/proj/MEMORY.md")).unwrap()
}

#[test]
fn write_creates_a_conforming_note_and_refuses_secrets_and_collisions() {
    let r = root("write");
    let (ok, out, _) = kept(&r.0, &["write", "fam/proj", "gamma", "--type", "feedback", "--description", "rule: never do X"], "The body of gamma.\n");
    assert!(ok, "{out}");
    let g = read(&r.0, "fam/proj/gamma");
    assert!(g.starts_with("---\nname: gamma\ndescription: \"rule: never do X\"\ntype: feedback\nstatus: active\nverified: "), "{g}");
    assert!(hot(&r.0).contains("- gamma: rule: never do X"), "the hot index follows the write");
    let (ok, _, err) = kept(&r.0, &["write", "fam/proj", "gamma", "--type", "feedback", "--description", "d"], "again");
    assert!(!ok && err.contains("already exists"), "{err}");
    let (ok, _, err) = kept(&r.0, &["write", "fam/proj", "delta", "--type", "project", "--description", "d"], "token glpat-ABCDEFGHIJKLMNOPQRS here");
    assert!(!ok && err.contains("secret"), "{err}");
    assert!(Store::open(&r.0).unwrap().get("fam/proj/delta").unwrap().is_none());
    let (ok, _, err) = kept(&r.0, &["write", "fam/proj", "Bad_Name", "--type", "project", "--description", "d"], "body");
    assert!(!ok && err.contains("convention"), "{err}");
}

#[test]
fn append_and_verify_update_the_note_and_its_date() {
    let r = root("append");
    let (ok, out, _) = kept(&r.0, &["append", "alpha"], "One more fact.");
    assert!(ok, "{out}");
    let a = read(&r.0, "fam/proj/alpha");
    assert!(a.ends_with("see [[beta]].\n\nOne more fact.\n"), "{a}");
    assert!(!a.contains("verified: 2026-01-01"), "verified must be today");
    let (ok, _, _) = kept(&r.0, &["verify", "beta"], "");
    assert!(ok);
    assert!(!read(&r.0, "fam/proj/beta").contains("verified: 2026-01-01"));
    let (ok, _, err) = kept(&r.0, &["verify", "unknown"], "");
    assert!(!ok && err.contains("not found"));
}

#[test]
fn supersede_archives_the_old_note_and_rewrites_links_to_it() {
    let r = root("supersede");
    let (ok, out, err) = kept(&r.0, &["supersede", "beta", "beta-2", "--type", "reference", "--description", "the beta note, version 2"], "New body.");
    assert!(ok, "{out}{err}");
    let old = read(&r.0, "fam/proj/beta");
    assert!(old.contains("status: archived") && old.contains("superseded_by: [[beta-2]]"), "{old}");
    assert!(read(&r.0, "fam/proj/beta-2").contains("New body."));
    assert!(read(&r.0, "fam/proj/alpha").contains("see [[beta-2]]."), "alpha's link follows the replacement");
    let hot = hot(&r.0);
    assert!(hot.contains("- beta-2: ") && !hot.contains("- beta: "), "{hot}");
    assert!(hot.contains("1 archived note(s)"));
}

#[test]
fn link_adds_a_cross_reference_both_ways_once() {
    let r = root("link");
    let (ok, _, err) = kept(&r.0, &["link", "alpha", "beta"], "");
    assert!(ok, "{err}");
    assert!(read(&r.0, "fam/proj/beta").contains("See also [[alpha]]"));
    // alpha already cited beta: no second reference
    assert_eq!(read(&r.0, "fam/proj/alpha").matches("[[beta]]").count(), 1);
    let (ok, _, _) = kept(&r.0, &["link", "alpha", "beta"], "");
    assert!(ok);
    assert_eq!(read(&r.0, "fam/proj/beta").matches("[[alpha]]").count(), 1, "idempotent");
}

#[test]
fn learn_derives_missed_reads_and_records_explicit_pairs() {
    let r = root("learn");
    // A search showed alpha; beta was read right after: beta was missed. A read of
    // alpha (already shown) teaches nothing, nor does a read outside the window.
    let mut store = Store::open(&r.0).unwrap();
    let [alpha, beta] = ["fam/proj/alpha", "fam/proj/beta"].map(|key| store.get(key).unwrap().unwrap().id);
    // After the import, which takes what came before as learned from.
    let later = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() + 1_000;
    store.put_searches(&[(later, "how does beta work".into(), vec![alpha])]).unwrap();
    for (at, note) in [(later + 10, beta), (later + 20, alpha), (later + 4_000, beta)] {
        store.put_read(at, note).unwrap();
    }
    let (ok, out, err) = kept(&r.0, &["learn"], "");
    assert!(ok, "{err}");
    assert!(out.starts_with("1 pair(s) learned"), "{out}");
    let (_, out, _) = kept(&r.0, &["learn", "--show"], "");
    assert!(out.starts_with("1 learned pair(s)") && out.contains("\"how does beta work\" -> fam/proj/beta.md"), "{out}");
    assert!(out.contains("missed") && !out.contains("alpha.md"), "a note already shown is not feedback: {out}");
    let (_, out, _) = kept(&r.0, &["learn"], "");
    assert!(out.starts_with("0 pair(s)"), "{out}");

    let (ok, out, err) = kept(&r.0, &["learn", "where is alpha", "alpha"], "");
    assert!(ok && out.contains("learned: \"where is alpha\" -> fam/proj/alpha.md"), "{out}{err}");
    let (_, out, _) = kept(&r.0, &["learn", "where is alpha", "alpha"], "");
    assert!(out.contains("already learned today"), "{out}");
    let (ok, _, err) = kept(&r.0, &["learn", "where is gamma", "gamma"], "");
    assert!(!ok && err.contains("not found"), "{err}");
    let (_, out, _) = kept(&r.0, &["learn", "--show"], "");
    assert!(out.starts_with("2 learned pair(s)") && out.contains("explicit") && out.contains("missed"), "{out}");
    let (_, out, _) = kept(&r.0, &["learn", "--forget", "where is alpha"], "");
    assert!(out.starts_with("1 pair(s) forgotten"), "{out}");
    let (_, out, _) = kept(&r.0, &["learn", "--show"], "");
    assert!(out.starts_with("1 learned pair(s)"), "{out}");
}

#[test]
fn a_read_is_logged_for_what_is_learned_from_it() {
    let r = root("read-log");
    let (ok, _, _) = kept(&r.0, &["read", "alpha"], "");
    assert!(ok);
    assert_eq!(Store::open(&r.0).unwrap().last_read(5).unwrap(), ["fam/proj/alpha"]);
}

#[test]
fn the_mcp_server_lists_and_calls_tools_over_stdio() {
    let r = root("mcp");
    let script = concat!(
        "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{}}\n",
        "{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n",
        "{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/list\"}\n",
        "{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"tools/call\",\"params\":{\"name\":\"read\",\"arguments\":{\"name\":\"beta\"}}}\n",
        "{\"jsonrpc\":\"2.0\",\"id\":4,\"method\":\"tools/call\",\"params\":{\"name\":\"append\",\"arguments\":{\"name\":\"beta\",\"text\":\"Added over MCP.\"}}}\n",
        "{\"jsonrpc\":\"2.0\",\"id\":5,\"method\":\"tools/call\",\"params\":{\"name\":\"read\",\"arguments\":{\"name\":\"nope\"}}}\n",
    );
    let (ok, out, err) = kept(&r.0, &["mcp"], script);
    assert!(ok, "{err}");
    let lines: Vec<serde_json::Value> = out.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    assert_eq!(lines.len(), 5, "{out}");
    assert_eq!(lines[0]["result"]["serverInfo"]["name"], "kept");
    let tools: Vec<&str> = lines[1]["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(tools, vec!["answer", "search", "read", "write", "append", "link", "learn"]);
    assert!(lines[2]["result"]["content"][0]["text"].as_str().unwrap().contains("Body of beta."));
    assert!(lines[3]["result"]["content"][0]["text"].as_str().unwrap().contains("completed"));
    assert!(read(&r.0, "fam/proj/beta").contains("Added over MCP."));
    assert_eq!(lines[4]["result"]["isError"], true);
}

#[test]
fn a_read_over_mcp_says_what_the_note_replaced_and_what_it_cites() {
    let r = root("around");
    let old = "---\nname: old-alpha\ndescription: the first way, left because it lost messages\ntype: project\nstatus: archived\nsuperseded_by: [[alpha]]\n---\n\nThe first way.\n";
    std::fs::write(r.0.join("fam/proj/old-alpha.md"), old).unwrap();
    kept::transfer::import(&r.0, &r.0, 450).unwrap();
    let call = "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{\"name\":\"read\",\"arguments\":{\"name\":\"alpha\"}}}\n";
    let (_, out, _) = kept(&r.0, &["mcp"], call);
    let reply: serde_json::Value = serde_json::from_str(out.lines().next().unwrap()).unwrap();
    let text = reply["result"]["content"][0]["text"].as_str().unwrap();
    let replaced = text.find("- old-alpha: the first way, left because it lost messages").expect(text);
    assert!(replaced < text.find("- beta: the beta note").expect(text), "{text}");
    // The note itself, for a person.
    assert_eq!(kept(&r.0, &["read", "alpha"], "").1, read(&r.0, "fam/proj/alpha"));
}

#[test]
fn a_long_note_over_mcp_comes_in_parts_from_the_database() {
    let r = root("parts");
    let body = (0..40).map(|i| format!("## Part {i}\n\n{}\n\n", "word ".repeat(100))).collect::<String>();
    assert!(kept(&r.0, &["write", "fam/proj", "long", "--type", "project", "--description", "d"], &body).0);
    let part = |arguments: &str| {
        let call = format!("{{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{{\"name\":\"read\",\"arguments\":{arguments}}}}}\n");
        kept(&r.0, &["mcp"], &call).1
    };
    let first = part(r#"{"name": "long"}"#);
    assert!(first.contains("name: long") && first.contains("part 1 of 7. The others:") && !first.contains("## Part 39"), "{first}");
    assert!(part(r#"{"name": "long", "part": 7}"#).contains("## Part 39"));
}

#[test]
fn a_note_written_over_mcp_keeps_its_questions() {
    let r = root("asks");
    let call = "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{\"name\":\"write\",\"arguments\":{\"project\":\"fam/proj\",\"name\":\"gamma\",\"type\":\"project\",\"description\":\"d\",\"body\":\"b\",\"asks\":[\"Why so slow?\",\"Pourquoi si lent ?\"]}}}\n";
    let (_, out, _) = kept(&r.0, &["mcp"], call);
    assert!(out.contains("written: fam/proj/gamma.md"), "{out}");
    let (_, out, _) = kept(&r.0, &["read", "gamma"], "");
    assert!(out.contains("\nasks: Why so slow? | Pourquoi si lent ?\n"), "{out}");
    let (ok, out, err) = kept(&r.0, &["asks", "alpha", "What is alpha?", "Qu'est-ce qu'alpha ?"], "");
    assert!(ok && out.contains("2 question(s) for fam/proj/alpha.md"), "{out}{err}");
    let (_, out, _) = kept(&r.0, &["curation"], "");
    let list = out.split("without the questions they answer").nth(1).expect(&out);
    assert!(list.starts_with(" (1)") && list.contains("`fam/proj/beta.md`") && !list.contains("`fam/proj/alpha.md`"), "{out}");
    let asks = ["--type", "project", "--description", "d", "--asks", "Why two? | Pourquoi deux ?"];
    assert!(kept(&r.0, &[&["supersede", "beta", "beta-2"][..], &asks].concat(), "New body.").0);
    assert!(read(&r.0, "fam/proj/beta-2").contains("\nasks: Why two? | Pourquoi deux ?\n"));
}

/// The revision `read --rev` prints, and the note under it.
fn opened(root: &Path, name: &str) -> (String, String) {
    let (_, out, _) = kept(root, &["read", name, "--rev"], "");
    (out.lines().find_map(|l| l.strip_prefix("revision: ")).expect(&out).to_string(), out)
}

#[test]
fn an_edit_on_standard_input_keeps_what_was_appended_meanwhile() {
    let r = root("edit");
    let (revision, text) = opened(&r.0, "alpha");
    assert!(kept(&r.0, &["append", "alpha"], "Meanwhile.").0);
    let (ok, _, err) = kept(&r.0, &["edit", "alpha"], &text);
    assert!(!ok && err.contains("--rev"), "without a revision, what came meanwhile could be lost: {err}");
    // As it was printed, the line of the revision included.
    let (ok, out, err) = kept(&r.0, &["edit", "alpha", "--rev", &revision], &text.replace("Body of", "New body of"));
    assert!(ok && out == "edited: fam/proj/alpha.md\n", "{out}{err}");
    assert!(read(&r.0, "fam/proj/alpha").ends_with("\n\nNew body of alpha, see [[beta]].\n\nMeanwhile.\n"));
    let (revision, text) = opened(&r.0, "alpha");
    assert_eq!(kept(&r.0, &["edit", "alpha", "--rev", &revision], &text).1, "unchanged: fam/proj/alpha.md\n");
}

/// `kept edit` with a terminal for its input and `editor` for its editor.
fn edited(root: &Path, editor: &str) -> (bool, String) {
    let (mut ours, mut theirs) = (0, 0);
    use std::ptr::null_mut;
    assert_eq!(unsafe { libc::openpty(&mut ours, &mut theirs, null_mut(), null_mut(), null_mut()) }, 0);
    let [_ours, theirs] = [ours, theirs].map(|fd| unsafe { <std::os::fd::OwnedFd as std::os::fd::FromRawFd>::from_raw_fd(fd) });
    let mut command = Command::new(env!("CARGO_BIN_EXE_kept"));
    command.args(["edit", "alpha"]).env("HOME", root.join("home")).env("KEPT_ROOT", root).env("EDITOR", editor).env_remove("VISUAL");
    let out = command.stdin(Stdio::from(theirs)).output().unwrap();
    (out.status.success(), String::from_utf8_lossy(&[out.stdout, out.stderr].concat()).into_owned())
}

#[test]
fn an_edit_in_an_editor_never_loses_the_text() {
    let r = root("editor");
    // The first word of a command, with an option: what people put in `EDITOR`.
    let (ok, said) = edited(&r.0, "perl -pi -e 's/Body of/New body of/'");
    assert!(ok && said.contains("edited: fam/proj/alpha.md"), "{said}");
    assert!(read(&r.0, "fam/proj/alpha").contains("New body of alpha"));
    let left =
        || std::fs::read_dir(r.0.join(".kept")).unwrap().map(|f| f.unwrap().path()).filter(|f| f.to_string_lossy().contains("edit-")).collect::<Vec<_>>();
    assert!(left().is_empty());

    let (ok, said) = edited(&r.0, "perl -pi -e 's/^description.*/an hour of work/'");
    assert!(!ok && said.contains("Your text is in"), "{said}");
    assert!(std::fs::read_to_string(&left()[0]).unwrap().contains("an hour of work"));
    let (ok, said) = edited(&r.0, "false");
    assert!(!ok && said.contains("nothing was written"), "{said}");
}

#[test]
fn a_deleted_note_is_gone_from_read_search_and_index_and_its_history_remains() {
    let r = root("delete");
    assert!(kept(&r.0, &["regen"], "").0 && hot(&r.0).contains("- alpha: "));
    let (ok, out, err) = kept(&r.0, &["delete", "alpha"], "");
    assert!(ok && out.starts_with("deleted: fam/proj/alpha.md"), "{out}{err}");
    let (ok, _, err) = kept(&r.0, &["read", "alpha"], "");
    assert!(!ok && err.contains("not found"), "{err}");
    assert!(!hot(&r.0).contains("alpha"));
    let (ok, out, _) = kept(&r.0, &["history", "alpha"], "");
    let deleted = out.find("deleted").expect(&out);
    assert!(ok && deleted < out.find("Body of alpha").expect(&out), "newest first: {out}");
}

#[test]
fn an_erased_note_leaves_no_trace_in_history() {
    let r = root("erase");
    let (ok, out, err) = kept(&r.0, &["delete", "alpha", "--erase"], "");
    assert!(ok && out.contains("erased: fam/proj/alpha.md"), "{out}{err}");
    let originals = r.0.join("before-kept-db/fam/proj");
    assert!(!originals.join("alpha.md").exists() && originals.join("beta.md").exists());
    let (ok, out, _) = kept(&r.0, &["history", "alpha"], "");
    assert!(ok && out.contains("erased") && !out.contains("Body of alpha") && !out.contains("the alpha note"), "{out}");
}

#[test]
fn writing_over_a_deleted_name_brings_a_new_note() {
    let r = root("again");
    assert!(kept(&r.0, &["delete", "alpha"], "").0);
    let (ok, _, err) = kept(&r.0, &["write", "fam/proj", "alpha", "--type", "project", "--description", "another one"], "Something else.");
    assert!(ok, "{err}");
    let now = read(&r.0, "fam/proj/alpha");
    assert!(now.contains("status: active") && now.ends_with("\n\nSomething else.\n"), "{now}");
    assert!(hot(&r.0).contains("- alpha: another one"));
}

#[test]
fn a_conflict_is_announced_by_read_and_cleared_by_edit() {
    let r = root("conflict");
    let (revision, text) = opened(&r.0, "alpha");
    for word in ["One", "Two"] {
        assert!(kept(&r.0, &["edit", "alpha", "--rev", &revision], &text.replace("Body", word)).0);
    }
    let (_, out, _) = kept(&r.0, &["read", "alpha"], "");
    assert!(out.starts_with("in conflict: ") && out.contains("Two of alpha"), "{out}");
    let (_, out, _) = kept(&r.0, &["history", "alpha"], "");
    assert_eq!(out.matches(", in conflict").count(), 2, "{out}");
    assert!(out.contains("One of alpha") && out.contains("Two of alpha"));
    let (revision, text) = opened(&r.0, "alpha");
    assert!(kept(&r.0, &["edit", "alpha", "--rev", &revision], &text.replace("Two", "One and two")).0);
    let (_, out, _) = kept(&r.0, &["read", "alpha"], "");
    assert!(out.starts_with("---\nname: alpha") && out.contains("One and two of alpha"), "{out}");
}

/// The error says to add `--project`: every command that can give it takes it.
#[test]
fn a_name_that_two_notes_have_is_settled_by_the_project() {
    let r = root("homonyms");
    for (project, name) in [("work/shop", "deploy"), ("work/site", "deploy"), ("work/site", "server")] {
        assert!(kept(&r.0, &["write", project, name, "--type", "project", "--description", name, "--force"], &format!("{name} of {project}.")).0);
    }
    for args in [&["link", "deploy", "server"][..], &["why", "deploy"]] {
        let (ok, _, err) = kept(&r.0, args, "");
        assert!(!ok && err.contains("add --project"), "{args:?}: {err}");
        let (ok, out, err) = kept(&r.0, &[args, &["--project", "work/shop"]].concat(), "");
        assert!(ok && out.contains("work/shop/deploy.md"), "{args:?}: {out}{err}");
    }
    // The other one is in another project, which is not the one that was given.
    assert!(kept(&r.0, &["read", "server"], "").1.contains("[[deploy]]"));
}

/// Somebody who tries it on another folder has to find their memory again.
#[test]
fn another_root_says_where_the_one_before_was() {
    let r = root("root-before");
    let [first, second] = ["it's my memory", "other"].map(|name| r.0.join(name).display().to_string());
    let said = |args: &[&str]| {
        let (ok, out, err) = kept(&r.0, args, "");
        assert!(ok, "{err}");
        out
    };
    let pointer = || std::fs::read_to_string(r.0.join("home/.kept/root")).unwrap();
    for again in [&first, &format!("{first}/")] {
        assert!(!said(&["init", again, "--no-download"]).contains("goes back"), "nothing was there, or the same folder");
    }
    for args in [&["init", &second, "--no-download"][..], &["config", "root", &second]] {
        said(&["config", "root", &first]);
        let out = said(args);
        let back = out.split('`').nth(1).unwrap_or_else(|| panic!("{out}"));
        assert!(out.contains(&format!("the notes were in {first}")) && back.starts_with("kept config root "), "{out}");
        // The command that is given, as a shell reads it.
        let taken = Command::new("sh").args(["-c", &format!("printf %s {}", back.trim_start_matches("kept config root "))]).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&taken.stdout), first);
        assert_eq!(pointer().trim(), second);
    }
}

#[test]
fn a_folder_of_notes_asks_for_the_import_and_an_empty_one_is_a_new_memory() {
    let r = folder("markdown");
    for args in [
        &["read", "alpha"][..],
        &["append", "alpha"],
        &["verify", "alpha"],
        &["edit", "alpha"],
        &["delete", "alpha"],
        &["history", "alpha"],
        &["regen"],
        &["asks", "alpha", "why?"],
        &["link", "alpha", "beta"],
    ] {
        let (ok, _, err) = kept(&r.0, args, "text");
        assert!(!ok && err.contains("run `kept import`"), "{args:?}: {err}");
    }
    assert!(kept(&r.0, &["init", r.0.to_str().unwrap(), "--no-download"], "").0);
    assert!(!Store::path(&r.0).exists(), "a folder of notes is not hidden behind an empty database");

    let new = r.0.join("new");
    for command in [&["init", new.to_str().unwrap(), "--no-download"][..], &["import"]] {
        let _ = std::fs::remove_dir_all(&new);
        std::fs::create_dir_all(&new).unwrap();
        let (ok, out, err) = kept(&new, command, "");
        assert!(ok, "{out}{err}");
        assert!(kept(&new, &["write", "fam/proj", "first", "--type", "project", "--description", "d"], "A first note.").0);
        assert!(kept(&new, &["read", "first"], "").1.contains("A first note."));
    }
}

#[test]
fn asking_what_a_command_does_does_not_run_it() {
    let r = folder("help");
    for command in ["init", "index", "search", "stop", "write", "import", "edit", "delete", "help"] {
        for flag in ["--help", "-h"] {
            let (ok, out, err) = kept(&r.0, &[command, flag], "");
            assert!(ok && out.contains("local memory for coding agents"), "{command} {flag}: {out}{err}");
        }
    }
    assert!(!r.0.join(".kept").exists(), "nothing was written");
}

/// `kept setup claude-code` with a home of its own and a `claude` that only takes notes.
fn setup(root: &Path, plugins: bool) -> (String, serde_json::Value) {
    use std::os::unix::fs::PermissionsExt;
    let (home, bin) = (root.join("home"), root.join("bin"));
    std::fs::create_dir_all(home.join(".claude")).unwrap();
    std::fs::create_dir_all(&bin).unwrap();
    let settings = home.join(".claude/settings.json");
    let before = r#"{"theme": "dark", "hooks": {"UserPromptSubmit": [
        {"hooks": [{"type": "command", "command": "/usr/local/bin/kept hook", "timeout": 15}]},
        {"hooks": [{"type": "command", "command": "other hook"}, {"type": "command", "command": "kept hook"}]}]}}"#;
    std::fs::write(&settings, before).unwrap();
    let refuses = if plugins { "[ \"$2\" = get ] && cat \"$HOME/server\" 2>/dev/null\n" } else { "[ \"$1\" = plugin ] && exit 1\n" };
    std::fs::write(bin.join("claude"), format!("#!/bin/sh\necho \"$@\" >> {}\n{refuses}exit 0\n", root.join("asked").display())).unwrap();
    std::fs::set_permissions(bin.join("claude"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_kept"))
        .args(["setup", "claude-code"])
        .env("HOME", &home)
        .env("KEPT_ROOT", root)
        .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    (std::fs::read_to_string(root.join("asked")).unwrap(), serde_json::from_str(&std::fs::read_to_string(settings).unwrap()).unwrap())
}

#[test]
fn setting_up_the_plugin_removes_what_an_older_version_wired_and_nothing_else() {
    let r = root("setup-plugin");
    let (asked, settings) = setup(&r.0, true);
    assert!(asked.contains("plugin install kept@kept") && asked.contains("mcp remove --scope user kept"), "{asked}");
    assert_eq!(settings["theme"], "dark");
    let order: Vec<&String> = settings.as_object().unwrap().keys().collect();
    assert_eq!(order, ["theme", "hooks"], "the settings keep the order of their author");
    let hooks = settings["hooks"]["UserPromptSubmit"].to_string();
    assert!(hooks.contains("other hook") && !hooks.contains("kept hook"), "{hooks}");
    // The plugin finds the program from an application with nothing on its `PATH`.
    let plugin = |args: &[&str]| {
        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("plugins/kept/kept.sh");
        Command::new("/bin/sh").arg(script).args(args).env("HOME", r.0.join("home")).env("PATH", "/usr/bin:/bin").output().unwrap()
    };
    let link = r.0.join("home/.kept/bin/kept");
    assert_eq!(std::fs::read_link(&link).unwrap(), Path::new(env!("CARGO_BIN_EXE_kept")));
    let usual = ["/opt/homebrew/bin/kept", "/usr/local/bin/kept", "/home/linuxbrew/.linuxbrew/bin/kept"];
    if usual.iter().any(|p| Path::new(p).exists()) {
        return; // this machine has its own
    }
    assert!(String::from_utf8_lossy(&plugin(&["version"]).stdout).starts_with("kept "));
    std::fs::remove_file(link).unwrap();
    let silent = plugin(&["hook", "--tools"]);
    assert!(silent.status.success() && silent.stdout.is_empty() && silent.stderr.is_empty(), "a hook without the program holds nobody");
    assert!(!plugin(&["mcp"]).status.success());
}

#[test]
fn a_server_registered_by_hand_with_its_own_settings_is_not_removed() {
    let r = root("setup-env");
    std::fs::create_dir_all(r.0.join("home")).unwrap();
    std::fs::write(r.0.join("home/server"), "  Environment:\n    KEPT_ROOT=/somewhere\n").unwrap();
    let (asked, _) = setup(&r.0, true);
    assert!(asked.contains("mcp get kept") && !asked.contains("mcp remove"), "{asked}");
}

#[test]
fn without_a_model_a_question_in_two_languages_searches_the_words_of_both() {
    let r = root("other");
    let call = |arguments: &str| {
        let line = format!("{{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{{\"name\":\"search\",\"arguments\":{arguments}}}}}\n");
        kept(&r.0, &["mcp"], &line).1
    };
    assert!(call(r#"{"query": "zzz body", "other": "planificateur"}"#).contains("beta.md"));
}

#[test]
fn without_plugins_the_hook_stays() {
    let r = root("setup-by-hand");
    let (asked, settings) = setup(&r.0, false);
    assert!(!asked.contains("mcp remove"), "{asked}");
    assert!(settings["hooks"]["UserPromptSubmit"].to_string().contains("kept hook"));
}

#[test]
fn an_answer_without_a_model_says_how_to_install_it() {
    let r = root("answer");
    let (ok, _, err) = kept(&r.0, &["answer", "what is beta"], "");
    assert!(!ok && err.contains("`kept init` installs it"), "{err}");
}

/// `kept setup <tool>` in a home of its own.
fn setup_agent(root: &Path, tool: &str) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_kept"))
        .args(["setup", tool])
        .env("HOME", root.join("home"))
        .env("KEPT_ROOT", root)
        .env_remove("XDG_CONFIG_HOME")
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// The files under a directory, with their content.
fn files_of(dir: &Path) -> std::collections::BTreeMap<PathBuf, Vec<u8>> {
    let mut found = std::collections::BTreeMap::new();
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        match entry.path() {
            p if p.is_symlink() => {}
            p if p.is_dir() => found.extend(files_of(&p)),
            p => drop(found.insert(p.clone(), std::fs::read(p).unwrap())),
        }
    }
    found
}

#[test]
fn setting_up_an_agent_adds_its_hook_and_skill_once_and_keeps_what_was_there() {
    let r = root("setup-agents");
    let home = r.0.join("home");
    let text = |home: &Path, file: &str| std::fs::read_to_string(home.join(file)).unwrap();
    let before = [
        (".config/opencode/opencode.json", r#"{"theme": "dark", "plugins": ["mine"], "mcp": {"servers": {"other": {"type": "local", "command": ["x"]}}}}"#),
        (".config/opencode/plugins/mine.js", "export default {}\n"),
        (".codex/hooks.json", r#"{"hooks": {"Stop": [{"hooks": [{"type": "command", "command": "mine"}]}]}}"#),
        (".gemini/settings.json", r#"{"theme": "dark", "hooks": {"BeforeAgent": [{"hooks": [{"type": "command", "command": "mine"}]}]}}"#),
    ];
    for (path, content) in before {
        std::fs::create_dir_all(home.join(path).parent().unwrap()).unwrap();
        std::fs::write(home.join(path), content).unwrap();
    }
    let tools = ["opencode", "codex", "gemini", "cursor"];
    for tool in tools {
        setup_agent(&r.0, tool);
    }
    let after = files_of(&home);
    for tool in tools {
        setup_agent(&r.0, tool);
    }
    assert_eq!(files_of(&home), after, "a second run changes nothing and saves no other copy");

    let json = |path: &str| serde_json::from_str::<serde_json::Value>(&text(&home, path)).unwrap();
    let config = json(".config/opencode/opencode.json");
    assert_eq!((&config["theme"], &config["plugins"]), (&"dark".into(), &serde_json::json!(["mine"])));
    assert_eq!(config["mcp"]["servers"]["other"]["command"][0], "x");
    assert_eq!(config["mcp"]["servers"]["kept"]["command"][1], "mcp");
    assert_eq!(text(&home, ".config/opencode/plugins/mine.js"), "export default {}\n");
    assert!(text(&home, ".config/opencode/plugins/kept.js").contains("kept.sh"));
    let saved: Vec<&PathBuf> = after.keys().filter(|p| p.to_string_lossy().contains("opencode.json.bak.")).collect();
    assert_eq!(after[saved[0]], before[0].1.as_bytes());

    let skill = text(&home, ".agents/skills/kept-memory/SKILL.md");
    assert!(skill.starts_with("---\nname: kept-memory\ndescription: ") && !skill.contains("mcp__"), "{skill}");

    let codex = json(".codex/hooks.json");
    assert_eq!(codex["hooks"]["Stop"][0]["hooks"][0]["command"], "mine");
    assert_eq!(codex["hooks"]["SessionStart"][0]["matcher"], "compact|clear");
    let gemini = json(".gemini/settings.json");
    assert_eq!(gemini["hooks"]["BeforeAgent"].as_array().unwrap().len(), 2);
    assert_eq!(gemini["mcpServers"]["kept"]["args"][0], "mcp");
    // What the hook runs finds the program.
    let command = codex["hooks"]["UserPromptSubmit"][0]["hooks"][0]["command"].as_str().unwrap();
    let run = Command::new("/bin/sh")
        .args(["-c", command])
        .env("HOME", &home)
        .env("KEPT_ROOT", &r.0)
        .env("PATH", "/usr/bin:/bin")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
}

#[test]
fn gemini_is_answered_in_json() {
    let r = root("gemini-hook");
    let input = r#"{"hook_event_name": "BeforeAgent", "session_id": "s", "prompt": "a question long enough to be searched"}"#;
    // Without a model the hook says so, which is enough to see the shape of what it says.
    let (ok, out, _) = kept(&r.0, &["hook"], input);
    let reply: serde_json::Value = serde_json::from_str(&out).expect(&out);
    assert!(ok && reply["hookSpecificOutput"]["additionalContext"].as_str().unwrap().starts_with("<working-memory>"), "{out}");
}

#[test]
fn the_opencode_plugin_gives_each_message_its_passages_and_never_holds_it() {
    use std::os::unix::fs::PermissionsExt;
    if Command::new("node").arg("--version").output().is_err() {
        return; // nothing here runs JavaScript
    }
    let r = root("plugin");
    setup_agent(&r.0, "opencode");
    let bin = r.0.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let asked = r.0.join("asked");
    let stub = format!(
        "#!/bin/sh\ninput=$(cat)\necho \"$* $input\" >> {}\ncase $input in *slow*) sleep 30;; *nothing*) ;; *) echo 'PASSAGES é';; esac\n",
        asked.display()
    );
    std::fs::write(bin.join("kept"), stub).unwrap();
    std::fs::set_permissions(bin.join("kept"), std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::copy(r.0.join("home/.config/opencode/plugins/kept.js"), r.0.join("plugin.mjs")).unwrap();
    std::fs::write(
        r.0.join("test.mjs"),
        r#"import assert from "node:assert"
import { rmSync } from "node:fs"
import plugin from "./plugin.mjs"
const hooks = {}
await plugin.setup({ session: { hook: async (name, run) => void (hooks[name] = run) } })
const ask = async (text) => {
  const event = { sessionID: "ses_1", prompt: { text } }
  await hooks.prompt(event)
  assert.equal(event.prompt.text, text)
  return event.metadata?.kept
}
assert.equal(await ask("first"), "PASSAGES é")
assert.equal(await ask("nothing"), undefined)
const started = Date.now()
assert.equal(await ask("slow"), undefined)
assert.ok(Date.now() - started < 9000)
const event = { messages: [{ content: [], metadata: { kept: "P" } }, { content: [] }] }
hooks.context(event)
assert.deepEqual(event.messages.map((m) => m.content), [[{ type: "text", text: "P" }], []])
await hooks.compaction({ sessionID: "ses_1" })
rmSync(process.env.HOME + "/.kept/kept.sh")
assert.equal(await ask("no program"), undefined)
"#,
    )
    .unwrap();
    let out = Command::new("node")
        .arg(r.0.join("test.mjs"))
        .env("HOME", r.0.join("home"))
        .env("PATH", format!("{}:{}", bin.display(), std::env::var("PATH").unwrap()))
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let asked = std::fs::read_to_string(asked).unwrap();
    assert!(asked.contains(r#"hook --tools {"session_id":"ses-1","cwd":"/"#) && asked.contains(r#"","prompt":"first"}"#), "{asked}");
    assert!(asked.contains(r#"","hook_event_name":"SessionStart"}"#), "{asked}");
}

#[test]
fn a_memory_without_a_database_says_what_to_run() {
    let r = folder("not-imported");
    // A model that looks complete: the memory is what is missing.
    let model = r.0.join("model");
    std::fs::create_dir_all(&model).unwrap();
    std::fs::write(model.join("model.onnx"), "").unwrap();
    let library = r.0.join("library");
    std::fs::write(&library, "").unwrap();
    let run = |args: &[&str], stdin: &str| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_kept"));
        command.args(args).env("KEPT_ROOT", &r.0).env("KEPT_MODEL", &model).env("ORT_DYLIB_PATH", &library).env("KEPT_NO_DAEMON", "1");
        let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        std::io::Write::write_all(&mut child.stdin.take().unwrap(), stdin.as_bytes()).unwrap();
        let out = child.wait_with_output().unwrap();
        (out.status.success(), String::from_utf8_lossy(&[out.stdout, out.stderr].concat()).into_owned())
    };
    for args in [&["search", "beta"][..], &["answer", "beta"], &["context", "beta"], &["index"], &["learn"], &["serve"]] {
        let (ok, said) = run(args, "");
        assert!(!ok && said.contains("run `kept import`"), "{args:?}: {said}");
    }
    // The hook does not fail, and says it once in a conversation.
    let prompt = |session: &str| format!(r#"{{"session_id": "{session}", "prompt": "what do the notes say about beta and the others"}}"#);
    let (ok, said) = run(&["hook"], &prompt("one"));
    assert!(ok && said.starts_with("<working-memory>") && said.contains("run `kept import`"), "{said}");
    assert_eq!(run(&["hook"], &prompt("one")), (true, String::new()));
    assert!(run(&["hook"], &prompt("two")).1.contains("run `kept import`"));
}

/// What is learned is searched for later, shown by `learn --show` and copied with the rest: a
/// secret has no more business there than in a note.
#[test]
fn a_secret_is_refused_in_a_query_that_is_learned() {
    let r = folder("learn-secret");
    assert!(kept(&r.0, &["import"], "").0);
    let secret = format!("ghp_{}", "aB3dE6gH9jK2mN5pQ8sT1vW4yZ7cF0hL2nR5");
    let (ok, out, err) = kept(&r.0, &["learn", &format!("why does {secret} fail"), "alpha"], "");
    assert!(!ok && err.contains("secret") && !out.contains(&secret) && !err.contains(&secret), "{out}{err}");
    let call = format!(
        r#"{{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{{"name":"learn","arguments":{{"query":"why does {secret} fail","name":"alpha"}}}}}}"#
    );
    let (_, out, _) = kept(&r.0, &["mcp"], &(call + "\n"));
    assert!(out.contains("secret") && !out.contains(&secret), "{out}");
    let store = Store::open(&r.0).unwrap();
    assert!(store.feedback().unwrap().is_empty());
    assert!(kept(&r.0, &["learn", "why does alpha fail", "alpha"], "").0);
}

/// The database is for its owner only, and so is every text that leaves it.
#[test]
fn what_is_written_next_to_the_database_is_for_its_owner_only() {
    use std::os::unix::fs::PermissionsExt;
    let r = folder("modes");
    // As a version before left it, for everybody to read.
    std::fs::write(r.0.join("fam/proj/MEMORY.md"), "- older\n").unwrap();
    std::fs::set_permissions(r.0.join("fam/proj/MEMORY.md"), std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(kept(&r.0, &["import"], "").0);
    assert!(kept(&r.0, &["write", "new/place", "gamma", "--type", "project", "--description", "d"], "Text.").0);
    let out = r.0.join("elsewhere/export");
    assert!(kept(&r.0, &["export", out.to_str().unwrap()], "").0);
    let mode = |path: &Path| std::fs::metadata(path).unwrap_or_else(|e| panic!("{}: {e}", path.display())).permissions().mode() & 0o777;
    for file in [r.0.join("fam/proj/MEMORY.md"), r.0.join("new/place/MEMORY.md"), out.join("fam/proj/alpha.md"), out.join("new/place/gamma.md")] {
        assert_eq!(mode(&file), 0o600, "{}", file.display());
    }
    for dir in [r.0.join("new"), r.0.join("new/place"), out.clone(), out.join("fam"), out.join("fam/proj"), r.0.join(".kept")] {
        assert_eq!(mode(&dir), 0o700, "{}", dir.display());
    }
    // While an editor has it, and when it stays because the text was refused.
    let editor = r.0.join("editor.sh");
    std::fs::write(&editor, format!("#!/bin/sh\nls -l \"$1\" | cut -c1-10 > {}\necho broken > \"$1\"\n", r.0.join("seen").display())).unwrap();
    std::fs::set_permissions(&editor, std::fs::Permissions::from_mode(0o755)).unwrap();
    edited(&r.0, editor.to_str().unwrap());
    assert_eq!(std::fs::read_to_string(r.0.join("seen")).unwrap().trim(), "-rw-------");
    let left: Vec<PathBuf> = std::fs::read_dir(r.0.join(".kept"))
        .unwrap()
        .map(|f| f.unwrap().path())
        .filter(|p| p.file_name().unwrap().to_string_lossy().starts_with("edit-"))
        .collect();
    assert!(left.len() == 1 && mode(&left[0]) == 0o600, "{left:?}");
}
