use anyhow::{Context, Result};
use serde::Serialize;
use std::env;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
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
    pub wgpu_backend_compiled: bool,
}

#[derive(Debug)]
struct CgroupMembership {
    controllers: Vec<String>,
    path: PathBuf,
}

#[derive(Debug)]
struct CgroupMount {
    fs_type: String,
    controllers: Vec<String>,
    root: PathBuf,
    mount_point: PathBuf,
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
        wgpu_backend_compiled: cfg!(feature = "gpu-wgpu"),
    })
}

pub fn cpu_count() -> usize {
    let host_count = thread::available_parallelism()
        .map(usize::from)
        .unwrap_or(1)
        .max(1);

    host_count
        .min(cgroup_cpu_quota().unwrap_or(usize::MAX))
        .min(cgroup_cpuset_count().unwrap_or(usize::MAX))
        .max(1)
}

pub fn cpu_worker_budget() -> usize {
    cpu_count().saturating_sub(1).clamp(1, 8)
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

pub fn state_directory() -> Result<PathBuf> {
    let base = env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/state")))
        .context("neither XDG_STATE_HOME nor HOME is set")?;
    Ok(base.join("edge-compute"))
}

fn memory_info() -> (Option<u64>, Option<u64>) {
    let host = host_memory_info();
    let group = cgroup_memory_info();

    match (host, group) {
        ((Some(host_available), Some(host_total)), Some((group_available, group_total))) => (
            Some(host_available.min(group_available)),
            Some(host_total.min(group_total)),
        ),
        ((available, total), Some((group_available, group_total))) => (
            available.map(|value| value.min(group_available)),
            total.map(|value| value.min(group_total)),
        ),
        ((available, total), None) => (available, total),
    }
}

fn host_memory_info() -> (Option<u64>, Option<u64>) {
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

fn cgroup_memory_info() -> Option<(u64, u64)> {
    #[cfg(target_os = "linux")]
    {
        let mut best: Option<(u64, u64)> = None;

        for (fs_type, paths) in cgroup_hierarchies("memory") {
            let unified = fs_type == "cgroup2";
            if let Some((available, total)) = effective_memory_for_paths(&paths, unified) {
                best = Some(match best {
                    Some((best_available, best_total)) => {
                        (best_available.min(available), best_total.min(total))
                    }
                    None => (available, total),
                });
            }
        }

        best.map(|(available, total)| (available / 1024 / 1024, total / 1024 / 1024))
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

fn effective_memory_for_paths(paths: &[PathBuf], unified: bool) -> Option<(u64, u64)> {
    let mut best: Option<(u64, u64)> = None;

    for path in paths {
        let Some((limit, usage)) = memory_limit_usage(path, unified) else {
            continue;
        };
        let available = limit.saturating_sub(usage);
        best = Some(match best {
            Some((best_available, best_total)) => {
                (best_available.min(available), best_total.min(limit))
            }
            None => (available, limit),
        });
    }

    best
}

fn memory_limit_usage(path: &Path, unified: bool) -> Option<(u64, u64)> {
    let (limit_file, usage_file) = if unified {
        ("memory.max", "memory.current")
    } else {
        ("memory.limit_in_bytes", "memory.usage_in_bytes")
    };

    let limit_raw = fs::read_to_string(path.join(limit_file)).ok()?;
    let limit = parse_memory_limit(&limit_raw)?;
    let usage = fs::read_to_string(path.join(usage_file))
        .ok()?
        .trim()
        .parse::<u64>()
        .ok()?;

    Some((limit, usage))
}

fn parse_memory_limit(raw: &str) -> Option<u64> {
    let value = raw.trim().parse::<u64>().ok()?;
    if value == 0 || value >= (1_u64 << 60) {
        None
    } else {
        Some(value)
    }
}

fn cgroup_cpu_quota() -> Option<usize> {
    #[cfg(target_os = "linux")]
    {
        let mut minimum_ratio: Option<f64> = None;

        for (fs_type, paths) in cgroup_hierarchies("cpu") {
            let unified = fs_type == "cgroup2";
            if let Some(ratio) = minimum_cpu_quota_for_paths(&paths, unified) {
                minimum_ratio = Some(match minimum_ratio {
                    Some(current) => current.min(ratio),
                    None => ratio,
                });
            }
        }

        minimum_ratio.map(cpu_ratio_to_count)
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

fn minimum_cpu_quota_for_paths(paths: &[PathBuf], unified: bool) -> Option<f64> {
    paths
        .iter()
        .filter_map(|path| cpu_quota_ratio(path, unified))
        .reduce(f64::min)
}

fn cpu_quota_ratio(path: &Path, unified: bool) -> Option<f64> {
    if unified {
        let raw = fs::read_to_string(path.join("cpu.max")).ok()?;
        parse_cpu_max(&raw)
    } else {
        let quota = fs::read_to_string(path.join("cpu.cfs_quota_us"))
            .ok()?
            .trim()
            .parse::<i64>()
            .ok()?;
        let period = fs::read_to_string(path.join("cpu.cfs_period_us"))
            .ok()?
            .trim()
            .parse::<u64>()
            .ok()?;

        if quota <= 0 || period == 0 {
            return None;
        }
        let ratio = quota as f64 / period as f64;
        (ratio.is_finite() && ratio > 0.0).then_some(ratio)
    }
}

fn parse_cpu_max(raw: &str) -> Option<f64> {
    let mut fields = raw.split_whitespace();
    let quota = fields.next()?;
    let period = fields.next()?.parse::<u64>().ok()?;
    if quota == "max" || period == 0 {
        return None;
    }

    let quota = quota.parse::<u64>().ok()?;
    if quota == 0 {
        return None;
    }

    let ratio = quota as f64 / period as f64;
    (ratio.is_finite() && ratio > 0.0).then_some(ratio)
}

fn cpu_ratio_to_count(ratio: f64) -> usize {
    ratio.ceil().clamp(1.0, usize::MAX as f64) as usize
}

fn cgroup_cpuset_count() -> Option<usize> {
    #[cfg(target_os = "linux")]
    {
        let mut minimum = None;

        for (fs_type, paths) in cgroup_hierarchies("cpuset") {
            let unified = fs_type == "cgroup2";
            let count = paths.iter().find_map(|path| {
                let candidates: &[&str] = if unified {
                    &["cpuset.cpus.effective", "cpuset.cpus"]
                } else {
                    &["cpuset.effective_cpus", "cpuset.cpus"]
                };

                candidates.iter().find_map(|name| {
                    let raw = fs::read_to_string(path.join(name)).ok()?;
                    parse_cpu_set_count(&raw)
                })
            });

            if let Some(count) = count {
                minimum = Some(minimum.map_or(count, |current: usize| current.min(count)));
            }
        }

        minimum
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

fn parse_cpu_set_count(raw: &str) -> Option<usize> {
    let mut ranges = Vec::new();

    for part in raw.trim().split(',') {
        let part = part.trim();
        if part.is_empty() {
            return None;
        }

        let (start, end) = match part.split_once('-') {
            Some((start, end)) => (start.parse::<u64>().ok()?, end.parse::<u64>().ok()?),
            None => {
                let cpu = part.parse::<u64>().ok()?;
                (cpu, cpu)
            }
        };

        if start > end {
            return None;
        }
        ranges.push((start, end));
    }

    if ranges.is_empty() {
        return None;
    }

    ranges.sort_unstable_by_key(|range| range.0);
    let mut merged: Vec<(u64, u64)> = Vec::with_capacity(ranges.len());

    for (start, end) in ranges {
        match merged.last_mut() {
            Some((_, last_end)) if start <= last_end.saturating_add(1) => {
                *last_end = (*last_end).max(end);
            }
            _ => merged.push((start, end)),
        }
    }

    let total = merged.iter().try_fold(0_u64, |sum, (start, end)| {
        sum.checked_add(end.checked_sub(*start)?.checked_add(1)?)
    })?;

    usize::try_from(total).ok()
}

fn cgroup_hierarchies(controller: &str) -> Vec<(String, Vec<PathBuf>)> {
    let Ok(membership_raw) = fs::read_to_string("/proc/self/cgroup") else {
        return Vec::new();
    };
    let Ok(mountinfo_raw) = fs::read_to_string("/proc/self/mountinfo") else {
        return Vec::new();
    };

    let memberships = parse_cgroup_memberships(&membership_raw);
    let mounts = parse_cgroup_mounts(&mountinfo_raw);
    let mut hierarchies = Vec::new();

    for mount in mounts {
        let membership = if mount.fs_type == "cgroup2" {
            memberships
                .iter()
                .find(|entry| entry.controllers.is_empty())
        } else if mount.fs_type == "cgroup" && mount.controllers.iter().any(|v| v == controller) {
            memberships
                .iter()
                .find(|entry| entry.controllers.iter().any(|value| value == controller))
        } else {
            None
        };

        let Some(membership) = membership else {
            continue;
        };
        let Some(current) =
            resolve_cgroup_directory(&mount.root, &mount.mount_point, &membership.path)
        else {
            continue;
        };
        let paths = cgroup_ancestor_paths(&current, &mount.mount_point);
        if !paths.is_empty() {
            hierarchies.push((mount.fs_type, paths));
        }
    }

    hierarchies
}

fn parse_cgroup_memberships(raw: &str) -> Vec<CgroupMembership> {
    raw.lines()
        .filter_map(|line| {
            let mut fields = line.splitn(3, ':');
            let _hierarchy_id = fields.next()?;
            let controllers = fields
                .next()?
                .split(',')
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
                .collect();
            let path = PathBuf::from(fields.next()?);
            if !path.is_absolute() {
                return None;
            }

            Some(CgroupMembership { controllers, path })
        })
        .collect()
}

fn parse_cgroup_mounts(raw: &str) -> Vec<CgroupMount> {
    raw.lines()
        .filter_map(|line| {
            let (mount_fields, filesystem_fields) = line.split_once(" - ")?;
            let mount_fields: Vec<_> = mount_fields.split_whitespace().collect();
            let filesystem_fields: Vec<_> = filesystem_fields.split_whitespace().collect();
            if mount_fields.len() < 5 || filesystem_fields.len() < 3 {
                return None;
            }

            let fs_type = filesystem_fields[0];
            if fs_type != "cgroup" && fs_type != "cgroup2" {
                return None;
            }

            let controllers = filesystem_fields[2]
                .split(',')
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
                .collect();

            Some(CgroupMount {
                fs_type: fs_type.to_owned(),
                controllers,
                root: PathBuf::from(decode_mount_field(mount_fields[3])),
                mount_point: PathBuf::from(decode_mount_field(mount_fields[4])),
            })
        })
        .collect()
}

fn decode_mount_field(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;

    while index < bytes.len() {
        if bytes[index] == b'\\'
            && index + 3 < bytes.len()
            && bytes[index + 1..index + 4]
                .iter()
                .all(|digit| (b'0'..=b'7').contains(digit))
        {
            let value = (bytes[index + 1] - b'0') * 64
                + (bytes[index + 2] - b'0') * 8
                + (bytes[index + 3] - b'0');
            decoded.push(value);
            index += 4;
        } else {
            decoded.push(bytes[index]);
            index += 1;
        }
    }

    String::from_utf8_lossy(&decoded).into_owned()
}

fn resolve_cgroup_directory(
    mount_root: &Path,
    mount_point: &Path,
    membership_path: &Path,
) -> Option<PathBuf> {
    if !mount_root.is_absolute() || !mount_point.is_absolute() || !membership_path.is_absolute() {
        return None;
    }

    let relative = membership_path.strip_prefix(mount_root).ok()?;
    if relative.components().any(|component| {
        matches!(
            component,
            std::path::Component::ParentDir | std::path::Component::RootDir
        )
    }) {
        return None;
    }

    Some(mount_point.join(relative))
}

fn cgroup_ancestor_paths(current: &Path, mount_point: &Path) -> Vec<PathBuf> {
    if !current.starts_with(mount_point) {
        return Vec::new();
    }

    let mut paths = Vec::new();
    let mut cursor = current;

    loop {
        paths.push(cursor.to_path_buf());
        if cursor == mount_point {
            return paths;
        }

        let Some(parent) = cursor.parent() else {
            return Vec::new();
        };
        if !parent.starts_with(mount_point) {
            return Vec::new();
        }
        cursor = parent;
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

fn valid_device_id(value: &str) -> bool {
    (16..=64).contains(&value.len()) && value.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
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
            if !valid_device_id(value) {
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
                    let value = value.trim();
                    if !valid_device_id(value) {
                        anyhow::bail!("stored device identity is malformed: {}", path.display());
                    }
                    Ok(value.to_owned())
                }
                Err(error) => Err(error).with_context(|| format!("create {}", path.display())),
            }
        }
        Err(error) => Err(error).with_context(|| format!("read {}", path.display())),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        cgroup_ancestor_paths, cpu_ratio_to_count, decode_mount_field, effective_memory_for_paths,
        minimum_cpu_quota_for_paths, parse_cgroup_memberships, parse_cgroup_mounts, parse_cpu_max,
        parse_cpu_set_count, parse_memory_limit, resolve_cgroup_directory,
    };
    use std::fs;
    use std::path::{Path, PathBuf};
    use uuid::Uuid;

    fn temporary_directory() -> PathBuf {
        let path = std::env::temp_dir().join(format!("edge-cgroup-test-{}", Uuid::new_v4()));
        fs::create_dir_all(&path).expect("create test directory");
        path
    }

    fn write_file(directory: &Path, name: &str, contents: &str) {
        fs::create_dir_all(directory).expect("create cgroup directory");
        fs::write(directory.join(name), contents).expect("write cgroup fixture");
    }

    #[test]
    fn worker_budget_is_bounded_and_nonzero() {
        let budget = super::cpu_worker_budget();
        assert!((1..=8).contains(&budget));
        assert!(budget <= super::cpu_count());
    }

    #[test]
    fn recognizes_unlimited_cgroup_memory() {
        assert_eq!(parse_memory_limit("max"), None);
        assert_eq!(parse_memory_limit("9223372036854771712"), None);
        assert_eq!(parse_memory_limit("1073741824"), Some(1_073_741_824));
    }

    #[test]
    fn parses_unified_and_legacy_cgroup_memberships() {
        let memberships = parse_cgroup_memberships(
            "0::/user.slice/user-1000.slice/session-2.scope\n\
             5:cpu,cpuacct:/user.slice/service.scope\n\
             6:memory:/user.slice/service.scope\n",
        );

        assert_eq!(memberships.len(), 3);
        assert!(memberships[0].controllers.is_empty());
        assert_eq!(
            memberships[0].path,
            PathBuf::from("/user.slice/user-1000.slice/session-2.scope")
        );
        assert!(memberships[1]
            .controllers
            .iter()
            .any(|value| value == "cpu"));
        assert!(memberships[2]
            .controllers
            .iter()
            .any(|value| value == "memory"));
    }

    #[test]
    fn parses_cgroup_mounts_and_decodes_escaped_mount_paths() {
        let mounts = parse_cgroup_mounts(
            "29 23 0:26 / /sys/fs/cgroup rw,nosuid - cgroup2 cgroup rw\n\
             30 23 0:27 / /sys/fs/cgroup/cpu\\040set rw - cgroup cgroup rw,cpu,cpuacct\n",
        );

        assert_eq!(mounts.len(), 2);
        assert_eq!(mounts[0].fs_type, "cgroup2");
        assert_eq!(
            mounts[1].mount_point,
            PathBuf::from("/sys/fs/cgroup/cpu set")
        );
        assert!(mounts[1].controllers.iter().any(|value| value == "cpu"));
        assert_eq!(decode_mount_field("/sys/a\\040b\\134c"), "/sys/a b\\c");
    }

    #[test]
    fn resolves_nested_cgroup_path_and_collects_all_parent_directories() {
        let mount_root = Path::new("/tenant.slice");
        let mount_point = Path::new("/sys/fs/cgroup");
        let membership = Path::new("/tenant.slice/user.slice/worker.service");
        let current = resolve_cgroup_directory(mount_root, mount_point, membership)
            .expect("resolve nested path");

        assert_eq!(
            current,
            PathBuf::from("/sys/fs/cgroup/user.slice/worker.service")
        );
        assert_eq!(
            cgroup_ancestor_paths(&current, mount_point),
            vec![
                PathBuf::from("/sys/fs/cgroup/user.slice/worker.service"),
                PathBuf::from("/sys/fs/cgroup/user.slice"),
                PathBuf::from("/sys/fs/cgroup"),
            ]
        );
        assert!(resolve_cgroup_directory(
            mount_root,
            mount_point,
            Path::new("/outside.slice/worker")
        )
        .is_none());
    }

    #[test]
    fn honors_the_tightest_cpu_quota_across_parent_and_child_groups() {
        let root = temporary_directory();
        let parent = root.join("parent");
        let child = parent.join("child");
        write_file(&root, "cpu.max", "400000 100000");
        write_file(&parent, "cpu.max", "150000 100000");
        write_file(&child, "cpu.max", "250000 100000");

        let paths = vec![child, parent, root.clone()];
        let quota = minimum_cpu_quota_for_paths(&paths, true).expect("read CPU quota");

        assert!((quota - 1.5).abs() < f64::EPSILON);
        assert_eq!(cpu_ratio_to_count(quota), 2);

        fs::remove_dir_all(root).expect("remove fixture");
    }

    #[test]
    fn honors_the_tightest_memory_headroom_across_parent_and_child_groups() {
        let root = temporary_directory();
        let parent = root.join("parent");
        let child = parent.join("child");
        write_file(&root, "memory.max", "268435456");
        write_file(&root, "memory.current", "104857600");
        write_file(&parent, "memory.max", "104857600");
        write_file(&parent, "memory.current", "83886080");
        write_file(&child, "memory.max", "52428800");
        write_file(&child, "memory.current", "41943040");

        let paths = vec![child, parent, root.clone()];
        assert_eq!(
            effective_memory_for_paths(&paths, true),
            Some((10 * 1024 * 1024, 50 * 1024 * 1024))
        );

        fs::remove_dir_all(root).expect("remove fixture");
    }

    #[test]
    fn parses_cpu_sets_without_double_counting_overlapping_ranges() {
        assert_eq!(parse_cpu_set_count("0-3,6,8-9"), Some(7));
        assert_eq!(parse_cpu_set_count("0-3,2-5"), Some(6));
        assert_eq!(parse_cpu_set_count(""), None);
        assert_eq!(parse_cpu_set_count("3-1"), None);
        assert_eq!(parse_cpu_set_count("0-2,bad"), None);
    }

    #[test]
    fn parses_cgroup_v2_cpu_quota_and_unlimited_values() {
        assert_eq!(parse_cpu_max("150000 100000"), Some(1.5));
        assert_eq!(parse_cpu_max("max 100000"), None);
        assert_eq!(parse_cpu_max("0 100000"), None);
        assert_eq!(parse_cpu_max("100000 0"), None);
    }
}
