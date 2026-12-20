# Edge Compute Protocol v1

This is the protocol implemented by the independent worker. It is intended for a controller operated by the project owner or a provider that explicitly authorizes integration.

It is not an EarnApp or Bright Data protocol specification.

## Authentication

Every request uses:

~~~http
Authorization: Bearer <EDGE_COMPUTE_TOKEN>
~~~

Use HTTPS. Plain HTTP is accepted only for loopback controller development.

## Registration

~~~http
POST /v1/worker/register
Content-Type: application/json
~~~

Request fields:

- device: device_id, OS, architecture, logical_cpu_count, available_memory_mb, total_memory_mb, load_average_1m, GPU inventory, and wgpu_backend_compiled.
- agent_version: worker version.
- supported_tasks: matmul_f32, and optionally onnx_infer_f32 when the worker is built with the ONNX Runtime feature.

Response:

~~~json
{
  "worker_id": "worker-123",
  "poll_interval_ms": 2500
}
~~~

## Heartbeat

~~~http
POST /v1/worker/heartbeat
Content-Type: application/json
~~~

The body contains worker_id, agent_version and a fresh device status snapshot.

## Polling

~~~http
GET /v1/worker/tasks/next?worker_id=worker-123
~~~

Return HTTP 204 when no work is available. Return HTTP 200 with a task envelope when a task is assigned:

For an ONNX inference task, the model must already be installed in the worker's verified local model cache:

~~~json
{
  "id": "task-124",
  "kind": "onnx_infer_f32",
  "payload": {
    "model_id": "tiny-model",
    "shape": [1, 4],
    "values": [0.1, 0.2, 0.3, 0.4]
  }
}
~~~

ONNX tasks are advertised only by builds compiled with --features onnx-runtime. Tensor input is restricted to F32, 1-8 dimensions, and at most 131072 values. Results are limited to 65536 F32 values. The worker does not download arbitrary model URLs.

~~~json
{
  "id": "task-123",
  "kind": "matmul_f32",
  "payload": {
    "n": 2,
    "a": [1, 2, 3, 4],
    "b": [5, 6, 7, 8],
    "backend": "auto"
  }
}
~~~

Matrix dimensions are limited to 128 for remote jobs. Both matrices must contain exactly n*n finite float values. backend can be auto, cpu or gpu.

## Result

~~~http
POST /v1/worker/tasks/task-123/result
Content-Type: application/json
~~~

Success response body from worker:

~~~json
{
  "worker_id": "worker-123",
  "task_id": "task-123",
  "status": "completed",
  "backend": "cpu",
  "elapsed_ms": 1,
  "output": {
    "n": 2,
    "values": [19, 22, 43, 50]
  },
  "error": null
}
~~~

Unsupported or invalid task types are reported as rejected. A controller must treat task IDs idempotently and must not issue duplicate settlement for a retried result submission.

## Worker-side handoff telemetry

The worker emits structured `info` events for each protocol stage:

- `register`: request/response bytes and elapsed time.
- `heartbeat`: request bytes, declared response bytes and elapsed time.
- `task_poll`: status, task ID/type when assigned, received payload bytes and elapsed time.
- `task execution finished`: task ID/type, outcome, backend, execution time and serialized result size.
- `result_submit`: task ID, outcome, HTTP status, request bytes, declared response bytes and elapsed time.
- `task result persisted to local outbox` and `task result acknowledged by controller`: durable queue lifecycle.

Logs deliberately exclude bearer tokens, cookies, full task payloads, input tensors and result tensors. A successful result-submission HTTP response followed by outbox acknowledgement proves delivery to this configured controller only; it does not prove acceptance by another provider or credit settlement.

## Security properties

- No remote shell or arbitrary command execution.
- No arbitrary model URL or executable download.
- Explicit task allowlist.
- Bounded matrix dimensions and finite-number validation.
- Bearer tokens are read from the process environment, never command-line arguments.
- HTTPS is mandatory except for loopback development.
- The controller is responsible for access control, task authorization, deduplication and result validation.

## CPU/GPU capability interpretation

`device.wgpu_backend_compiled` reports whether this binary was built with the optional `gpu-wgpu` feature. It does not, by itself, mean a usable GPU exists. Each enumerated adapter reports `device_type` and `non_cpu_adapter`. CPU-type adapters such as Mesa llvmpipe/lavapipe are inventory entries only and are excluded from GPU task execution. The worker prefers discrete, then integrated, then virtual/other non-CPU adapters. If no non-CPU adapter is available, an explicit `backend: "gpu"` task is rejected; `backend: "auto"` falls back to the bounded CPU implementation and reports `backend: "cpu"`.
