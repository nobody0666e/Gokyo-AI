# Flutter ↔ Gokyo Core Integration Design

Status: proposed implementation design (not implemented)

## 1. Current repository baseline

The current repository contains these working pieces:

- `gokyo-core` defines `CoreRequest`, `CoreResponse`, `ModelEvent`, cancellation, conversation validation, and a thread-based `ConversationTask`.
- `gokyo-runtime-llama` contains a serialized `RuntimeActor` and an optional CPU-only llama.cpp adapter.
- `gokyo-registry-store` persists model release metadata and review transitions.
- `gokyo-model-service` gates loading on an approved registry release, verifies the artifact, forwards it to the runtime, and exposes a streaming-generation method.
- Flutter currently contains only an application shell. Its model-runtime card explicitly says that the runtime is not connected.

This baseline does **not** establish end-to-end Flutter inference. The current conversation task accepts a `ModelAdapter`, while the model service exposes a separate `generate_stream` method. No adapter/session layer currently joins those contracts. There is also no Rust FFI crate or Flutter transport implementation.

## 2. Recommended boundary

Use a narrow native FFI boundary between Dart and Rust. Keep model orchestration, registry access, cancellation, and inference inside Rust. Flutter should handle presentation, user input, local settings, and rendering events.

Recommended dependency direction:

```text
Flutter widgets / state controller
        |
        v
Dart GokyoClient API
        |
        v
Long-lived Dart worker isolate
        |
        v
Versioned C ABI (small, explicit surface)
        |
        v
gokyo-ffi (new crate; owns FFI safety boundary)
        |
        v
GokyoSession / task coordinator (new application layer)
        |
        +--> gokyo-core conversation validation
        +--> gokyo-model-service
        |       +--> SQLite approved-release registry
        |       +--> RuntimeActor
        |               +--> NativeLlamaEngine
        |
        +--> bounded event queue / cancellation
```

The FFI crate should be the only crate allowed to contain unsafe pointer handling. Keep `gokyo-core`, `gokyo-model-service`, and the runtime contracts free of FFI concerns. Do not expose Rust `String`, `Vec`, trait objects, references, or Rust enums directly across the C ABI.

Flutter's current native interop guidance recommends an FFI package template for direct native calls. FFI calls are synchronous, so long-running model loading and token generation must not execute on Flutter's UI isolate. Use a long-lived worker isolate for the native calls and event polling. The main isolate should receive typed Dart messages and update UI state only.

References:
- Flutter FFI: https://docs.flutter.dev/interop/bind-native-code
- Flutter isolates: https://docs.flutter.dev/perf/isolates
- Flutter platform channels: https://docs.flutter.dev/platform-integration/platform-channels

## 3. Native API contract

Create a versioned C ABI with opaque engine/session handles. The first public API should remain deliberately small:

| Operation | Purpose | Expected behavior |
|---|---|---|
| `gokyo_abi_version` | Compatibility check | Return ABI major/minor |
| `gokyo_session_create` | Create one session | Validate configuration; return opaque handle |
| `gokyo_model_load` | Load a release | Accept model ID + release version, not an arbitrary untrusted file path |
| `gokyo_generation_start` | Start a request | Validate request ID and UTF-8 prompt; return task ID immediately |
| `gokyo_event_next` | Retrieve next event | Bounded wait; return event kind and UTF-8 payload into caller-owned buffer |
| `gokyo_generation_cancel` | Request cancellation | Idempotent cooperative cancellation |
| `gokyo_model_unload` | Release loaded model | Wait for generation to settle, then unload |
| `gokyo_session_destroy` | Shut down | Cancel outstanding work, join workers, release handles |

ABI rules:

1. Every exported function validates null pointers, lengths, and buffer capacities.
2. Never assume a Dart-provided byte sequence is valid UTF-8.
3. Never allow a Rust panic to unwind across the C ABI. Catch panics at each exported boundary and return a stable error code.
4. Never return borrowed pointers into temporary Rust allocations.
5. Prefer caller-owned output buffers with an explicit required-length result over ambiguous ownership of allocated C strings.
6. Include a protocol version and stable numeric error codes. Do not serialize Rust Debug strings as the public API.
7. Document thread-safety per function. A session handle must not be concurrently destroyed while another call is using it.

