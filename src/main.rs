use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand, ValueEnum};
use edge_compute::{compute, earnapp, gpu, model, provider, system};
use serde::Serialize;
use std::path::PathBuf;
use std::time::Instant;
use tokio::sync::watch;
use tracing_subscriber::EnvFilter;

#[derive(Parser)]
#[command(
    name = "edge-compute",
    version,
    about = "Resource-aware Linux compute worker"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Print CPU, memory, device identity and GPU inventory.
    Status,
    /// Run a local matrix-multiplication workload.
    Compute {
        #[arg(long, default_value_t = 64)]
        size: usize,
        #[arg(long, value_enum, default_value_t = BackendChoice::Auto)]
        backend: BackendChoice,
    },
    /// Import and inspect locally cached ONNX models.
    Model {
        #[command(subcommand)]
        action: ModelAction,
    },
    /// Build a candidate browser URL for an existing EarnApp bandwidth device ID.
    /// This does not create a device or register a CPU/GPU worker.
    #[command(name = "earnapp-bandwidth-link", alias = "earnapp-link")]
    EarnappBandwidthLink {
        #[arg(long)]
        node_id: String,
    },
    /// Build a candidate account-link URL from an existing Windows ID or its official install-ID file.
    #[command(name = "earnapp-windows-device-link")]
    EarnappWindowsDeviceLink {
        #[arg(
            long,
            conflicts_with = "install_id_file",
            required_unless_present = "install_id_file"
        )]
        device_id: Option<String>,
        #[arg(
            long,
            value_name = "FILE",
            conflicts_with = "device_id",
            required_unless_present = "device_id"
        )]
        install_id_file: Option<PathBuf>,
    },
    /// Inspect an existing official Windows install ID and local desktop settings without network access.
    #[command(name = "earnapp-windows-inspect")]
    EarnappWindowsInspect {
        #[arg(long, value_name = "FILE")]
        install_id_file: PathBuf,
        #[arg(long, value_name = "FILE")]
        settings_file: PathBuf,
        #[arg(long, default_value = "1.764.57")]
        expected_app_version: String,
    },
    /// Connect to a compatible, self-hosted Edge Compute Protocol v1 controller.
    Connect {
        #[arg(long)]
        controller: String,
        #[arg(long, default_value_t = 0.70)]
        max_load_ratio: f64,
        #[arg(long, default_value_t = 512)]
        reserve_memory_mb: u64,
        #[arg(long, default_value_t = 2500)]
        poll_ms: u64,
    },
}

#[derive(Subcommand)]
enum ModelAction {
    /// Verify SHA-256 and import an ONNX model into the private cache.
    Add {
        #[arg(long)]
        id: String,
        #[arg(long)]
        file: PathBuf,
        #[arg(long)]
        sha256: String,
    },
    /// List locally cached ONNX models.
    List,
    /// Run a local ONNX tensor inference (requires --features onnx-runtime).
    Infer {
        #[arg(long)]
        id: String,
        #[arg(long, value_delimiter = ',')]
        shape: Vec<usize>,
        #[arg(long, value_delimiter = ',')]
        values: Vec<f32>,
    },
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum BackendChoice {
    Auto,
    Cpu,
    Gpu,
}

#[derive(Serialize)]
struct ComputeReport {
    size: usize,
    backend: &'static str,
    elapsed_ms: u128,
    checksum: f64,
}

#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn main() -> Result<()> {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(false)
        .init();

