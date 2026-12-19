use anyhow::{bail, Context, Result};
use reqwest::{Client, StatusCode, Url};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::time::{Duration, Instant};
use tokio::time::sleep;
use tracing::{info, warn};

use crate::compute::{self, MAX_REMOTE_MATRIX_SIZE};
use crate::system;

#[derive(Serialize)]
struct RegistrationRequest {
    device: system::SystemSnapshot,
    agent_version: &'static str,
    supported_tasks: [&'static str; 1],
}

#[derive(Deserialize)]
struct RegistrationResponse {
    worker_id: String,
    #[serde(default)]
    poll_interval_ms: Option<u64>,
}

#[derive(Deserialize)]
struct TaskEnvelope {
    id: String,
    kind: String,
    payload: Value,
}

#[derive(Deserialize)]
struct MatrixPayload {
    n: usize,
    a: Vec<f32>,
    b: Vec<f32>,
    #[serde(default)]
    backend: Option<String>,
}

#[derive(Serialize)]
struct TaskOutcome {
    worker_id: String,
    task_id: String,
    status: &'static str,
    backend: Option<&'static str>,
    elapsed_ms: u128,
    output: Option<Value>,
    error: Option<String>,
}

pub async fn run(
    controller: &str,
    token: &str,
    max_load_ratio: f64,
    reserve_memory_mb: u64,
    poll_ms: u64,
) -> Result<()> {
    let base = validate_controller(controller)?;
    let client = Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(30))
        .pool_idle_timeout(Duration::from_secs(90))
        .user_agent(concat!("edge-compute/", env!("CARGO_PKG_VERSION")))
        .build()?;

    let registration = RegistrationRequest {
        device: system::snapshot()?,
        agent_version: env!("CARGO_PKG_VERSION"),
        supported_tasks: ["matmul_f32"],
    };
    let registration_url = endpoint(&base, &["v1", "worker", "register"])?;
    let response = client
        .post(registration_url)
        .bearer_auth(token)
        .json(&registration)
        .send()
        .await?
        .error_for_status()
        .context("controller registration failed")?
        .json::<RegistrationResponse>()
        .await
        .context("controller returned an invalid registration response")?;

    if response.worker_id.trim().is_empty() {
        bail!("controller returned an empty worker_id");
    }
    info!(worker_id = %response.worker_id, "registered with controller");

    let poll_interval = Duration::from_millis(
        response
            .poll_interval_ms
            .unwrap_or(poll_ms)
            .clamp(500, 60_000),
    );
    let mut last_heartbeat = Instant::now() - Duration::from_secs(31);

    loop {
        if !system::can_accept_work(max_load_ratio, reserve_memory_mb) {
            info!("resource guard active; no remote task will be requested");
            sleep(poll_interval).await;
            continue;
        }

        if last_heartbeat.elapsed() >= Duration::from_secs(30) {
            let heartbeat_url = endpoint(&base, &["v1", "worker", "heartbeat"])?;
            let heartbeat = json!({
                "worker_id": response.worker_id,
                "agent_version": env!("CARGO_PKG_VERSION"),
                "device": system::snapshot()?,
            });
            if let Err(error) = client
                .post(heartbeat_url)
                .bearer_auth(token)
                .json(&heartbeat)
                .send()
                .await
                .and_then(reqwest::Response::error_for_status)
            {
                warn!(%error, "heartbeat failed");
            }
            last_heartbeat = Instant::now();
        }

        match fetch_next_task(&client, &base, token, &response.worker_id).await {
            Ok(Some(task)) => {
                let outcome = execute_task(&response.worker_id, task).await;
                let task_id = outcome.task_id.clone();
                let result_url = endpoint(&base, &["v1", "worker", "tasks", &task_id, "result"])?;
                if let Err(error) = client
                    .post(result_url)
                    .bearer_auth(token)
                    .json(&outcome)
                    .send()
                    .await
                    .and_then(reqwest::Response::error_for_status)
                {
                    warn!(%task_id, %error, "failed to submit task result");
                    sleep(poll_interval).await;
                }
            }
            Ok(None) => sleep(poll_interval).await,
            Err(error) => {
                warn!(%error, "task polling failed");
                sleep(poll_interval).await;
            }
        }
    }
}

fn validate_controller(controller: &str) -> Result<Url> {
    let url = Url::parse(controller).context("controller must be a valid absolute URL")?;
    let loopback = matches!(
        url.host_str().unwrap_or_default(),
        "localhost" | "127.0.0.1" | "::1"
    );
    if url.scheme() != "https" && !(url.scheme() == "http" && loopback) {
        bail!("controller must use HTTPS; HTTP is permitted only for localhost");
    }
    if url.host_str().is_none() {
        bail!("controller URL must include a host");
    }
    Ok(url)
}

