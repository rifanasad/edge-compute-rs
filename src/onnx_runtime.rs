use anyhow::{bail, Context, Result};
use ort::environment::Environment;
use ort::session::Session;
use ort::value::Tensor;
use std::collections::HashMap;
use std::env;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use crate::model;
use crate::system;

const MAX_TENSOR_ELEMENTS: usize = 131_072;
const MAX_OUTPUT_ELEMENTS: usize = 65_536;

static ENVIRONMENT: OnceLock<std::result::Result<Environment, String>> = OnceLock::new();
static SESSIONS: OnceLock<Mutex<HashMap<String, Session>>> = OnceLock::new();

fn environment() -> Result<&'static Environment> {
    match ENVIRONMENT.get_or_init(|| {
        let library = env::var("EDGE_COMPUTE_ONNXRUNTIME_LIBRARY")
            .map_err(|_| "EDGE_COMPUTE_ONNXRUNTIME_LIBRARY is not set".to_owned())?;
        let library_path = PathBuf::from(library);
        if !library_path.is_absolute() || !library_path.is_file() {
            return Err(format!(
                "ONNX Runtime library must be an existing absolute file path: {}",
                library_path.display()
            ));
        }

        let builder = ort::init_from(&library_path)
            .map_err(|error| format!("failed to load ONNX Runtime library: {error}"))?
            .with_telemetry(false);

        #[cfg(feature = "onnx-cuda")]
        let builder = builder.with_execution_providers([ort::ep::CUDA::default().build()]);

        builder
            .build()
            .map_err(|error| format!("failed to initialize ONNX Runtime: {error}"))
    }) {
        Ok(environment) => Ok(environment),
        Err(error) => bail!(error.clone()),
    }
}

pub fn infer(model_id: &str, shape: Vec<usize>, values: Vec<f32>) -> Result<InferenceResult> {
    model::validate_model_id(model_id)?;
    validate_tensor(&shape, &values)?;

    let model_info = model::model_info(model_id)?;
    let model_path = model::model_path(model_id)?;
    let session_key = format!("{}:{}", model_info.id, model_info.sha256);

    let environment = environment()?;
    let sessions = SESSIONS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut sessions = sessions
        .lock()
        .map_err(|_| anyhow::anyhow!("ONNX session cache lock is poisoned"))?;

    if !sessions.contains_key(&session_key) {
        let session = Session::builder(environment)?
            .with_intra_threads(system::cpu_worker_budget())?
            .commit_from_file(&model_path)
            .with_context(|| format!("load ONNX model '{}'", model_path.display()))?;

        if sessions.len() >= 4 {
            if let Some(eviction_key) = sessions.keys().next().cloned() {
                sessions.remove(&eviction_key);
            }
        }
        sessions.insert(session_key.clone(), session);
    }

    let session = sessions
        .get_mut(&session_key)
        .context("ONNX session disappeared from cache")?;
    let tensor = Tensor::from_array((shape, values.into_boxed_slice()))?;
    let outputs = session.run(ort::inputs![tensor])?;
    if outputs.is_empty() {
        bail!("ONNX model returned no outputs");
    }

    let (output_shape, output_values) = outputs[0].try_extract_tensor::<f32>()?;
    if output_values.len() > MAX_OUTPUT_ELEMENTS {
        bail!("ONNX output exceeded the maximum {MAX_OUTPUT_ELEMENTS} elements");
    }

    Ok(InferenceResult {
        shape: output_shape
            .iter()
            .map(|dimension| *dimension as usize)
            .collect(),
        values: output_values.to_vec(),
    })
}

fn validate_tensor(shape: &[usize], values: &[f32]) -> Result<()> {
    if shape.is_empty() || shape.len() > 8 {
        bail!("tensor shape must contain 1-8 dimensions");
    }
    let elements = shape
        .iter()
        .try_fold(1usize, |total, dimension| {
            if *dimension == 0 {
                None
            } else {
                total.checked_mul(*dimension)
            }
        })
        .context("tensor shape is empty or overflows")?;
    if elements > MAX_TENSOR_ELEMENTS {
        bail!("tensor is larger than the maximum {MAX_TENSOR_ELEMENTS} elements");
    }
    if elements != values.len() {
        bail!("tensor shape does not match the number of input values");
    }
    if values.iter().any(|value| !value.is_finite()) {
        bail!("tensor values must be finite");
    }
    Ok(())
}

#[derive(serde::Serialize)]
pub struct InferenceResult {
    pub shape: Vec<usize>,
    pub values: Vec<f32>,
}

#[cfg(test)]
mod tests {
    use super::validate_tensor;

    #[test]
    fn validates_tensor_shape_and_values() {
        assert!(validate_tensor(&[1, 2], &[1.0, 2.0]).is_ok());
        assert!(validate_tensor(&[1, 2], &[1.0]).is_err());
        assert!(validate_tensor(&[0], &[1.0]).is_err());
        assert!(validate_tensor(&[1], &[f32::INFINITY]).is_err());
        assert!(validate_tensor(&[131_073], &vec![0.0; 131_073]).is_err());
    }
}
