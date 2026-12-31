//! ONNX Runtime, on the processor, from the official library loaded on demand.
//!
//! The library sits next to the models, under `~/.kept/lib`, and only the processes
//! that embed something open it: the other commands stay a small binary.
//!
//! The binding stops at API 21 on purpose. From 22 on it lets the runtime choose the
//! device, and on a Mac it takes the neural engine: 1 350 MB and 240 ms for a full
//! window, against 215 MB and 147 ms on the processor.

use ort::environment::Environment;
use ort::session::Session;
use ort::value::{DynValue, Tensor};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

/// The version of the library this code was measured with.
pub const VERSION: &str = "1.32.0";

/// Past four, a short query gains nothing and the rest of the machine pays.
const THREADS: usize = 4;

#[cfg(target_os = "macos")]
const LIBRARY: &str = "libonnxruntime.dylib";
#[cfg(not(target_os = "macos"))]
const LIBRARY: &str = "libonnxruntime.so";

/// Where the library is expected: `ORT_DYLIB_PATH`, else `~/.kept/lib`.
pub fn library() -> PathBuf {
    std::env::var("ORT_DYLIB_PATH")
        .map(PathBuf::from)
        .unwrap_or_else(|_| crate::paths::config_dir().join("lib").join(format!("onnxruntime-{VERSION}")).join(LIBRARY))
}

fn environment() -> Result<&'static Environment, String> {
    static ENVIRONMENT: OnceLock<Result<Environment, String>> = OnceLock::new();
    ENVIRONMENT
        .get_or_init(|| {
            let path = library();
            if !path.exists() {
                return Err(format!("ONNX Runtime is missing from {}: run `kept init`", path.display()));
            }
            // Before it is loaded, whatever the environment says. The official libraries, macOS
            // and Linux alike, tell Microsoft about the machine as soon as they start, and what
            // turns that off below comes after the first message has left.
            std::env::set_var("ORT_DISABLE_TELEMETRY", "1");
            let builder = ort::init_from(&path).map_err(|e| format!("{} does not load ({e}): run `kept init`", path.display()))?;
            builder.with_telemetry(false).build().map_err(|e| format!("ONNX Runtime: {e}"))
        })
        .as_ref()
        .map_err(Clone::clone)
}

/// What a model returns: the values, and the size of their last dimension.
pub struct Output {
    pub data: Vec<f32>,
    pub dim: usize,
}

pub struct Model {
    session: Mutex<Session>,
    inputs: Vec<String>,
    /// Urgent calls waiting for the session.
    waiting: AtomicUsize,
}

impl std::fmt::Debug for Model {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Model").field("inputs", &self.inputs).finish_non_exhaustive()
    }
}

impl Model {
    /// `bounded` says that what it reads never goes over a certain length: it then keeps the
    /// memory it works in from one call to the next, some 40 MB, and a call is a quarter
    /// faster.
    pub fn open(file: &Path, bounded: bool) -> Result<Self, String> {
        let unreadable = |e: &dyn std::fmt::Display| format!("{} is unreadable ({e}): run `kept init`", file.display());
        // One at a time. Once, on a machine under load, one of two sessions opened together failed
        // on "GetElementType is not implemented" with a sound file. It never came back.
        static OPENING: Mutex<()> = Mutex::new(());
        let _one = OPENING.lock().map_err(|_| "the model stopped on an earlier error".to_string())?;
        // The weights are mapped, so the pages nobody reads cost nothing. No arena for who
        // reads anything: it would keep the peak of the longest text for the life of the
        // process. No spinning: the threads sleep between two calls.
        let session = Session::builder(environment()?)
            .and_then(|b| Ok(b.with_intra_threads(THREADS)?))
            .and_then(|b| Ok(b.with_intra_op_spinning(false)?))
            .and_then(|b| Ok(b.with_memory_pattern(false)?))
            .and_then(|b| Ok(b.with_execution_providers([ort::ep::CPU::default().with_arena_allocator(bounded).build()])?))
            .and_then(|mut b| b.commit_from_file(file))
            .map_err(|e| unreadable(&e))?;
        let inputs = session.inputs().iter().map(|i| i.name().to_string()).collect();
        Ok(Model { session: Mutex::new(session), inputs, waiting: AtomicUsize::new(0) })
    }

    /// Reads one text, and returns the `wanted` outputs. There is one session, a second one
    /// would cost as much again: whoever reads many texts lets an `urgent` call pass between
    /// two.
    pub fn run(&self, ids: &[u32], wanted: &[&str], urgent: bool) -> Result<Vec<Output>, String> {
        if ids.is_empty() {
            return Err("nothing to encode".into());
        }
        let mut inputs: Vec<(String, DynValue)> = Vec::with_capacity(self.inputs.len());
        for name in &self.inputs {
            let values: Vec<i64> = match name.as_str() {
                "input_ids" => ids.iter().map(|&id| i64::from(id)).collect(),
                "attention_mask" => vec![1; ids.len()],
                "token_type_ids" => vec![0; ids.len()],
                "position_ids" => (0..ids.len() as i64).collect(),
                other => return Err(format!("unsupported model input `{other}`")),
            };
            let tensor = Tensor::from_array(([1, ids.len()], values)).map_err(|e| format!("input: {e}"))?;
            inputs.push((name.clone(), tensor.into_dyn()));
        }
        let mut session = if urgent {
            self.waiting.fetch_add(1, Ordering::SeqCst);
            let session = self.session.lock();
            self.waiting.fetch_sub(1, Ordering::SeqCst);
            session
        } else {
            while self.waiting.load(Ordering::SeqCst) > 0 {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            self.session.lock()
        }
        .map_err(|_| "the model stopped on an earlier error".to_string())?;
        let outputs = session.run(inputs).map_err(|e| format!("inference: {e}"))?;
        let read = |name: &&str| {
            // Many exports do not name their only output as the others do.
            let output = outputs.get(*name).unwrap_or(&outputs[0]);
            let (shape, data) = output.try_extract_tensor::<f32>().map_err(|e| format!("output: {e}"))?;
            Ok(Output { data: data.to_vec(), dim: shape.last().map_or(0, |&d| d as usize) })
        };
        wanted.iter().map(read).collect()
    }
}
