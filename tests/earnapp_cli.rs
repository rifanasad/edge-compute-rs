use std::process::Command;

#[test]
fn bandwidth_link_prints_candidate_url_and_explains_its_scope() {
    let output = Command::new(env!("CARGO_BIN_EXE_edge-compute"))
        .args([
            "earnapp-bandwidth-link",
            "--node-id",
            "sdk-android-d804509c27e2491bb425a9e24fa6b36c",
        ])
        .output()
        .expect("run bandwidth link command");

    assert!(
        output.status.success(),
        "command failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8(output.stdout)
            .expect("UTF-8 stdout")
            .trim(),
        "https://earnapp.com/r/sdk-android-d804509c27e2491bb425a9e24fa6b36c"
    );

    let stderr = String::from_utf8(output.stderr).expect("UTF-8 stderr");
    assert!(stderr.contains("bandwidth-device link formatter only"));
    assert!(stderr.contains("does not enroll CPU/GPU compute"));
}

#[test]
fn windows_link_prints_candidate_url_and_explains_provisioning_boundary() {
    let output = Command::new(env!("CARGO_BIN_EXE_edge-compute"))
        .args([
            "earnapp-windows-device-link",
            "--device-id",
            "sdk-win-0123456789abcdef0123456789abcdef",
        ])
        .output()
        .expect("run Windows link command");

    assert!(
        output.status.success(),
        "command failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8(output.stdout)
            .expect("UTF-8 stdout")
            .trim(),
        "https://earnapp.com/r/sdk-win-0123456789abcdef0123456789abcdef"
    );

    let stderr = String::from_utf8(output.stderr).expect("UTF-8 stderr");
    assert!(stderr.contains("candidate account-link URL only"));
    assert!(stderr.contains("official app's provisioning and account flow are separate"));
    assert!(stderr.contains("does not enroll a third-party Linux CPU/GPU worker"));
}
