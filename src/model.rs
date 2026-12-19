use anyhow::{bail, Context, Result};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::env;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use uuid::Uuid;

pub const MAX_MODEL_BYTES: u64 = 512 * 1024 * 1024;
pub const MAX_MODEL_CACHE_BYTES: u64 = 1024 * 1024 * 1024;

#[derive(Clone, Debug, Serialize)]
pub struct ModelInfo {
    pub id: String,
    pub sha256: String,
    pub size_bytes: u64,
}

pub fn validate_model_id(id: &str) -> Result<()> {
    if id.is_empty()
        || id.len() > 64
        || !id
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, '-' | '_'))
    {
        bail!("model id must contain 1-64 ASCII letters, digits, hyphens or underscores");
    }
    Ok(())
}

pub fn model_cache_dir() -> Result<PathBuf> {
    let base = env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache")))
        .context("neither XDG_CACHE_HOME nor HOME is set")?;
    let app_directory = base.join("edge-compute");
    let directory = app_directory.join("models");
    fs::create_dir_all(&directory)
        .with_context(|| format!("create model cache {}", directory.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&app_directory, fs::Permissions::from_mode(0o700))?;
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o700))?;
    }
    Ok(directory)
}

pub fn model_path(id: &str) -> Result<PathBuf> {
    validate_model_id(id)?;
    Ok(model_cache_dir()?.join(format!("{id}.onnx")))
}

pub fn import_model(id: &str, source: &Path, expected_sha256: &str) -> Result<ModelInfo> {
    import_model_to(&model_cache_dir()?, id, source, expected_sha256)
}

fn import_model_to(
    directory: &Path,
    id: &str,
    source: &Path,
    expected_sha256: &str,
) -> Result<ModelInfo> {
    validate_model_id(id)?;
    if expected_sha256.len() != 64
        || !expected_sha256
            .chars()
            .all(|character| character.is_ascii_hexdigit())
    {
        bail!("--sha256 must contain exactly 64 hexadecimal characters");
    }

    let metadata = fs::metadata(source)
        .with_context(|| format!("inspect model source {}", source.display()))?;
    if !metadata.is_file() {
        bail!("model source is not a regular file");
    }
    if metadata.len() == 0 || metadata.len() > MAX_MODEL_BYTES {
        bail!(
            "model size must be between 1 byte and {} MiB",
            MAX_MODEL_BYTES / 1024 / 1024
        );
    }

    fs::create_dir_all(directory)?;
    let destination = directory.join(format!("{id}.onnx"));
    let existing_bytes = cache_usage(directory, Some(&destination))?;
    if existing_bytes.saturating_add(metadata.len()) > MAX_MODEL_CACHE_BYTES {
        bail!(
            "model cache quota exceeded: {} MiB maximum",
            MAX_MODEL_CACHE_BYTES / 1024 / 1024
        );
    }

    let temporary = directory.join(format!(".{id}.{}.tmp", Uuid::new_v4()));
    let mut input =
        File::open(source).with_context(|| format!("open model source {}", source.display()))?;
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }

    let mut output = options.open(&temporary)?;
    let mut hasher = Sha256::new();
    let mut copied = 0_u64;
    let mut buffer = [0_u8; 64 * 1024];

    let result = (|| -> Result<String> {
        loop {
            let count = input.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            copied = copied.saturating_add(count as u64);
            if copied > MAX_MODEL_BYTES {
                bail!("model exceeded the maximum allowed size while importing");
            }
            if existing_bytes.saturating_add(copied) > MAX_MODEL_CACHE_BYTES {
                bail!("model cache quota exceeded while importing");
            }
            hasher.update(&buffer[..count]);
            output.write_all(&buffer[..count])?;
        }

        output.sync_all()?;
        let actual_sha256 = format!("{:x}", hasher.finalize());
        if !actual_sha256.eq_ignore_ascii_case(expected_sha256) {
            bail!("model SHA-256 mismatch: expected {expected_sha256}, got {actual_sha256}");
        }

        fs::rename(&temporary, &destination)
            .with_context(|| format!("activate model {}", destination.display()))?;
        File::open(directory)?.sync_all()?;
        Ok(actual_sha256)
    })();

    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    let sha256 = result?;

    Ok(ModelInfo {
        id: id.to_owned(),
        sha256,
        size_bytes: copied,
    })
}

