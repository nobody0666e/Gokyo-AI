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

- Request identifiers with basic shape validation.
- Request validation that rejects blank input.
- A synchronous `ModelAdapter` contract for future local and cloud backends.
- A `ConversationEngine` that validates input, delegates to an adapter, and rejects mismatched response identifiers or blank model output.
- Unit tests for the request validation and conversation orchestration contracts.

These are foundational contracts, not a connected AI runtime. No production model backend, streaming, cancellation, or persistent conversation storage is implemented yet.


## Streaming and cancellation contract

The Core now defines a backward-compatible model streaming interface:

- `ModelEvent::TextDelta` carries a validated request identifier and a text fragment.
- `ModelEvent::Completed` explicitly closes a response stream.
- `CancellationToken` provides a clonable cancellation signal for adapters.
- `ConversationEngine::process_stream` validates event identifiers, rejects duplicate completion or incomplete streams, assembles the final response, and forwards validated text fragments to a callback.

The current interface is synchronous and callback-driven; it does not yet provide an async runtime, task scheduling, or guaranteed interruption of a blocking model call. The default adapter implementation wraps a complete response as one text fragment. A production local/cloud adapter must override streaming to emit incremental fragments and check cancellation between generation steps.

## Proposed next steps

1. Implement and test a production model adapter with true incremental generation and cooperative cancellation.
2. Define an asynchronous model execution boundary with cancellation and streaming semantics.
3. Add a real local model adapter behind the existing contract.
4. Add conversation persistence and migration tests.
5. Connect the Flutter shell to the Core through a narrow platform bridge.
