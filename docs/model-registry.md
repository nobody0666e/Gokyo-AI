# Gokyo Model Registry

- Status: In-memory Core registry foundation and a SQLite persistence adapter are implemented. The adapter persists immutable release metadata, ordered provenance evidence, review state, and audit events with transactional state changes and reopen tests. Registry service/API, download/import workflow, publisher-signature verification, and user interface are not implemented.
- Scope: Core Alpha local-model discovery, trust evaluation, and lifecycle metadata.
- Initial artifact target: GGUF.
- Security posture: fail closed for integrity failures; never treat a checksum as proof of publisher identity or license rights.

## Purpose

The Model Registry is the authoritative catalog of models that Gokyo knows about. It separates discovery, trust review, artifact acquisition, local verification, and runtime availability. A model may be visible in the catalog without being approved for download or execution.

The registry is metadata and policy infrastructure. It is not itself a model host, downloader, antivirus engine, or guarantee that a model is safe.

## Review audit behavior

Successful review-state transitions now append an in-memory audit event containing the model ID, immutable release version, previous state, next state, and actor category. Internal transitions are marked as `System`; caller-attributed transitions can use `set_review_state_by` with a reviewer ID.

The reviewer ID is caller-supplied metadata only. It is not authenticated by the Core library. Any network or UI service exposing reviewer-attributed transitions must authenticate and authorize the caller before passing the ID. Failed transitions and invalid reviewer IDs do not append audit events.

The Core in-memory audit history is lost when the process exits. The SQLite adapter persists audit events and installs UPDATE/DELETE rejection triggers; these provide database-level append-only behavior, not cryptographic tamper evidence. Authenticated reviewer identities are not implemented.

## Current Core implementation

The Rust Core currently provides an in-memory catalog foundation:

- Immutable release keys based on `(model_id, release_version)`; duplicate keys are rejected.
- Basic required-field, identifier, GGUF filename, size, SHA-256, and HTTPS URI shape validation.
- Explicit review-state transitions.
- Approval is blocked unless license metadata, provenance evidence, and a known redistribution status are present.
- Stable iteration and filtering by review state.

The HTTPS checks are intentionally basic syntax checks, not a complete URL parser or proof that a destination is trustworthy. Evidence links are references for human/policy review, not cryptographic publisher authentication.

The Core policy catalog remains in-memory, while the `gokyo-registry-store` crate persists release metadata, ordered provenance evidence, review states, and review audit events in SQLite. Schema version 1 is created transactionally, and each review-state update plus its audit event is committed atomically. The store has reopen/persistence tests and append-only audit triggers. Authenticated reviewer identity, tamper-evident audit storage, API server, download/import worker, publisher-signature verifier, and user-facing model manager are not implemented yet.

## Trust states

Every model record has one registry review state:

- `DISCOVERED`: metadata found; no trust conclusion.
- `METADATA_INCOMPLETE`: required fields are missing or contradictory.
- `UNDER_REVIEW`: source, license, or artifact details are being checked.
- `APPROVED`: provenance and license evidence reviewed for the stated use and artifact version.
- `RESTRICTED`: known limitations require an explicit policy decision or user warning.
- `REJECTED`: source, rights, integrity, or safety evidence is unacceptable.
- `WITHDRAWN`: previously listed artifact or release is no longer endorsed.

Trust state is distinct from local runtime state. An approved model can be absent from a device; a locally present file can remain untrusted.

## Required model record

Each immutable model release record should contain:

