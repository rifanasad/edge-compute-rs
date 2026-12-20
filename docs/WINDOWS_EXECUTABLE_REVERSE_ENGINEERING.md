# Windows EarnApp executable reverse-engineering audit

Date: 2026-12-20  
Target: EarnApp Windows installer 1.764.57  
Method: offline NSIS extraction, .NET IL decompilation, PE import-table inspection, and static string inventory.  
Execution/network: the vendor installer and vendor executables were **not executed**; no vendor endpoint was contacted.

## 1. Provenance and extraction

The installer was recovered from the project Library and its SHA-256 was recalculated before inspection:

| File | Bytes | SHA-256 |
|---|---:|---|
| earnapp-setup-1.764.57.exe | 11,642,552 | `f2b73c252041d93452eaa08498ae3ff1f2c0b1c4e2d937caf560ef948808ba7c` |

The hash matches the value already recorded by the repository. The installer identifies itself as EarnApp 1.764.57 / Bright Data Ltd. and is an NSIS 3 Unicode installer. The bundled 7-Zip extractor listed and extracted it successfully without launching it.

The payload contained 14 files totaling 51,568,976 bytes:

| File | Bytes | SHA-256 |
|---|---:|---|
| earnapp.exe | 6,094,872 | `81e39a3386de979a9791fc3e9c19e559a705acc08bccc69ad2cb75040088732a` |
| distributed_compute_sdk.exe | 19,059,224 | `fa9a266ba27bf26f1ec4443e15c88f51ed9bb2561e5306dcc7d02a8ef9ec786f` |
| dcmp_genai.exe | 576,536 | `76cb2d26508cbd52dc26ff534f1c7920a013eb63becd2cc178bb0cada3127858` |
| EarnAppUpdater.exe | 42,008 | `6ded742b7b3f31c51e621f65725132edbea2a44202ba5a97691554145a0f29f9` |
| brd_config.json | 298 | `51844a4f3a601008876a79fc38c8566b062e9396b3e9870e7e2185421c7da550` |

The `.new` copies of `earnapp.exe`, `distributed_compute_sdk.exe`, and `dcmp_genai.exe` have hashes identical to their corresponding non-`.new` files; they are update/staging duplicates in this installer, not additional worker implementations.

The managed `earnapp.exe` assembly was decompiled offline using the project's pinned ILSpy 9.1.0.7988 tool. The native `distributed_compute_sdk.exe` and `dcmp_genai.exe` were not decompiled to source: their PE metadata/imports and embedded strings were inspected. This distinction matters; the native string inventory is evidence of available names/behaviors, not a complete wire-protocol reconstruction.

## 2. Windows installation identity

The decompiled `SdkInstallId.GetOrCreateUuid(installDir)` method shows that the Windows identity is persistent and tied to the installation directory:

1. It derives an application-data subdirectory under the Windows Common Application Data location, `BrightData`, using the lowercase hexadecimal SHA-1 of the installation directory path.
2. It reads `lum_sdk_install_id` from that directory when the file already exists.
3. The stored value is a 32-character GUID without hyphens, followed by a colon.
4. If the file is absent or malformed, the official application creates a GUID using `Guid.NewGuid().ToString("N")` and persists it.
5. The public app identity is `sdk-win-` plus that persisted GUID.

The same `conf.Uuid` value is used for the browser account-link URL and passed to the native compute SDK. The GUID is not merely an arbitrary suffix selected for a URL. It belongs to an official Windows installation and is reused across the desktop app and compute worker.

The separate user settings file is under the user's roaming `EarnApp` directory. It stores settings such as the installed app version and CPU/GPU consent/pause state; it is not the source of the installation GUID.

## 3. Installation provisioning precedes browser linking

The decompiled WPF application constructor calls `conf.EnsureDeviceInstalled()` before asynchronous app configuration initialization.

The provisioning path is version-gated:

- The app compares the locally persisted install version with the current app version (1.764.57).
- When they differ, it builds the installation-device information from the machine's active network adapters. The source filters for adapters that are Up and excludes loopback and tunnel interfaces; it then reads their physical addresses.
- It sends the provisioning request through the app's HTTPS CCGI helper.
- The response is accepted for this step only when the JSON `ok` value converts to integer `1`.
- Only after that positive response does the app persist the current install version and treat the installation as installed.

