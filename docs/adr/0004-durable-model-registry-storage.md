# ADR 0004: Durable local model registry storage

- Status: Accepted for Core Alpha implementation.
- Date: 2026-12-10.
- Decision owners: Gokyo AI project.

## Context

The current model registry is an in-memory catalog. Model release metadata and review transitions disappear when the process exits. Review events are also not durable, and the current core API does not authenticate reviewer identities.

The local model registry needs durable records, schema evolution, and atomic review transitions without coupling the inference runtime or the shared Core contracts to a database engine.

## Decision

1. Use SQLite as the first durable local registry store.
2. Keep database-specific code in a dedicated persistence adapter crate. Do not add SQLite dependencies to `gokyo-core` or the llama.cpp runtime.
3. Store immutable release metadata by the composite key `(model_id, release_version)`.
4. Store provenance evidence as ordered child rows, not as an opaque serialized blob.
5. Store every successful review transition in an append-only audit table. A state transition and its audit row must commit in the same SQLite transaction.
6. Enforce audit append-only behavior with database triggers that reject UPDATE and DELETE.
7. Version the schema with ordered SQL migrations. A migration must be transactional and safe to retry only when its version has not already been applied.
8. Use prepared statements for all values. Never build SQL by interpolating model metadata or reviewer input.
9. Keep reviewer authentication and authorization outside the persistence adapter. A caller-supplied reviewer ID is attribution metadata, not identity proof.
10. Keep local model artifacts outside the database. The registry stores metadata and verification references, not multi-gigabyte model bytes.

## Transaction and recovery rules

- Registering a release and its provenance rows is one transaction.
- Changing review state and appending the audit event is one transaction.
- A failed validation or transition writes neither the new state nor an audit row.
- On startup, enable foreign-key enforcement and verify the schema migration version before serving registry operations.
- Database corruption, unsupported schema versions, and failed migrations must fail closed. Do not silently recreate or discard the registry.
- Backups must use SQLite's supported backup mechanism or a coordinated checkpoint/copy procedure; copying a live database file without its WAL is not an accepted backup strategy.

## Security and privacy boundaries

- The database must live under an application-owned private data directory with platform-appropriate filesystem permissions.
- SQL constraints and triggers are defense in depth, not a substitute for application-level validation or authenticated authorization.
- Do not store prompts, secrets, or model weights in this registry.
- Encryption at rest is a platform/storage policy decision and must not be claimed until implemented and tested on each supported platform.
- The first implementation is a local single-device store. It is not a distributed multi-writer registry or cloud synchronization protocol.

## Consequences

Positive:
- Release metadata and review history survive restarts.
- SQLite transactions keep state and audit history consistent.
- Schema migrations provide a controlled path for future fields and indexes.
- The Core remains independent of database-specific APIs.

Trade-offs:
- A new persistence crate and migration tests are required.
- SQLite serializes writes; high-volume multi-writer cloud workloads would need a separate service architecture.
- The database audit log is append-only through this application's schema and triggers, but a privileged filesystem/database administrator can still replace the database. It is not cryptographically tamper-proof.

## Implementation gates

- Apply migrations on a fresh database and on an older supported schema.
- Verify duplicate release rejection and foreign-key enforcement.
- Verify register and review transitions are atomic.
- Verify failed transitions do not create audit rows.
- Verify audit UPDATE and DELETE are rejected.
- Verify close/reopen preserves records and audit history.
- Verify corruption and migration failures do not trigger destructive auto-reset.
- Run Core MSRV, formatting, Clippy, and full test suites.
