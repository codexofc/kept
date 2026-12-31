//! What Kept downloads, and nothing else: the runtime and the embedding model. Every file
//! is pinned to a revision and checked by its SHA-256 before it takes its place, so a
//! truncated or altered download never reaches the engine. Only `kept init`, the guided
//! setup and `kept models use` come here.

use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::process::Command;

pub struct Download {
    pub url: &'static str,
    /// Where it goes, relative to the directory of the model.
    pub file: &'static str,
    pub sha256: &'static str,
}

/// The official builds of ONNX Runtime, with their library inside the archive.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
const RUNTIME: Option<(Download, &str)> = Some((
    Download {
        url: "https://github.com/microsoft/onnxruntime/releases/download/v1.32.0/onnxruntime-osx-arm64-1.32.0.tgz",
        file: "onnxruntime.tgz",
        sha256: "8ddca23f532b9d4fbb279ba9b08dab6c0ac94fdc9aec2eb44a1db7049216c043",
    },
    "onnxruntime-osx-arm64-1.32.0/lib/libonnxruntime.1.32.0.dylib",
));
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
const RUNTIME: Option<(Download, &str)> = Some((
    Download {
        url: "https://github.com/microsoft/onnxruntime/releases/download/v1.32.0/onnxruntime-linux-x64-1.32.0.tgz",
        file: "onnxruntime.tgz",
        sha256: "bb169b7e374731730d2ae406fb39de7be4b315f413a9132efe896261c31bb503",
    },
    "onnxruntime-linux-x64-1.32.0/lib/libonnxruntime.so.1.32.0",
));
#[cfg(all(target_os = "linux", target_arch = "aarch64"))]
const RUNTIME: Option<(Download, &str)> = Some((
    Download {
        url: "https://github.com/microsoft/onnxruntime/releases/download/v1.32.0/onnxruntime-linux-aarch64-1.32.0.tgz",
        file: "onnxruntime.tgz",
        sha256: "81a46251dd90da4122f4b9ceb4433f836fbc79ee1eddffca7c09033af81a1939",
    },
    "onnxruntime-linux-aarch64-1.32.0/lib/libonnxruntime.so.1.32.0",
));
#[cfg(not(any(all(target_os = "macos", target_arch = "aarch64"), all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64")))))]
const RUNTIME: Option<(Download, &str)> = None;

