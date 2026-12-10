# Native llama.cpp adapter implementation plan

- Status: Native loader and bounded raw-text generation implemented; opt-in real-model acceptance harness added; real-model acceptance pending
- Date: 2026-12-10
- Crate: `gokyo-runtime-llama`
- Pinned dependency: `llama-cpp-2 = 0.1.161`

## Current verified repository boundary

The current repository already has:
- `RuntimeActor`, which serializes engine lifecycle and generation calls on one owner thread.
- `VerifiedArtifact`, which retains the file handle whose size and SHA-256 were checked.
- `StagedArtifact::from_verified`, which copies from that handle and rechecks size and SHA-256.
- A feature-gated llama.cpp dependency and a CI job that compiles the `llama-cpp` feature.

The feature-gated `NativeLlamaEngine` now initializes the backend, stages and loads one GGUF model, creates a bounded context, decodes a raw-text prompt, samples tokens, streams UTF-8 text deltas, checks cooperative cancellation, and emits completion on normal termination. The public status remains `GenerationImplementedUnverified` until a real GGUF smoke test and lifecycle acceptance suite pass.

## Pinned API findings

The following API details were checked against the 0.1.161 documentation/source:

1. Initialize the native backend with `LlamaBackend::init()`. The binding guards against a second simultaneous initialization, so backend ownership must be centralized in the actor.
2. Load the model with `LlamaModel::load_from_file(&backend, staged_path, &model_params)`. The loader accepts a path, not the verified `File`; only the private staged path may be passed to it.
3. Build a context with `LlamaModel::new_context(&backend, LlamaContextParams)`. Set a bounded context size with `with_n_ctx` and bounded decode batch sizes with `with_n_batch` / `with_n_ubatch`.
4. Decode with `LlamaContext::decode(&mut batch)`; populate batches with `LlamaBatch::new` and `add` or `add_sequence`.
5. Sampling is exposed through `LlamaSampler`; the selected token must be accepted/sampled in the correct sequence after the decode step.
6. The model vocabulary is exposed by `LlamaModel::vocab()`; vocabulary APIs provide tokenization, token-to-piece conversion, and end-of-generation checks. Their exact method signatures must be confirmed in the implementation diff before use.
7. `LlamaContext<'model>` borrows its model and is not `Sync`. The binding explicitly warns that concurrent context creation from one model may be unsound. Keep context creation and generation serialized on the actor worker.

## Implementation sequence

### A. Native engine ownership
- Add a feature-gated concrete engine module.
- Initialize one backend inside the worker-owned engine.
- Store each loaded model together with its `StagedArtifact`.
- Ensure unload drops the model before its staged file.
- Ensure shutdown drops all models and staged files before dropping the backend.
- Do not introduce unsafe code or self-referential model/context storage.

### B. Bounded generation
- [x] Tokenize raw request text without interpreting control-token spellings.
- [x] Reject empty prompts and prompts that exceed the configured context budget.
- [x] Use bounded prompt batches and one serialized generation context.
- [x] Sample tokens, incrementally decode UTF-8 pieces, and emit text deltas.
- [x] Stop on the model's end-of-generation token or a fixed 256-token output cap.
- [x] Check cooperative cancellation between decode/sample operations.
- [x] Emit completion only after normal successful termination.
- [ ] Validate request byte/token limits independently of context window.
- [ ] Add chat-template, role, and configurable generation contracts after CoreRequest is extended.
- [ ] Validate behavior using a real, legally redistributable GGUF fixture.

### C. Error and resource handling
- Map native load, context, batch, decode, sampling, and token conversion failures into stable `RuntimeError` variants/messages.
- Never report partial output as successful completion after an error or cancellation.
- Keep all native objects on the actor worker.
- Keep CPU-only capabilities until a separately tested GPU build and device-selection path exist.

