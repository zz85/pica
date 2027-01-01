//! Starts ONNX Runtime, which all models share.

use anyhow::{Context as _, Result, anyhow};
use ort::{
    environment::Environment,
    session::{
        Session,
        builder::{GraphOptimizationLevel, SessionBuilder},
    },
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
    open_with(model, threads, Ok)
}

/// Opens a model that turns square pictures of this size into others, on the graphics card
/// where Pica can use that. These are small enough for it, and take far too long otherwise.
/// `names` is what the model calls height and width.
pub fn open_for_pictures(
    model: &Path,
    names: [&str; 2],
    side: usize,
    threads: usize,
) -> Result<Session> {
    open_with(model, threads, |mut builder| {
        // Core ML only takes a model whose sizes are all known beforehand.
        for name in names {
            let sized = builder.with_dimension_override(name, side as i64);
            builder = sized.map_err(|error| error.to_string())?;
        }
        #[cfg(target_os = "macos")]
        {
            use ort::ep::{
                CoreML,
                coreml::{ComputeUnits, ModelFormat},
            };
            let card = CoreML::default()
                .with_model_format(ModelFormat::MLProgram)
                .with_compute_units(ComputeUnits::CPUAndGPU)
                .with_static_input_shapes(true);
            let ready = builder.with_execution_providers([card.build()]);
            builder = ready.map_err(|error| error.to_string())?;
        }
        Ok(builder)
    })
}

fn open_with(
    model: &Path,
    threads: usize,
    how: impl FnOnce(SessionBuilder) -> Result<SessionBuilder, String>,
) -> Result<Session> {
    let runtime = RUNTIME.as_ref().map_err(|error| anyhow!("{error}"))?;
    let open = || -> Result<Session, String> {
        let text = |error: &dyn std::fmt::Display| error.to_string();
        let builder = Session::builder(runtime)
            .map_err(|e| text(&e))?
            .with_optimization_level(GraphOptimizationLevel::Level3)
            .map_err(|e| text(&e))?
            .with_intra_threads(threads)
            .map_err(|e| text(&e))?
            // Waiting threads would keep a core busy with nothing.
            .with_intra_op_spinning(false)
            .map_err(|e| text(&e))?;
        let mut builder = how(builder)?;
        builder.commit_from_file(model).map_err(|e| text(&e))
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
