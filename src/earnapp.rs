//! Local construction of a candidate EarnApp bandwidth-device browser-registration URL.
//!
//! This module performs no network requests and does not authenticate or register
//! a device. It only validates an existing bandwidth-device identifier and formats the
//! community-observed URL shape for a user to inspect and open themselves. It
//! does not create or register a CPU/GPU device.

use anyhow::{bail, Result};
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


/// Build the Windows EarnApp account-link URL from an existing Windows app ID.
///
/// Static inspection of EarnApp Windows 1.764.57 shows that the desktop app
/// builds this URL from https://earnapp.com/r/ plus its persisted
/// sdk-win-<32 hex> ID. The same ID is passed to the distributed-compute
/// SDK as --uuid. This helper does not provision the ID or register a
/// device; the official app performs a separate installation-registration
/// step before its account-link flow.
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

    Ok(Url::parse(&format!("{REGISTRATION_URL_PREFIX}{device_id}"))?)
}

#[cfg(test)]
mod tests {
    use super::{bandwidth_registration_url, windows_device_registration_url};

    const ANDROID_ID: &str = "sdk-android-d804509c27e2491bb425a9e24fa6b36c";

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
    fn rejects_bandwidth_ids_for_windows_compute_link() {
        assert!(windows_device_registration_url(
            "sdk-android-d804509c27e2491bb425a9e24fa6b36c"
        )
        .is_err());
        assert!(windows_device_registration_url(
            "sdk-node-0123456789abcdef0123456789abcdef"
        )
        .is_err());
    }

    #[test]
    fn rejects_invalid_windows_id_shapes() {
        assert!(windows_device_registration_url("sdk-win-0123456789abcdef").is_err());
        assert!(
            windows_device_registration_url("sdk-win-0123456789abcdef0123456789abcg").is_err()
        );
        assert!(
            windows_device_registration_url(
                "sdk-win-0123456789abcdef0123456789abcdef/extra"
            )
            .is_err()
        );
        assert!(
            windows_device_registration_url(
                " sdk-win-0123456789abcdef0123456789abcdef"
            )
            .is_err()
        );
    }

    #[test]
    fn rejects_unknown_prefix() {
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
