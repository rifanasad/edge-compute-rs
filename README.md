# Edge Compute RS

A small, native Linux compute worker written in Rust.

This repository is an independent compute runtime. It is not an official EarnApp client and does not impersonate EarnApp or Bright Data devices. It does not implement undocumented EarnApp endpoints or payment flows. A provider can be connected only through a documented, authorized API.

## Implemented in this first slice

- Persistent random device identity stored under the user's state directory with restrictive permissions.
- Linux CPU, memory and load monitoring using procfs.
- Resource gate before taking remote work.
- Bounded CPU matrix-multiplication worker with a fixed thread budget.
- Optional GPU matrix multiplication through WGPU on Vulkan / GLES.
- HTTPS controller connection with bearer-token authentication.
- A narrow task protocol: only known compute task types are accepted. No shell, arbitrary executable, plugin download or remote code execution.
- Retry-by-polling behavior and periodic heartbeat.
- CI checks for x86_64 and AArch64 Linux.

## GPU build

The default build has no GPU dependency and stays small:

~~~sh
cargo build --release
~~~

Build the optional Vulkan / GLES GPU backend:

~~~sh
cargo build --release --features gpu-wgpu
~~~

The GPU feature uses WGPU 31.0.1. A working Vulkan or GLES driver and device permissions are required at runtime. GPU availability is detected at runtime; the CPU path remains available.

## Commands

Show device and accelerator inventory:

~~~sh
./target/release/edge-compute status
~~~

Run a local CPU benchmark:

~~~sh
./target/release/edge-compute compute --size 64 --backend cpu
~~~

Run using a GPU if the binary was built with the GPU feature:

~~~sh
./target/release/edge-compute compute --size 128 --backend gpu
~~~

Run automatically (try GPU, then fall back to CPU):

~~~sh
./target/release/edge-compute compute --size 128 --backend auto
~~~

Connect to a self-hosted controller implementing the protocol in docs/PROVIDER_API.md:

~~~sh
export EDGE_COMPUTE_TOKEN='your-controller-token'
./target/release/edge-compute connect --controller https://compute.example.com
~~~

For local controller development only, HTTP is accepted on loopback addresses. Tokens must be supplied through the environment and must never be committed.

## Resource behavior

- Remote work is not polled while normalized 1-minute load is above the configured threshold.
- Remote work is not polled when available memory falls below the configured reserve.
- CPU workers are capped to at most eight threads and one less than the available logical CPU count when possible.
- Remote matrix jobs are bounded to 128 × 128 in this initial protocol.
- The worker never takes over the whole device by default.

## Current limitations

This is a functional compute-worker foundation, not a feature-complete EarnApp replacement. The uploaded Windows installer is an NSIS package and its embedded payload has not yet been extracted and verified in this environment. No claim is made that its Windows CPU/GPU worker uses the same task types or runtime as this project.

ONNX / GenAI model execution, model cache lifecycle, CUDA-specific execution providers, account OAuth, official EarnApp integration and reward reporting are not implemented. Those require a verified runtime/API specification and, for third-party service connectivity, an authorized integration path. WGPU provides a portable Vulkan/GLES compute path; it is not a substitute for CUDA, DirectML or ONNX Runtime.

## Verification

CI runs formatting, Clippy, unit tests, the optional GPU feature check and AArch64 cross-target checks. A CI check is not evidence that a particular device has a usable GPU driver; run status locally to verify hardware availability.


## Prebuilt binaries

Run the **Linux binaries** workflow from the Actions tab or push a version tag such as `v0.1.0`. The workflow builds CPU-only and WGPU-enabled binaries for x86_64 and AArch64 and uploads SHA-256 checksums with the artifacts.

## Install with systemd

From the extracted repository or release bundle containing the service template:

```sh
sudo sh packaging/install-systemd.sh ./edge-compute
sudoedit /etc/edge-compute/worker.env
sudo systemctl enable --now edge-compute
sudo systemctl status edge-compute
```

The environment file must contain a controller URL and the token issued by that controller. The template runs as a systemd dynamic user and stores persistent state under `/var/lib/edge-compute`. GPU access may require a systemd override that adds the device's `render` or `video` group, depending on the Linux distribution and driver.