For the initial implementation, the model load API must resolve the model ID and release version through the persistent registry and configured model storage. Do not let Flutter supply publisher, checksum, licence, review state, or an arbitrary path as trusted metadata.

## 4. Streaming event protocol

Use a versioned event envelope. The event queue must be bounded and must have an explicit slow-consumer policy.

Suggested logical schema:

```json
{
  "protocol_version": 1,
  "task_id": "opaque-task-id",
  "request_id": "request-id",
  "sequence": 12,
  "type": "delta",
  "payload": "partial generated text",
  "error_code": null
}
```

Supported event types:

- `started`: task accepted and generation began.
- `delta`: a UTF-8 text fragment.
- `completed`: generation completed successfully.
- `cancelled`: cooperative cancellation completed.
- `failed`: stable error code and safe diagnostic message.

Contract invariants:

- Sequence numbers increase monotonically per task.
- Every event is associated with exactly one task and request.
- A task has exactly one terminal event: `completed`, `cancelled`, or `failed`.
- No `delta` is emitted after a terminal event.
- The UI must ignore events for a task that has been closed or replaced.
- Partial output is not treated as a successful final response until a terminal `completed` event arrives.
- The event queue has a configured maximum size. Coalesce adjacent text deltas where possible. If a consumer remains too slow, apply a documented backpressure/cancellation policy rather than allowing unbounded memory growth.

The current Rust standard `mpsc::channel` is unbounded; `sync_channel` is bounded but its send operation blocks when full. A production event queue therefore needs an intentional design that checks cancellation while waiting or coalesces output. Do not merely replace one channel with another without defining what happens when the UI stops reading.

Reference: https://doc.rust-lang.org/std/sync/mpsc/index.html

## 5. Rust session/task integration

Add a session coordinator between `gokyo-model-service` and the FFI layer.

Responsibilities:

- Own the model service and one selected loaded model for the first alpha slice.
- Validate `CoreRequest` before dispatch.
- Generate a unique task ID and retain a cancellation token per active task.
- Run blocking inference away from the FFI caller and Flutter UI isolate.
- Forward validated `ModelEvent` values into the bounded event queue.
- Enforce one active generation per loaded model until concurrency behavior has been proven safe.
- Reject model unload while generation is active, or cancel and join it through a clearly defined shutdown path.
- Ensure all worker threads are joined before session destruction.
- Convert internal errors into stable public error codes without leaking filesystem paths, secrets, or native stack details.

Do not force `ModelLoadService` into `ModelAdapter` by hiding important load errors. Either add a dedicated session adapter that preserves service errors at the application boundary, or introduce a conversation coordinator that accepts a validated model-service interface and returns a structured task result.

## 6. Flutter integration

Add a Dart package layer with:

- `GokyoNativeBindings`: generated or carefully maintained FFI declarations.
- `GokyoClient`: typed methods for create, load, start, event stream, cancel, unload, and dispose.
- `GokyoTaskEvent`: sealed/typed Dart event representation.
- `ConversationController`: UI-facing state machine.
- `ModelController`: model availability, load progress, loaded model, and unload state.

The UI state machine should be explicit:

```text
idle -> loading -> ready -> generating -> ready
                         \-> failed
generating -> cancelling -> ready
any state -> disposed
```

The main isolate must never synchronously wait for inference. A worker isolate owns the FFI handle and polls `gokyo_event_next` with a finite timeout. It forwards decoded events to the main isolate. On route disposal or app shutdown, send cancellation, wait for a terminal event with a timeout, unload if appropriate, then destroy the session.

For the first UI slice, implement only:
- model status and load/unload controls;
- a prompt field and send button;
- a streaming response area;
- stop-generation control;
- clear loading, cancellation, and failure states.

Do not build project studio navigation or unrelated creative tools into this integration milestone.

## 7. Security and model trust gates

The current registry approval gate is useful but should not be described as proof that a model publisher is authentic. The current SHA-256 comparison verifies bytes against the digest stored in the registry; it does not prove who published those bytes, whether the licence claim is correct, or whether the model is safe.

Before a release can be treated as production-trusted, add:

