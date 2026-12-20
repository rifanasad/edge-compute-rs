//! Offline construction and local inspection of EarnApp device-link inputs.
//!
//! This module never contacts EarnApp, provisions an identity, or registers a
//! device. Windows inspection reads only files exported from an existing
//! official installation and deliberately redacts account values.

use anyhow::{bail, Result};
use serde::Serialize;
use url::Url;

const REGISTRATION_URL_PREFIX: &str = "https://earnapp.com/r/";
const BANDWIDTH_NODE_ID_PREFIXES: [&str; 2] = ["sdk-android-", "sdk-node-"];
const WINDOWS_DEVICE_ID_PREFIX: &str = "sdk-win-";
const NODE_ID_HEX_LEN: usize = 32;

/// Build a candidate browser-registration URL from an existing bandwidth device ID.
///
/// Supported identifier shapes are the observed Android and Node prefixes,
/// followed by exactly 32 hexadecimal characters. No network traffic occurs.
pub fn bandwidth_registration_url(node_id: &str) -> Result<Url> {
    if node_id.trim() != node_id {
        bail!("node ID must not contain leading or trailing whitespace");
    }

    let suffix = BANDWIDTH_NODE_ID_PREFIXES
        .iter()
        .find_map(|prefix| node_id.strip_prefix(prefix))
        .ok_or_else(|| {
            anyhow::anyhow!("unsupported node ID prefix; expected sdk-android- or sdk-node-")
        })?;

    if suffix.len() != NODE_ID_HEX_LEN || !suffix.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        bail!("node ID suffix must contain exactly 32 hexadecimal characters");
    }

    let url = Url::parse(&format!("{REGISTRATION_URL_PREFIX}{node_id}"))?;
    Ok(url)
}

/// Build a Windows account-link URL from the raw install ID stored by the official app.
///
/// The inspected Windows app stores a 32-character GUID followed by a colon
/// in its `lum_sdk_install_id` file. This converts only that persisted value
/// into the documented `sdk-win-<guid>` shape; it does not provision it.
pub fn windows_device_registration_url_from_install_id(raw: &str) -> Result<Url> {
    let install_id = raw.trim();
    let install_id = install_id
        .strip_suffix(':')
        .ok_or_else(|| anyhow::anyhow!("official install ID file must end with a colon"))?;
    if install_id.len() != NODE_ID_HEX_LEN
        || !install_id.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        bail!("install ID file must contain exactly 32 hexadecimal characters, optionally followed by a colon");
    }

    windows_device_registration_url(&format!("{WINDOWS_DEVICE_ID_PREFIX}{install_id}"))
}

/// Build the Windows EarnApp account-link URL from an existing Windows app ID.
///
/// This formats an existing identity only. It does not provision the ID,
/// register the installation, or enroll a compute worker.
pub fn windows_device_registration_url(device_id: &str) -> Result<Url> {
    if device_id.trim() != device_id {
        bail!("Windows device ID must not contain leading or trailing whitespace");
    }

    let suffix = device_id
        .strip_prefix(WINDOWS_DEVICE_ID_PREFIX)
        .ok_or_else(|| anyhow::anyhow!("expected a Windows device ID with sdk-win- prefix"))?;

    if suffix.len() != NODE_ID_HEX_LEN || !suffix.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        bail!("Windows device ID suffix must contain exactly 32 hexadecimal characters");
    }

    Ok(Url::parse(&format!(
        "{REGISTRATION_URL_PREFIX}{device_id}"
    ))?)
}

/// A redacted, offline view of the official Windows desktop app's persisted state.
///
/// The Windows 1.764.57 desktop app writes `install_version` only after its
/// provisioning helper receives an `ok == 1` response. It writes `email`
/// and `user_id` after the account-link polling response says `linked`.
/// Values themselves are never returned, logged, or transmitted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WindowsInstallAudit {
    pub link_url: String,
    pub expected_app_version: String,
    pub installed_version: Option<String>,
    pub provisioning_confirmed_for_version: bool,
    pub account_link_recorded: bool,
    pub cpu_gpu_consent: Option<bool>,
    pub cpu_gpu_paused: bool,
    /// Local persisted preconditions only; earning blocks and live worker
    /// registration are provider-side states and cannot be inferred here.
    pub local_cpu_gpu_preconditions_met: bool,
}

