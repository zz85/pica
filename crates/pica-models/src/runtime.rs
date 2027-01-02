//! Starts ONNX Runtime, which all models share.

use anyhow::{Context as _, Result, anyhow, ensure};
use ort::{
    environment::Environment,
    session::{
        Session,
        builder::{GraphOptimizationLevel, SessionBuilder},
    },
    value::Tensor,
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
    // Core ML only takes a model whose sizes are all known beforehand, and DirectML is
    // faster then.
    let sized = |mut builder: SessionBuilder| {
        for name in names {
            let sized = builder.with_dimension_override(name, side as i64);
            builder = sized.map_err(|error| error.to_string())?;
        }
        Ok(builder)
    };
    let on_card = open_with(model, threads, |builder| on_card(sized(builder)?));
    if cfg!(not(windows)) {
        return on_card;
    }
    // Not every computer has a card for it, and what a driver gets wrong only shows once
    // it's tried. The processor can always do it.
    let works = on_card.and_then(|mut session| {
        let grey = Tensor::from_array(([1, 3, side, side], vec![0.5; 3 * side * side]))?;
        let is_right = {
            let output = session.run(ort::inputs![grey])?;
            let (_, values) = output[0].try_extract_tensor::<f32>()?;
            values.iter().all(|value| value.is_finite())
        };
        ensure!(is_right, "the graphics card makes mistakes");
        Ok(session)
    });
    works.or_else(|_| open_with(model, threads, sized))
}

/// Has the graphics card run a model, if the system has a way to do that.
fn on_card(builder: SessionBuilder) -> Result<SessionBuilder, String> {
    #[cfg(target_os = "macos")]
    let builder = {
        use ort::ep::{
            CoreML,
            coreml::{ComputeUnits, ModelFormat},
        };
        let card = CoreML::default()
            .with_model_format(ModelFormat::MLProgram)
            .with_compute_units(ComputeUnits::CPUAndGPU)
            .with_static_input_shapes(true);
        let ready = builder.with_execution_providers([card.build()]);
        ready.map_err(|error| error.to_string())?
    };
    // It comes with Windows, and wants memory and steps to be handled like this.
    #[cfg(windows)]
    let builder = {
        use ort::ep::{DirectML, directml::PerformancePreference};
        let card = DirectML::default()
            .with_performance_preference(PerformancePreference::HighPerformance)
            .build()
            .error_on_failure();
        builder
            .with_memory_pattern(false)
            .map_err(|error| error.to_string())?
            .with_parallel_execution(false)
            .map_err(|error| error.to_string())?
            .with_execution_providers([card])
            .map_err(|error| error.to_string())?
    };
    Ok(builder)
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// A part of a file in the format of models: which one it is, and what's in it.
    fn part(number: u8, bytes: &[u8]) -> Vec<u8> {
        [&[number << 3 | 2, bytes.len() as u8], bytes].concat()
    }

    fn value(number: u8, value: u8) -> Vec<u8> {
        vec![number << 3, value]
    }

    /// A picture of any size, with three colors.
    fn picture(name: &str) -> Vec<u8> {
        let known = |size| part(1, &value(1, size));
        let open = |name: &str| part(1, &part(2, name.as_bytes()));
        let shape = [known(1), known(3), open("H"), open("W")].concat();
        let tensor = [value(1, 1), part(2, &shape)].concat();
        [part(1, name.as_bytes()), part(2, &part(1, &tensor))].concat()
    }

    #[test]
    fn a_model_for_pictures_runs_with_and_without_a_card() {
        // It only turns everything around.
        let node = [part(1, b"in"), part(2, b"out"), part(4, b"Neg")].concat();
        let graph = [
            part(1, &node),
            part(2, b"turn"),
            part(11, &picture("in")),
            part(12, &picture("out")),
        ];
        let model = [
            value(1, 8),
            part(7, &graph.concat()),
            part(8, &value(2, 17)),
        ];
        let folder = std::env::temp_dir().join(format!("pica-runtime-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let path = folder.join("turn.onnx");
        fs::write(&path, model.concat()).unwrap();
        let mut session = open_for_pictures(&path, ["H", "W"], 8, 1).unwrap();
        let pixels: Vec<f32> = (0..3 * 8 * 8).map(|at| at as f32).collect();
        let input = Tensor::from_array(([1, 3, 8, 8], pixels.clone())).unwrap();
        let output = session.run(ort::inputs![input]).unwrap();
        let (_, turned) = output[0].try_extract_tensor::<f32>().unwrap();
        let wanted: Vec<f32> = pixels.iter().map(|pixel| -pixel).collect();
        assert_eq!(turned, wanted);
        assert!(open_for_pictures(&folder.join("none.onnx"), ["H", "W"], 8, 1).is_err());
        fs::remove_dir_all(folder).unwrap();
    }
}
