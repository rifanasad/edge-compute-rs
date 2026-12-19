# EarnApp Account Linking and Integration Gate

## Purpose

This document distinguishes linking the official EarnApp Linux client to an EarnApp account from registering this independent Rust worker as an EarnApp compute provider.

## What the official Linux flow does

EarnApp's current Linux help article lists these commands:

- `earnapp register`: prints a browser link to assign the installed EarnApp device to an account.
- `earnapp showid`: prints the installed EarnApp device ID.
- `earnapp status`: reports the official client's status.

The registration link belongs to the installed official EarnApp client. It does not register an unrelated executable, and it does not provide a credential or API contract that this project can reuse.

Official documentation:
- [EarnApp commands for Linux](https://help.earnapp.com/hc/en-us/articles/11987016499089-EarnApp-commands-for-Linux)
- [How to install EarnApp and link it to an account](https://help.earnapp.com/hc/en-us/articles/10199566186385-How-can-I-install-EarnApp-and-link-it-to-my-account)
- [Linux installation requirements](https://help.earnapp.com/hc/en-us/articles/10261224561553-Installation-instructions-and-hardware-software-requirements)

## Current integration status

This repository does not currently have an EarnApp account-linking implementation. The public official documentation reviewed for this project documents the official app's registration flow, but does not publish a third-party worker registration API, compute-task protocol, worker SDK, or settlement API.

The existing `edge-compute connect` command talks only to the independent Edge Compute Protocol v1 controller documented in [PROVIDER_API.md](PROVIDER_API.md). Its worker ID, bearer token, tasks, and results are not EarnApp credentials or EarnApp activity. Running it cannot create EarnApp earnings.

No implementation may:
- reuse, scrape, or replay an official app's private registration URL or session;
- impersonate an EarnApp device or forge device identifiers, request headers, capabilities, or task results;
- call undocumented private EarnApp endpoints or reverse-engineer private payment/settlement flows;
- modify or bypass security checks in the official EarnApp software;
- claim EarnApp earnings based on local task execution or a self-hosted controller response.

## Community-observed URL shape (not an official API contract)

An unofficial Docker wrapper's public README documents a URL shaped like
`https://earnapp.com/r/sdk-node-MY_UUID` and says its node ID is stored locally
at `/etc/earnapp/uuid`. This is useful forensic context, but it is not an
EarnApp/Bright Data specification and does not prove that the route, identifier
format, or registration semantics remain supported.

## Local URL-construction experiment

The Rust CLI now exposes `edge-compute earnapp-link --node-id <ID>`. It
accepts the supplied Android identifier shape used in the project test case
(`sdk-android-` + 32 hexadecimal characters) and the community-observed Node
shape (`sdk-node-` + 32 hexadecimal characters), then formats the candidate
URL locally. Unit tests verify the exact output for both shapes and reject
malformed identifiers, whitespace, and path injection.

This proves only the local string-construction hypothesis. The helper performs
no DNS lookup, HTTP request, browser action, authentication, or device
registration; it cannot establish that the current EarnApp server accepts the
route or associates the ID with an account.

The current official interface remains the documented `earnapp register`
command. Do not treat the community URL pattern as a supported way to create,
claim, or impersonate a custom provider device. The URL is only a browser
registration step; it does not establish that a Rust worker is authenticated,
eligible for CPU/GPU tasks, accepted by the provider, or entitled to credits.

Reference: [TrakkDev/earnapp_docker (unofficial)](https://github.com/TrakkDev/earnapp_docker).

## Authorization gate

The current EarnApp User Agreement (publication/effective date shown as December 2, 2026) says users may not use EarnApp when they are developing a competing product and intend to access EarnApp for competitive purposes. It also prohibits attempts to bypass security/usage controls, unauthorized modification of Bright Data software, impersonation, forged identifiers, and fraudulent manipulation of credits.

Before implementing a custom EarnApp provider adapter or testing it against a real EarnApp account, obtain written authorization from Bright Data that explicitly covers:
1. use of the EarnApp account for third-party Rust worker integration and testing;
2. the permitted registration and authentication mechanism;
3. the worker protocol, task types, model/runtime requirements, and result/settlement reporting;
4. CPU/GPU resource sharing eligibility and supported Linux architectures;
5. use of any test account, sandbox, or test environment and the applicable terms.

Official agreement: [EarnApp User Agreement](https://earnapp.com/user-agreement).

Until that authorization and a documented interface are available, the project must remain an independent compute-worker implementation. This is a real external dependency, not a missing URL, CLI flag, or local credential.

## Verification criteria after authorization

An EarnApp integration will not be considered complete until all of the following are demonstrated using the authorized interface:

- account/device linking completes using the documented flow;
- the device appears in the intended EarnApp account dashboard;
- the service reports the same assigned device identity after restart;
- CPU and GPU eligibility/capabilities are negotiated exactly as documented;
- a real provider-issued test task is received and completed;
- provider-side task acceptance is confirmed;
- CPU/GPU earning records appear in the correct dashboard category;
- stop/opt-out, token revocation, retry, and device unlinking behave as documented;
- no secrets, session cookies, or one-time registration URLs are written to logs.

A local mock-controller test proves only the independent Edge Compute Protocol; it is not evidence of EarnApp linking, task acceptance, or earnings.
