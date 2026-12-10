# Gokyo AI Architecture Baseline

## Status

Initial engineering baseline for Core Alpha. This document is not a claim that the described systems have been implemented.

## Product decisions

- Unified user experience backed by specialized internal modules and model adapters.
- Hybrid local/cloud execution.
- Offline capability wherever downloaded models, tools, and device resources permit.
- Privacy-aware data routing with clear user control.
- High autonomy for routine work; explicit approval for sensitive or consequential actions.
- Strict verification for important outputs.
- Apache-2.0 for original repository code, subject to separate review of third-party models, datasets, and assets.

## Core Alpha scope

1. Flutter shell and navigation.
2. Rust Core library and stable request/response contracts.
3. One model adapter and one usable model runtime.
4. Text conversation with streaming and cancellation.
5. Local conversation persistence.
6. Basic project management.
7. Task lifecycle: create, run, pause, resume, cancel, and verify.
8. Error reporting and automated tests.
9. Initial offline mode and controlled cloud bridge.

## Initial component boundaries

- `apps/gokyo_flutter`: cross-platform user interface.
- `crates/gokyo-core`: shared contracts and orchestration foundation.
- `services/`: cloud services, added only when justified.
- `models/`: model manifests, provenance, and license metadata.
- `studios/`: studio integrations, introduced after Core Alpha stabilizes.

## Engineering rules

- Keep the first release a modular monolith where practical.
- Do not add microservices without a demonstrated scaling or isolation need.
- No generated code executes outside a constrained sandbox.
- Agents cannot grant themselves additional permissions.
- Store secrets outside source control.
- Pin dependencies and review licenses before adoption.
- A feature is complete only after implementation, tests, and documented verification.


## Implemented Core foundation

The following items are present in the repository:

- Request identifiers with basic shape validation and request validation that rejects blank input.
- A synchronous `ModelAdapter` contract for future local and cloud backends.
- A `ConversationEngine` that validates input, delegates generation, and verifies response identifiers and output.
- A callback-based streaming contract with text deltas, explicit completion, and cooperative cancellation.
- A thread-based `ConversationTask` that reports streaming updates through a channel and can be cancelled and joined.
- Unit tests for request validation, conversation orchestration, streaming lifecycle, and background task delivery.

These are execution and integration foundations, not a connected AI runtime. No production model backend or persistent conversation storage is implemented yet.

## Streaming and cancellation contract

- `ModelEvent::TextDelta` carries a request identifier and a text fragment.
- `ModelEvent::Completed` explicitly closes a response stream.
- `CancellationToken` provides a clonable cancellation signal for adapters.
- `ConversationEngine::process_stream` validates event identifiers, rejects duplicate completion or incomplete streams, assembles the final response, and forwards validated text fragments to a callback.
- The default adapter implementation wraps a complete response as one text fragment. A production adapter must override streaming to emit incremental fragments and check cancellation between generation steps.

The streaming interface is synchronous and callback-driven. `ConversationTask` supplies a standard-library worker-thread boundary and channel-based updates; it is not an async runtime. Cooperative cancellation cannot interrupt a model adapter while it is blocked unless that adapter checks the cancellation token.

## Background conversation tasks

The Core now provides `ConversationTask`, which runs a conversation on a standard-library worker thread and delivers `Delta` and `Finished` updates through a channel. Callers can receive updates in blocking or non-blocking mode, request cooperative cancellation, and join the worker to detect a panic.

This is a thread-based execution boundary, not Tokio or an async runtime. Cancellation is cooperative: a model adapter must check the shared token during generation. A blocking adapter that never checks cancellation cannot be forcibly interrupted safely.

## Local model catalog and lifecycle metadata

The Core includes a metadata-only `ModelManager` for registering local model specifications and tracking `Registered`, `Loaded`, and `Failed` states. The initial artifact format contract is GGUF. Metadata validation checks the model identifier, display name, file extension, declared size, context window, license reference, and optional SHA-256 syntax.

