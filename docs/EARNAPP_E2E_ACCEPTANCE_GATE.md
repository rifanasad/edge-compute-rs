# EarnApp CPU/GPU integration: end-to-end acceptance gate

## Status

This repository is an independent Rust compute worker. It is not an EarnApp client and must not claim EarnApp compatibility until Bright Data/EarnApp supplies or authorizes a third-party worker interface.

The current implementation can:
- inspect local CPU, memory, cgroup limits and GPU adapters;
- execute bounded local CPU matrix tasks and optional ONNX inference;
- connect to a controller implementing the independent Edge Compute Protocol v1;
- persist task results and retry delivery to that controller.

The current implementation cannot:
- provision an EarnApp device;
- authenticate a worker to EarnApp's distributed-compute service;
- negotiate EarnApp capabilities or receive provider-issued tasks;
- submit/settle EarnApp task results or query earnings.

The existing `earnapp-*-link` commands only format candidate browser URLs from existing IDs. They are offline helpers, not registration clients.

## Evidence and interpretation

The official Windows 1.764.57 application uses a persisted `sdk-win-<32-hex>` identity for its account-link flow and passes that identity to its distributed-compute SDK. Static inspection also found a separate installation-provisioning step before onboarding and a proprietary distributed-compute transport. See [EARNAPP_LINKING.md](EARNAPP_LINKING.md) and [WINDOWS_CPU_GPU_RUNTIME.md](WINDOWS_CPU_GPU_RUNTIME.md).

The Linux Node worker inspected in this project uses `sdk-node-...` for bandwidth peer registration. That is not evidence of Linux CPU/GPU compute support.

A browser response saying **"This device was already linked"** means the linking service considers the submitted identifier already linked and refuses a new link operation. It does not establish which account owns it, whether it is a compute-capable installation, whether a worker is online, or whether a compute task has been accepted. The account's device list is needed to resolve the account association.

## Required authorized provider contract

Do not implement an EarnApp adapter until the provider documents or explicitly authorizes all required operations:

1. Device provisioning and identity lifecycle, including platform eligibility and revocation.
2. Authentication/token issuance and refresh for third-party workers.
3. Worker registration and capability negotiation (CPU, GPU backend, memory, architecture).
4. Task acquisition, lease/acknowledgement, cancellation, timeout and retry semantics.
5. Task payload schema, model/artifact delivery and integrity verification.
6. Result submission, idempotency, validation and settlement semantics.
7. Heartbeat, health reporting, rate limits, error codes and backoff policy.
8. Test/sandbox environment and a support contact for account/device linking.

A URL format or a reverse-engineered hostname is not a substitute for this contract. Do not replay private application requests, mint vendor IDs, spoof application metadata, or treat undocumented endpoints as a supported integration surface.

## Implementation plan once authorization exists

Keep provider-specific code behind a separate adapter module. Reuse the existing bounded execution engine only after validating provider-issued task envelopes. Do not mix EarnApp credentials or identity with the independent controller token/state.

The adapter must have:
- explicit opt-in configuration and a provider-specific state directory;
- TLS-only transport, bounded response bodies and strict schemas;
- no arbitrary shell, executable download or arbitrary model URL;
- task leases and idempotent result outbox;
- redacted structured logs (never log credentials or full private task payloads);
- deterministic protocol fixtures and a mock provider for CI;
- a live sandbox acceptance test before enabling production mode.

## End-to-end acceptance matrix

| Stage | Required evidence | Current status |
|---|---|---|
| Rust build | Successful CI for supported targets/features | Previously passed at commit `d8e38c2`; rerun after changes |
| Local execution | CPU task and optional GPU/ONNX smoke tests | Local/mock-controller capability only |
| Device identity | ID issued by an actual eligible installation | Windows ID format observed; no verified Linux compute identity |
| Account linking | Device visible in intended account's device list | Not verified; browser showed "already linked" |
| Worker enrollment | Provider confirms worker online and eligible | Blocked: no authorized public contract |
| Compute task | Provider-issued task accepted, completed and acknowledged | Not implemented / not verified |
| Earnings | Dashboard attributes compute earnings to this worker | Not verified |

Never collapse these stages into a single "connected" status.

## Immediate evidence needed from the account owner

To interpret the already-linked browser result, inspect **Open devices list** in the same signed-in account and provide the device row/details with sensitive account information redacted. This may establish account association, but it still cannot prove CPU/GPU task eligibility.

For a legitimate Linux CPU/GPU integration, obtain written confirmation and the supported third-party worker SDK/API specification from EarnApp/Bright Data. Until that exists, the correct project behavior is to remain an independent compute worker and not impersonate the official app.
