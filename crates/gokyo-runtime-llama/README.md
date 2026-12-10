# Gokyo llama runtime

This crate is the isolation boundary for a future llama.cpp implementation of
Gokyo Core's `LocalModelRuntime` contract.

## Current status

**Experimental CPU inference implementation; real-model acceptance is still pending.**

- The native dependency is optional and disabled by default.
- `cargo test --workspace` must not require the llama.cpp native toolchain.
- Enabling `--features llama-cpp` provides staged GGUF loading and a bounded
  raw-text token-generation path. The public availability API reports
  `GenerationImplementedUnverified`: a real-model prompt/response smoke test
  and lifecycle acceptance suite have not yet passed.
- No llama.cpp types or native dependencies are exposed by `gokyo-core`.

## Candidate

The first candidate is pinned to `llama-cpp-2 = 0.1.161`. Its documented
`LlamaModel::load_from_file` API accepts a filesystem path, while Gokyo Core
hands runtimes an already-verified open file handle. Passing the original path
to that API would reopen the file and weaken the verifier's same-handle
guarantee.

Before implementing model loading, the adapter must therefore introduce a
private, app-managed staging step:

1. Consume the verified file handle supplied by `VerifiedArtifact`.
2. Copy it into an exclusively-created file inside a private staging directory.
3. Calculate SHA-256 and byte count during the copy, then compare both with the
   verification metadata before publishing the staged path.
4. On Unix, create the staging directory with mode 0700 and the staged file
   with mode 0600. On Windows and other targets, establish equivalent
   application-private ACLs before using the path; this crate does not claim
   to configure those ACLs automatically.
5. Keep the staged artifact alive and protected for the full native model
   lifetime, then clean it up after unload.
6. Never silently reopen the original untrusted artifact path.

The staging implementation currently verifies byte count and SHA-256 while
copying from the verified handle, uses exclusive file creation, applies Unix
0700/0600 permissions, and cleans up on ordinary error returns and drop.
Automated coverage includes content mutation, symlink-root rejection,
non-directory/missing roots, concurrent staging, and drop cleanup. Crash
recovery, hostile writable-root races, Windows ACL configuration, and a
real-model native loader lifetime test remain open gates.

## Current generation boundary

The first generation path is deliberately raw-text rather than chat-template
aware. It uses one context per serialized generation, CPU-only model loading,
a fixed sampling seed, and a hard output cap of 256 tokens. It emits streaming
text deltas and a completion event on normal completion. This is an experimental
baseline, not a production chat implementation. Prompt roles, model-specific
chat templates, configurable sampling, user-controlled output limits, and
GPU execution are not implemented. A real, legally redistributable GGUF fixture
is still required to validate actual text generation.

## Build and compatibility gates

The repository workspace currently declares Rust 1.75. The candidate's
feature-enabled build has not yet been proven against that MSRV or against
Android/Windows toolchains. Do not raise the workspace MSRV or enable the
feature by default without a separate compatibility review.

The candidate uses generated native bindings and a C/C++ build. Its published
documentation states that Clang is required for bindgen, and the 0.1.161 model
loader accepts a filesystem path rather than an already-open Rust file handle.
The adapter must therefore use the verified-handle staging path above and keep
the staging guard alive for the model lifetime. Target support must be
demonstrated by actual builds, not inferred from upstream llama.cpp support.

## Required acceptance tests

- Clean CPU-only Linux build with the feature enabled.
- Android arm64 and Windows x64 feature-enabled builds.
- A tiny, legally redistributable GGUF fixture loads successfully.
- Bounded generation returns text through Gokyo streaming events.
- Event ordering, cooperative cancellation, unload, and error mapping pass.
- Context and memory limits are enforced, including failure cases.
- Staging integrity, path protection, cleanup, SBOM, and third-party notices
  are reviewed.

Until these gates pass, this crate is not a usable inference backend.
