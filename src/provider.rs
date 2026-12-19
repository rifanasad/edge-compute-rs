use anyhow::{bail, Context, Result};
use reqwest::{Client, Response, StatusCode, Url};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tokio::sync::watch;
use tokio::time::sleep;
use tracing::{info, warn};
use url::Host;
use uuid::Uuid;

use crate::compute::{self, MAX_REMOTE_MATRIX_SIZE};
use crate::system;

const MAX_TASK_BODY_BYTES: usize = 2 * 1024 * 1024;
const MAX_OUTBOX_FILES: usize = 128;

#[derive(Serialize)]
struct RegistrationRequest {
    device: system::SystemSnapshot,
    agent_version: &'static str,
    supported_tasks: Vec<&'static str>,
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

#[cfg(feature = "onnx-runtime")]
#[derive(Deserialize)]
struct OnnxInferencePayload {
    model_id: String,
    shape: Vec<usize>,
    values: Vec<f32>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct TaskOutcome {
    worker_id: String,
    task_id: String,
    status: String,
    backend: Option<String>,
    elapsed_ms: u128,
    output: Option<Value>,
    error: Option<String>,
}

struct Outbox {
    directory: PathBuf,
}

impl Outbox {
    fn new() -> Result<Self> {
        let directory = system::state_directory()?.join("outbox");
        Self::at(directory)
    }

    fn at(directory: PathBuf) -> Result<Self> {
        fs::create_dir_all(&directory)
            .with_context(|| format!("create outbox {}", directory.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&directory, fs::Permissions::from_mode(0o700))?;
        }
        Ok(Self { directory })
    }

    fn path_for(&self, task_id: &str) -> PathBuf {
        let digest = Sha256::digest(task_id.as_bytes());
        self.directory.join(format!("{digest:x}.json"))
    }

    fn persist(&self, outcome: &TaskOutcome) -> Result<()> {
        let path = self.path_for(&outcome.task_id);
        if path.exists() {
            return Ok(());
        }

        let pending = self.pending_paths()?;
        if pending.len() >= MAX_OUTBOX_FILES {
            bail!(
                "result outbox is full ({} pending files); refusing to accept more tasks",
                MAX_OUTBOX_FILES
            );
        }

        let bytes = serde_json::to_vec(outcome)?;
        if bytes.len() > MAX_TASK_BODY_BYTES {
            bail!("serialized task result exceeds the outbox size limit");
        }

        let temporary = self
            .directory
            .join(format!(".{}.{}.tmp", Uuid::new_v4(), "result"));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }

        let write_result = (|| -> Result<()> {
            let mut file = options.open(&temporary)?;
            file.write_all(&bytes)?;
            file.sync_all()?;
            fs::rename(&temporary, &path)?;
            // Persist the directory entry too, not just the file contents.
            File::open(&self.directory)?.sync_all()?;
            Ok(())
        })();

        if write_result.is_err() {
            let _ = fs::remove_file(&temporary);
        }
        if write_result.is_ok() {
            info!(
                task_id = %outcome.task_id,
                result_bytes = bytes.len(),
                "task result persisted to local outbox"
            );
        }
        write_result
    }

    fn pending_paths(&self) -> Result<Vec<PathBuf>> {
        let mut paths = fs::read_dir(&self.directory)?
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .filter(|path| {
                path.extension()
                    .is_some_and(|extension| extension == "json")
            })
            .collect::<Vec<_>>();
        paths.sort();
        Ok(paths)
    }

    fn load(&self, path: &Path) -> Result<TaskOutcome> {
        let metadata = fs::metadata(path)?;
        if metadata.len() as usize > MAX_TASK_BODY_BYTES {
            bail!("outbox result {} exceeds the size limit", path.display());
        }
        let bytes = fs::read(path)?;
        serde_json::from_slice(&bytes)
            .with_context(|| format!("decode outbox result {}", path.display()))
    }

    fn acknowledge(&self, path: &Path) -> Result<()> {
        fs::remove_file(path)
            .with_context(|| format!("remove acknowledged result {}", path.display()))
    }
}

#[cfg(feature = "onnx-runtime")]
fn supported_tasks() -> Vec<&'static str> {
    vec!["matmul_f32", "onnx_infer_f32"]
}

