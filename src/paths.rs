//! Where things live.
//!
//! The root holds the database, its dated copies in `backups/`, and one directory per
//! project with its hot index. What can be made again sits in `<root>/.kept/`. The
//! model is shared across roots under `~/.kept/models/`.

use std::path::{Path, PathBuf};

/// Hugging Face repository of the default model.
pub const DEFAULT_MODEL_REPO: &str = "codexofc/kept-embedding-v1";

/// The default until 0.7.
pub const FORMER_MODEL_REPO: &str = "ibm-granite/granite-embedding-278m-multilingual";

pub fn home() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_default())
}

/// The user-level configuration directory, `~/.kept`.
pub fn config_dir() -> PathBuf {
    home().join(".kept")
}

/// The notes directory: `KEPT_ROOT`, else the path written by `kept init` in
/// `~/.kept/root`, else `~/kept`.
pub fn root() -> PathBuf {
    if let Ok(r) = std::env::var("KEPT_ROOT") {
        return PathBuf::from(r);
    }
    // Set by cargo, see `.cargo/config.toml`: no test falls on the notes of who runs it.
    assert!(std::env::var_os("KEPT_NO_DEFAULT_ROOT").is_none(), "KEPT_ROOT is not set, and the default memory is not for a test: say which one");
    if let Ok(pointer) = std::fs::read_to_string(config_dir().join("root")) {
        let p = pointer.trim();
        if !p.is_empty() {
            return PathBuf::from(p);
        }
    }
    home().join("kept")
}

/// Makes a folder, and those above it that are missing, for this user alone.
pub fn own_dir(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)
}

/// Writes a file that only this user can read, also when it was there for everybody.
pub fn own_file(file: &Path, text: &str) -> std::io::Result<()> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    // Closed to the others before the text is in it.
    let mut open = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(file)?;
    open.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    std::io::Write::write_all(&mut open, text.as_bytes())
}

/// Derived state of a root: index, caches, logs, socket.
pub fn state_dir(root: &Path) -> PathBuf {
    root.join(".kept")
}

/// Where an import puts the markdown files of a root once they are in its database.
pub const ORIGINALS: &str = "before-kept-db";

/// Where the menu bar writes the notes to have them read: a folder of its own for each user
/// and root, so that the next start finds what a killed one left.
pub fn reading_copies(root: &Path) -> PathBuf {
    // SAFETY: getuid only reads the identity of the process.
    let user = unsafe { libc::getuid() };
    std::env::temp_dir().join(format!("kept-read-{user}-{:x}", crate::store::text_hash(&root.to_string_lossy())))
}

/// The file of one note there. A name is not a path: nothing in it may leave the folder, hide
/// the file or be too long.
pub fn reading_copy(root: &Path, key: &str) -> PathBuf {
    let plain = |c: char| c.is_alphanumeric() || "-_.".contains(c);
    let name = crate::store::event::name_of(key);
    let safe: String = name.chars().map(|c| if plain(c) { c } else { '-' }).skip_while(|c| *c == '.').take(48).collect();
    reading_copies(root).join(format!("{safe}-{:08x}.md", crate::store::text_hash(key) as u32))
}

/// The file, in the state of a root, where `kept edit` opens a note.
pub fn edit_file(name: &str) -> String {
    format!("edit-{name}-{}.md", std::process::id())
}

/// Whether a file is one of those, left by an edit that was refused.
pub fn is_edit_of(file: &str, name: &str) -> bool {
    let process = file.strip_prefix(&format!("edit-{name}-")).and_then(|rest| rest.strip_suffix(".md"));
    process.is_some_and(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
}

/// The model directory: `KEPT_MODEL`, else the default model under `~/.kept/models/`. Who has
/// the former default and not this one keeps it until `kept init` brings the new one.
pub fn model_dir() -> PathBuf {
    let (default, former) = (model_dir_of(DEFAULT_MODEL_REPO), model_dir_of(FORMER_MODEL_REPO));
    let there = crate::install::has_model;
    let default = || if !there(&default) && there(&former) { former } else { default };
    std::env::var("KEPT_MODEL").map_or_else(|_| default(), PathBuf::from)
}

/// Path of a note relative to the root. This is its identity, never its `name`
/// field, which two projects may share.
pub fn relative(file: &Path, root: &Path) -> String {
    file.strip_prefix(root).unwrap_or(file).to_string_lossy().into_owned()
}

/// Hugging Face repository of the long-context multilingual ModernBERT model.
pub const ALT_MODEL_REPO: &str = "ibm-granite/granite-embedding-97m-multilingual-r2";

/// Directory of a model repository under `~/.kept/models/`.
pub fn model_dir_of(repo: &str) -> PathBuf {
    config_dir().join("models").join(repo.rsplit('/').next().unwrap_or(repo))
}

/// The long-context ModernBERT model, for tests and the model choice.
pub fn alt_model_dir() -> PathBuf {
    std::env::var("KEPT_MODEL_ALT").map(PathBuf::from).unwrap_or_else(|_| model_dir_of(ALT_MODEL_REPO))
}