| Field | Meaning |
|---|---|
| `model_id` | Stable Gokyo identifier, namespaced by publisher or source |
| `display_name` | Human-readable model name |
| `publisher` | Organization or person responsible for the release |
| `source_uri` | Canonical publisher or repository page |
| `release_version` | Publisher's immutable release/version identifier |
| `artifact_uri` | Exact artifact location, when redistribution/download is permitted |
| `artifact_filename` | Expected local filename |
| `format` | Initially GGUF |
| `size_bytes` | Exact expected byte length |
| `sha256` | SHA-256 of the exact artifact bytes |
| `license_spdx` | SPDX identifier when one accurately applies |
| `license_uri` | Exact license text or publisher license page |
| `license_notes` | Use restrictions, attribution, acceptable-use terms, and unresolved interpretation |
| `redistribution_status` | `ALLOWED`, `PROHIBITED`, or `UNKNOWN` |
| `intended_use` | Inference, evaluation, fine-tuning, or other permitted use |
| `architecture` | Model architecture/family if reliably documented |
| `parameter_count` | Optional publisher-documented parameter count |
| `quantization` | Quantization metadata when applicable |
| `context_window` | Supported context claim and its evidence |
| `tokenizer` | Tokenizer identity/version where available |
| `runtime_requirements` | CPU, RAM, accelerator, and runtime compatibility claims |
| `provenance_evidence` | Evidence links and review notes |
| `review_state` | One of the trust states above |
| `reviewed_at` | Timestamp of last review |
| `reviewer` | Automated policy version or authorized reviewer identity |
| `record_version` | Gokyo schema version |

Fields such as parameter count, context window, architecture, and hardware requirements must be marked unknown when they cannot be substantiated. Do not infer them from a filename.

## Artifact acquisition and verification

1. Discover metadata from a publisher-controlled source or a clearly identified distributor.
2. Preserve the exact source URI, release identifier, retrieval time, and evidence.
3. Review model license, tokenizer license, dataset obligations where known, and redistribution rights separately.
4. Reject ambiguous or prohibited redistribution for bundled/preloaded downloads. A user-provided local artifact may be handled under a separate user-directed import policy, but must not be silently redistributed.
5. Download only from an approved source over authenticated TLS. Do not execute installers, scripts, or model-provided code as part of acquisition.
6. Verify exact byte length and SHA-256 against independently recorded release metadata.
7. Store the verified artifact in a controlled local model store and retain the verification report.
8. Pass the verified file handle to the runtime boundary. If a native API requires a path, stage only from that verified handle and verify the staged bytes again.
9. Record runtime compatibility separately from trust approval.

A checksum obtained from the same untrusted page as the file is useful for detecting accidental corruption, but does not independently establish publisher authenticity. Prefer signed releases or checksums distributed through a separately authenticated publisher channel. Record what was actually verified; never label a hash-only check as publisher verification.


## Implemented approved-release verification path

The SQLite adapter exposes `open_verified_release(model_id, release_version, artifact_path, context_window)`, which returns the registry-derived `ModelSpec` together with the verified handle. A convenience method, `open_verified_release_artifact`, returns only the handle. These are library operations, not HTTP endpoints or a complete import/download workflow.

Before opening the local artifact, the method loads the immutable release record and fails closed unless its review state is `APPROVED`. It also requires the supplied path's filename to match the registry's expected artifact filename. It then builds the GGUF `ModelSpec` from the stored release metadata and delegates to Core's verified-artifact opener.

The returned `VerifiedArtifact` contains the already-open file handle and the verification result. The Core verification checks the exact byte length and SHA-256 against the values stored in the registry record. The caller must pass this handle onward to the runtime/staging boundary; it must not reopen the original path after verification. The llama runtime staging primitive is designed to copy from this handle and re-check the copied bytes.

This gate establishes that the local bytes match the digest and size recorded in the approved registry entry. It does **not** independently prove publisher identity, signature authenticity, license rights, or that the model contents are safe. Approval remains a recorded review decision, and reviewer authentication/authorization still belongs to a future service boundary. The `gokyo-model-service` crate now implements the application-level path: it obtains the approved release, passes the registry-derived spec and verified handle to the `LocalModelRuntime` boundary, and exposes load/unload operations. Its optional `native-llama` feature provides `ModelLoadService::with_native_llama`, which wires `NativeLlamaEngine` through `RuntimeActor`. The CI workflow now compiles, lints, and tests this feature path. A real licensed GGUF smoke test on supported hardware is still required before claiming production-ready inference.