/// Inspect two files copied from an existing official Windows installation.
///
/// `install_id_contents` is the exact contents of `lum_sdk_install_id`.
/// `settings_contents` is the line-oriented `%APPDATA%\\EarnApp\\earnapp.settings`
/// file. Only a small allowlist of keys is read; account values are reduced to
/// a boolean and are never included in the result.
pub fn audit_windows_install(
    install_id_contents: &str,
    settings_contents: &str,
    expected_app_version: &str,
) -> Result<WindowsInstallAudit> {
    if expected_app_version.trim().is_empty() {
        bail!("expected app version must not be empty");
    }

    let link_url = windows_device_registration_url_from_install_id(install_id_contents)?;
    let settings = parse_windows_settings(settings_contents);

    let installed_version = settings.get("install_version").cloned();
    let provisioning_confirmed_for_version =
        installed_version.as_deref() == Some(expected_app_version);

    let account_link_recorded =
        is_non_empty_setting(&settings, "email") && is_non_empty_setting(&settings, "user_id");

    let cpu_gpu_consent = settings
        .get("consent_choice")
        .and_then(|value| parse_bool(value));

    // Match the inspected desktop app's compatibility behavior:
    // cpu_gpu_paused wins when explicitly present; otherwise the legacy
    // cpu_gpu_consent_choice/cpu_gpu_active pair is consulted.
    let cpu_gpu_paused = match settings.get("cpu_gpu_paused") {
        Some(value) => parse_bool(value).unwrap_or(false),
        None if setting_is_true(&settings, "cpu_gpu_consent_choice") => {
            !setting_is_true(&settings, "cpu_gpu_active")
        }
        None => false,
    };

    let local_cpu_gpu_preconditions_met = provisioning_confirmed_for_version
        && account_link_recorded
        && cpu_gpu_consent == Some(true)
        && !cpu_gpu_paused;

    Ok(WindowsInstallAudit {
        link_url: link_url.to_string(),
        expected_app_version: expected_app_version.to_owned(),
        installed_version,
        provisioning_confirmed_for_version,
        account_link_recorded,
        cpu_gpu_consent,
        cpu_gpu_paused,
        local_cpu_gpu_preconditions_met,
    })
}

fn parse_windows_settings(contents: &str) -> std::collections::HashMap<String, String> {
    let mut settings = std::collections::HashMap::new();
    for line in contents
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
    {
        if let Some((key, value)) = line.split_once('=') {
            let key = key.trim();
            if !key.is_empty() {
                settings.insert(key.to_owned(), value.trim().to_owned());
            }
        }
    }
    settings
}