#[cfg(not(feature = "onnx-runtime"))]
fn supported_tasks() -> Vec<&'static str> {
    vec!["matmul_f32"]
}
pub async fn run(
    controller: &str,
    token: &str,
    max_load_ratio: f64,
    reserve_memory_mb: u64,
    poll_ms: u64,
    mut shutdown: watch::Receiver<bool>,
) -> Result<()> {
    if !max_load_ratio.is_finite() || !(0.05..=8.0).contains(&max_load_ratio) {
        bail!("max_load_ratio must be between 0.05 and 8.0");
    }
    if !(500..=60_000).contains(&poll_ms) {
        bail!("poll_ms must be between 500 and 60000");
    }

    let base = validate_controller(controller)?;
    let client = Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(30))
        .pool_idle_timeout(Duration::from_secs(90))
        .user_agent(concat!("edge-compute/", env!("CARGO_PKG_VERSION")))
        .build()?;
    let outbox = Outbox::new()?;

    let mut reconnect_delay = Duration::from_secs(1);
    loop {
        if *shutdown.borrow() {
            info!("shutdown requested");
            return Ok(());
        }

        let registration = RegistrationRequest {
            device: system::snapshot()?,
            agent_version: env!("CARGO_PKG_VERSION"),
            supported_tasks: supported_tasks(),
        };

        match register(&client, &base, token, &registration).await {
            Ok(response) => {
                if response.worker_id.trim().is_empty() {
                    warn!("controller returned an empty worker_id; retrying registration");
                } else {
                    info!(worker_id = %response.worker_id, "registered with controller");
                    let poll_interval = Duration::from_millis(
                        response
                            .poll_interval_ms
                            .unwrap_or(poll_ms)
                            .clamp(500, 60_000),
                    );
                    match run_session(
                        Session {
                            client: &client,
                            base: &base,
                            token,
                            worker_id: &response.worker_id,
                            max_load_ratio,
                            reserve_memory_mb,
                            poll_interval,
                            outbox: &outbox,
                        },
                        &mut shutdown,
                    )
                    .await
                    {
                        Ok(()) if *shutdown.borrow() => return Ok(()),
                        Ok(()) => warn!("worker session ended; reconnecting"),
                        Err(error) => warn!(%error, "worker session failed; reconnecting"),
                    }
                    reconnect_delay = Duration::from_secs(1);
                }
            }
            Err(error) => {
                warn!(%error, ?reconnect_delay, "controller registration failed");
            }
        }

        if sleep_or_shutdown(&mut shutdown, reconnect_delay).await {
            info!("shutdown requested while reconnecting");
            return Ok(());
        }
        reconnect_delay = (reconnect_delay * 2).min(Duration::from_secs(60));
    }
}

async fn register(
    client: &Client,
    base: &Url,
    token: &str,
    registration: &RegistrationRequest,
) -> Result<RegistrationResponse> {
    let url = endpoint(base, &["v1", "worker", "register"])?;
    let body = serde_json::to_vec(registration)?;
    let request_bytes = body.len();
    let started = Instant::now();
    let response = client
        .post(url)
        .bearer_auth(token)
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .body(body)
        .send()
        .await?;
    let status = response.status();
    let response = response
        .error_for_status()
        .context("controller registration failed")?;
    let (registration, response_bytes) =
        decode_json_counted(response, MAX_TASK_BODY_BYTES, "registration response").await?;
    info!(
        stage = "register",
        http_status = status.as_u16(),
        request_bytes,
        response_bytes,
        elapsed_ms = started.elapsed().as_millis(),
        "worker protocol exchange"
    );
    Ok(registration)
}

struct Session<'a> {
    client: &'a Client,
    base: &'a Url,
    token: &'a str,
    worker_id: &'a str,
    max_load_ratio: f64,
    reserve_memory_mb: u64,
    poll_interval: Duration,
    outbox: &'a Outbox,
}

