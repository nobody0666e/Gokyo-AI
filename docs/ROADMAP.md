# Core Alpha Engineering Roadmap

This roadmap records the next verifiable engineering gates. It is intentionally
short: the project should ship working increments, not accumulate an endless
list of speculative phases.

## Current repository baseline

- Rust workspace with `gokyo-core`, `gokyo-registry-store`, and the isolated
  `gokyo-runtime-llama` adapter.
- Flutter application shell with a widget test.
- Core request validation, model adapter contracts, conversation orchestration,
  streaming lifecycle, cancellation, and background task foundations.
- SQLite model-release metadata, provenance, review-state persistence, and
  audit-event storage.
- Verified artifact staging and an optional CPU llama.cpp generation path.

These are repository contents, not a claim that every production acceptance
gate has passed.

## Priority 1: reproducible baseline

- [ ] Run formatting, workspace tests, and Clippy in CI on every pull request.
- [ ] Add a supported Flutter SDK check and run Flutter analyze/widget tests.
- [ ] Pin and document the supported Rust and Flutter toolchain versions.
- [ ] Keep optional native inference disabled in the default workspace test path.

## Priority 2: local inference acceptance

- [ ] Obtain a legally redistributable GGUF test fixture with recorded provenance.
- [ ] Run a real prompt/response smoke test on a supported CPU environment.
- [ ] Verify load, generate, unload, and reload lifecycle behavior.
- [ ] Test cancellation, output bounds, malformed artifacts, and failure cleanup.
- [ ] Keep the backend status explicitly unverified until all acceptance tests pass.

## Priority 3: persistence and model trust

- [ ] Add migration tests from every released SQLite schema version.
- [ ] Test transactional behavior and audit-event ordering under failures.
- [ ] Add authenticated reviewer identity at the service boundary.
- [ ] Define tamper-evident audit retention and backup/restore behavior.
- [ ] Review model licenses and redistribution terms per exact artifact.

## Priority 4: usable application vertical slice

- [ ] Connect Flutter to the Rust Core through a documented platform bridge.
- [ ] Implement a local conversation store and conversation history UI.
- [ ] Add model discovery/import with checksum verification and clear consent.
- [ ] Expose streaming, cancellation, and useful runtime error states in the UI.
- [ ] Add Android and Windows build/test jobs; add iOS validation on macOS runners.

## Release gate

A feature is complete only when implementation, automated tests, platform
compatibility, security review where applicable, and user-facing status
documentation agree. A green CI run does not replace real-model or device
acceptance testing.
