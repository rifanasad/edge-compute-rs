# EarnApp account linking, bandwidth IDs, and Windows CPU/GPU findings

## Executive finding

The Windows EarnApp 1.764.57 desktop application does not use a separate URL path or identifier prefix exclusively for CPU/GPU. Its onboarding flow links the Windows app installation to an account using the app's persistent Windows device ID:

    https://earnapp.com/r/sdk-win-<32-hex-install-id>

The same sdk-win ID is passed to distributed_compute_sdk.exe --uuid. Therefore this is the account-link URL for the Windows installation that hosts the CPU/GPU feature, not a dedicated CPU/GPU endpoint.

The Rust CLI has two strictly distinct offline formatters:

- earnapp-bandwidth-link --node-id <ID> accepts existing Android/Node bandwidth IDs (sdk-android- and sdk-node-).
- `earnapp-windows-device-link --device-id <ID>` accepts an existing Windows app ID (`sdk-win-`).
- `earnapp-windows-device-link --install-id-file <FILE>` reads the raw GUID from the official Windows app's persisted `lum_sdk_install_id` file.

Neither command creates an EarnApp identity, provisions the device, signs in, or proves server acceptance.

## Generate the URL from the official Windows installation

The least ambiguous input is the existing `lum_sdk_install_id` file created by the official Windows app. Launch the official EarnApp desktop app and let its normal startup/installation checks finish first. From PowerShell, locate candidate files:

~~~powershell
$root = Join-Path $env:ProgramData "BrightData"
Get-ChildItem -LiteralPath $root -Filter lum_sdk_install_id -File -Recurse -ErrorAction SilentlyContinue |
  Select-Object -ExpandProperty FullName
~~~

If more than one file is found, use the file belonging to the active EarnApp installation. Copy that file to the Linux machine running this Rust program, then execute:

~~~sh
./edge-compute earnapp-windows-device-link --install-id-file ./lum_sdk_install_id
~~~

The command reads the persisted 32-hex GUID followed by the required colon, validates it, adds the observed `sdk-win-` prefix, and prints. The official app treats a missing colon as a corrupt ID file and creates a new GUID, so the Rust helper rejects that state:

~~~text
https://earnapp.com/r/sdk-win-<persisted-install-id>
~~~

Alternatively, pass the complete existing ID directly with `--device-id sdk-win-<32-hex>`. Do not substitute a random UUID or an Android/Node bandwidth ID. This helper only proves deterministic URL construction from the selected file; it cannot prove that the desktop app's private provisioning step completed or that EarnApp has associated the device with an account. Open the printed link while signed into the intended EarnApp account and check the account/device page for the result.

## Audit the real Windows installation state locally

The desktop app stores its line-oriented settings at
`%APPDATA%\\EarnApp\\earnapp.settings`. Relevant keys are
`install_version`, `email`, `user_id`, `consent_choice`, and
`cpu_gpu_paused`. The inspected app writes `install_version` only after
`EnsureDeviceInstalled()` receives a response whose `ok` value is `1`;
account values are saved after the `is_linked` poll returns `linked = true`.

Copy the settings file from the **same Windows installation** as
`lum_sdk_install_id`, then run:

~~~sh
./edge-compute earnapp-windows-inspect \
  --install-id-file ./lum_sdk_install_id \
  --settings-file ./earnapp.settings
~~~

The expected desktop version defaults to `1.764.57`; override it with
`--expected-app-version` only when auditing a different verified installer.
For Windows, the repository also includes a read-only helper that resolves
the correct `BrightData\\<sha1-install-path>` directory from the currently
running `earnapp.exe`, then inspects its ID/settings without copying the
settings file elsewhere:

~~~powershell
powershell -NoProfile -File .\\scripts\\inspect-earnapp-windows-install.ps1
~~~

The helper requires exactly one running `earnapp.exe` process and refuses
ambiguous or malformed install-ID files. It derives the data-directory hash
using the same UTF-8 SHA-1 path calculation found in `SdkInstallId.SdkDataDir`.
The output includes the account-link URL and redacted status metadata only.
The command does not print or transmit email, user ID, or other settings.