async fn run_session(session: Session<'_>, shutdown: &mut watch::Receiver<bool>) -> Result<()> {
    let Session {
        client,
        base,
        token,
        worker_id,
        max_load_ratio,
        reserve_memory_mb,
        poll_interval,
        outbox,
    } = session;
    let mut last_heartbeat = Instant::now() - Duration::from_secs(31);

    loop {
        if *shutdown.borrow() {
            return Ok(());
        }

        if last_heartbeat.elapsed() >= Duration::from_secs(30) {
            send_heartbeat(client, base, token, worker_id).await?;
            last_heartbeat = Instant::now();
        }

        flush_outbox(client, base, token, outbox).await?;

        if !system::can_accept_work(max_load_ratio, reserve_memory_mb) {
            info!("resource guard active; heartbeat continues but no new task is requested");
            if sleep_or_shutdown(shutdown, poll_interval.min(Duration::from_secs(5))).await {
                return Ok(());
            }
            continue;
        }

        match fetch_next_task(client, base, token, worker_id).await? {
            Some(task) => {
                let task_id = task.id.clone();
                let task_kind = task.kind.clone();
                let outcome = execute_task(worker_id, task).await;
                info!(
                    task_id = %task_id,
                    task_kind = %task_kind,
                    outcome = %outcome.status,
                    backend = ?outcome.backend,
                    execution_ms = outcome.elapsed_ms,
                    result_bytes = serde_json::to_vec(&outcome)?.len(),
                    "task execution finished"
                );
                outbox.persist(&outcome)?;
                flush_outbox(client, base, token, outbox).await?;
            }
            None => {
                if sleep_or_shutdown(shutdown, poll_interval).await {
                    return Ok(());
                }
            }
        }
    }
}

async fn send_heartbeat(client: &Client, base: &Url, token: &str, worker_id: &str) -> Result<()> {
    let heartbeat_url = endpoint(base, &["v1", "worker", "heartbeat"])?;
    let heartbeat = json!({
        "worker_id": worker_id,
        "agent_version": env!("CARGO_PKG_VERSION"),
        "device": system::snapshot()?,
    });
    let body = serde_json::to_vec(&heartbeat)?;
    let request_bytes = body.len();
    let started = Instant::now();
    let response = client
        .post(heartbeat_url)
        .bearer_auth(token)
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .body(body)
        .send()
        .await?;
    let status = response.status();
    let response_bytes = response.content_length().unwrap_or(0);
    response
        .error_for_status()
        .context("heartbeat request failed")?;
    info!(
        stage = "heartbeat",
        http_status = status.as_u16(),
        request_bytes,
        response_bytes_declared = response_bytes,
        elapsed_ms = started.elapsed().as_millis(),
        "worker protocol exchange"
    );
    Ok(())
}

async fn flush_outbox(client: &Client, base: &Url, token: &str, outbox: &Outbox) -> Result<()> {
    for path in outbox.pending_paths()? {
        let outcome = outbox.load(&path)?;
        let url = endpoint(base, &["v1", "worker", "tasks", &outcome.task_id, "result"])?;
        let body = serde_json::to_vec(&outcome)?;
        let request_bytes = body.len();
        let started = Instant::now();
        let response = client
            .post(url)
            .bearer_auth(token)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(body)
            .send()
            .await?;
        let status = response.status();
        let response_bytes = response.content_length().unwrap_or(0);
        response
            .error_for_status()
            .with_context(|| format!("result submission failed for task {}", outcome.task_id))?;
        info!(
            stage = "result_submit",
            task_id = %outcome.task_id,
            outcome = %outcome.status,
            http_status = status.as_u16(),
            request_bytes,
            response_bytes_declared = response_bytes,
            elapsed_ms = started.elapsed().as_millis(),
            "worker protocol exchange"
        );
        outbox.acknowledge(&path)?;
        info!(task_id = %outcome.task_id, "task result acknowledged by controller");
    }
    Ok(())
}

