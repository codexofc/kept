//! How token vectors become one document vector.
//!
//! Pooling is read from the model, never guessed: mean-pooling a model that
//! declares `cls` silently costs fourteen points of recall.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pooling {
    /// The first token carries the document.
    Cls,
    /// Mean of the tokens.
    Mean,
}

impl Pooling {
    /// Reads `1_Pooling/config.json`. Refuses an unknown configuration rather than
    /// falling back to a default.
    pub fn from_config(json: &str) -> Result<Self, String> {
        let v: serde_json::Value = serde_json::from_str(json).map_err(|e| format!("unreadable pooling config: {e}"))?;
        let is_true = |key: &str| v.get(key).and_then(serde_json::Value::as_bool) == Some(true);
        match (is_true("pooling_mode_cls_token"), is_true("pooling_mode_mean_tokens")) {
            (true, false) => Ok(Pooling::Cls),
            (false, true) => Ok(Pooling::Mean),
            _ => Err("unsupported pooling: the model declares neither cls nor mean alone".into()),
        }
    }
}

/// Reduces the token vectors of one text, laid end to end, to one vector.
pub fn pool(hidden: &[f32], dim: usize, how: Pooling) -> Vec<f32> {
    match how {
        Pooling::Cls => hidden[..dim].to_vec(),
        Pooling::Mean => {
            let mut sum = vec![0.0; dim];
            for token in hidden.chunks_exact(dim) {
                for (s, x) in sum.iter_mut().zip(token) {
                    *s += x;
                }
            }
            let count = (hidden.len() / dim) as f32;
            sum.into_iter().map(|s| s / count).collect()
        }
    }
}