## Local device state

Local state is per device and separate from the global trust record:

- `NOT_PRESENT`
- `DOWNLOADING`
- `VERIFYING`
- `AVAILABLE`
- `LOAD_PENDING`
- `LOADED`
- `UNLOADING`
- `FAILED`
- `QUARANTINED`
- `REMOVED`

A model can enter `AVAILABLE` only after required local integrity checks pass. A model can enter `LOADED` only after the selected runtime confirms successful loading. A registry trust decision never substitutes for runtime checks.

## Policy gates

- No automatic execution of model-supplied code, plugins, or scripts.
- No silent model downloads or uploads.
- Show source, publisher, license, size, and trust status before user-approved acquisition.
- Unknown license means no Gokyo redistribution or bundling until reviewed.
- License approval is scoped to a specific artifact release and intended use.
- Re-review when artifact bytes, publisher, license, source, or material metadata changes.
- Preserve audit records for trust-state transitions and artifact verification.
- Respect user storage limits and explicit deletion controls.
- Do not upload local model files or prompts to cloud services without a clear, separate permission.

## Initial API shape (proposed)

- `GET /v1/models`: search/list catalog records, filtered by format, trust state, and compatibility.
- `GET /v1/models/{model_id}/releases/{release_version}`: immutable release metadata.
- `POST /v1/models/imports`: create a user-authorized local import job.
- `GET /v1/models/imports/{import_id}`: inspect acquisition/verification progress.
- `POST /v1/models/{model_id}/releases/{release_version}/verify`: verify a local artifact against an approved manifest.
- `GET /v1/device/models`: inspect per-device presence and runtime state.
- `POST /v1/device/models/{model_id}/load`: request a policy-checked load.
- `POST /v1/device/models/{model_id}/unload`: request unload.

These routes are proposed contracts, not implemented endpoints. Mutating operations require authenticated user context, authorization, idempotency, audit events, and bounded resource use.

## Initial acceptance tests

- Reject missing or malformed identifiers, release versions, hashes, and byte sizes.
- Reject a manifest whose artifact checksum or size does not match the local file.
- Keep publisher authenticity and license review separate from hash verification.
- Reject automatic redistribution when license status is unknown or prohibited.
- Ensure a changed artifact creates a new immutable release record or fails verification.
- Ensure untrusted model files cannot cause automatic code execution.
- Ensure local state transitions cannot mark a model loaded without runtime confirmation.
- Verify cancellation, partial-download cleanup, disk quotas, and concurrent import behavior.
- Verify that user-visible model details accurately distinguish discovered, reviewed, verified, and runtime-loaded states.

## Non-goals for the first increment

- A universal model marketplace with arbitrary third-party uploads.
- Automatic fine-tuning or model-weight modification.
- Claims that model-card metadata is independently verified merely because it is present.
- GPU compatibility claims without target-device tests.
- Silent telemetry or cloud synchronization of local model artifacts.


## Durable storage decision

ADR 0004 selects SQLite for the first local persistent registry, isolated behind the `gokyo-registry-store` adapter so database dependencies do not enter `gokyo-core` or the inference runtime.

The canonical adapter now provides schema versioning, transactional release registration, ordered provenance storage, review-state transitions, and atomic audit-event persistence. Reopen tests verify that release state and audit history survive closing and reopening the database. Database triggers reject UPDATE and DELETE operations on audit events. This is append-only protection inside the database, not cryptographic tamper evidence against an administrator who can replace or rewrite the database file.

The earlier `gokyo-registry-sqlite` schema-only crate duplicated the adapter boundary and used a separate schema representation. It has been removed from the workspace; `gokyo-registry-store` is the single canonical SQLite implementation. Authenticated reviewer identities, external service/API, migrations beyond schema version 1, and platform-specific private database location remain future work.