fn parse_bool(value: &str) -> Option<bool> {
    match value.trim().to_ascii_lowercase().as_str() {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

fn is_non_empty_setting(settings: &std::collections::HashMap<String, String>, key: &str) -> bool {
    settings
        .get(key)
        .is_some_and(|value| !value.trim().is_empty())
}

fn setting_is_true(settings: &std::collections::HashMap<String, String>, key: &str) -> bool {
    settings.get(key).and_then(|value| parse_bool(value)) == Some(true)
}

#[cfg(test)]
mod tests {
    use super::{
        audit_windows_install, bandwidth_registration_url, windows_device_registration_url,
    };

    const ANDROID_ID: &str = "sdk-android-d804509c27e2491bb425a9e24fa6b36c";
    const WINDOWS_INSTALL_ID: &str = "0123456789abcdef0123456789abcdef";

    #[test]
    fn builds_candidate_bandwidth_url_for_supplied_android_device_id() {
        let url = bandwidth_registration_url(ANDROID_ID).expect("valid Android node ID");
        assert_eq!(
            url.as_str(),
            "https://earnapp.com/r/sdk-android-d804509c27e2491bb425a9e24fa6b36c"
        );
    }

    #[test]
    fn builds_candidate_bandwidth_url_for_node_identifier_shape() {
        let url = bandwidth_registration_url("sdk-node-0123456789abcdef0123456789abcdef")
            .expect("valid Node ID");
        assert_eq!(
            url.as_str(),
            "https://earnapp.com/r/sdk-node-0123456789abcdef0123456789abcdef"
        );
    }

    #[test]
    fn builds_candidate_windows_device_link_for_existing_windows_id() {
        let url = windows_device_registration_url("sdk-win-0123456789abcdef0123456789abcdef")
            .expect("valid Windows device ID");
        assert_eq!(
            url.as_str(),
            "https://earnapp.com/r/sdk-win-0123456789abcdef0123456789abcdef"
        );
    }

    #[test]
    fn builds_windows_link_from_official_persisted_install_id_file_value() {
        let url = super::windows_device_registration_url_from_install_id(
            "0123456789abcdef0123456789abcdef:\r\n",
        )
        .expect("valid persisted install ID");
        assert_eq!(
            url.as_str(),
            "https://earnapp.com/r/sdk-win-0123456789abcdef0123456789abcdef"
        );
    }

    #[test]
    fn audits_provisioned_linked_and_consented_install_without_exposing_account_values() {
        let settings = concat!(
            "install_version=1.764.57\n",
            "email=private@example.invalid\n",
            "user_id=private-user-id\n",
            "consent_choice=True\n",
            "cpu_gpu_paused=False\n"
        );
        let audit = audit_windows_install(&format!("{WINDOWS_INSTALL_ID}:"), settings, "1.764.57")
            .expect("valid official install data");

        assert!(audit.provisioning_confirmed_for_version);
        assert!(audit.account_link_recorded);
        assert_eq!(audit.cpu_gpu_consent, Some(true));
        assert!(!audit.cpu_gpu_paused);
        assert!(audit.local_cpu_gpu_preconditions_met);
        assert_eq!(
            audit.link_url,
            "https://earnapp.com/r/sdk-win-0123456789abcdef0123456789abcdef"
        );

        let serialized = serde_json::to_string(&audit).expect("serialize audit");
        assert!(!serialized.contains("private@example.invalid"));
        assert!(!serialized.contains("private-user-id"));
    }

    #[test]
    fn does_not_claim_provisioning_or_compute_ready_when_install_version_is_stale() {
        let settings = concat!(
            "install_version=1.764.56\n",
            "email=private@example.invalid\n",
            "user_id=private-user-id\n",
            "consent_choice=True\n",
            "cpu_gpu_paused=False\n"
        );
        let audit = audit_windows_install(&format!("{WINDOWS_INSTALL_ID}:"), settings, "1.764.57")
            .expect("valid files");

        assert!(!audit.provisioning_confirmed_for_version);
        assert!(!audit.local_cpu_gpu_preconditions_met);
    }

    #[test]
    fn does_not_claim_account_linked_when_identity_fields_are_absent() {
        let audit = audit_windows_install(
            &format!("{WINDOWS_INSTALL_ID}:"),
            "install_version=1.764.57\nconsent_choice=True\ncpu_gpu_paused=False\n",
            "1.764.57",
        )
        .expect("valid files");

        assert!(!audit.account_link_recorded);
        assert!(!audit.local_cpu_gpu_preconditions_met);
    }

    #[test]
    fn honors_legacy_cpu_gpu_pause_settings() {
        let settings = concat!(
            "install_version=1.764.57\n",
            "email=private@example.invalid\n",
            "user_id=private-user-id\n",
            "consent_choice=True\n",
            "cpu_gpu_consent_choice=True\n",
            "cpu_gpu_active=False\n"
        );
        let audit = audit_windows_install(
            &format!("{WINDOWS_INSTALL_ID}:"),
            settings,
            "1.764.57",
        )
        .expect("valid files");

        assert!(audit.cpu_gpu_paused);
        assert!(!audit.local_cpu_gpu_preconditions_met);
    }

    #[test]
    fn rejects_invalid_or_prefixed_install_id_file_values() {
        assert!(super::windows_device_registration_url_from_install_id("short:").is_err());
        assert!(super::windows_device_registration_url_from_install_id(
            "0123456789abcdef0123456789abcdef"
        )
        .is_err());
        assert!(super::windows_device_registration_url_from_install_id(
            "0123456789abcdef0123456789abcdef::"
        )
        .is_err());
        assert!(super::windows_device_registration_url_from_install_id(
            "sdk-win-0123456789abcdef0123456789abcdef"
        )
        .is_err());
        assert!(super::windows_device_registration_url_from_install_id(
            "0123456789abcdef0123456789abcdeg:"
        )
        .is_err());
    }

    #[test]
    fn rejects_bandwidth_ids_for_windows_compute_link() {
        assert!(windows_device_registration_url(ANDROID_ID).is_err());
        assert!(
            windows_device_registration_url("sdk-node-0123456789abcdef0123456789abcdef").is_err()
        );
    }

    #[test]
    fn rejects_invalid_windows_id_shapes() {
        assert!(windows_device_registration_url("sdk-win-0123456789abcdef").is_err());
        assert!(windows_device_registration_url("sdk-win-0123456789abcdef0123456789abcg").is_err());
        assert!(
            windows_device_registration_url("sdk-win-0123456789abcdef0123456789abcdef/extra")
                .is_err()
        );
        assert!(
            windows_device_registration_url(" sdk-win-0123456789abcdef0123456789abcdef").is_err()
        );
    }

    #[test]
    fn rejects_unknown_bandwidth_prefix() {
        assert!(bandwidth_registration_url("sdk-ios-0123456789abcdef0123456789abcdef").is_err());
    }

    #[test]
    fn rejects_wrong_length_or_non_hex_suffix() {
        assert!(bandwidth_registration_url("sdk-android-0123456789abcdef").is_err());
        assert!(bandwidth_registration_url("sdk-android-0123456789abcdef0123456789abcg").is_err());
    }

    #[test]
    fn rejects_whitespace_and_path_injection() {
        assert!(bandwidth_registration_url(&format!(" {ANDROID_ID}")).is_err());
        assert!(
            bandwidth_registration_url("sdk-android-0123456789abcdef0123456789abcdef/extra")
                .is_err()
        );
    }
}
