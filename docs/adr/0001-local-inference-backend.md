# ADR-0001: Local GGUF inference backend evaluation

- Status: Accepted for a bounded prototype evaluation; production adoption is not yet approved.
- Date: 2026-12-10
- Decision owners: Gokyo AI project

## Context

Gokyo Core exposes a platform-independent `LocalModelRuntime` contract and verifies model artifact size and SHA-256 before handing a `VerifiedArtifact` file handle to a backend. The project targets Android and Windows and requires offline-capable local inference. A backend must therefore support GGUF, incremental token generation, explicit resource limits, cancellation, and a maintainable native build across both targets.

## Candidate

Evaluate `llama-cpp-2` version `0.1.161` from crates.io as the first Rust adapter candidate, backed by upstream `ggml-org/llama.cpp`.

Reasons to evaluate it:

- It exposes Rust wrappers around llama.cpp model, context, GGUF, vocabulary, sampling, and backend-device APIs.
- The upstream project documents Android arm64 and Windows x64/arm64 builds, plus CPU and several optional accelerator backends.
- The low-level `llama-cpp-sys-2` package declares `MIT OR Apache-2.0`, compatible with the repository's Apache-2.0 direction when notices and bundled third-party licenses are preserved.

Evidence:
- https://docs.rs/llama-cpp-2/0.1.161/llama_cpp_2/
- https://docs.rs/crate/llama-cpp-2/0.1.161
- https://docs.rs/crate/llama-cpp-sys-2/0.1.161/source/Cargo.toml
- https://github.com/ggml-org/llama.cpp/blob/master/docs/build.md
- https://github.com/ggml-org/llama.cpp/releases

## Decision

Use `llama-cpp-2` as the first candidate for an isolated, feature-gated prototype adapter. Do not add it to `gokyo-core` and do not make it a default workspace dependency yet.

The eventual adapter belongs in a separate crate (proposed: `gokyo-runtime-llama`) that implements `LocalModelRuntime`. The Core must remain independent of llama.cpp types and native build details.

The first supported prototype target is CPU-only. GPU backends are separate build variants and must not be required for a working baseline. Android arm64 and Windows x64 are the first target validation pair; Windows arm64 and Android accelerator backends follow only after baseline builds pass.

## Constraints and risks

- The Rust binding tracks a fast-moving C++ API and explicitly warns that its API is close to upstream and not stable in an idiomatic-Rust sense.
- The crate documentation warns that the low-level API can be misused and may permit undefined behavior. Keep the binding isolated, review every unsafe boundary in its dependency chain, and do not expose raw backend types through Core.
- The sys crate uses bindgen and native C/C++ compilation, so CI/build images need Clang/libclang, CMake, a C/C++ toolchain, and target-specific Android NDK or Windows build tools.
- Upstream support for a target does not prove that the Rust crate builds for that target. A prototype is not accepted until real target builds and inference tests pass.
- Cancellation must be checked at generation boundaries. If the binding cannot interrupt an in-flight decode safely, document cancellation as cooperative and do not promise immediate interruption.
- Memory budgets and context limits must be enforced before allocation. A requested budget is not proof that the native backend obeyed it.
- Model license metadata is not proof of permission to use or redistribute the model. Model provenance and license review remain separate gates.
- The documented Rust wrapper model loader accepts a filesystem path, not Gokyo's verified open file handle. The adapter must stage from the verified handle into a private, exclusively-created artifact, re-check the staged bytes, protect the staging path for the model lifetime, and clean it up after unload. Reopening the original artifact path is not acceptable.
- The workspace currently declares Rust 1.75. Feature-enabled compatibility with this candidate has not been demonstrated; the optional feature must remain disabled by default until MSRV and native target builds are verified.
- Preserve upstream notices and review all bundled dependency licenses before shipping binaries.

## Acceptance gates

1. Build the isolated adapter with CPU-only settings on a clean Linux CI runner.
2. Build the adapter for Android arm64 using the Android NDK toolchain.
3. Build the adapter for Windows x64 with the supported native toolchain.
4. Load a tiny, legally redistributable GGUF fixture and produce deterministic test output within a bounded context.
5. Verify streaming event ordering, cancellation behavior, unload behavior, and error mapping.
6. Demonstrate memory/context limit enforcement and failure behavior under insufficient resources.
7. Generate and review an SBOM and third-party notices for shipped artifacts.

Until all required gates pass, the integration status remains experimental and no production local-inference capability is claimed.
