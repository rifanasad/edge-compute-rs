# Windows CPU/GPU Runtime — Static Audit

## Scope and provenance

This report records static inspection of the Windows EarnApp 1.764.57 installer. The installer and extracted executables were never launched. No network connection was made by the inspected vendor binaries.

Installer:

- File: earnapp-setup-1.764.57.exe
- Size: 11,642,552 bytes
- SHA-256: f2b73c252041d93452eaa08498ae3ff1f2c0b1c4e2d937caf560ef948808ba7c
- Container: NSIS 3 Unicode, version 3.12
- Extracted file count: 14
- Total extracted bytes: 51,568,976

The installer payload contains three notable executable families:

| File | Size | Format | SHA-256 |
|---|---:|---|---|
| distributed_compute_sdk.exe | 19,059,224 | PE32+ x86_64 Windows console | fa9a266ba27bf26f1ec4443e15c88f51ed9bb2561e5306dcc7d02a8ef9ec786f |
| dcmp_genai.exe | 576,536 | PE32+ x86_64 Windows console | 76cb2d26508cbd52dc26ff534f1c7920a013eb63becd2cc178bb0cada3127858 |
| earnapp.exe | 6,094,872 | .NET Framework Windows GUI | 81e39a3386de979a9791fc3e9c19e559a705acc08bccc69ad2cb75040088732a |

Each of those three files is also present with a `.new` suffix. The base and `.new` files have identical SHA-256 values; they are duplicate update/staging copies, not separate worker implementations.

## Desktop app and worker identity

The decompiled desktop assembly exposes its device identity as:

    sdk-win-<32 hexadecimal characters>

The suffix is a random GUID without hyphens, persisted by the Windows application in its BrightData application-data directory. The same complete `sdk-win-` value is passed to the distributed-compute worker through its required `--uuid` argument.

The Windows desktop app's onboarding URL uses the `/r/` route with that existing ID. This is the app/device account-link flow for the Windows installation that hosts CPU/GPU sharing; it is not a separate CPU/GPU-only route. The desktop app provisions its installation before the account-link step. Creating a random string with the same prefix does not perform that provisioning.

See [EARNAPP_LINKING.md](EARNAPP_LINKING.md) for the identity and account-link findings. For the full offline extraction, provisioning sequence, response validation, account-link polling, consent checks, native worker launch, PE imports, and protocol vocabulary, see [WINDOWS_EXECUTABLE_REVERSE_ENGINEERING.md](WINDOWS_EXECUTABLE_REVERSE_ENGINEERING.md).

## Distributed-compute executable

`distributed_compute_sdk.exe` is a native 64-bit Windows executable, not a portable Linux binary. Its PE import table includes Windows components such as:

- `dxgi.dll` and `pdh.dll` for display/device and performance-monitoring integration;
- `winhttp.dll` and `ws2_32.dll` for Windows HTTP and socket facilities;
- `setupapi.dll`, `advapi32.dll`, `bcrypt.dll`, `crypt32.dll`, `ole32.dll`, and standard Windows runtime libraries.

The binary's own metadata strings identify the following runtime behavior:

- CPU is a supported engine.
- NVIDIA GPUs use the CUDA backend.
- Other compatible DirectX 12 GPUs use the DirectML backend.
- `DCMP_GPU_LIB` can force `cuda` or `directml`; automatic selection is the default.
- GPU runtime/bootstrap and integrity/re-verification logic exist in the worker.
- If GPU bootstrap or engine loading fails, the worker can remain available on its CPU engine.
- A successfully prepared GPU runtime can trigger a reconnect so GPU capability is advertised.

The binary exposes local data-directory, log-level, server, and UUID options. The UUID option is required for usage tracking. These are observations from static metadata and the desktop launcher; they do not establish a supported third-party provider API.

The PE import table and embedded runtime strings are Windows-specific. This installer package contains no Linux ELF build of the distributed-compute worker. This does not prove that a separate Linux build is unavailable elsewhere; it only bounds the evidence in this installer.

## GenAI helper

`dcmp_genai.exe` is also a Windows x86_64 PE executable. Its metadata indicates that it loads ONNX Runtime GenAI and ONNX Runtime dynamically, including:

- `onnxruntime-genai.dll`
- `onnxruntime.dll`
- `genai_config.json`
- a model directory supplied to the helper
- an optional GenAI CUDA runtime directory

The helper includes GenAI model-loading and generation entry points, but the installer payload does not contain the referenced ONNX Runtime DLLs or model files. Therefore the presence of the helper alone does not prove that a particular GenAI model is locally usable immediately after extracting the installer. Runtime availability depends on additional files/configuration.

## What this means for a Linux/Rust implementation

The inspected Windows worker cannot be launched directly on Linux. Its PE format, Windows imports, DXGI integration, CUDA/DirectML dispatch, and helper DLL loading are tied to the Windows runtime.

The independent Linux ONNX CPU path has now passed a synthetic Relu smoke test
on x86_64 using the system ONNX Runtime 1.21.0 library and the checked-in
fixture described in [ONNX_RUNTIME_TEST.md](ONNX_RUNTIME_TEST.md). The test
returned the expected tensor [1.0, 0.0]. The runtime emitted duplicate
operator-schema registration warnings during initialization, so those
warnings remain an operational diagnostic to investigate.

The repository already has independent Linux building blocks:

| Capability | Current project implementation | Gap versus the inspected Windows worker |
|---|---|---|
| CPU execution | Bounded Rust CPU compute | Workload is currently a test matrix task, not provider-supplied AI task types |
| GPU compute kernels | Optional WGPU Vulkan/GLES backend; CPU software adapters are inventory-only | This is not ONNX model inference and is not DirectML |
| ONNX CPU inference | Optional ONNX Runtime binding | Needs an installed compatible Linux runtime and real-model execution tests |
| ONNX CUDA inference | Optional CUDA Execution Provider build | Requires compatible Linux ONNX Runtime, CUDA, and cuDNN libraries |
| DirectML | Not applicable to native Linux builds | DirectML is a Windows execution path; do not label WGPU as DirectML |
| GenAI | No complete GenAI runtime/model manager yet | The Windows helper depends on additional ONNX Runtime GenAI libraries and model assets |
| GPU runtime bootstrap | Not implemented | Needs a documented, verifiable runtime distribution source and platform-specific checks |
| EarnApp account/provisioning | Not implemented | No authorized third-party provisioning/task protocol has been established |

The next legitimate Linux engineering milestone is to make the independent Linux worker production-ready for CPU and ONNX inference: validate real ONNX models on the target architecture, add cancellation/deadlines and per-task resource limits, expose accurate CPU/GPU capability inventory, and keep provider integration behind a documented/authorized adapter boundary.

A Linux WGPU adapter is not equivalent to the Windows DirectML backend. The worker also excludes WGPU adapters reported as `DeviceType::Cpu` (for example, llvmpipe/lavapipe) from GPU task execution; an `auto` task falls back to CPU and records the CPU backend instead of misreporting software rendering as GPU acceleration. Likewise, compiling the ONNX CUDA feature does not prove a working CUDA runtime on a target device; the required native libraries and a compatible GPU must be present and tested.

## Evidence limits

This is a metadata and static-string audit, not a decompilation of the native C++ worker. It does not identify or reproduce the private task protocol, provisioning calls, authentication, model-delivery service, result settlement, or reward accounting. None of those private interfaces was contacted or implemented.

A successful Rust local compute test, successful ONNX compilation, or a generated `/r/` URL does not establish EarnApp device registration, compute eligibility, task acceptance, or earnings.
