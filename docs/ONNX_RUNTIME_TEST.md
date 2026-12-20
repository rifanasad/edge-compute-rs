# ONNX Runtime CPU smoke test

This test verifies the real dynamic ONNX Runtime path, not only the Rust compile check. It uses a checked-in 115-byte ONNX graph with one input, one Relu node, and one output.

## Requirements

- Linux x86_64 or AArch64.
- The worker built with `--features onnx-runtime`.
- A compatible ONNX Runtime shared library. The Rust binding targets the ONNX Runtime 1.21 C API baseline (`api-21`).
- Set `EDGE_COMPUTE_ONNXRUNTIME_LIBRARY` to the absolute path of the shared library.

## Run

From the repository root:

```sh
cargo build --locked --release --features onnx-runtime

export EDGE_COMPUTE_ONNXRUNTIME_LIBRARY=/absolute/path/to/libonnxruntime.so
export XDG_CACHE_HOME="$(mktemp -d)"

./target/release/edge-compute model add \
  --id relu-smoke \
  --file tests/fixtures/relu_1x2.onnx \
  --sha256 ce85ee901ebdf85c4df56d8d2272d83e14c45f3719d62a0d667c198b0bcc2a48

./target/release/edge-compute model infer \
  --id relu-smoke \
  --shape 1,2 \
  --values 1.0,-2.0
```

Expected inference output:

```json
{
  "shape": [1, 2],
  "values": [1.0, 0.0]
}
```

## Observed validation

The fixture was run against the system ONNX Runtime 1.21.0 library using an x86_64 release binary built with the `api-21` feature. Model SHA-256 verification succeeded and inference returned exactly `[1.0, 0.0]`.

That runtime also emitted duplicate operator-schema registration warnings during initialization, but the session executed the graph and returned the correct output. The warnings should be investigated for each runtime package; they are not suppressed by the worker.

A successful CPU smoke test proves only that this ONNX graph runs through the installed CPU runtime. It does not prove CUDA availability, GPU inference, GenAI model compatibility, model performance, or EarnApp provider integration.
