# Gokyo AI

Gokyo AI is a unified, hybrid local/cloud AI platform. This repository begins with the Core Alpha foundation and will grow through tested, reviewable increments.

## Project status

**Planning and repository bootstrap.** The architecture is approved as a direction; features are not considered implemented until code, tests, and platform builds demonstrate them.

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

## Development principles

1. Ship a small, working Core Alpha before expanding into studios.
2. Keep architecture decisions in `docs/adr/`.
3. Pin dependencies and review licenses.
4. Require tests and security checks before merging.
5. Never claim a capability is complete without reproducible verification.

## License

Apache-2.0. See [LICENSE](LICENSE).