async fn fetch_next_task(
    client: &Client,
    base: &Url,
    token: &str,
    worker_id: &str,
) -> Result<Option<TaskEnvelope>> {
    let mut url = endpoint(base, &["v1", "worker", "tasks", "next"])?;
    url.query_pairs_mut().append_pair("worker_id", worker_id);
    let started = Instant::now();
    let response = client.get(url).bearer_auth(token).send().await?;
    let status = response.status();
    if status == StatusCode::NO_CONTENT {
        info!(
            stage = "task_poll",
            http_status = status.as_u16(),
            request_bytes = 0,
            response_bytes = 0,
            elapsed_ms = started.elapsed().as_millis(),
            "worker protocol exchange"
        );
        return Ok(None);
    }
    let response = response
        .error_for_status()
        .context("task endpoint returned an error")?;
    let (task, response_bytes): (TaskEnvelope, usize) =
        decode_json_counted(response, MAX_TASK_BODY_BYTES, "task envelope").await?;
    info!(
        stage = "task_poll",
        http_status = status.as_u16(),
        request_bytes = 0,
        response_bytes,
        task_id = %task.id,
        task_kind = %task.kind,
        elapsed_ms = started.elapsed().as_millis(),
        "worker protocol exchange"
    );
    if task.id.is_empty()
        || task.id.len() > 128
        || !task
            .id
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, '-' | '_'))
    {
        bail!("controller returned an invalid task id");
    }
    Ok(Some(task))
}

async fn decode_json_counted<T: for<'de> Deserialize<'de>>(
    mut response: Response,
    limit: usize,
    description: &str,
) -> Result<(T, usize)> {
    if response
        .content_length()
        .is_some_and(|length| length > limit as u64)
    {
        bail!("{description} exceeds the {limit}-byte limit");
    }

    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if bytes.len().saturating_add(chunk.len()) > limit {
            bail!("{description} exceeds the {limit}-byte limit");
        }
        bytes.extend_from_slice(&chunk);
    }
    let byte_count = bytes.len();
    let value = serde_json::from_slice(&bytes).with_context(|| format!("invalid {description}"))?;
    Ok((value, byte_count))
}

async fn sleep_or_shutdown(shutdown: &mut watch::Receiver<bool>, duration: Duration) -> bool {
    tokio::select! {
        _ = sleep(duration) => false,
        changed = shutdown.changed() => changed.is_err() || *shutdown.borrow(),
    }
}

fn validate_controller(controller: &str) -> Result<Url> {
    let url = Url::parse(controller).context("controller must be a valid absolute URL")?;
    if !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        bail!("controller URL must not contain credentials, query parameters or a fragment");
    }

    let loopback = match url.host() {
        Some(Host::Ipv4(address)) => address.is_loopback(),
        Some(Host::Ipv6(address)) => address.is_loopback(),
        Some(Host::Domain(host)) => host.eq_ignore_ascii_case("localhost"),
        None => false,
    };

    if url.scheme() != "https" && !(url.scheme() == "http" && loopback) {
        bail!("controller must use HTTPS; HTTP is permitted only for loopback hosts");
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
                                status: "completed".into(),
                                backend: Some("gpu".into()),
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
                        status: "completed".into(),
                        backend: Some("cpu".into()),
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
        "onnx_infer_f32" => {
            #[cfg(feature = "onnx-runtime")]
            {
                match serde_json::from_value::<OnnxInferencePayload>(task.payload) {
                    Ok(payload) => {
                        let task_id = task.id;
                        let model_id = payload.model_id;
                        let backend = if cfg!(feature = "onnx-cuda") {
                            "onnxruntime-cuda"
                        } else {
                            "onnxruntime-cpu"
                        };
                        match crate::onnx_runtime::infer(&model_id, payload.shape, payload.values)
                            .await
                        {
                            Ok(output) => TaskOutcome {
                                worker_id: worker_id.to_owned(),
                                task_id,
                                status: "completed".into(),
                                backend: Some(backend.into()),
                                elapsed_ms: started.elapsed().as_millis(),
                                output: Some(json!({
                                    "shape": output.shape,
                                    "values": output.values
                                })),
                                error: None,
                            },
                            Err(error) => rejected(
                                worker_id,
                                &task_id,
                                started,
                                format!("ONNX inference failed: {error}"),
                            ),
                        }
                    }
                    Err(error) => rejected(
                        worker_id,
                        &task.id,
                        started,
                        format!("invalid ONNX inference payload: {error}"),
                    ),
                }
            }
            #[cfg(not(feature = "onnx-runtime"))]
            {
                rejected(
                    worker_id,
                    &task.id,
                    started,
                    "ONNX inference is disabled in this build".into(),
                )
            }
        }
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
        status: "rejected".into(),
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
        assert!(validate_controller("http://[::1]:8080").is_ok());
    }

    #[test]
    fn rejects_controller_url_with_embedded_credentials() {
        assert!(validate_controller("https://user:pass@controller.example").is_err());
    }

    #[test]
    fn rejects_controller_url_with_query_or_fragment() {
        assert!(validate_controller("https://controller.example?token=leak").is_err());
        assert!(validate_controller("https://controller.example/#fragment").is_err());
    }
}

