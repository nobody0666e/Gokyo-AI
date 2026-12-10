# Gokyo Model Registry

- Status: In-memory Core registry foundation is implemented. ADR 0004 and the first SQLite schema migration are committed, but the Rust persistence adapter and migration runner are not implemented. Registry service/API, download/import workflow, publisher-signature verification, and user interface are also not implemented.
- Scope: Core Alpha local-model discovery, trust evaluation, and lifecycle metadata.
- Initial artifact target: GGUF.
- Security posture: fail closed for integrity failures; never treat a checksum as proof of publisher identity or license rights.

## Purpose

The Model Registry is the authoritative catalog of models that Gokyo knows about. It separates discovery, trust review, artifact acquisition, local verification, and runtime availability. A model may be visible in the catalog without being approved for download or execution.

The registry is metadata and policy infrastructure. It is not itself a model host, downloader, antivirus engine, or guarantee that a model is safe.

## Review audit behavior

Successful review-state transitions now append an in-memory audit event containing the model ID, immutable release version, previous state, next state, and actor category. Internal transitions are marked as `System`; caller-attributed transitions can use `set_review_state_by` with a reviewer ID.

The reviewer ID is caller-supplied metadata only. It is not authenticated by the Core library. Any network or UI service exposing reviewer-attributed transitions must authenticate and authorize the caller before passing the ID. Failed transitions and invalid reviewer IDs do not append audit events.

The current in-memory audit history is lost when the process exits. The initial SQLite schema now defines an append-only audit table with UPDATE/DELETE rejection triggers, but no persistence adapter writes to it yet. Authenticated reviewer identities are not implemented.

## Current Core implementation

The Rust Core currently provides an in-memory catalog foundation:

- Immutable release keys based on `(model_id, release_version)`; duplicate keys are rejected.
- Basic required-field, identifier, GGUF filename, size, SHA-256, and HTTPS URI shape validation.
- Explicit review-state transitions.
- Approval is blocked unless license metadata, provenance evidence, and a known redistribution status are present.
- Stable iteration and filtering by review state.

The HTTPS checks are intentionally basic syntax checks, not a complete URL parser or proof that a destination is trustworthy. Evidence links are references for human/policy review, not cryptographic publisher authentication.

The Core policy catalog remains in-memory, while the `gokyo-registry-store` crate now persists release metadata, ordered provenance evidence, review states, and review audit events in SQLite. Schema version 1 is created transactionally, and each review-state update plus its audit event is committed atomically. The SQLite store has reopen/persistence tests. Authenticated reviewer identity, tamper-evident audit storage, API server, download/import worker, publisher-signature verifier, and user-facing model manager are not implemented yet.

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

ADR 0004 selects SQLite for the first local persistent registry, isolated behind a dedicated adapter crate so database dependencies do not enter `gokyo-core` or the inference runtime. The initial schema is committed at [`crates/gokyo-registry-sqlite/migrations/0001_initial.sql`](../crates/gokyo-registry-sqlite/migrations/0001_initial.sql).

The migration defines immutable release keys, ordered provenance evidence, review-state values, and an append-only audit table with UPDATE/DELETE rejection triggers. It also records the schema version. The SQL migration was syntax-checked against SQLite, including a basic foreign-key and audit-trigger check.

This is schema groundwork only. The migration runner, Rust adapter, transactional application methods, reopen/recovery tests, and platform-specific private database location are not implemented yet. The database audit table is append-only through its triggers, not cryptographically tamper-proof against an administrator who can replace the database file.
