# Gokyo llama runtime

This crate is the isolation boundary for a future llama.cpp implementation of
Gokyo Core's `LocalModelRuntime` contract.

## Current status

**Experimental scaffold only. Local inference is not implemented.**

- The native dependency is optional and disabled by default.
- `cargo test --workspace` must not require the llama.cpp native toolchain.
- Enabling `--features llama-cpp` does not currently provide model loading or
  text generation. The public availability API reports
  `AdapterNotImplemented` rather than pretending otherwise.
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
4. Ensure the staging directory and file permissions prevent untrusted writes;
   use platform-specific protections where required.
5. Keep the staged artifact alive and protected for the full native model
   lifetime, then clean it up after unload.
6. Never silently reopen the original untrusted artifact path.

The staging implementation must be tested for partial writes, interrupted
copies, path substitution, cleanup, and concurrent access before it is used.

## Build and compatibility gates

The repository workspace currently declares Rust 1.75. The candidate's
feature-enabled build has not yet been proven against that MSRV or against
Android/Windows toolchains. Do not raise the workspace MSRV or enable the
feature by default without a separate compatibility review.

The candidate uses generated native bindings and a C/C++ build. A working
feature-enabled build requires a suitable Clang/libclang and native build
environment. Target support must be demonstrated by actual builds, not inferred
from upstream llama.cpp support.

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