    match Cli::parse().command {
        Command::Status => {
            let status = system::snapshot()?;
            println!("{}", serde_json::to_string_pretty(&status)?);
        }
        Command::Compute { size, backend } => {
            if !(1..=512).contains(&size) {
                bail!("--size must be between 1 and 512");
            }

            let a = compute::demo_matrix(size, 17);
            let b = compute::demo_matrix(size, 43);
            let started = Instant::now();

            let (output, backend_name) = match backend {
                BackendChoice::Cpu => {
                    let result = compute::matmul_cpu(size, &a, &b, system::cpu_worker_budget())?;
                    (result, "cpu")
                }
                BackendChoice::Gpu => {
                    let result = gpu::matmul(size, &a, &b).await?;
                    (result, "gpu")
                }
                BackendChoice::Auto => match gpu::matmul(size, &a, &b).await {
                    Ok(result) => (result, "gpu"),
                    Err(error) => {
                        tracing::debug!(%error, "GPU unavailable; using bounded CPU backend");
                        let result =
                            compute::matmul_cpu(size, &a, &b, system::cpu_worker_budget())?;
                        (result, "cpu")
                    }
                },
            };

            let report = ComputeReport {
                size,
                backend: backend_name,
                elapsed_ms: started.elapsed().as_millis(),
                checksum: compute::checksum(&output),
            };
            println!("{}", serde_json::to_string_pretty(&report)?);
        }
        Command::Model { action } => {
            match action {
                ModelAction::Add { id, file, sha256 } => {
                    let info = model::import_model(&id, &file, &sha256)?;
                    println!("{}", serde_json::to_string_pretty(&info)?);
                }
                ModelAction::List => {
                    let models = model::list_models()?;
                    println!("{}", serde_json::to_string_pretty(&models)?);
                }
                ModelAction::Infer { id, shape, values } => {
                    #[cfg(feature = "onnx-runtime")]
                    {
                        let result = edge_compute::onnx_runtime::infer(&id, shape, values).await?;
                        println!("{}", serde_json::to_string_pretty(&result)?);
                    }
                    #[cfg(not(feature = "onnx-runtime"))]
                    {
                        let _ = (id, shape, values);
                        bail!("ONNX inference is not compiled in; rebuild with --features onnx-runtime");
                    }
                }
            }
        }
        Command::EarnappBandwidthLink { node_id } => {
            let url = earnapp::bandwidth_registration_url(&node_id)?;
            eprintln!(
                "Note: this is a bandwidth-device link formatter only; it does not provision or register a device and does not enroll CPU/GPU compute."
            );
            println!("{url}");
        }
        Command::EarnappWindowsDeviceLink {
            device_id,
            install_id_file,
        } => {
            let url = match (device_id, install_id_file) {
                (Some(device_id), None) => earnapp::windows_device_registration_url(&device_id)?,
                (None, Some(path)) => {
                    let raw = std::fs::read_to_string(&path).with_context(|| {
                        format!("read official install ID file {}", path.display())
                    })?;
                    earnapp::windows_device_registration_url_from_install_id(&raw)?
                }
                _ => bail!("provide exactly one of --device-id or --install-id-file"),
            };
            eprintln!(
                "Note: candidate account-link URL only; the official app's provisioning and account flow are separate. This does not enroll a third-party Linux CPU/GPU worker."
            );
            println!("{url}");
        }
        Command::EarnappWindowsInspect {
            install_id_file,
            settings_file,
            expected_app_version,
        } => {
            let install_id = std::fs::read_to_string(&install_id_file).with_context(|| {
                format!(
                    "read official install ID file {}",
                    install_id_file.display()
                )
            })?;
            let settings = std::fs::read_to_string(&settings_file).with_context(|| {
                format!(
                    "read official settings file {}",
                    settings_file.display()
                )
            })?;
            let audit =
                earnapp::audit_windows_install(&install_id, &settings, &expected_app_version)?;
            eprintln!(
                "Local-only audit: account values are redacted; no request is sent to EarnApp.\n\
                 provisioning_confirmed_for_version is inferred from the desktop app's persisted install_version."
            );
            println!("{}", serde_json::to_string_pretty(&audit)?);
        }
        Command::Connect {
            controller,
            max_load_ratio,
            reserve_memory_mb,
            poll_ms,
        } => {
            if !max_load_ratio.is_finite() || !(0.05..=8.0).contains(&max_load_ratio) {
                bail!("--max-load-ratio must be between 0.05 and 8.0");
            }
            if !(500..=60_000).contains(&poll_ms) {
                bail!("--poll-ms must be between 500 and 60000");
            }
            let token = std::env::var("EDGE_COMPUTE_TOKEN")
                .map_err(|_| anyhow::anyhow!("EDGE_COMPUTE_TOKEN is required"))?;
            if token.trim().is_empty() {
                bail!("EDGE_COMPUTE_TOKEN must not be empty");
            }

            let (shutdown_tx, shutdown_rx) = watch::channel(false);
            tokio::spawn(async move {
                if tokio::signal::ctrl_c().await.is_ok() {
                    let _ = shutdown_tx.send(true);
                }
            });

            provider::run(
                &controller,
                &token,
                max_load_ratio,
                reserve_memory_mb,
                poll_ms,
                shutdown_rx,
            )
            .await?;
        }
    }

    Ok(())
}