### D. Acceptance gates
- [x] Feature-enabled compile.
- [x] Feature-enabled Clippy on CI.
- [ ] Feature-enabled unit and integration test suite on CI.
- [x] Unit tests for incremental UTF-8 decoding and invalid byte sequences.
- [ ] Unit tests for prompt bounds, cancellation, end-of-generation, and runtime error mapping.
- [ ] A small GGUF fixture whose source, redistribution terms, and checksum provenance are recorded and reviewed.
- [x] Add an ignored, opt-in real-model integration harness at `crates/gokyo-runtime-llama/tests/real_model_smoke.rs`.
- [ ] Run the harness with a real, independently verified GGUF artifact.
- [ ] Confirm a non-empty response and completion event from the real model.
- [ ] Confirm load -> generate -> unload -> reload -> unload.
- [ ] Confirm the staged artifact is removed after each unload.
- Only after these gates pass may backend availability change from `GenerationImplementedUnverified`.

## Explicit non-goals for the first adapter

- GPU acceleration.
- Parallel contexts or parallel generations for one model.
- Automatic chat-template formatting.
- Tool calling, structured output, or multimodal inference.
- A claim that checksum equality proves publisher authenticity or license compliance.

## Reference documentation

- Backend initialization: https://docs.rs/llama-cpp-2/0.1.161/llama_cpp_2/llama_backend/struct.LlamaBackend.html
- Model loading and context construction: https://docs.rs/llama-cpp-2/0.1.161/llama_cpp_2/model/struct.LlamaModel.html
- Context parameters: https://docs.rs/llama-cpp-2/0.1.161/llama_cpp_2/context/params/struct.LlamaContextParams.html
- Context decode and lifetime: https://docs.rs/llama-cpp-2/0.1.161/llama_cpp_2/context/struct.LlamaContext.html
- Batch construction: https://docs.rs/llama-cpp-2/0.1.161/llama_cpp_2/llama_batch/struct.LlamaBatch.html
- Sampler: https://docs.rs/llama-cpp-2/0.1.161/llama_cpp_2/sampling/struct.LlamaSampler.html
- Vocabulary: https://docs.rs/llama-cpp-2/0.1.161/llama_cpp_2/vocab/struct.LlamaVocab.html

## Opt-in real-model smoke harness

The ignored integration test uses the actual `RuntimeActor` and `NativeLlamaEngine`. It verifies the supplied file against an independently recorded byte size and SHA-256, loads it, requests a short response, checks the streaming completion event and non-empty output, unloads, confirms staging cleanup, then reloads and unloads again.

Required environment variables:

- `GOKYO_TEST_GGUF_PATH`: path to a local GGUF file.
- `GOKYO_TEST_GGUF_SIZE_BYTES`: exact byte count, not a rounded MB display value.
- `GOKYO_TEST_GGUF_SHA256`: independently recorded SHA-256 for that exact artifact.

Run explicitly with:

```sh
GOKYO_TEST_GGUF_PATH=/path/to/model.gguf \
GOKYO_TEST_GGUF_SIZE_BYTES=123456789 \
GOKYO_TEST_GGUF_SHA256=<verified-64-hex-digest> \
cargo test -p gokyo-runtime-llama --features llama-cpp --test real_model_smoke -- --ignored --nocapture
```

The test is ignored by default because the repository must not silently download or bundle model weights. A passing compile or an ignored test is not evidence of real-model inference.

### Candidate fixture for evaluation (not approved)

The Qwen organization hosts `Qwen2.5-0.5B-Instruct-GGUF`. Its model page declares Apache-2.0 and lists a Q4_K_M GGUF file at approximately 491 MB. The file page currently displays SHA-256 `74a4da8c9fdbcd15bd1f6d01d621410d31c6fc00986f5eb687824e7b93d7a9db`. Before using it as an acceptance fixture, pin the full immutable repository revision, independently record the exact byte count, re-check the license and provenance, and verify the downloaded bytes against the digest. It is only a candidate, not an approved or downloaded project dependency.

- Model repository: https://huggingface.co/Qwen/Qwen2.5-0.5B-Instruct-GGUF
- Q4_K_M artifact page: https://huggingface.co/Qwen/Qwen2.5-0.5B-Instruct-GGUF/blob/main/qwen2.5-0.5b-instruct-q4_k_m.gguf
- Repository license file: https://huggingface.co/Qwen/Qwen2.5-0.5B-Instruct-GGUF/blob/main/LICENSE
