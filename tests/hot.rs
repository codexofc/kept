//! The hot index: strata by type, archived notes excluded and counted, compaction
//! under the bound, shared section of the family.
mod common;

use common::write;
use kept::hot::{projects, refresh, render, BOUND};
use kept::store::event::{Content, Kind, Status};
use kept::store::{Entry, Store};
use std::path::PathBuf;

struct Memory(PathBuf, Store);

impl Drop for Memory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl Memory {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("kept-hot-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let store = Store::open(&root).unwrap();
        Memory(root, store)
    }

    /// Notes as `(key, type, status, verified)`, described over `long` characters more.
    fn add<'a>(&mut self, notes: impl IntoIterator<Item = (&'a str, &'a str, Status, &'a str)>, long: usize) {
        let mut writes = Vec::new();
        for (key, kind, status, verified) in notes {
            let description = format!("Description of {}{}", key.rsplit('/').next().unwrap(), "x".repeat(long));
            let content = Content { description, kind: kind.into(), verified: Some(verified.into()), body: "body\n".into(), ..Content::default() };
            writes.push((key.to_string(), Kind::Put(content)));
            writes.push((key.to_string(), Kind::Status(status)));
        }
        write(&mut self.1, &writes, None).unwrap();
    }

    fn all(&self) -> Vec<Entry> {
        self.1.all().unwrap()
    }
}

#[test]
fn strata_archived_and_shared_notes_are_rendered_in_order() {
    let mut m = Memory::new("strata");
    let archived = Status::Archived { by: None };
    m.add(
        [
            ("fam/proj/rule", "feedback", Status::Active, "2026-09-01"),
            ("fam/proj/ref", "reference", Status::Active, "2026-09-01"),
            ("fam/proj/work", "project", Status::Active, "2026-09-01"),
            ("fam/proj/old", "project", archived, "2026-01-01"),
            ("fam/project-two/other", "project", Status::Active, "2026-09-01"),
            ("fam/common/shared", "reference", Status::Active, "2026-09-01"),
        ],
        0,
    );
    let text = render(&m.all(), "fam/proj");
    let pos = |s: &str| text.find(s).unwrap_or_else(|| panic!("{s} missing in:\n{text}"));
    assert!(pos("`kept read <name>`") < pos("## Durable knowledge"), "it says how to open a note");
    assert!(pos("## Durable knowledge") < pos("## Ways of working"));
    assert!(pos("## Ways of working") < pos("## Projects"));
    assert!(pos("## Projects") < pos("## Shared by fam"));
    assert!(text.contains("\n- shared: Description of shared\n") && text.contains("\n- work: Description of work\n"), "{text}");
    assert!(!text.contains("- old") && !text.contains(".md"), "neither an archived note nor a file: {text}");
    assert!(!text.contains("other"), "a project whose name starts the same is another one");
    assert!(text.contains("<!-- 1 archived note(s)"));
    assert_eq!(projects(&m.all()), ["fam/common", "fam/proj", "fam/project-two"]);
    assert!(!render(&m.all(), "fam/common").contains("## Shared"), "the shared project does not include itself");
}

#[test]
fn an_overflowing_index_drops_the_oldest_project_notes_first() {
    let mut m = Memory::new("bound");
    let names: Vec<(String, String)> = (0..200).map(|i| (format!("fam/proj/work-{i:03}"), format!("2026-{:02}-{:02}", 1 + i % 12, 1 + i % 28))).collect();
    m.add(names.iter().map(|(key, verified)| (key.as_str(), "project", Status::Active, verified.as_str())), 150);
    m.add([("fam/proj/rule", "feedback", Status::Active, "2026-09-01")], 0);
    let text = render(&m.all(), "fam/proj");
    assert!(text.len() <= BOUND, "index at {} bytes", text.len());
    assert!(text.contains("left out of the hot index"));
    assert!(text.contains("- rule: "), "a way of working never leaves");
    assert!(text.contains("work-011") || text.contains("work-023"), "a recent note must stay");
    assert!(!text.contains("- work-000:"), "the oldest must leave first");
}

#[test]
fn once_the_projects_are_gone_references_leave_then_ways_of_working() {
    let mut m = Memory::new("durable");
    for (kind, count) in [("project", 5), ("reference", 150), ("feedback", 60)] {
        let names: Vec<(String, String)> =
            (0..count).map(|i| (format!("fam/proj/{kind}-{i:03}"), format!("2026-{:02}-{:02}", 1 + i / 28, 1 + i % 28))).collect();
        m.add(names.iter().map(|(key, verified)| (key.as_str(), kind, Status::Active, verified.as_str())), 150);
    }
    m.add([("fam/proj/me", "user", Status::Active, "2020-01-01"), ("fam/common/shared", "reference", Status::Active, "2020-01-01")], 0);
    let text = render(&m.all(), "fam/proj");
    assert!(text.len() <= BOUND, "index at {} bytes", text.len());
    assert!(!text.contains("- project-"), "ongoing projects leave first");
    assert!(!text.contains("- reference-000:"), "then the oldest reference");
    assert!(text.contains("- reference-149:"), "the newest reference stays while there is room");
    assert!(text.contains("- feedback-000:"), "a way of working outlives every reference");
    assert!(text.contains("- me: ") && text.contains("- shared: "), "user and shared notes never leave");
    let listed = text.lines().filter(|l| l.starts_with("- ") && l.contains(": Description")).count();
    assert!(text.contains(&format!("- {} older notes left out of the hot index", 217 - listed)), "the count covers every type");
}

#[test]
fn a_shared_note_reaches_the_index_of_every_project_of_its_family() {
    let mut m = Memory::new("refresh");
    m.add([("fam/proj/a", "project", Status::Active, "2026-09-01"), ("other/proj/b", "project", Status::Active, "2026-09-01")], 0);
    let read = |m: &Memory, project: &str| std::fs::read_to_string(m.0.join(project).join("MEMORY.md")).unwrap_or_default();
    let root = m.0.clone();
    assert_eq!(refresh(&mut m.1, &root, None).unwrap().len(), 2);
    assert!(read(&m, "fam/proj").contains("- a: ") && read(&m, "other/proj").contains("- b: "));

    m.add([("fam/common/shared", "reference", Status::Active, "2026-09-01")], 0);
    let written: Vec<String> = refresh(&mut m.1, &root, Some("fam/common")).unwrap().into_iter().map(|(p, _)| p).collect();
    assert_eq!(written, ["fam/common", "fam/proj"]);
    assert!(read(&m, "fam/proj").contains("- shared: "));

    // The last note of a project goes: its index says so. A project that never was has none.
    write(&mut m.1, &[("other/proj/b".into(), Kind::Status(Status::Deleted))], None).unwrap();
    refresh(&mut m.1, &root, Some("other/proj")).unwrap();
    assert!(!read(&m, "other/proj").contains("- b: ") && root.join("other/proj/MEMORY.md").exists());
    refresh(&mut m.1, &root, Some("fam/typo")).unwrap();
    assert!(!root.join("fam/typo").exists());
}