fn endpoint(base: &Url, parts: &[&str]) -> Result<Url> {
    let mut url = base.clone();
    {
        let mut segments = url
            .path_segments_mut()
            .map_err(|_| anyhow::anyhow!("controller URL cannot accept path segments"))?;
        segments.pop_if_empty();
        for part in parts {
            segments.push(part);
        }
    }
    Ok(url)
}

async fn fetch_next_task(
    client: &Client,
    base: &Url,
    token: &str,
    worker_id: &str,
) -> Result<Option<TaskEnvelope>> {
    let mut url = endpoint(base, &["v1", "worker", "tasks", "next"])?;
    url.query_pairs_mut().append_pair("worker_id", worker_id);
    let response = client.get(url).bearer_auth(token).send().await?;
    if response.status() == StatusCode::NO_CONTENT {
        return Ok(None);
    }
    let response = response
        .error_for_status()
        .context("task endpoint returned an error")?;
    Ok(Some(
        response
            .json::<TaskEnvelope>()
            .await
            .context("invalid task envelope")?,
    ))
}

async fn execute_task(worker_id: &str, task: TaskEnvelope) -> TaskOutcome {
    let started = Instant::now();
    match task.kind.as_str() {
        "matmul_f32" => match serde_json::from_value::<MatrixPayload>(task.payload) {
            Ok(payload) => {
                if let Err(error) = compute::validate_matrix(
                    payload.n,
                    &payload.a,
                    &payload.b,
                    MAX_REMOTE_MATRIX_SIZE,
                ) {
                    return rejected(worker_id, &task.id, started, error.to_string());
                }

                let requested_backend = payload.backend.as_deref().unwrap_or("auto");
                let gpu_requested = requested_backend == "gpu" || requested_backend == "auto";
                if !matches!(requested_backend, "auto" | "cpu" | "gpu") {
                    return rejected(
                        worker_id,
                        &task.id,
                        started,
                        "backend must be auto, cpu or gpu".into(),
                    );
                }

                if gpu_requested {
                    match crate::gpu::matmul(payload.n, &payload.a, &payload.b).await {
                        Ok(result) => {
                            return TaskOutcome {
                                worker_id: worker_id.to_owned(),
                                task_id: task.id,
                                status: "completed",
                                backend: Some("gpu"),
                                elapsed_ms: started.elapsed().as_millis(),
                                output: Some(json!({"n": payload.n, "values": result})),
                                error: None,
                            }
                        }
                        Err(error) if requested_backend == "gpu" => {
                            return rejected(worker_id, &task.id, started, error.to_string());
                        }
                        Err(error) => warn!(%error, "GPU unavailable; task will use CPU"),
                    }
                }

                match compute::matmul_cpu(
                    payload.n,
                    &payload.a,
                    &payload.b,
                    system::cpu_worker_budget(),
                ) {
                    Ok(result) => TaskOutcome {
                        worker_id: worker_id.to_owned(),
                        task_id: task.id,
                        status: "completed",
                        backend: Some("cpu"),
                        elapsed_ms: started.elapsed().as_millis(),
                        output: Some(json!({"n": payload.n, "values": result})),
                        error: None,
                    },
                    Err(error) => rejected(worker_id, &task.id, started, error.to_string()),
                }
            }
            Err(error) => rejected(
                worker_id,
                &task.id,
                started,
                format!("invalid matrix payload: {error}"),
            ),
        },
        _ => rejected(
            worker_id,
            &task.id,
            started,
            format!("unsupported task kind: {}", task.kind),
        ),
    }
}

fn rejected(worker_id: &str, task_id: &str, started: Instant, error: String) -> TaskOutcome {
    TaskOutcome {
        worker_id: worker_id.to_owned(),
        task_id: task_id.to_owned(),
        status: "rejected",
        backend: None,
        elapsed_ms: started.elapsed().as_millis(),
        output: None,
        error: Some(error),
    }
}

#[cfg(test)]
mod tests {
    use super::validate_controller;

    #[test]
    fn requires_tls_for_non_loopback_controller() {
        assert!(validate_controller("http://controller.example").is_err());
        assert!(validate_controller("https://controller.example").is_ok());
    }

    #[test]
    fn allows_plain_http_only_on_loopback() {
        assert!(validate_controller("http://127.0.0.1:8080").is_ok());
        assert!(validate_controller("http://localhost:8080").is_ok());
    }
}
