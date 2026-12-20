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

#[test]
fn windows_inspect_reads_local_install_files_and_redacts_account_values() {
    let directory = std::env::temp_dir().join(format!(
        "edge-compute-earnapp-inspect-{}",
        uuid::Uuid::new_v4()
    ));
    std::fs::create_dir_all(&directory).expect("create temporary test directory");

    let install_id_file = directory.join("lum_sdk_install_id");
    let settings_file = directory.join("earnapp.settings");
    std::fs::write(
        &install_id_file,
        "0123456789abcdef0123456789abcdef:\\n",
    )
    .expect("write install ID fixture");
    std::fs::write(
        &settings_file,
        concat!(
            "install_version=1.764.57\n",
            "email=private@example.invalid\n",
            "user_id=private-user-id\n",
            "consent_choice=True\n",
            "cpu_gpu_paused=False\n"
        ),
    )
    .expect("write settings fixture");

    let output = Command::new(env!("CARGO_BIN_EXE_edge-compute"))
        .args([
            "earnapp-windows-inspect",
            "--install-id-file",
            install_id_file.to_str().expect("UTF-8 temp path"),
            "--settings-file",
            settings_file.to_str().expect("UTF-8 temp path"),
        ])
        .output()
        .expect("run Windows install audit command");

    let _ = std::fs::remove_dir_all(&directory);

    assert!(
        output.status.success(),
        "command failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).expect("UTF-8 stdout");
    assert!(stdout.contains("\\"provisioning_confirmed_for_version\\": true"));
    assert!(stdout.contains("\\"account_link_recorded\\": true"));
    assert!(stdout.contains("\\"local_cpu_gpu_preconditions_met\\": true"));
    assert!(stdout.contains(
        "https://earnapp.com/r/sdk-win-0123456789abcdef0123456789abcdef"
    ));
    assert!(!stdout.contains("private@example.invalid"));
    assert!(!stdout.contains("private-user-id"));
}
