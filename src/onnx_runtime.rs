use anyhow::{bail, Context, Result};
use ort::environment::Environment;
use ort::session::Session;
use ort::value::Tensor;
use std::collections::HashMap;
use std::env;
use std::path::PathBuf;
use std::thread;
use tokio::sync::{mpsc, oneshot, OnceCell};

use crate::model;
use crate::system;

const MAX_TENSOR_ELEMENTS: usize = 131_072;
const MAX_OUTPUT_ELEMENTS: usize = 65_536;
const INFERENCE_QUEUE_CAPACITY: usize = 2;
const MAX_CACHED_SESSIONS: usize = 4;

struct InferenceJob {
    model_id: String,
    shape: Vec<usize>,
    values: Vec<f32>,
    response: oneshot::Sender<std::result::Result<InferenceResult, String>>,
}

static INFERENCE_WORKER: OnceCell<mpsc::Sender<InferenceJob>> = OnceCell::const_new();

/// Execute inference on one dedicated OS thread. ONNX Runtime's Environment and
/// Session stay on that thread; neither is sent across thread boundaries.
pub async fn infer(model_id: &str, shape: Vec<usize>, values: Vec<f32>) -> Result<InferenceResult> {
    model::validate_model_id(model_id)?;
    validate_tensor(&shape, &values)?;

    // Verify the model path before queueing. The owner thread hashes the model
    // exactly once when it resolves the session revision.
    let path = model::model_path(model_id)?;
    if !path.is_file() {
        bail!("model '{model_id}' is not installed in the local model cache");
    }

    let sender = INFERENCE_WORKER.get_or_try_init(start_worker).await?;

    let (response, receiver) = oneshot::channel();
    sender
        .send(InferenceJob {
            model_id: model_id.to_owned(),
            shape,
            values,
            response,
        })
        .await
        .map_err(|_| anyhow::anyhow!("ONNX inference worker has stopped"))?;

    receiver
        .await
        .map_err(|_| anyhow::anyhow!("ONNX inference worker dropped its response"))?
        .map_err(anyhow::Error::msg)
}

async fn start_worker() -> Result<mpsc::Sender<InferenceJob>> {
    let (sender, receiver) = mpsc::channel(INFERENCE_QUEUE_CAPACITY);
    let (ready_sender, ready_receiver) = oneshot::channel::<std::result::Result<(), String>>();

    thread::Builder::new()
        .name("edge-onnx-runtime".to_owned())
        .spawn(move || {
            let environment = match create_environment() {
                Ok(environment) => {
                    let _ = ready_sender.send(Ok(()));
                    environment
                }
                Err(error) => {
                    let _ = ready_sender.send(Err(format!("{error:#}")));
                    return;
                }
            };

            inference_worker_loop(environment, receiver);
        })
        .context("spawn ONNX Runtime owner thread")?;

    match ready_receiver
        .await
        .map_err(|_| anyhow::anyhow!("ONNX Runtime owner thread exited during initialization"))?
    {
        Ok(()) => Ok(sender),
        Err(error) => bail!(error),
    }
}

fn create_environment() -> Result<Environment> {
    let library = env::var("EDGE_COMPUTE_ONNXRUNTIME_LIBRARY")
        .context("EDGE_COMPUTE_ONNXRUNTIME_LIBRARY is not set")?;
    let library_path = PathBuf::from(library);
    if !library_path.is_absolute() || !library_path.is_file() {
        bail!(
            "ONNX Runtime library must be an existing absolute file path: {}",
            library_path.display()
        );
    }

    let builder = ort::init_from(&library_path)
        .context("load ONNX Runtime shared library")?
        .with_telemetry(false);

    #[cfg(feature = "onnx-cuda")]
    let builder = builder.with_execution_providers([ort::ep::CUDA::default().build()]);

    builder
        .build()
        .context("initialize ONNX Runtime environment")
}

fn inference_worker_loop(environment: Environment, mut receiver: mpsc::Receiver<InferenceJob>) {
    let mut sessions: HashMap<String, Session> = HashMap::new();

    while let Some(job) = receiver.blocking_recv() {
        let result = infer_on_owner_thread(
            &environment,
            &mut sessions,
            &job.model_id,
            job.shape,
            job.values,
        )
        .map_err(|error| format!("{error:#}"));

        // A caller may have cancelled while the request was executing. Dropping
        // the response is safe; the worker remains available for later tasks.
        let _ = job.response.send(result);
    }
}

fn infer_on_owner_thread(
    environment: &Environment,
    sessions: &mut HashMap<String, Session>,
    model_id: &str,
    shape: Vec<usize>,
    values: Vec<f32>,
) -> Result<InferenceResult> {
    validate_tensor(&shape, &values)?;

    let model_info = model::model_info(model_id)?;
    let model_path = model::model_path(model_id)?;
    let session_key = format!("{}:{}", model_info.id, model_info.sha256);

    if !sessions.contains_key(&session_key) {
        // SessionBuilder errors carry the builder itself, which is not Send/Sync.
        // Convert those errors to text on this owner thread before using anyhow.
        let mut builder = Session::builder(environment)
            .map_err(|error| anyhow::anyhow!("create ONNX session builder: {error}"))?;
        builder = builder
            .with_intra_threads(system::cpu_worker_budget())
            .map_err(|error| anyhow::anyhow!("configure ONNX intra-op threads: {error}"))?;
        let session = builder
            .commit_from_file(&model_path)
            .map_err(|error| {
                anyhow::anyhow!("load ONNX model '{}': {error}", model_path.display())
            })?;

        if sessions.len() >= MAX_CACHED_SESSIONS {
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
    if outputs.len() == 0 {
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

#[derive(Debug, serde::Serialize)]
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
