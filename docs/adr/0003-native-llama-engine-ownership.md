# ADR 0003: Native llama.cpp engine ownership and generation boundary

- Status: Accepted for the first CPU inference adapter
- Date: 2026-12-10
- Scope: `gokyo-runtime-llama`

## Context

The pinned binding is `llama-cpp-2 = 0.1.161`. Its model loader accepts a filesystem path rather than an already-open file handle. Gokyo must therefore keep the verified-handle staging boundary and must never reopen the original untrusted artifact path.

The binding's `LlamaContext<'model>` borrows its model, is `Send` but not `Sync`, and the binding explicitly warns that constructing multiple contexts from one model concurrently can be unsound. The native backend must outlive the model and every context derived from it.

## Decision

1. The existing single-owner `RuntimeActor` worker remains the only thread allowed to call the native engine.
2. The engine stages `VerifiedArtifact` from its already-verified file handle and passes only the staged path to `LlamaModel::load_from_file`.
3. The engine retains the `StagedArtifact` for the entire loaded-model lifetime.
4. The backend and model are owned by the worker engine. Contexts are created and used inside a scoped generation call, then dropped before that call returns. This avoids unsafe self-referential storage.
5. Context creation and generation are serialized for each model. No parallel context pool is permitted for a single model.
6. Unload explicitly releases model resources before releasing the staged artifact and backend. Worker shutdown follows the same order.
7. The first adapter reports CPU-only capability. GPU offload is not advertised until a separately tested backend build and device-selection path exist.
8. The first generation path uses the model vocabulary tokenizer, a bounded prompt batch, a sampler chain, token-to-piece conversion, and cooperative cancellation checks between decode steps.
9. Chat-template formatting and configurable generation parameters are deferred until the request contract carries explicit conversation roles and generation options. The initial raw-text path must be documented as such.
10. A successful native compile is not proof of inference correctness. Acceptance requires a legally redistributable GGUF fixture with verified provenance and license, a real prompt/response smoke test, cancellation tests, unload/reload tests, and resource-lifetime tests.

## Resource ordering

The intended worker-owned lifetime is:

`LlamaBackend -> LlamaModel -> scoped LlamaContext -> generation-local sampler/batch`

The context and generation-local objects are dropped at the end of generation. On unload, drop the model first, then the staged artifact. Drop the backend only after the model is gone. The implementation must enforce this explicitly rather than relying on incidental field order.

## Consequences

- The first implementation favors correctness and predictable ownership over parallel throughput.
- One model processes one generation at a time.
- The model file remains present in the private staging directory until unload.
- The first CPU adapter does not claim GPU support, full chat-template compatibility, or strict enforcement of a device-memory budget.
- Native API changes are isolated to this crate and covered by the feature-enabled CI job.

## Validation references

- `LlamaModel::load_from_file` accepts a path: https://docs.rs/llama-cpp-2/0.1.161/llama_cpp_2/model/struct.LlamaModel.html
- `LlamaContext` ownership and thread traits: https://docs.rs/llama-cpp-2/0.1.161/llama_cpp_2/context/struct.LlamaContext.html
- `LlamaBatch` and `decode`: https://docs.rs/llama-cpp-2/0.1.161/llama_cpp_2/llama_batch/struct.LlamaBatch.html
- Vocabulary tokenization and token-to-piece conversion: https://docs.rs/llama-cpp-2/0.1.161/llama_cpp_2/vocab/struct.LlamaVocab.html
- Sampler API: https://docs.rs/llama-cpp-2/0.1.161/llama_cpp_2/sampling/struct.LlamaSampler.html
