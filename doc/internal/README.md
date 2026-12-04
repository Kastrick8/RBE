# RBE Internal & Architecture Documentation

![Scope](https://img.shields.io/badge/Scope-Internal%20%2F%20Crates-purple?style=flat-square) ![Docs](https://img.shields.io/badge/Public%20Docs-kastrick--docs.vercel.app%2Frbe-blue?style=flat-square)

Internal crate maps, process boundaries, IPC/security contracts, build-system specs, and language design proposals. For user-facing syntax, server configuration, CLI usage, and error codes, see the [Public Documentation](../README.md).

## Crate Map & Reconstruction

- [`commit-details.md`](commit-details.md) — Per-commit engineering ledger (updated on every commit with exact IDs, files, and verification).
- [`health-audit.md`](health-audit.md) — Repository & architecture health audit ledger (`H-01`–`H-10`, `A-01`–`A-07`).
- [`crates.md`](crates.md) — Fact-checked inventory of all 58 Cargo packages across 6 workspaces with direct source links.
- [`crate-naming-audit.md`](crate-naming-audit.md) — Applied crate naming & structural reconstruction ledger (`vault/`, `container/`, `service/`, `engine/`, `package/`, `lib/`).
- [`ipc-global.md`](ipc-global.md)
- [`pm-global.md`](pm-global.md) — Unified cross-platform process manager (`global/pm/`, `pm-global` / `process_manager_global`). — Zero-plaintext AES-256-GCM encrypted IPC crate (`global/ipc/`, `ipc-global`).
- [`lib-exe-plan.md`](lib-exe-plan.md) — Internal `lib.exe` (`engine-lib`) component-host plan and `build.py` selection model.

## Runtime, Container & Library Host Internals

- [`runtime-image.md`](runtime-image.md) — Runtime Image data contract, SHA-256 `imageId`, capability binding, and atomic activation.
- [`container-integrity.md`](container-integrity.md) — Container dependency integrity, release layout, signing keys, and crash supervision.
- [`library-system.md`](library-system.md) — Project package graph, lockfile activation, attestation, and hydration architecture.
- [`library-host.md`](library-host.md) — Library Host trust boundary and `container --library-worker-proxy` execution mode.
- [`library-host-web-build.md`](library-host-web-build.md) — Verified Library Host worker launch, sealed launch proofs, and managed Bun/npm builds.
- [`library-worker-capabilities.md`](library-worker-capabilities.md) — Capability boundaries for Library Host workers.
- [`library-worker-launch-preparation.md`](library-worker-launch-preparation.md) — Sealed worker launch preparation contract.
- [`oid-compiler-cache.md`](oid-compiler-cache.md) — OID address space, one-index layout, native Service assembly, and Vault-attested cache security.
- [`rbe-sys-runtimes.md`](rbe-sys-runtimes.md) — LES (`les/`) managed runtimes and `LES -> S` scripter contracts.
- [`rbe-auth-plan.md`](rbe-auth-plan.md) — Authentication and managed runtime planning notes.

## Security & Capability Boundaries

- [`source-security.md`](source-security.md) — Source integrity, Runtime ENV hardening, and sealed deployment.
- [`request-time-capabilities.md`](request-time-capabilities.md) — Bounded local ZIP operations, `workspace.run`, and remaining signer/CAS boundaries.
- [`sdk-capability-authority.md`](sdk-capability-authority.md) — SDK capability authority model.
- [`rel-archive-security.md`](rel-archive-security.md) — REL archive extraction and verification security.
- [`rel-script-security.md`](rel-script-security.md) — REL script execution security model.
- [`rel-host-capability-status.md`](rel-host-capability-status.md) — Current implementation status of REL host capabilities.

## Build & Release Internals

- [`linux-builds.md`](linux-builds.md) — Linux build prerequisites, Windows/MSVC cross-builds via `cargo-xwin`, and build-tool CI contract.
- [`binary-updates.md`](binary-updates.md) — First-run admin setup, binary-only tags, verified downloads, and standalone updates.

## Design Proposals & Workspace Specs

- [`rel-roadmap.md`](rel-roadmap.md) — Standalone REL feature roadmap and linked [`rel-design/`](rel-design/syntax.md) proposals (`async-runtime.md`, `builtins-security.md`, `sdk-versioning.md`, `small-backends.md`, `syntax.md`).
- Workspace specs: [`rel-workspace-api-version.md`](rel-workspace-api-version.md), [`rel-workspace-build-integration.md`](rel-workspace-build-integration.md), [`rel-workspace-examples.md`](rel-workspace-examples.md), [`rel-workspace-notes.md`](rel-workspace-notes.md), [`rel-workspace-paths.md`](rel-workspace-paths.md), [`rel-workspace-roadmap.md`](rel-workspace-roadmap.md), [`rel-workspace-script-archive.md`](rel-workspace-script-archive.md).
- Historical archive: [`../archive/`](../archive/rbe-branch-audit-2026-10-15.md) (branch audit and archived workspace resume notes).
