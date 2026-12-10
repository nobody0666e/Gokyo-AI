# Gokyo AI

Gokyo AI is a unified, hybrid local/cloud AI platform. This repository begins with the Core Alpha foundation and will grow through tested, reviewable increments.

## Project status

**Early implementation / experimental Core Alpha.** The Rust Core foundation, Flutter shell, feature-gated llama.cpp CPU adapter, verified artifact staging, and bounded raw-text generation path are present. Real-model inference acceptance, full platform builds, authenticated review workflows, and production security review remain outstanding. Features are not considered complete until code, tests, and platform builds demonstrate them.

## Initial architecture

- **Core:** Rust workspace for shared contracts and orchestration.
- **UI:** Flutter application with native platform integrations where required.
- **Execution:** local-first capabilities with controlled cloud services.
- **Data:** SQLite on-device; PostgreSQL for cloud persistence when introduced.
- **Security:** least privilege, explicit permissions for sensitive actions, and sandboxing for generated code.

## Repository layout

```text
apps/                 Flutter applications
crates/               Rust workspace crates
services/             Cloud services (introduced when needed)
models/               Model manifests and integration metadata
studios/              Internal studio modules
docs/                 Architecture and engineering decisions
tests/                Cross-component test plans
scripts/              Development and CI helpers
```

## Current implementation notes

- The llama.cpp adapter is experimental and CPU-only. It reports `GenerationImplementedUnverified` until a real, legally redistributable GGUF model passes prompt/response and lifecycle tests.
- Core includes an in-memory model release policy registry. The separate `gokyo-registry-store` crate persists release metadata, provenance evidence, review states, and audit events in SQLite. Authenticated reviewer identity, tamper-evident audit storage, acquisition, and network APIs remain unimplemented; see [docs/model-registry.md](docs/model-registry.md).
- See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) for implemented boundaries and remaining acceptance work.

## Development principles

1. Ship a small, working Core Alpha before expanding into studios.
2. Keep architecture decisions in `docs/adr/`.
3. Pin dependencies and review licenses.
4. Require tests and security checks before merging.
5. Never claim a capability is complete without reproducible verification.

## License

Apache-2.0. See [LICENSE](LICENSE).