This catalog does not verify the actual file contents, calculate checksums, inspect licenses, reserve memory, or load/unload a model. Those actions must be performed by a trusted importer and a concrete inference runtime. A successful `mark_loaded` call records an external runtime result; it does not itself load a model.

## Model artifact verification

The Core provides `verify_artifact`, which opens a registered local artifact, requires a declared SHA-256 checksum, checks that the opened object is a regular file, compares its actual byte length with the declared size, and calculates SHA-256 incrementally in fixed-size chunks. Verification fails closed when the checksum is absent or does not match.

This verifies file integrity against the supplied checksum, not the authenticity of the publisher, the truth of a license declaration, or the safety of model architecture and metadata. Trusted provenance, license review, and runtime-level parser/resource protections remain separate requirements. The verifier does not download files or load model weights.

## Proposed next steps

1. Pass a real-model prompt/response smoke test and load/generate/unload/reload lifecycle suite for the experimental CPU llama.cpp adapter; keep native dependencies out of `gokyo-core`.
2. Extend the in-memory model registry into durable storage with schema migrations, review audit history, and transactional state changes.
3. Implement a user-authorized model import workflow with independently reviewed provenance, license policy, byte-size and checksum verification, and safe cleanup.
4. Enforce realistic resource accounting for model weights, context/KV cache, and runtime overhead; the current artifact-size check is only a lower-bound guard.
5. Connect the Flutter shell to Core through a narrow platform bridge and add end-to-end tests using a legally redistributable model fixture.


## Local inference runtime contract

The Core defines a platform-independent LocalModelRuntime interface for backend identity, device capabilities, resource-bounded model loading, unloading, and incremental generation with cooperative cancellation. Loading receives a VerifiedArtifact that owns the same open file handle used during checksum verification, avoiding a simple path-reopen substitution race.

This is an interface contract, not a connected inference engine. The repository now contains a separate `crates/gokyo-runtime-llama` implementation with `llama-cpp-2 = 0.1.161` behind an optional, default-disabled feature. It includes verified-handle staging, CPU-only GGUF loading, bounded raw-text token generation, streaming UTF-8 text deltas, and cooperative cancellation. The backend status is explicitly `GenerationImplementedUnverified`: a real-model prompt/response smoke test and full lifecycle acceptance have not yet passed. GPU support, chat templates, configurable sampling, and a production memory-accounting strategy are not included.

The candidate binding's documented model loader accepts a filesystem path rather than Gokyo's verified open file handle. The adapter must not reopen the original artifact path. The current design gate is to copy from the verified handle into a private, exclusively-created staging artifact, verify the staged bytes again, protect the staging path for the native model lifetime, and clean it up after unload. The staging primitive is implemented and has automated tests, but its security acceptance remains incomplete: platform-specific ACL enforcement, crash recovery, hostile writable-root races, and native loader lifetime tests remain open.



### Verified model artifact staging

The isolated `gokyo-runtime-llama` crate now contains an initial staging
primitive. It consumes the verified file handle from Core, copies the artifact
into an exclusively-created child directory below an application-owned staging
root, recalculates byte count and SHA-256, and owns cleanup through an RAII
guard. The staging root must be private and trusted; platform-specific ACL
enforcement, crash recovery, concurrency hardening, and native backend lifetime
integration remain open acceptance work. This staging path is used by the experimental CPU inference adapter. It does not by itself establish that a real model can generate valid responses.


## Model registry

The trust, provenance, license, acquisition, and per-device lifecycle contract is documented in [docs/model-registry.md](model-registry.md). Core now has an in-memory registry foundation; persistent catalog storage, audit history, network APIs, download management, and user-facing model management are not yet implemented.


## Model Registry implementation status

The Core exposes an in-memory model release registry with basic metadata validation, immutable `(model_id, release_version)` keys, explicit review states, and evidence gates before approval. ADR 0004 selects SQLite for local persistence, and the first SQL schema migration is committed; the Rust persistence adapter and migration runner are not implemented yet. Publisher-signature authentication, artifact acquisition, and a network API also remain unimplemented. See [docs/model-registry.md](model-registry.md) for the policy and remaining acceptance work.