pub fn model_info(id: &str) -> Result<ModelInfo> {
    let path = model_path(id)?;
    let metadata = fs::metadata(&path)
        .with_context(|| format!("model '{id}' is not installed in the local cache"))?;
    if !metadata.is_file() || metadata.len() == 0 || metadata.len() > MAX_MODEL_BYTES {
        bail!("cached model '{id}' is not a valid regular model file");
    }

    Ok(ModelInfo {
        id: id.to_owned(),
        sha256: file_sha256(&path)?,
        size_bytes: metadata.len(),
    })
}

pub fn list_models() -> Result<Vec<ModelInfo>> {
    let directory = model_cache_dir()?;
    let mut models = Vec::new();

    for entry in fs::read_dir(&directory)? {
        let path = entry?.path();
        if path.extension().is_none_or(|extension| extension != "onnx") {
            continue;
        }

        let Some(id) = path.file_stem().and_then(|value| value.to_str()) else {
            continue;
        };
        if validate_model_id(id).is_err() {
            continue;
        }

        let metadata = fs::metadata(&path)?;
        if !metadata.is_file() || metadata.len() == 0 || metadata.len() > MAX_MODEL_BYTES {
            continue;
        }

        models.push(ModelInfo {
            id: id.to_owned(),
            sha256: file_sha256(&path)?,
            size_bytes: metadata.len(),
        });
    }

    models.sort_by(|left, right| left.id.cmp(&right.id));
    Ok(models)
}

fn cache_usage(directory: &Path, exclude: Option<&Path>) -> Result<u64> {
    let mut total = 0_u64;
    for entry in fs::read_dir(directory)? {
        let path = entry?.path();
        if exclude.is_some_and(|excluded| excluded == path) {
            continue;
        }
        if path.extension().is_none_or(|extension| extension != "onnx") {
            continue;
        }
        total = total.saturating_add(fs::metadata(path)?.len());
    }
    Ok(total)
}

fn file_sha256(path: &Path) -> Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        hasher.update(&buffer[..count]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

#[cfg(test)]
mod tests {
    use super::{import_model_to, validate_model_id, MAX_MODEL_BYTES};
    use sha2::{Digest, Sha256};
    use std::fs;
    use uuid::Uuid;

    fn test_directory() -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!("edge-model-test-{}", Uuid::new_v4()));
        fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn validates_model_identifiers() {
        assert!(validate_model_id("tiny-llm_1").is_ok());
        assert!(validate_model_id("../model").is_err());
        assert!(validate_model_id("").is_err());
    }

    #[test]
    fn refuses_model_with_wrong_checksum_without_activating_it() {
        let root = test_directory();
        let source = root.join("model.onnx");
        fs::write(&source, b"fake onnx bytes").unwrap();

        let cache = root.join("cache");
        let result = import_model_to(&cache, "bad-model", &source, &"0".repeat(64));
        assert!(result.is_err());
        assert!(!cache.join("bad-model.onnx").exists());

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn imports_model_after_sha256_verification() {
        let root = test_directory();
        let source = root.join("model.onnx");
        fs::write(&source, b"verified onnx test bytes").unwrap();
        let expected = format!("{:x}", Sha256::digest(b"verified onnx test bytes"));

        let cache = root.join("cache");
        let result = import_model_to(&cache, "verified-model", &source, &expected).unwrap();
        assert_eq!(result.sha256, expected);
        assert_eq!(result.size_bytes, b"verified onnx test bytes".len() as u64);
        assert!(result.size_bytes <= MAX_MODEL_BYTES);
        assert_eq!(
            fs::read(cache.join("verified-model.onnx")).unwrap(),
            b"verified onnx test bytes"
        );

        fs::remove_dir_all(root).unwrap();
    }
}