pub fn sha256_of(file: &Path) -> Result<String, String> {
    let mut hasher = Sha256::new();
    let mut from = std::fs::File::open(file).map_err(|e| format!("{}: {e}", file.display()))?;
    std::io::copy(&mut from, &mut hasher).map_err(|e| format!("{}: {e}", file.display()))?;
    Ok(hasher.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Downloads next to the target, with curl's progress bar, and hands the file over only
/// if it is the expected one.
fn fetch(url: &str, target: &Path, sha256: Option<&str>) -> Result<(), String> {
    if let Some(dir) = target.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let mut aside = target.as_os_str().to_owned();
    aside.push(".part");
    let aside = PathBuf::from(aside);
    let download = |resume: &[&str]| {
        let curl = Command::new("curl").args(["-L", "--fail", "--progress-bar"]).args(resume).arg("-o").arg(&aside).arg(url).status();
        curl.map_err(|e| format!("curl: {e}"))
    };
    // What an interruption left goes on from there, when a hash can tell whether the whole is
    // right. It starts over when the server cannot go on, or when it was not that file.
    let begun = sha256.is_some() && aside.exists();
    let mut status = download(if begun { &["-C", "-"] } else { &[] })?;
    let wrong = |status: &std::process::ExitStatus| match status.success() {
        true => sha256.is_some_and(|expected| sha256_of(&aside).is_ok_and(|got| got != expected)),
        false => matches!(status.code(), Some(22 | 33 | 36)),
    };
    if begun && wrong(&status) {
        let _ = std::fs::remove_file(&aside);
        status = download(&[])?;
    }
    if !status.success() {
        return Err(format!("download failed: {url}"));
    }
    match (sha256, sha256_of(&aside)?) {
        (Some(expected), got) if got != expected => {
            let _ = std::fs::remove_file(&aside);
            Err(format!("{url} is not the file expected (SHA-256 {got}, expected {expected}): nothing was installed"))
        }
        _ => std::fs::rename(&aside, target).map_err(|e| format!("{}: {e}", target.display())),
    }
}

/// Brings a directory level with its list. A file already there and intact is kept.
pub fn files(list: &[Download], dir: &Path, say: &dyn Fn(&str)) -> Result<(), String> {
    for d in list {
        let target = dir.join(d.file);
        if target.exists() && sha256_of(&target)? == d.sha256 {
            say(&format!("{} already present", d.file));
            continue;
        }
        println!("  downloading {}", d.file);
        fetch(d.url, &target, Some(d.sha256))?;
    }
    Ok(())
}

/// A model that is not in the catalogue, from its Hugging Face repository. There is
/// nothing to compare its files with, and the caller says so.
pub fn unlisted(repo: &str, dir: &Path) -> Result<(), String> {
    let at = |file: &str| format!("https://huggingface.co/{repo}/resolve/main/{file}");
    for file in ["config.json", "1_Pooling/config.json"] {
        println!("  downloading {file}");
        fetch(&at(file), &dir.join(file), None)?;
    }
    for file in ["sentence_bert_config.json", "config_sentence_transformers.json", "sentencepiece.bpe.model", "tokenizer.json"] {
        // Absent from many repositories, and the loader names what it misses.
        let _ = fetch(&at(file), &dir.join(file), None);
    }
    for file in ["onnx/model.onnx_data", "onnx/model.onnx"] {
        println!("  downloading {file}");
        let done = fetch(&at(file), &dir.join(file.trim_start_matches("onnx/")), None);
        if file.ends_with(".onnx") {
            done.map_err(|e| format!("{repo} has no onnx/model.onnx ({e})"))?;
        }
    }
    Ok(())
}

/// The ONNX Runtime library, in the place where `runtime::library` looks for it.
pub fn runtime(say: &dyn Fn(&str)) -> Result<(), String> {
    let target = crate::runtime::library();
    if target.exists() {
        say(&format!("ONNX Runtime {} already present", crate::runtime::VERSION));
        return Ok(());
    }
    let Some((archive, member)) = RUNTIME else {
        return Err("there is no official ONNX Runtime for this platform: install one and give its path in ORT_DYLIB_PATH".into());
    };
    let dir = target.parent().ok_or("no directory for ONNX Runtime")?;
    println!("  downloading ONNX Runtime {}", crate::runtime::VERSION);
    let tgz = dir.join(archive.file);
    fetch(archive.url, &tgz, Some(archive.sha256))?;
    let unpacked = Command::new("tar").arg("-xzf").arg(&tgz).arg("-C").arg(dir).arg(member).status();
    let outcome = match unpacked {
        Ok(s) if s.success() => std::fs::rename(dir.join(member), &target).map_err(|e| format!("{}: {e}", target.display())),
        Ok(s) => Err(format!("tar stopped on {}: {s}", tgz.display())),
        Err(e) => Err(format!("tar: {e}")),
    };
    let _ = std::fs::remove_file(&tgz);
    if let Some(top) = member.split('/').next() {
        let _ = std::fs::remove_dir_all(dir.join(top));
    }
    outcome
}

/// A model of the catalogue. The tokenizer of ours weighs 34 MB and only serves to make the
/// 8 MB file that the engine maps: it goes once that is done.
pub fn model(list: &[Download], dir: &Path, say: &dyn Fn(&str)) -> Result<(), String> {
    let ours = list.iter().any(|d| d.file == crate::models::QUESTIONS);
    let (tokenizer, others): (Vec<&Download>, Vec<&Download>) = list.iter().partition(|d| ours && d.file == "tokenizer.json");
    for d in others {
        files(std::slice::from_ref(d), dir, say)?;
    }
    if tokenizer.is_empty() || crate::gemma::Gemma::from_dir(dir).is_ok() {
        return Ok(());
    }
    for d in tokenizer {
        files(std::slice::from_ref(d), dir, say)?;
    }
    crate::gemma::Gemma::from_dir(dir)?;
    std::fs::remove_file(dir.join("tokenizer.json")).map_err(|e| format!("tokenizer.json: {e}"))
}

/// Whether a model is there. A file only takes its name once it is whole and checked, so
/// being there is enough.
pub fn has_model(dir: &Path) -> bool {
    let listed = dir.file_name().and_then(|n| n.to_str()).and_then(crate::models::find).map_or(&[][..], |m| m.files);
    // Its tokenizer may be there in the form the engine maps, see `model`.
    let there = |d: &Download| dir.join(d.file).exists() || (d.file == "tokenizer.json" && dir.join("tokenizer.bin").exists());
    crate::models::weights(dir).exists() && listed.iter().filter(|d| d.file.contains(".onnx") || d.file == "tokenizer.json").all(there)
}

/// What the engine misses to embed anything, if something.
pub fn missing(model: &Path) -> Option<&'static str> {
    if !has_model(model) {
        return Some("the embedding model");
    }
    (!crate::runtime::library().exists()).then_some("ONNX Runtime")
}
