//! Starts ONNX Runtime, which all models share.

use anyhow::{Context as _, Result, anyhow};
use ort::{
    environment::Environment,
    session::{Session, builder::GraphOptimizationLevel},
};
use std::{path::Path, sync::LazyLock};
use tokenizers::{EncodeOptions, Tokenizer};

static RUNTIME: LazyLock<Result<Environment, String>> = LazyLock::new(|| {
    let runtime = ort::init().with_telemetry(false).build();
    runtime.map_err(|error| error.to_string())
});

/// Opens a model that may use this many threads at a time.
///
/// Core ML would be the other way. It takes up to two minutes to open the one for
/// photos, a gigabyte of disk, and the graphics card; on the neural engine, numbers
/// in the middle of it get too large. See `docs/DECISIONS.md`.
pub fn open(model: &Path, threads: usize) -> Result<Session> {
    let runtime = RUNTIME.as_ref().map_err(|error| anyhow!("{error}"))?;
    let open = || -> Result<Session, String> {
        let text = |error: &dyn std::fmt::Display| error.to_string();
        Session::builder(runtime)
            .map_err(|e| text(&e))?
            .with_optimization_level(GraphOptimizationLevel::Level3)
            .map_err(|e| text(&e))?
            .with_intra_threads(threads)
            .map_err(|e| text(&e))?
            // Waiting threads would keep a core busy with nothing.
            .with_intra_op_spinning(false)
            .map_err(|e| text(&e))?
            .commit_from_file(model)
            .map_err(|e| text(&e))
    };
    let name = model.file_name().unwrap_or_default().to_string_lossy();
    open()
        .map_err(anyhow::Error::msg)
        .with_context(|| format!("{name} can't be opened"))
}

/// Reads the list of words that belongs to a model.
pub fn tokenizer(path: &Path) -> Result<Tokenizer> {
    tokenizers::from_file(path)
        .map_err(|error| anyhow!("{error}"))
        .context("the list of words can't be read")
}

/// Takes a text apart into what the model has numbers for, and adds nothing.
pub fn tokens(tokenizer: &Tokenizer, text: &str) -> Result<Vec<i64>> {
    let options = EncodeOptions::no_specials().without_padding();
    let all = tokenizer.encode(text, &options).wait();
    let all = all.map_err(|error| anyhow!("{error}"))?;
    let tokens = all.iter().flat_map(|part| part.ids());
    Ok(tokens.map(|token| i64::from(*token)).collect())
}
