# ADR 0002: llama.cpp runtime ownership and execution lifecycle

- Status: Proposed for implementation
- Date: 2026-12-10
- Scope: `gokyo-runtime-llama`

## Context

The core runtime contract is synchronous and platform-independent, while the
native llama.cpp API has process-global backend initialization and model-bound
contexts. A context borrows its model, is mutable during inference, and is
`Send` but not `Sync` in llama-cpp-2 0.1.161. The backend initialization
guard is process-global. The native model loader accepts a filesystem path,
whereas Gokyo's trust boundary supplies a previously verified open file
handle.

Storing a context beside the model it borrows in an ordinary Rust struct
would create a self-referential ownership problem. Reopening the original
artifact path would also invalidate the verified-handle boundary.

## Decision

Use a dedicated runtime worker thread as the sole owner of llama.cpp resources.

The public runtime handle remains a lightweight, thread-safe command
dispatcher. It sends typed commands to the worker and receives typed results
and generation events over channels. The worker creates and owns the backend,
loads models, creates contexts for generation, and drops native resources.

### Ownership and lifetime rules

1. Initialize the llama backend once inside the worker. Do not initialize a
   second backend concurrently in the same process.
2. On load, consume the supplied `VerifiedArtifact` and stage bytes from that
   exact open handle. Never reopen `ModelSpec::artifact_path`.
3. Keep the `StagedArtifact` alive for the entire native model lifetime.
4. Keep each loaded model in worker-owned state. Do not store a context that
   borrows a model in the same ordinary struct.
5. For each generation command, create a context from the worker-owned model,
   run inference while the borrow is local to that command, then explicitly
   drop the context before returning to the command loop.
6. On unload, explicitly drop the model before dropping its staged artifact.
7. On worker shutdown, unload every model and staged artifact before dropping
   the backend. The backend must outlive all native model/context resources.
8. Keep native objects on the worker unless the exact crate version's auto
   traits and thread-safety requirements have been verified by compilation
   and tests. Do not add unsafe Send/Sync implementations to bypass this rule.

## Command and state model

The initial actor protocol should support:

- `Load { spec, verified_artifact, options, reply }`
- `Generate { model_id, request, cancellation, event_sender, reply }`
- `Unload { model_id, reply }`
- `Shutdown { reply }`

The worker maintains an explicit model registry. Each entry owns both the
native model and its staged artifact. Duplicate IDs, unknown IDs, invalid
options, unsupported formats, and resource-budget violations must return
structured errors without corrupting registry state.

Generation is serialized per worker in the first implementation. This avoids
concurrent mutable access to a context and gives deterministic ownership.
The pinned llama-cpp-2 0.1.161 source also documents that constructing multiple
contexts from the same model in parallel is unsound because context creation
may mutate model state. Therefore, context creation and generation for a given
model must remain serialized; do not add a per-model context pool or parallel
context creation as an optimization. Parallel model execution can be considered
later only after the exact backend version explicitly supports it and memory
budgeting and concurrency behavior are measured.

## Cancellation and streaming

Cancellation is cooperative. The generation loop checks the shared
cancellation token between decode/sample iterations and stops before starting
another iteration when cancellation is requested. A command queued behind a
currently running generation cannot pre-empt native decode; cancellation
therefore must not depend on receiving a second actor command.

Emit text deltas as tokens are decoded and converted. Emit exactly one
terminal completion event on success. On cancellation or failure, return a
typed error and do not report successful completion. The adapter must define
how partial text is represented on cancellation and must preserve request IDs.

## Failure handling

- A failed load must drop any partially created model before its staged file.
- A failed context creation must leave the loaded model available for retry or
  explicit unload.
- A failed generation must drop its context before processing the next command.
- Worker panic or channel closure must become a backend-unavailable error at
  the public boundary; it must not be reported as a successful unload.
- Shutdown must be idempotent at the public handle and bounded by a documented
  timeout at the application boundary.

## Resource and security requirements

- Validate model format, file size, checksum, context window, and configured
  memory budget before native loading.
- Treat checksum verification as integrity against the declared digest, not
  proof of publisher identity or license validity.
- Keep the staging root private and apply platform-specific ACLs; Unix mode
  bits alone do not provide cross-platform protection.
- Do not claim GPU acceleration unless the compiled backend and runtime device
  both report support.
- Keep parser/native library failures isolated behind the runtime error type.
- Do not use unsafe code in the adapter until a separately reviewed,
  documented safety case demonstrates that it is unavoidable.

## Consequences

This design avoids self-referential Rust structs and keeps native mutable
state serialized behind one ownership boundary. It adds a worker thread and
message protocol, and the first version intentionally serializes generation.
The actor protocol, native API calls, cancellation checks, resource limits,
and shutdown behavior still require implementation and tests.

## Validation gates before declaring inference available

1. The optional llama.cpp feature builds in CI on the supported CPU target.
2. The exact pinned crate API compiles with the workspace's declared Rust
   toolchain policy; MSRV must be tested, not inferred from docs.rs.
3. Tests cover backend initialization uniqueness, model/context drop order,
   failed-load cleanup, unload cleanup, cancellation, stream completion,
   unknown model IDs, and worker shutdown.
4. A legally redistributable, checksummed GGUF fixture is selected and its
   provenance and license are documented before integration tests use it.
5. A real end-to-end inference test passes before backend availability is
   changed from `AdapterNotImplemented`.

## References

- llama-cpp-2 0.1.161 backend source:
  https://docs.rs/crate/llama-cpp-2/0.1.161/source/src/llama_backend.rs
- llama-cpp-2 0.1.161 context source:
  https://docs.rs/crate/llama-cpp-2/0.1.161/source/src/context.rs
- llama-cpp-2 0.1.161 model source:
  https://docs.rs/crate/llama-cpp-2/0.1.161/source/src/model.rs