The app's CCGI helper constructs an HTTPS request with app/version/architecture/UUID context and the Windows app ID. It chooses from its configured host pool, sets an EarnApp version/OS user-agent, and can retry across configured routes. A body-bearing request is serialized as JSON. This is not equivalent to concatenating a UUID onto `/r/`.

The key consequence is that a syntactically valid `sdk-win-<32 hex>` string is not sufficient. The actual Windows app first establishes its installation state with a response that it explicitly validates. A client that only invents the string and opens the browser has skipped this gate.

This audit records the observed structure only. It does not provide a request-replay implementation, fabricate adapter identifiers, or emulate the official application's device identity.

## 4. Browser account-link flow

The decompiled `device_linked_checker` implements this sequence:

1. It checks the `is_linked` status first, with a short initial timeout.
2. If the device is not linked, it opens `https://earnapp.com/r/` followed by the existing `sdk-win` identity. When a tracking ID is available, the app adds the `tid` query parameter.
3. It polls the `is_linked` status endpoint every five seconds, for up to 60 checks.
4. The status response is represented by the fields `linked`, `user`, and `user_id`.
5. When linked, the app saves the account email/user ID, emits an authentication-success event, and refreshes the Windows app configuration.

This is why the browser URL is an account-association step, not a provisioning mechanism. The Windows app does not assume that opening the URL alone has completed the process.

## 5. CPU/GPU consent and worker launch

The CPU/GPU controller is a separate state machine from the ordinary bandwidth peer:

- It checks whether the account/device is blocked from earning.
- It requires an affirmative consent choice.
- It respects a persisted CPU/GPU pause state.
- When started, it asks the compute process manager to start the worker and reports a `cpu_gpu_start` event.
- When stopped, it persists the paused state and stops the native worker.

The desktop process manager launches the adjacent `distributed_compute_sdk.exe` with the existing Windows identity as its `--uuid` argument. It runs without a visible console window. It refuses to start without consent, when earnings are blocked, when the worker executable is missing, or when another worker process is already running.

The app configuration model also contains a separate CPU/GPU accounting object with fields for CPU/GPU milliseconds, task counts, uptime, earnings, and balance. That accounting object is distinct from ordinary bandwidth traffic/earnings.

Thus the flow has at least three distinct checkpoints:

1. the installation is provisioned;
2. the Windows app is associated with the account and CPU/GPU sharing is explicitly enabled;
3. the native compute worker connects and is accepted by the compute service.

A successful browser link is not proof of checkpoint 3.

## 6. Native distributed-compute worker findings

### 6.1 Platform and operating-system dependencies

The worker is a PE32+ x86-64 Windows console executable, not a portable Linux binary. Its import table includes:

- `WS2_32.dll` for Windows socket/network functions;
- `WINHTTP.dll` for Windows HTTP facilities;
- `dxgi.dll` for GPU/display adapter enumeration;
- `pdh.dll` for performance counters;
- `SETUPAPI.dll` for device/system integration;
- `bcrypt.dll` and `CRYPT32.dll` for cryptographic/certificate facilities;
- `KERNEL32.dll`, `ADVAPI32.dll`, `SHELL32.dll`, `ole32.dll`, and `dbghelp.dll`.

The installer contains no Linux ELF variant of this worker. The PE imports and Windows adapter/DirectX dependencies mean this executable cannot be dropped into the Linux Rust worker as-is.

### 6.2 Runtime configuration exposed by static strings

The native worker contains the following option/environment names:

| Name | Static indication |
|---|---|
| `--uuid` | Required identity argument for usage tracking |
| `--server` | Overrides the WebSocket service URL |
| `--data-dir` | Selects worker data/log/model/runtime directory |
| `DCMP_SERVER_URL` | Server URL override |
| `DCMP_GPU_LIB` | Forces `cuda` or `directml`; automatic selection otherwise |
| `DCMP_GPU_BOOTSTRAP` | `0` disables GPU runtime bootstrap |
| `DCMP_GPU_RUNTIME_URL` | Runtime package base URL; default string points to the Bright Data GPU runtime bucket |
| `DCMP_GPU_MIN_FREE_GB` | Free-disk floor used by GPU bootstrap; default string indicates 50 GB |

