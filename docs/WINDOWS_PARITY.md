# Windows Feature Parity Audit

This document defines the scope for a legitimate Linux/Rust implementation. It separates publicly documented EarnApp behavior from unverified Windows implementation details.

## Evidence boundary

The Windows setup package `earnapp-setup-1.764.57.exe` has been checksum-verified and extracted offline without executing it. Its payload and the Windows desktop .NET assembly have been inspected. The findings are recorded in [WINDOWS_CPU_GPU_RUNTIME.md](WINDOWS_CPU_GPU_RUNTIME.md) and [EARNAPP_LINKING.md](EARNAPP_LINKING.md).

Static analysis confirmed:

- a Windows x86_64 `distributed_compute_sdk.exe`;
- a separate Windows x86_64 `dcmp_genai.exe` helper;
- an `sdk-win-` identity shared between the desktop account-link flow and the distributed-compute launch argument;
- CUDA selection for NVIDIA and DirectML for compatible non-NVIDIA DirectX 12 GPUs;
- a CPU fallback path when GPU initialization fails.

The installer payload does not contain a Linux ELF version of the distributed-compute worker. This is a statement about this installer only, not proof that a separate Linux implementation does not exist elsewhere. No private provider protocol or provisioning API has been called or reimplemented.

## Publicly documented behavior

EarnApp describes CPU/GPU Resource Sharing as a separate way to earn from unused processing capacity by running background AI tasks for customer data. The support article names data labeling and classification as examples, says the tasks use open-source AI models, and explicitly says the feature is not cryptocurrency mining.

The same article describes these capability classes:

| Capability | Publicly documented description |
|---|---|
| CPU | Basic AI inference and small GenAI models; no dedicated GPU required |
| GPU Standard | AI inference; VRAM requirement varies by model; NVIDIA recommended |
| GPU Training | NVIDIA GPU with at least 4 GB VRAM |
| GPU Advanced GenAI | NVIDIA GPU with at least 12 GB VRAM and current drivers |

CPU/GPU sharing can be disabled independently from ordinary bandwidth sharing. The article also says hardware specifications are collected only while CPU/GPU sharing is enabled and deleted when it is disabled or EarnApp is uninstalled. It describes temporary files as contained in one standard application folder and says the feature does not install deep-system drivers or modify GPU settings.

Official reference: [Maximize Your Earnings with CPU/GPU Sharing](https://help.earnapp.com/hc/en-us/articles/52695189758353-Maximize-Your-Earnings-with-CPU-GPU-Sharing).

There is an older support article titled [Does EarnApp use GPU resources?](https://help.earnapp.com/hc/en-us/articles/34367835094929-Does-EarnApp-use-GPU-resources) whose answer says GPU resources are not used. That statement conflicts with the newer CPU/GPU sharing article. This project treats the newer, detailed CPU/GPU Sharing article as the better description of the current feature, while retaining the contradiction as a documentation caveat.

EarnApp's installation requirements page says Linux x64 and common ARM platforms including arm7 and arm64 are supported for the standard app. That does not prove that every CPU/GPU sharing tier or model is supported on every Linux architecture.

Official reference: [Installation instructions and hardware/software requirements](https://help.earnapp.com/hc/en-us/articles/10261224561553-Installation-instructions-and-hardware-software-requirements).

## Implementation status in this repository

| Windows/product capability | Rust implementation status |
|---|---|
| Persistent device identity | Implemented locally, private state directory and file |
| Hardware inventory | Partial: CPU count, RAM, Linux load and optional WGPU adapter inventory |
| Resource-aware scheduling | Partial: CPU load and available-memory admission gate |
| CPU compute | Partial: bounded multi-threaded F32 matrix kernel |
| GPU compute | Partial: optional WGPU compute kernel; compile and hardware-runtime validation still required |
| Account/device linking to EarnApp | Offline formatters for existing bandwidth and Windows IDs; no account provisioning or authorized EarnApp API |
| Bandwidth-sharing tunnel/relay | Not implemented |
| CPU inference / small GenAI | Partial: optional ONNX Runtime CPU binding; synthetic Relu smoke test passed on x86_64 with ORT 1.21.0; production models and small GenAI still pending |
| GPU inference | Partial: optional ONNX CUDA EP binding; requires compatible Linux ONNX Runtime/CUDA/cuDNN at runtime |
| WGPU kernels | Optional Vulkan/GLES kernels; not equivalent to DirectML or ONNX GPU inference |
| DirectML | Windows-only path identified in static audit; not implemented on Linux |
| GPU training | Not implemented |
| Advanced GenAI / multimodal models | Not implemented; GenAI helper/runtime/model assets not ported |
| Model download, integrity checks and cache eviction | Partial: local SHA-256 verified import; no remote downloader or automatic LRU deletion |
| Task leases, cancellation and workload-specific protocol | Not implemented |
| CPU/GPU sharing consent and opt-out | Not implemented |
| EarnApp earnings and reward reporting | Not implemented |
| Official update channel / Windows service parity | Not implemented |
| Self-hosted controller protocol | Implemented as an independent protocol, not EarnApp's protocol |

## Target module layout

The implementation should stay modular and keep expensive capabilities optional:

1. **App lifecycle** — one headless process, systemd unit, graceful shutdown, state/config migration.
2. **Identity and consent** — device identity, explicit CPU/GPU opt-in, separate bandwidth/compute controls, no fabricated hardware identifiers.
3. **Provider adapter** — only documented and authorized service APIs; no imitation of undocumented private endpoints.
4. **Resource governor** — CPU affinity/thread budget, cgroup-aware RAM limits, GPU memory budget, thermal and power signals where Linux exposes them, backpressure and cancellation.
5. **Compute runtime** — bounded CPU execution, WGPU portable Vulkan/GLES kernels, optional ONNX Runtime CPU/CUDA execution providers where compatible runtime libraries are installed.
6. **Model manager** — signed manifests when available, SHA-256 verification, atomic download, cache quota, LRU eviction, disk-space guard, cleanup.
7. **Task scheduler** — typed task allowlist, lease deadlines, cancellation, retry policy, idempotent results and separate CPU/GPU queues.
8. **Telemetry** — resource use, task duration, errors, model/runtime inventory; no user-file inspection.
9. **Operations** — status/diagnostics, systemd integration, update verification, reproducible release binaries for x86_64 and AArch64.

## Acceptance criteria for actual parity

A feature is not considered ported merely because the CLI has a corresponding flag or module name. Each capability requires:

- a verified source-of-truth behavior or an authorized integration contract;
- a working implementation with explicit resource and security boundaries;
- tests for success, cancellation, resource pressure, malformed tasks and restart recovery;
- runtime verification on the target architecture and, for GPU, an actual supported GPU/driver;
- documented operational behavior and cleanup.

The Windows payload is now statically inspected; an authorized provider interface is still unavailable. This repository remains an independent compute-worker foundation, not a drop-in EarnApp replacement.
