use anyhow::{Context, Result};
use serde::Serialize;
use std::env;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::thread;
use uuid::Uuid;

use crate::gpu::{self, GpuInfo};

#[derive(Debug, Serialize)]
pub struct SystemSnapshot {
    pub device_id: String,
    pub os: &'static str,
    pub architecture: &'static str,
    pub logical_cpu_count: usize,
    pub available_memory_mb: Option<u64>,
    pub total_memory_mb: Option<u64>,
    pub load_average_1m: Option<f64>,
    pub gpus: Vec<GpuInfo>,
}

pub fn snapshot() -> Result<SystemSnapshot> {
    let (available_memory_mb, total_memory_mb) = memory_info();
    Ok(SystemSnapshot {
        device_id: device_id()?,
        os: env::consts::OS,
        architecture: env::consts::ARCH,
        logical_cpu_count: cpu_count(),
        available_memory_mb,
        total_memory_mb,
        load_average_1m: load_average_1m(),
        gpus: gpu::list_adapters(),
    })
}

pub fn cpu_count() -> usize {
    thread::available_parallelism()
        .map(usize::from)
        .unwrap_or(1)
        .max(1)
}

pub fn cpu_worker_budget() -> usize {
    cpu_count().saturating_sub(1).max(1).min(8)
}

pub fn can_accept_work(max_load_ratio: f64, reserve_memory_mb: u64) -> bool {
    let cpus = cpu_count().max(1) as f64;
    let load = match load_average_1m() {
        Some(value) => value / cpus,
        None => return false,
    };
    let (available, _) = memory_info();
    let Some(available) = available else {
        return false;
    };
    load <= max_load_ratio && available >= reserve_memory_mb
}

fn memory_info() -> (Option<u64>, Option<u64>) {
    #[cfg(target_os = "linux")]
    {
        let Ok(contents) = fs::read_to_string("/proc/meminfo") else {
            return (None, None);
        };
        let mut available = None;
        let mut total = None;
        for line in contents.lines() {
            let mut fields = line.split_whitespace();
            let Some(key) = fields.next() else { continue };
            let Some(value) = fields.next().and_then(|v| v.parse::<u64>().ok()) else {
                continue;
            };
            match key {
                "MemAvailable:" => available = Some(value / 1024),
                "MemTotal:" => total = Some(value / 1024),
                _ => {}
            }
        }
        (available, total)
    }
    #[cfg(not(target_os = "linux"))]
    {
        (None, None)
    }
}

fn load_average_1m() -> Option<f64> {
    #[cfg(target_os = "linux")]
    {
        fs::read_to_string("/proc/loadavg")
            .ok()?
            .split_whitespace()
            .next()?
            .parse()
            .ok()
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

fn state_directory() -> Result<PathBuf> {
    let base = env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/state")))
        .context("neither XDG_STATE_HOME nor HOME is set")?;
    Ok(base.join("edge-compute"))
}

fn device_id() -> Result<String> {
    let directory = state_directory()?;
    fs::create_dir_all(&directory)
        .with_context(|| format!("create state directory {}", directory.display()))?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o700))?;
    }

    let path = directory.join("device-id");
    match fs::read_to_string(&path) {
        Ok(value) => {
            let value = value.trim();
            if value.len() < 16
                || value.len() > 64
                || !value.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
            {
                anyhow::bail!("stored device identity is malformed: {}", path.display());
            }
            Ok(value.to_owned())
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let value = Uuid::new_v4().to_string();
            let mut options = OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            match options.open(&path) {
                Ok(mut file) => {
                    file.write_all(value.as_bytes())?;
                    file.write_all(b"\n")?;
                    file.sync_all()?;
                    Ok(value)
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    let value = fs::read_to_string(&path)?;
                    Ok(value.trim().to_owned())
                }
                Err(error) => Err(error).with_context(|| format!("create {}", path.display())),
            }
        }
        Err(error) => Err(error).with_context(|| format!("read {}", path.display())),
    }
}

#[cfg(test)]
mod tests {
    use super::{cpu_count, cpu_worker_budget};

    #[test]
    fn worker_budget_is_bounded_and_nonzero() {
        let budget = cpu_worker_budget();
        assert!(budget >= 1);
        assert!(budget <= 8);
        assert!(budget <= cpu_count());
    }
}
