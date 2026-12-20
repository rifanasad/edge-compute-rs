# Edge Compute RS

A native, resource-aware Linux compute worker written in Rust.

This repository is an independent compute runtime. It is not an official EarnApp client and does not impersonate EarnApp or Bright Data devices. It does not implement undocumented EarnApp endpoints or payment flows. A third-party provider can be connected only through a documented, authorized API.

## Implemented

- Persistent device identity under a private state directory.
- Linux CPU, RAM, cgroup CPU quota and cgroup memory-limit awareness.
- Resource gate before requesting work.
- Bounded CPU matrix-multiplication worker.
- Optional WGPU compute backend for Vulkan / GLES; CPU software adapters such as llvmpipe are excluded from GPU execution.
- Optional ONNX Runtime inference (dynamic native runtime).
- SHA-256-verified local model import and private cache with size quotas.
- HTTPS controller connection with bearer-token authentication.
- Reconnection with exponential backoff.
- Heartbeat continues while the worker is resource-paused.
- Durable result outbox across network failures and restarts.
- Typed task allowlist, bounded JSON and tensor sizes.
- Graceful Ctrl-C shutdown.
- End-to-end mock-controller test for registration, heartbeat, CPU task execution and result reporting.
- CI checks for x86_64 and AArch64 Linux, with optional GPU and ONNX feature builds.

## Build variants

Small CPU worker:

~~~sh
cargo build --locked --release
~~~

Optional Vulkan / GLES compute backend:

~~~sh
cargo build --locked --release --features gpu-wgpu
~~~

Optional CPU ONNX Runtime binding:

~~~sh
cargo build --locked --release --features onnx-runtime
~~~

See [docs/ONNX_RUNTIME_TEST.md](docs/ONNX_RUNTIME_TEST.md) for a repeatable
CPU inference smoke test using the tiny checked-in ONNX fixture.

Optional CUDA Execution Provider binding:

~~~sh
cargo build --locked --release --features onnx-cuda
~~~

The default binary does not include WGPU or ONNX crates. The ONNX features use dynamic loading against the ONNX Runtime 1.21 C API baseline: the native ONNX Runtime library (1.21 or compatible newer 1.x build) is installed separately and selected with an absolute path in EDGE_COMPUTE_ONNXRUNTIME_LIBRARY. The CUDA feature requires a matching ONNX Runtime build with CUDA EP plus compatible NVIDIA CUDA and cuDNN libraries. It does not bundle drivers, CUDA, cuDNN, or the ONNX Runtime shared library.

WGPU and ONNX CUDA are separate backends: WGPU runs the project's portable compute kernels; ONNX CUDA runs supported ONNX model graphs through the native CUDA Execution Provider.

## EarnApp bandwidth registration URL helper (candidate format)

Build a browser URL from an existing device ID:

~~~sh
./target/release/edge-compute earnapp-bandwidth-link \
  --node-id sdk-android-d804509c27e2491bb425a9e24fa6b36c
~~~

The command is deliberately offline and applies only to an existing **bandwidth** device ID. It validates the supplied ID and formats
`https://earnapp.com/r/{node_id}`. The legacy `earnapp-link` command remains
an alias.