Interpretation:
- `provisioning_confirmed_for_version`: persisted `install_version` matches the expected app version. In the inspected app, this value is written after the provisioning response is accepted.
- `account_link_recorded`: both account fields are present locally; their values are not exposed.
- `cpu_gpu_consent` and `cpu_gpu_paused`: locally persisted user settings.
- `local_cpu_gpu_preconditions_met`: all of the above local checks pass. It does **not** know whether the account is earning-blocked, whether the native worker is online, or whether the compute service acknowledged `REGISTER`.

This is an offline audit of local files, not a provisioning or registration request.
Never upload or paste the unredacted `earnapp.settings` file; it contains account identifiers.

## Why earnapp-rs can make a server-accepted link, but does not make a Windows CPU/GPU link

The sibling repository [`rifanasad/earnapp-rs`](https://github.com/rifanasad/earnapp-rs) implements a different, observed Linux **Node/bandwidth** registration flow. Its implementation:

1. creates a cryptographically random `sdk-node-<32-hex>` identity;
2. sends the Node registration payload to the observed `POST /install_device` endpoint using the Node SDK version/app ID and Linux platform metadata;
3. accepts registration only after HTTP 200 **and** a JSON body that confirms `ok` or `preinstall`;
4. persists the accepted `sdk-node` identity and its `https://earnapp.com/r/sdk-node-...` association URL.

Relevant implementation references in that repository:
- [ID generation and validation](https://github.com/rifanasad/earnapp-rs/blob/main/src/data.rs#L325-L342)
- [Node registration request and response validation](https://github.com/rifanasad/earnapp-rs/blob/main/src/client.rs#L93-L220)
- [Node registration command](https://github.com/rifanasad/earnapp-rs/blob/main/src/commands.rs#L39-L84)
- [Node wire contract](https://github.com/rifanasad/earnapp-rs/blob/main/docs/PROTOKOL.md#3-registrasi-node)

This is meaningful evidence that a server-confirmed **Node/bandwidth** link can be created. It is not evidence that the same payload provisions a Windows desktop installation. The observed Node flow sends a Node app ID and Linux/ARM metadata; it does not create the Windows app's `sdk-win` identity, install record, Windows hardware identity, consent state, or distributed-compute worker enrollment.

The sibling project also explicitly records that compute/earning workload is not implemented. Do not copy its `sdk-node` registration into this project's Windows path, relabel an `sdk-node` as `sdk-win`, or interpret a successful Node link as CPU/GPU enrollment.

## Evidence recovered from Windows 1.764.57

The installer earnapp-setup-1.764.57.exe was verified against SHA-256:

    f2b73c252041d93452eaa08498ae3ff1f2c0b1c4e2d937caf560ef948808ba7c

It is an NSIS 3.12 installer. Its payload was extracted offline without executing the installer. Relevant files include:

- earnapp.exe — .NET Framework 4.8.1 Windows desktop application;
- distributed_compute_sdk.exe — native x86_64 distributed-compute worker;
- dcmp_genai.exe — native GenAI helper;
- EarnAppUpdater.exe and configuration assets.

### Windows install identity

The decompiled SdkInstallId.GetOrCreateUuid(installDir) function:

1. derives a storage directory from SHA-1 of the existing install directory under the common application-data BrightData directory;
2. reads lum_sdk_install_id if present;
3. otherwise creates Guid.NewGuid().ToString("N"), i.e. 32 hexadecimal characters without hyphens;
4. persists the value with a trailing colon.

The desktop application exposes:

    public static string Uuid =>
        "sdk-win-" + SdkInstallId.GetOrCreateUuid(cwd);

### Account-link flow

The onboarding device_linked_checker first checks whether the device is already linked. If not, it opens config.check_link + conf.Uuid, where CheckLink is https://earnapp.com/r/. If a tracking ID exists, the app adds ?tid=<tracking_id>. It then polls is_linked; a successful response stores the account email and user ID.

This proves the /r/ URL is the Windows app's account-link URL. It is not proof that a newly invented ID is already registered with the service.

### Provisioning happens before onboarding

The WPF application constructor calls conf.EnsureDeviceInstalled() before initializing the main flow. When the stored install version is stale or missing, EnsureDeviceInstalled() posts to install_device with the installation's MAC-address list. The app's CCGI requests also carry its application/version/architecture/UUID context.

This is an important distinction: the link is not the entire registration process. The official application provisions its installation first, then opens the account-link URL and waits for is_linked. This project does not call or reproduce that private provisioning flow.

### CPU/GPU uses that same ID

The decompiled DistributedComputeSdkManager starts distributed_compute_sdk.exe with:

    --uuid <conf.Uuid>

The CpuGpuController requires user consent and no earning block, starts the compute SDK, and reports the cpu_gpu_start event. Its worker connects to the distributed-compute service, whose native SDK contains the WebSocket host gate.dcmp.brightdata.com.

The source also distinguishes the CPU/GPU consent/paused state from the bandwidth service state. However, it does not define a separate CPU/GPU browser-link route.

The native worker's static runtime findings are documented separately in
[WINDOWS_CPU_GPU_RUNTIME.md](WINDOWS_CPU_GPU_RUNTIME.md): Windows 1.764.57
selects CUDA for NVIDIA GPUs and DirectML for compatible non-NVIDIA DirectX 12
GPUs, with CPU fallback when GPU initialization fails.

The /i/ route is different: the application constructs it from a referral code for inviting others. It is not the device account-link route.

## Linux versus Windows IDs

The recovered EarnApp Linux 1.665.73 Node peer source creates IDs using sdk-<platform>- plus a UUID v4 without hyphens. Its Linux config uses the Node platform, producing sdk-node-..., stores it in /etc/earnapp/uuid, and its register command prints https://earnapp.com/r/<uuid>. That source describes the bandwidth peer engine; the inspected Linux build did not contain a distributed-compute worker, CUDA/DirectML runtime, ONNX GenAI runtime, or GPU job scheduler.

The Windows build's sdk-win identity is the only CPU/GPU-capable account-link identity established by the 1.764.57 evidence. Do not relabel an sdk-node or sdk-android bandwidth identifier as CPU/GPU, and do not claim that a Windows identity format proves Linux compute support.

## Why this project does not generate a fresh sdk-win ID

A new random UUID with an sdk-win prefix would only manufacture the appearance of a Windows app identity. The official app first provisions the installation through its own flow and uses the same persisted ID in its worker. Creating a fresh ID in a Linux Rust process does not perform that provisioning and does not establish that EarnApp will link or accept it.

The formatter therefore requires an existing Windows app ID rather than generating a synthetic one. It is intentionally offline. The project will not call private EarnApp endpoints, forge platform/device metadata, or impersonate the official Windows application.

## Current integration boundary

This repository's edge-compute connect command speaks only the independent Edge Compute Protocol v1 in PROVIDER_API.md. Its worker ID, token, controller tasks, and result outbox are unrelated to EarnApp.

The Windows installer exposes a native compute SDK and its runtime host, but the public contract for third-party registration, compute task delivery, capability negotiation, result submission, and earnings is not established by the source recovery alone. No live private API calls have been made.

A real EarnApp integration requires an authorized/documented provisioning and compute interface. Until then, local URL formatting, offline static analysis, and independent mock-controller tests are the only verified operations.

## Verification criteria

Do not call the link flow successful until all relevant evidence exists:

1. the ID comes from an actual provisioned device installation;
2. the account-link flow associates it with the intended account;
3. the device appears in the correct dashboard category;
4. the worker uses the same assigned ID and is accepted by the provider;
5. a provider-issued CPU/GPU test task is accepted and completed;
6. the correct CPU/GPU activity is visible in the account dashboard.

A URL that parses or opens in a browser is not, by itself, evidence of device registration, compute eligibility, task acceptance, or earnings.
