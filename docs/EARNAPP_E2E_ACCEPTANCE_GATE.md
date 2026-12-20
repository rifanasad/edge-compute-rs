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

## Current official product evidence (checked 2026-12-20)

EarnApp's help article **Maximize Your Earnings with CPU/GPU Sharing**, updated November 12, 2026, publicly confirms that the feature is live. It describes background AI inference / data-labeling workloads, user consent and opt-out, hardware checks, and a separate CPU/GPU earnings dashboard:
https://help.earnapp.com/hc/en-us/articles/52695189758353-Maximize-Your-Earnings-with-CPU-GPU-Sharing

The published tiers state:
- CPU: any modern CPU, no GPU needed, for basic inference and small GenAI models.
- GPU standard: dedicated GPU; VRAM depends on model, NVIDIA recommended.
- GPU training: NVIDIA GPU with at least 4 GB VRAM.
- Advanced GenAI: NVIDIA GPU with at least 12 GB VRAM and current drivers.
- Devices that fail the relevant minimum requirements do not run CPU/GPU sharing and do not show CPU/GPU earnings.

The same article says EarnApp checks the GPU model and available memory while CPU/GPU sharing is enabled, and that the user can disable the feature at **Passive Income → CPU/GPU Sharing**. This describes the official product behavior; it does not publish a third-party worker protocol, provisioning API, task schema, SDK contract, or Linux CPU/GPU compatibility matrix.

EarnApp's general Linux installation article (updated July 30, 2026) documents x64 Linux and arm7/arm64 Raspberry Pi support for the EarnApp app:
https://help.earnapp.com/hc/en-us/articles/10261224561553-Installation-instructions-and-hardware-software-requirements

That general application compatibility statement must **not** be interpreted as proof that CPU/GPU compute sharing is supported on Linux ARM64, arbitrary ARM boards, Armbian, or this Rust worker. The recovered Windows 1.764.57 app is the only inspected build in this repository with an established distributed-compute SDK path. The public CPU/GPU FAQ does not identify a complete OS/architecture compatibility matrix.

## Terms and device eligibility

The EarnApp EULA currently displays a revised publication/effective date of **December 2, 2026**:
https://earnapp.com/user-agreement

Relevant published restrictions include:
- EarnApp is intended for personal devices used as part of everyday life; hosting services, personal/home servers and other non-personal-use devices are excluded.
- Users may not bypass security/monitoring measures or usage rules, impersonate an entity, forge headers, manipulate identifiers to disguise origin, or make unauthorized modifications.
- The EULA also restricts access by people developing a competing product when access is intended for competitive purposes.

The separate hosting-services FAQ explicitly lists personal/home servers, VMs, Docker and cloud hosting as prohibited environments:
https://help.earnapp.com/hc/en-us/articles/10199416541969--Can-I-install-EarnApp-on-Hosting-Services-Virtual-Machines-or-Dockers

**Practical effect for this project:** the previously discussed HG680P/Armbian always-on daemon or home-server deployment should be treated as ineligible unless EarnApp confirms an exception in writing. Do not build deployment steps that hide its nature or bypass those restrictions. Keep this repository's independent controller path separate from EarnApp. Obtain written confirmation from EarnApp support before attempting any EarnApp use on a device whose classification is unclear.

The user's browser result **"This device was already linked"** only indicates that the submitted identifier is already linked according to the linking flow. It does not establish which account owns it, whether it is eligible for CPU/GPU, whether a worker is online, or whether a compute task has been accepted. The account's device list is needed to resolve account association.

## Evidence from inspected Windows client

The official Windows 1.764.57 application uses a persisted `sdk-win-<32-hex>` identity for its account-link flow and passes that identity to its distributed-compute SDK. Static inspection also found a separate installation-provisioning step before onboarding and a proprietary distributed-compute transport. See [EARNAPP_LINKING.md](EARNAPP_LINKING.md) and [WINDOWS_CPU_GPU_RUNTIME.md](WINDOWS_CPU_GPU_RUNTIME.md).

The Linux Node worker inspected in this project uses `sdk-node-...` for bandwidth peer registration. That is not evidence of Linux CPU/GPU compute support.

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

A URL format or a reverse-engineered hostname is not a substitute for this contract. Do not replay private application requests, mint vendor IDs, spoof application metadata, modify the official client, or treat undocumented endpoints as a supported integration surface.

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
| Rust build | Successful CI for supported targets/features | Previously passed at commit `d8e38c2`; PR #5 CI rerun in progress |
| Local execution | CPU task and optional GPU/ONNX smoke tests | Local/mock-controller capability only |
| Device identity | ID issued by an actual eligible installation | Windows ID format observed; no verified Linux compute identity |
| Account linking | Device visible in intended account's device list | Not verified; browser showed "already linked" |
| Device eligibility | Device class, OS and architecture explicitly supported | HG680P always-on server use appears excluded by current EULA; no written exception |
| Worker enrollment | Provider confirms worker online and eligible | Blocked: no authorized third-party worker contract |
| Compute task | Provider-issued task accepted, completed and acknowledged | Not implemented / not verified |
| Earnings | Dashboard attributes compute earnings to this worker | Not verified |

Never collapse these stages into a single "connected" status.

## Immediate evidence needed from the account owner

To interpret the already-linked browser result, inspect **Open devices list** in the same signed-in account and provide the device row/details with sensitive account information redacted. This may establish account association, but it still cannot prove CPU/GPU task eligibility.

For a legitimate third-party compute integration, obtain written confirmation and the supported worker SDK/API specification from EarnApp/Bright Data. Ask support specifically whether a third-party Linux ARM64 worker is supported, whether the intended device category is eligible, and whether external worker enrollment is authorized. Until that exists, the correct project behavior is to remain an independent compute worker and not impersonate the official app.