The sibling repository [`rifanasad/earnapp-rs`](https://github.com/rifanasad/earnapp-rs)
implements a server-confirmed `sdk-node-` registration flow for the Linux
Node/bandwidth peer. That is a separate product path; its successful
`/install_device` registration does not provision a Windows `sdk-win-`
installation or enroll CPU/GPU compute. See the comparison and source references
in [docs/EARNAPP_LINKING.md](docs/EARNAPP_LINKING.md).

The Windows installer audit established a separate account-link format for
an existing Windows app ID used by the CPU/GPU-capable desktop client:

~~~sh
./target/release/edge-compute earnapp-windows-device-link \
  --device-id sdk-win-0123456789abcdef0123456789abcdef

# Or read the real install ID from the official Windows app's lum_sdk_install_id file:
./target/release/edge-compute earnapp-windows-device-link \
  --install-id-file ./lum_sdk_install_id
~~~

This command accepts either an existing `sdk-win-` ID or the raw persisted
`lum_sdk_install_id` file from an official Windows installation. For the
file-based mode, the official trailing colon is required; the desktop app
treats a missing colon as a corrupt install-ID file. Windows
1.764.57 passes that same ID to its distributed-compute SDK, but the official
app provisions the installation before opening its account-link URL. The Rust
formatter validates and constructs the URL; it does not create or provision
the ID, contact EarnApp, authenticate, register a device, or prove server
acceptance. It does not establish CPU/GPU support on
Linux. See [docs/EARNAPP_LINKING.md](docs/EARNAPP_LINKING.md) and
[docs/WINDOWS_CPU_GPU_RUNTIME.md](docs/WINDOWS_CPU_GPU_RUNTIME.md).

## Audit an existing Windows installation locally

Copy `lum_sdk_install_id` and `%APPDATA%\\EarnApp\\earnapp.settings` from
the same official Windows installation, then run:

~~~sh
./target/release/edge-compute earnapp-windows-inspect \
  --install-id-file ./lum_sdk_install_id \
  --settings-file ./earnapp.settings
~~~

A read-only PowerShell helper can inspect the currently running
official installation directly, resolve its SHA-1-specific BrightData data
directory, and print the same redacted status without copying the settings
file:

~~~powershell
powershell -NoProfile -File .\\scripts\\inspect-earnapp-windows-install.ps1
~~~

The command reports whether the saved app version matches, whether the account
link is recorded, and whether consent is enabled and CPU/GPU is not locally
paused. Email and user ID values are reduced to a boolean and never printed.
This is offline local-state evidence only; it does not query EarnApp, detect
earning blocks, or prove live compute-worker registration/task acceptance.

## Commands

Inspect hardware, resource limits, whether WGPU was compiled in, and enumerated adapter types (`non_cpu_adapter` distinguishes CPU software renderers):

~~~sh
./target/release/edge-compute status
~~~

Run CPU matrix multiplication:

~~~sh
./target/release/edge-compute compute --size 64 --backend cpu
~~~

Try WGPU and fall back to CPU:

~~~sh
./target/release/edge-compute compute --size 128 --backend auto
~~~

Import a model after computing its SHA-256:

~~~sh
sha256sum tiny-model.onnx
./target/release/edge-compute model add --id tiny-model --file tiny-model.onnx --sha256 64-hex-digest
./target/release/edge-compute model list
~~~

Run a flat F32 tensor inference (requires the onnx-runtime feature and the native runtime library):

~~~sh
export EDGE_COMPUTE_ONNXRUNTIME_LIBRARY=/absolute/path/to/libonnxruntime.so
./target/release/edge-compute model infer --id tiny-model --shape 1,4 --values 0.1,0.2,0.3,0.4
~~~

Connect to a compatible self-hosted controller:

~~~sh
export EDGE_COMPUTE_TOKEN='your-controller-token'
./target/release/edge-compute connect --controller https://compute.example.com
~~~

The controller can request the onnx_infer_f32 task only when the worker is compiled with onnx-runtime and the requested model is already installed in the local cache. Remote model URLs are not accepted.

Press Ctrl-C for graceful shutdown. Plain HTTP is accepted only for loopback controller development.

## Resource safeguards

- Remote jobs are not requested when normalized one-minute system load exceeds the configured threshold.
- Available memory is bounded by host MemAvailable and the tightest applicable cgroup memory headroom across the current group and its ancestors (cgroup v1/v2).
- CPU workers respect available parallelism, the effective cpuset, and the tightest ancestor CPU quota; the worker pool is capped at eight threads.
- Remote matrix jobs are limited to 128 × 128.
- ONNX input tensors are limited to 131,072 F32 elements and 8 dimensions; output is limited to 65,536 elements.
- The model cache permits at most 512 MiB per model and 1 GiB total.
- The ONNX session cache retains at most four model revisions. ONNX session calls are serialized to respect ONNX Runtime's session thread-safety contract.
- Only explicit task types are accepted. There is no remote shell, arbitrary executable, arbitrary model URL or plugin download.
- Result outbox is private and capped at 128 pending files. If it fills, the worker stops accepting work rather than discarding stored results.
- Tokens are read from EDGE_COMPUTE_TOKEN, never from command-line arguments.

## systemd

Install the binary and service template:

~~~sh
sudo sh packaging/install-systemd.sh ./edge-compute
sudoedit /etc/edge-compute/worker.env
sudo systemctl enable --now edge-compute
sudo systemctl status edge-compute
~~~

The installer creates a dedicated edge-compute service account. The token file is root-owned and readable only by the service group. State and model cache directories are created under /var/lib/edge-compute and /var/cache/edge-compute. GPU device permissions may require an explicit systemd group override for render or video.

## Protocol and testing

See docs/PROVIDER_API.md for the independent Edge Compute Protocol v1.

EarnApp account linking and the authorization requirements for a future provider adapter are documented in [docs/EARNAPP_LINKING.md](docs/EARNAPP_LINKING.md).

~~~
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --all-targets
~~~

## Windows installer static audit

The Windows 1.764.57 installer was checksum-verified and extracted
offline without executing it. The installer SHA-256 is:

```text
f2b73c252041d93452eaa08498ae3ff1f2c0b1c4e2d937caf560ef948808ba7c
```

GitHub Actions builds and publishes the NSIS-capable extractor and a
self-contained .NET decompiler for repeatable static inspection. The vendor
installer and extracted executables are not published as repository artifacts.
Static analysis identified the Windows distributed-compute worker, the GenAI
helper, CUDA/DirectML selection, CPU fallback, and the shared Windows app ID
used by the account-link flow and compute SDK. Details and exact file hashes
are in [docs/WINDOWS_CPU_GPU_RUNTIME.md](docs/WINDOWS_CPU_GPU_RUNTIME.md). The
installation-provisioning, account-link, consent, and native compute-worker
startup sequence is documented in the [offline executable reverse-engineering
audit](docs/WINDOWS_EXECUTABLE_REVERSE_ENGINEERING.md).

## Current limitations

This is an independent compute-worker foundation, not a feature-complete EarnApp replacement.

The Windows 1.764.57 payload has been extracted and statically inspected.
The Rust project has not ported the proprietary distributed-compute worker,
its WebSocket protocol, private provisioning flow, CUDA/DirectML bootstrap, or
EarnApp task/earnings reporting. The inspected Linux 1.665.73 Node worker uses
sdk-node- IDs for its bandwidth peer; it is not evidence of a Linux CPU/GPU
compute worker.

The ONNX binding is optional and uses the ort Rust wrapper with the ONNX Runtime 1.21 C API baseline. A tiny synthetic Relu model has been executed successfully against ONNX Runtime 1.21.0 on x86_64 Linux. Production model compatibility, large-model performance, ARM64 runtime execution and GPU inference still require target-specific validation. See [docs/ONNX_RUNTIME_TEST.md](docs/ONNX_RUNTIME_TEST.md).