#[cfg(test)]
mod outbox_tests {
    use super::{Outbox, TaskOutcome};
    use serde_json::json;
    use std::fs;
    use uuid::Uuid;

    fn outbox() -> (std::path::PathBuf, Outbox) {
        let root = std::env::temp_dir().join(format!("edge-outbox-test-{}", Uuid::new_v4()));
        let outbox = Outbox::at(root.join("outbox")).expect("create test outbox");
        (root, outbox)
    }

    fn completed(task_id: &str, value: f32) -> TaskOutcome {
        TaskOutcome {
            worker_id: "worker-test".into(),
            task_id: task_id.into(),
            status: "completed".into(),
            backend: Some("cpu".into()),
            elapsed_ms: 12,
            output: Some(json!({"values": [value]})),
            error: None,
        }
    }

    #[test]
    fn persists_result_before_network_submission_and_can_reload_it() {
        let (root, outbox) = outbox();
        let expected = completed("task-durable", 42.0);

        outbox.persist(&expected).expect("persist result");
        let paths = outbox.pending_paths().expect("list pending");
        assert_eq!(paths.len(), 1);
        assert_eq!(outbox.load(&paths[0]).expect("load result"), expected);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let directory_mode = fs::metadata(&outbox.directory)
                .expect("outbox directory metadata")
                .permissions()
                .mode()
                & 0o777;
            let file_mode = fs::metadata(&paths[0])
                .expect("outbox file metadata")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(directory_mode, 0o700);
            assert_eq!(file_mode, 0o600);
        }

        fs::remove_dir_all(root).expect("remove test outbox");
    }

    #[test]
    fn duplicate_task_id_does_not_replace_the_first_durable_result() {
        let (root, outbox) = outbox();
        let original = completed("task-same-id", 10.0);
        let conflicting = TaskOutcome {
            worker_id: "worker-test".into(),
            task_id: "task-same-id".into(),
            status: "rejected".into(),
            backend: None,
            elapsed_ms: 20,
            output: None,
            error: Some("retry payload differs".into()),
        };

        outbox.persist(&original).expect("persist original");
        outbox
            .persist(&conflicting)
            .expect("duplicate should be idempotent");
        let paths = outbox.pending_paths().expect("list pending");
        assert_eq!(paths.len(), 1);
        assert_eq!(outbox.load(&paths[0]).expect("load original"), original);

        fs::remove_dir_all(root).expect("remove test outbox");
    }

    #[test]
    fn acknowledgement_removes_a_result_from_the_pending_queue() {
        let (root, outbox) = outbox();
        let expected = completed("task-ack", 99.0);
        outbox.persist(&expected).expect("persist result");

        let paths = outbox.pending_paths().expect("list pending");
        assert_eq!(paths.len(), 1);
        outbox.acknowledge(&paths[0]).expect("acknowledge result");
        assert!(outbox.pending_paths().expect("list after ack").is_empty());

        fs::remove_dir_all(root).expect("remove test outbox");
    }

    #[test]
    fn invalid_or_oversized_outbox_records_are_not_accepted() {
        let (root, outbox) = outbox();
        let oversized = TaskOutcome {
            worker_id: "worker-test".into(),
            task_id: "task-oversized".into(),
            status: "completed".into(),
            backend: Some("cpu".into()),
            elapsed_ms: 1,
            output: Some(json!({"payload": "x".repeat(2 * 1024 * 1024)})),
            error: None,
        };
        assert!(outbox.persist(&oversized).is_err());
        assert!(outbox.pending_paths().expect("list pending").is_empty());

        let invalid = root.join("outbox").join("corrupt.json");
        fs::write(&invalid, b"{not-json").expect("write corrupt record");
        assert!(outbox.load(&invalid).is_err());

        fs::remove_dir_all(root).expect("remove test outbox");
    }
}
