# ADR 0004: Persistent Model Registry Storage

- Status: Accepted for Core Alpha
- Date: 2026-12-10
- Decision owners: Gokyo AI project

## Context

The Core model registry initially stores model release records and review events in process memory. That is useful for policy tests but loses all catalog and review history when the process exits. Model metadata and review transitions need durable local storage before a user-facing model manager is introduced.

## Decision

Introduce a separate Rust workspace crate, `gokyo-registry-store`, backed by SQLite through the pinned `rusqlite 0.31.0` dependency with the bundled SQLite library.

The store persists:
- immutable model release records keyed by model ID and release version;
- ordered provenance evidence links;
- current review state;
- review-state audit events, including system or caller-supplied reviewer attribution.

Schema creation is transactional and tracked with SQLite `user_version`. A review-state update and its corresponding audit event are written in one SQLite transaction. The store uses foreign-key constraints and an immediate transaction for state transitions.

The existing `gokyo-core` registry remains the in-memory policy/catalog foundation. The persistence crate is a separate adapter and does not introduce SQLite into the shared Core crate.

## Security and trust boundaries

- A reviewer ID is caller-supplied metadata, not authenticated identity. The future service/UI boundary must authenticate and authorize before calling reviewer-attributed methods.
- The audit table is append-only through this crate's public API, but SQLite file access can still modify it. Tamper-evident or signed audit records are not implemented.
- SQLite persistence does not prove publisher identity, license rights, or model safety.
- No model download, network access, or model execution is performed by this crate.
- Database file permissions, encryption at rest, backup/restore, and multi-process coordination need platform-specific review before production use.

## Consequences

Benefits:
- Model records and review history survive application restarts.
- Review-state changes and audit entries remain transactionally consistent.
- SQLite is isolated from the Core policy crate and can be replaced behind a storage boundary if needed.

Trade-offs and remaining work:
- This first version is synchronous and owns one SQLite connection.
- Schema version 1 is intentionally small; future schema changes require explicit migrations.
- The API is a local persistence primitive, not a complete registry service.
- CI must validate the declared Rust 1.75 MSRV, formatting, Clippy, tests, and the existing llama.cpp feature path.

## Acceptance tests

- Reopen a database and recover release metadata, evidence links, review state, and audit events.
- Reject invalid review transitions without writing audit events.
- Reject approval when the existing Core evidence gate fails.
- Keep duplicate release keys rejected by the SQLite primary key.
