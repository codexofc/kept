//! The project that is open where somebody works: found from the folder, never guessed, and
//! only there to move the order.
use kept::place::{Opened, Place};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;

struct Folder(PathBuf);

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn folder(name: &str) -> Folder {
    let d = std::env::temp_dir().join(format!("kept-place-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    Folder(d.canonicalize().unwrap())
}

fn git(dir: &Path, args: &[&str]) {
    let mut git = Command::new("git");
    git.arg("-C").arg(dir).args(["-c", "user.name=t", "-c", "user.email=t@example.org", "-c", "commit.gpgsign=false", "-c", "init.defaultBranch=main"]);
    let out = git.args(args).env("GIT_CONFIG_GLOBAL", "/dev/null").env("GIT_CONFIG_SYSTEM", "/dev/null").output().unwrap();
    assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

fn repository(at: &Path) {
    std::fs::create_dir_all(at.join("src/deep")).unwrap();
    git(at, &["init", "-q"]);
    git(at, &["commit", "-q", "--allow-empty", "-m", "first"]);
}

const PROJECTS: [&str; 5] = ["work/my-app", "work/billing", "home/garden", "work/common", "home/common"];

fn opened(place: &Place) -> Option<(&'static str, Opened)> {
    place.project(&HashMap::new(), &PROJECTS)
}

#[test]
fn a_folder_of_a_repository_is_its_root_and_a_worktree_is_the_main_one() {
    let d = folder("git");
    let main = d.0.join("My_App");
    repository(&main);
    let root = Place::of(&main);
    assert_eq!(root.root, main.to_string_lossy());
    assert_eq!((Place::of(&main.join("src/deep")), opened(&root)), (root.clone(), Some(("work/my-app", Opened::SameName))));

    git(&main, &["worktree", "add", "-q", "../fix-of-the-day", "-b", "fix"]);
    let worktree = d.0.join("fix-of-the-day");
    std::fs::create_dir_all(worktree.join("src")).unwrap();
    assert_eq!((Place::of(&worktree), Place::of(&worktree.join("src"))), (root.clone(), root.clone()));

    // A worktree of a bare repository, which has no folder of its own.
    git(&d.0, &["clone", "-q", "--bare", "My_App", "billing.git"]);
    git(&d.0.join("billing.git"), &["worktree", "add", "-q", "../elsewhere", "main"]);
    assert_eq!(opened(&Place::of(&d.0.join("elsewhere"))), Some(("work/billing", Opened::SameName)));
}

#[test]
fn the_remote_gives_its_name_when_the_folder_does_not() {
    let d = folder("remote");
    let at = d.0.join("checkout-2");
    repository(&at);
    assert_eq!(opened(&Place::of(&at)), None);
    git(&at, &["remote", "add", "backup", "git@example.org:mirror/garden.git"]);
    assert_eq!(opened(&Place::of(&at)), Some(("home/garden", Opened::SameRemote)), "the only one there is");
    git(&at, &["remote", "add", "origin", "https://example.org/team/My.App.git"]);
    assert_eq!(opened(&Place::of(&at)), Some(("work/my-app", Opened::SameRemote)));
}

#[test]
fn without_git_a_folder_is_itself() {
    let d = folder("plain");
    let at = d.0.join("garden");
    std::fs::create_dir_all(at.join("photos")).unwrap();
    assert_eq!(opened(&Place::of(&at)), Some(("home/garden", Opened::SameName)));
    assert_eq!(opened(&Place::of(&at.join("photos"))), None, "nothing says that it is a part of it");
    assert_eq!((opened(&Place::of(&d.0)), Place::of(&d.0.join("nowhere"))), (None, Place::default()));
}

#[test]
fn a_name_that_two_projects_have_or_only_begin_with_opens_nothing() {
    let d = folder("names");
    for name in ["common", "my", "my-app-2", "app", ""] {
        let at = d.0.join(name);
        std::fs::create_dir_all(&at).unwrap();
        assert_eq!(opened(&Place::of(&at)), None, "{name:?}");
    }
}

#[test]
fn where_a_note_was_written_from_says_more_than_a_name() {
    let d = folder("written");
    let at = d.0.join("garden");
    std::fs::create_dir_all(&at).unwrap();
    let place = Place::of(&at);
    let wrote = |project: &str| HashMap::from([(place.root.clone(), project.to_string())]);
    assert_eq!(place.project(&wrote("work/billing"), &PROJECTS), Some(("work/billing", Opened::Written)));
    assert_eq!(place.project(&wrote("work/gone"), &PROJECTS), Some(("home/garden", Opened::SameName)), "that project has no note any more");
    assert_eq!(Place::from_line(&place.line()), place);
    assert_eq!(Place::default().project(&wrote("work/billing"), &PROJECTS), None);
}
