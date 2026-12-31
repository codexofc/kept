//! Downloads, without a network: curl reads `file://` just as well.
use kept::install::{files, sha256_of, Download};
use std::path::{Path, PathBuf};

fn scratch(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("kept-install-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// SHA-256 of "abc", from FIPS 180-2.
const ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

fn from(source: &Path, sha256: &'static str) -> [Download; 1] {
    [Download { url: Box::leak(format!("file://{}", source.display()).into_boxed_str()), file: "sub/model.onnx", sha256 }]
}

fn left_in(dir: &Path) -> usize {
    std::fs::read_dir(dir.join("sub")).map_or(0, |d| d.count())
}

#[test]
fn a_checked_file_takes_its_place_and_is_not_fetched_again() {
    let d = scratch("good");
    let source = d.join("source");
    std::fs::write(&source, "abc").unwrap();
    assert_eq!(sha256_of(&source).unwrap(), ABC);
    files(&from(&source, ABC), &d, &|_| {}).unwrap();
    assert_eq!(std::fs::read_to_string(d.join("sub/model.onnx")).unwrap(), "abc");
    std::fs::remove_file(&source).unwrap();
    let said = std::cell::RefCell::new(String::new());
    files(&from(&source, ABC), &d, &|line| said.borrow_mut().push_str(line)).unwrap();
    assert!(said.borrow().contains("already present"), "{said:?}");
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn a_file_with_another_fingerprint_is_refused_and_leaves_nothing() {
    let d = scratch("bad");
    let source = d.join("source");
    std::fs::write(&source, "abd").unwrap();
    let error = files(&from(&source, ABC), &d, &|_| {}).unwrap_err();
    assert!(error.contains("not the file expected"), "{error}");
    assert_eq!(left_in(&d), 0);
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn a_damaged_file_is_replaced() {
    let d = scratch("damaged");
    let source = d.join("source");
    std::fs::write(&source, "abc").unwrap();
    std::fs::create_dir_all(d.join("sub")).unwrap();
    std::fs::write(d.join("sub/model.onnx"), "ab").unwrap();
    files(&from(&source, ABC), &d, &|_| {}).unwrap();
    assert_eq!(std::fs::read_to_string(d.join("sub/model.onnx")).unwrap(), "abc");
    assert_eq!(left_in(&d), 1);
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn an_interrupted_download_goes_on_from_where_it_stopped() {
    let d = scratch("resumed");
    let source = d.join("source");
    std::fs::write(&source, "abc").unwrap();
    std::fs::create_dir_all(d.join("sub")).unwrap();
    // The beginning, the whole of it, and something else: the last one starts over.
    for begun in ["ab", "abc", "zzz", "far too long to be the beginning"] {
        std::fs::write(d.join("sub/model.onnx.part"), begun).unwrap();
        files(&from(&source, ABC), &d, &|_| {}).unwrap();
        assert_eq!((std::fs::read_to_string(d.join("sub/model.onnx")).unwrap().as_str(), left_in(&d)), ("abc", 1), "{begun}");
        std::fs::remove_file(d.join("sub/model.onnx")).unwrap();
    }
    // Without a network, what was begun waits for the next time.
    std::fs::write(d.join("sub/model.onnx.part"), "ab").unwrap();
    std::fs::rename(&source, d.join("away")).unwrap();
    assert!(files(&from(&source, ABC), &d, &|_| {}).unwrap_err().contains("download failed"));
    assert_eq!(std::fs::read_to_string(d.join("sub/model.onnx.part")).unwrap(), "ab");
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn a_download_that_fails_says_what_and_leaves_what_was_there() {
    let d = scratch("absent");
    std::fs::create_dir_all(d.join("sub")).unwrap();
    std::fs::write(d.join("sub/model.onnx"), "older").unwrap();
    let error = files(&from(&d.join("nowhere"), ABC), &d, &|_| {}).unwrap_err();
    assert!(error.contains("download failed") && error.contains("nowhere"), "{error}");
    assert_eq!(std::fs::read_to_string(d.join("sub/model.onnx")).unwrap(), "older");
    assert_eq!(left_in(&d), 1);
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn every_file_of_the_catalogue_is_pinned() {
    for list in kept::models::KNOWN.iter().map(|m| m.files) {
        assert!(list.iter().any(|d| ["model.onnx", kept::models::QUESTIONS].contains(&d.file)));
        for d in list {
            assert!(d.sha256.len() == 64 && d.sha256.bytes().all(|b| b.is_ascii_hexdigit()), "{}", d.url);
            assert!(d.url.starts_with("https://") && !d.url.contains("/main/"), "{}", d.url);
        }
    }
}

#[test]
fn a_model_whose_weights_did_not_arrive_is_missing() {
    let d = scratch("partial").join("granite-embedding-278m-multilingual");
    std::fs::create_dir_all(&d).unwrap();
    assert_eq!(kept::install::missing(&d), Some("the embedding model"));
    std::fs::write(d.join("model.onnx"), "graph").unwrap();
    assert_eq!(kept::install::missing(&d), Some("the embedding model"), "the graph without its weights");
    std::fs::write(d.join("model.onnx.data"), "weights").unwrap();
    assert_ne!(kept::install::missing(&d), Some("the embedding model"));
    std::fs::remove_dir_all(d.parent().unwrap()).unwrap();
}

/// `kept init` with a curl that only writes down what it was asked.
fn init(home: &Path, model: Option<&Path>) -> (String, String) {
    use std::os::unix::fs::PermissionsExt;
    let bin = home.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(bin.join("curl"), "#!/bin/sh\nfor a; do url=$a; done\necho \"$url\" >> \"$HOME/asked\"\nexit 22\n").unwrap();
    std::fs::set_permissions(bin.join("curl"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let library = home.join("library");
    std::fs::write(&library, "").unwrap();
    let mut kept = std::process::Command::new(env!("CARGO_BIN_EXE_kept"));
    match model {
        Some(model) => kept.env("KEPT_MODEL", model),
        None => kept.env_remove("KEPT_MODEL"),
    };
    let out = kept
        .args(["init", &home.join("notes").display().to_string()])
        .env("HOME", home)
        .env_remove("KEPT_ROOT")
        // The root this one writes in its own home is what is tested.
        .env_remove("KEPT_NO_DEFAULT_ROOT")
        .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
        .env("ORT_DYLIB_PATH", &library)
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    (std::fs::read_to_string(home.join("asked")).unwrap_or_default(), String::from_utf8_lossy(&out.stderr).into_owned())
}

#[test]
fn an_update_completes_the_model_in_use_and_no_other() {
    let home = scratch("init-listed");
    let (asked, _) = init(&home, Some(&home.join("models/gte-modernbert-base")));
    assert!(asked.contains("Alibaba-NLP/gte-modernbert-base"), "{asked}");
    assert!(!asked.contains("granite"), "another model in its directory: {asked}");
    std::fs::remove_dir_all(&home).unwrap();

    let home = scratch("init-unknown");
    let (asked, error) = init(&home, Some(&home.join("models/my-own")));
    assert_eq!(asked, "", "nothing is written in the directory of a model we do not know");
    assert!(error.contains("--model"), "{error}");
    std::fs::remove_dir_all(&home).unwrap();
}

#[test]
fn the_former_default_model_goes_on_until_the_new_one_is_there() {
    let home = scratch("init-former");
    let models = home.join(".kept/models");
    let former = models.join("granite-embedding-278m-multilingual");
    std::fs::create_dir_all(&former).unwrap();
    for file in ["model.onnx", "model.onnx.data"] {
        std::fs::write(former.join(file), "").unwrap();
    }
    let used = || {
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_kept"))
            .arg("status")
            .env("HOME", &home)
            .env("KEPT_ROOT", home.join("notes"))
            .env_remove("KEPT_MODEL")
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let (asked, _) = init(&home, None);
    assert!(asked.contains("codexofc/kept-embedding-v1") && !asked.contains("ibm-granite"), "{asked}");
    let said = used();
    assert!(said.contains(&format!("model: {}", former.display())) && said.contains("`kept init` brings"), "{said}");
    // Only once all of it is there: an interrupted download changes nothing.
    let new = models.join("kept-embedding-v1");
    std::fs::create_dir_all(&new).unwrap();
    for file in ["notes.onnx", "questions.onnx", "model.onnx.data", "tokenizer.bin"] {
        assert!(used().contains(&format!("model: {}", former.display())), "before {file}");
        std::fs::write(new.join(file), "").unwrap();
    }
    let said = used();
    assert!(said.contains(&format!("model: {}", new.display())) && !said.contains("`kept init` brings"), "{said}");
    std::fs::remove_dir_all(&home).unwrap();
}