- authenticated reviewer identity and authorization at the service boundary;
- verified publisher identity or signed release metadata;
- provenance and licence evidence review;
- storage-root confinement and path traversal protections;
- model format/parser hardening and malformed-file tests;
- explicit user consent before downloading or enabling large model packages;
- audit events for approval, load, unload, and failure;
- safe error redaction.

The native llama.cpp binding documentation explicitly warns that its API is closely coupled to a fast-moving native library and that the wrapper cannot eliminate every misuse/undefined-behavior risk. Keep the native boundary small, pin the crate version, and test upgrades deliberately.

Reference: https://docs.rs/crate/llama-cpp-2/0.1.161

## 8. Resource limits and known inference limitations

The current native adapter is CPU-only, supports GGUF, uses a fixed generation cap of 256 tokens, and accepts raw text prompts. It does not yet apply model chat templates or expose user-configurable sampling settings. A real licensed GGUF smoke test has not yet been demonstrated.

The current memory-budget check only rejects when the model artifact file size exceeds the configured budget. It does not calculate or enforce total resident memory, tensor mapping, context/KV cache, batch, or allocator overhead. Do not label it a complete memory budget.

Before increasing concurrency or enabling GPU:
- estimate model and KV-cache memory from architecture metadata;
- include context window, batch size, threads, and device memory in resource planning;
- reject configurations that exceed a conservative budget;
- test cancellation during prompt ingestion and token generation;
- test unload/reload and repeated session creation;
- verify the native backend's process-level initialization and teardown behavior;
- add a real-model smoke test using a model with a verified licence and provenance.

The current llama.cpp binding uses a backend initialization singleton and documents a safety warning around creating multiple contexts from the same model in parallel. Keep the existing serialized actor ownership model; do not introduce parallel contexts for one model without revalidating the exact pinned API.

References:
- Backend initialization source: https://docs.rs/crate/llama-cpp-2/0.1.161/source/src/llama_backend.rs
- Context source: https://docs.rs/crate/llama-cpp-2/0.1.161/source/src/context.rs

## 9. Test plan

### Rust unit tests
- ABI input validation, null pointers, buffer-too-small behavior, and UTF-8 validation.
- Session lifecycle and double-destroy protection.
- Task IDs, event sequence monotonicity, and exactly-one-terminal-event invariant.
- Cancellation before start, during generation, and after completion.
- Slow-consumer/backpressure behavior.
- Model load approval gate and registry digest mismatch.
- Reject unload while generation is active.
- Ensure worker threads terminate on session destruction.

### Rust integration tests
- Fake runtime end-to-end through registry -> model service -> session -> FFI event polling.
- Native feature compile, Clippy, and tests.
- A separate opt-in real GGUF smoke test using a legally redistributable test model, never a placeholder byte fixture.
- Repeated load/generate/cancel/unload cycles.

### Flutter tests
- Dart event decoder and unknown protocol-version handling.
- Controller state transitions.
- Deltas append in sequence order.
- Stale task events are ignored.
- Cancel, failure, and disposal behavior.
- Widget tests for model state, prompt submission, streamed output, and stop button.

### CI matrix
- Keep the existing Rust MSRV, stable formatting, Clippy, workspace tests, and native llama feature checks.
- Add FFI crate checks and tests.
- Add Flutter analyze and widget tests.
- Add platform compile checks for Android, iOS, and Windows once native build scripts and SDK runners are configured.
- Keep real-model smoke tests opt-in or on a controlled runner with an explicitly licensed fixture and documented resource envelope.

## 10. Recommended implementation order

1. **Stabilize current CI** and retain the passing formatting, Clippy, workspace, and Flutter checks.
2. Add the Rust session/task coordinator with a bounded event queue and fake-runtime integration tests.
3. Add the narrow versioned C ABI crate and its safety tests.
4. Add the Dart FFI package and worker-isolate client.
5. Connect Flutter model status, prompt, streaming output, and cancellation UI.
6. Add a real, licensed GGUF smoke test and verify memory, cancellation, and unload/reload behavior.
7. Only then enable broader platform packaging or GPU work.

This document is an implementation proposal. None of the proposed FFI, session, Dart client, or Flutter inference UI should be considered implemented until corresponding source files and passing tests exist.
