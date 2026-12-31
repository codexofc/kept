//! Where somebody works: the folder a question comes from, and the project it opens.
//!
//! The answer is often in the project that is open, and what its notes share with a question
//! does not say so. The folder is the root of its git repository, the main one for a worktree,
//! or itself. It opens the project of the last note that was written from it. Until there is
//! one, the project whose name is the one of the folder, or of its remote: the same name, or
//! nothing, since the beginning of a name leads to another project.
//!
//! A path says a lot about somebody. It goes to the database and to the warm process of the
//! same user, and is never printed, logged or exported.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Between the parts of a place, on one line.
const PART: char = '\u{1f}';

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Place {
    /// Empty when nobody knows.
    pub root: String,
    /// The name of its first remote.
    remote: String,
}

/// Why a project is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Opened {
    /// A note was written from here.
    Written,
    SameName,
    SameRemote,
}

impl Place {
    pub fn of(folder: &Path) -> Place {
        let Ok(folder) = folder.canonicalize() else { return Place::default() };
        let (root, remote) = match repository(&folder) {
            Some((root, git)) => (root, remote_of(&git).unwrap_or_default()),
            None => (folder, String::new()),
        };
        Place { root: root.to_string_lossy().into_owned(), remote }
    }

    /// On one line, without the characters that cut a request.
    pub fn line(&self) -> String {
        format!("{}{PART}{}", self.root, self.remote).replace(['\n', '\t'], " ")
    }

    pub fn from_line(line: &str) -> Place {
        let (root, remote) = line.split_once(PART).unwrap_or((line, ""));
        Place { root: root.into(), remote: remote.into() }
    }

    /// The project it opens among these, `family/project`, and why. `written` says from where
    /// the last note of a project was written.
    pub fn project<'a>(&self, written: &HashMap<String, String>, projects: &[&'a str]) -> Option<(&'a str, Opened)> {
        if self.root.is_empty() {
            return None;
        }
        if let Some(project) = written.get(&self.root).and_then(|wrote| projects.iter().find(|p| *p == wrote)) {
            return Some((project, Opened::Written));
        }
        let folder = self.root.rsplit('/').next().unwrap_or_default();
        for (name, why) in [(folder, Opened::SameName), (self.remote.as_str(), Opened::SameRemote)] {
            let mut named = projects.iter().filter(|p| !name.is_empty() && plain(p.rsplit('/').next().unwrap_or_default()) == plain(name));
            match (named.next(), named.next()) {
                (Some(project), None) => return Some((project, why)),
                // Two of them: which one is a guess.
                (Some(_), Some(_)) => return None,
                _ => {}
            }
        }
        None
    }
}

/// `My_App`, `my-app` and `my.app` are the same name.
fn plain(name: &str) -> String {
    name.to_lowercase().replace(['_', '.'], "-")
}

/// The root of the repository a folder is in, and its git directory: those of the main one for
/// a worktree. Read from the files, since starting git would cost more than the search.
fn repository(folder: &Path) -> Option<(PathBuf, PathBuf)> {
    let (root, git) = folder.ancestors().map(|dir| (dir, dir.join(".git"))).find(|(_, git)| git.exists())?;
    if git.is_dir() {
        return Some((root.to_path_buf(), git));
    }
    let said = std::fs::read_to_string(&git).ok()?;
    let own = root.join(said.trim().strip_prefix("gitdir:")?.trim());
    // A submodule has no `commondir`, and is a repository of its own.
    let Ok(common) = std::fs::read_to_string(own.join("commondir")) else { return Some((root.to_path_buf(), own)) };
    let common = own.join(common.trim()).canonicalize().ok()?;
    let main = if common.ends_with(".git") { common.parent()?.to_path_buf() } else { common.with_extension("") };
    Some((main, common))
}

/// The last part of the address of `origin`, or of the first remote there is.
fn remote_of(git: &Path) -> Option<String> {
    let config = std::fs::read_to_string(git.join("config")).ok()?;
    let (mut section, mut first) = ("", None);
    for line in config.lines().map(str::trim) {
        if line.starts_with('[') {
            section = line;
        } else if let Some(url) = line.split_once('=').filter(|(key, _)| section.starts_with("[remote ") && key.trim() == "url").map(|(_, url)| url.trim()) {
            let name = url.trim_end_matches('/').rsplit(['/', ':']).next().unwrap_or_default();
            let name = name.strip_suffix(".git").unwrap_or(name).to_string();
            if section == "[remote \"origin\"]" {
                return Some(name);
            }
            first.get_or_insert(name);
        }
    }
    first
}