The embedded default WebSocket URL is `wss://gate.dcmp.brightdata.com`. NVIDIA devices use the CUDA path; other compatible DirectX 12 devices use DirectML. The worker includes a GPU-runtime bootstrap path and can reconnect after successful GPU runtime preparation so that GPU capability can be advertised. GPU initialization failure can leave the CPU path available.

These are static configuration findings, not evidence that a specific hardware device is eligible or that a worker has been accepted by the live service.

### 6.3 Protocol vocabulary recovered from the native binary

The static string inventory includes registration messages:

- `REGISTER`
- `REGISTER_ACK`
- `REGISTER_REJECT`

It also includes model/task lifecycle names:

- `LOAD_MODEL`, `MODEL_LOADED`, `MODEL_LOAD_FAILED`, `MODEL_LOAD_PROGRESS`
- `INFERENCE_TASK`, `INFERENCE_RESULT`
- `TRAINING_TASK`
- `UNLOAD_MODEL`
- `CANCEL_TASK`
- `TASK_FAILED`
- `RT_TASK`

The executable contains telemetry/capability field names such as CPU core count/model/usage, GPU availability/backend/usage/memory, CUDA and driver versions, compute capability, model limits, runtime versions, loaded models, device ID, task ID, and task timestamps.

Its task/model vocabulary also includes fields such as model URL, model size, checksum, download token, model format/metadata, and session token. The strings establish that model delivery, registration, task dispatch and result/error reporting are separate operations. They do **not** reveal a complete authoritative JSON schema or the server's acceptance policy.

### 6.4 GenAI helper

`dcmp_genai.exe` is a separate native Windows x86-64 helper. Static strings and the earlier import/metadata inspection indicate dynamic dependencies on ONNX Runtime GenAI and ONNX Runtime, plus a model directory and optional CUDA runtime assets. The helper's presence does not mean its model/runtime dependencies are all included in the installer.

## 7. What the sibling Rust project proves—and what it does not

The sibling `rifanasad/earnapp-rs` implements a Linux Node/bandwidth registration flow using a different identity class (`sdk-node-`), Node app ID, Linux/ARM metadata and its own server-confirmed registration logic. That demonstrates that a server-accepted Node URL can be created by that specific flow.

It does not implement the Windows installation state above:

- it does not produce the Windows installation GUID persisted by the desktop app;
- it does not provision the Windows installation state/version;
- it does not carry the Windows app ID/architecture/context;
- it does not start or enroll `distributed_compute_sdk.exe`;
- its README explicitly says compute/earning workload is not implemented.

Consequently, a successfully registered `sdk-node-` URL cannot be relabeled as a valid Windows CPU/GPU device. Likewise, generating a random `sdk-win-` string in Linux does not create the official Windows installation state.

## 8. Implications for edge-compute-rs

The current `edge-compute-rs` Windows link command is a deterministic offline formatter for an existing Windows installation ID. It is not a provisioning client. Its independent `connect` command communicates with the project's own Edge Compute Protocol, not with EarnApp's compute service.

The executable audit establishes the following implementation boundary:

- **Safe and directly supported by current evidence:** read an existing official `lum_sdk_install_id` file, validate its GUID and format the corresponding browser URL; inspect local Linux CPU/GPU hardware; run independent local compute tasks.
- **Not established as a supported third-party integration:** creating a Windows identity from Linux, replaying the private desktop provisioning flow, forging Windows/MAC/OS identity information, implementing the undocumented compute WebSocket/task contract, or submitting earnings.
- **Still required for legitimate EarnApp CPU/GPU compatibility:** a provider-authorized third-party worker interface or an official Linux/ARM CPU/GPU worker package and its documented enrollment contract.

The user's test URL built from the fixed illustrative GUID returned “The device is linked to someone else”. This confirms that the chosen sample identifier was already associated elsewhere; it is not evidence that the user's own device was provisioned or that the URL format alone can register a new installation.

## 9. Evidence limits

- Installer SHA-256 was verified.
- NSIS payload was extracted offline; the installer was never executed.
- The .NET desktop assembly was decompiled with ILSpy; the code paths above are directly visible in the managed source.
- The native compute worker was inspected through PE metadata/imports and static strings. It was not fully decompiled to source, run, or attached to a debugger.
- No live provisioning request, account-link request, native worker handshake, or task was made.
- No private endpoint was replayed; no synthetic identity or device telemetry was generated.

This document should be treated as a reproducible static audit, not as a complete reverse engineering of the native compute protocol.
