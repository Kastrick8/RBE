# RBE Documentation

![RBE Version](https://img.shields.io/badge/RBE-0.1.0-7c3aed?style=flat-square) ![Rust](https://img.shields.io/badge/Rust-2021-orange?style=flat-square&logo=rust) ![Docs](https://img.shields.io/badge/Docs-kastrick--docs.vercel.app%2Frbe-0ea5e9?style=flat-square)

Canonical user-facing documentation for **RBE (Rust Backend Engine)** and **REL (Runtime Engine Language)**. Also published at [kastrick-docs.vercel.app/rbe](https://kastrick-docs.vercel.app/rbe).

> **Honesty rule:** These docs describe what the engine actually implements today and explicitly label partial or planned features. For crate-level internals, IPC/security contracts, and roadmaps, see [`internal/`](internal/README.md).

## Core Runtime & Operations

- [`rbe.md`](rbe.md) — Architecture overview and why RBE is structured this way.
- [`runtime.md`](runtime.md) — Process boundaries, Runtime Image ownership, Service/Container/Vault supervision, CONTROL ER, and Control Room.
- [`hot-reload.md`](hot-reload.md) — Dev-mode sub-second hot reload (`ArcSwap` + `notify` debounce + incremental dependency graph).
- [`service-runtime.md`](service-runtime.md) — `.service` supervision, lifecycle classes, CONTROL ER recovery, and Vault child recovery.
- [`storage.md`](storage.md) — Environment Storage, unified `storage.write(...)`, and frozen `$$/` ProjectRoot semantics.
- [`quickdb.md`](quickdb.md) — Service-only probabilistic membership/indexing through `quickDB`.
- [`video-manager.md`](video-manager.md) — Video Manager media pipeline, hardware normalization, and live-session control.
- [`server-logging.md`](server-logging.md) — Structured server logging and log frames.
- [`compatibility.md`](compatibility.md) — Cross-file capability and runtime support matrix.

## REL Language & File Types

- [`rel.md`](rel.md) — REL shared grammar, capabilities, Runtime ENV, embedded sources, and recursion rules.
- [`rel-builtins.md`](rel-builtins.md) — Built-in primitives, bounded password work, HTTP deadlines, and memory/filter limits.
- [`rel-host-builtins.md`](rel-host-builtins.md) — Host-provided REL built-ins.
- [`relc.md`](relc.md) — RELC compilation/link pipeline and Runtime Image format.
- [`rel-lsp.md`](rel-lsp.md) — REL Language Server (`rel-lsp --stdio`), `rpx lsp`, diagnostics, completion, and editor setup.
- [`route-language.md`](route-language.md) — Full `.route` language specification and compiler pipeline.
- [`module-language.md`](module-language.md) — Full `.module` language specification, exports, caching, and error isolation.
- [`field-manager.md`](field-manager.md) — First-class `.field` sources and typed query-field IR.
- File-type references: [`server.server/`](server.server/README.md) · [`x.route/`](x.route/README.md) · [`x.module/`](x.module/README.md) · [`x.service/`](x.service/README.md)

## Package Server, RPX, Cloud Node & SDK

- [`package-host.md`](package-host.md) — Hosting and configuring an RBE Package Server.
- [`rpx-standalone.md`](rpx-standalone.md) — Standalone `rpx` CLI installation and usage.
- [`rpx-application-package-system.md`](rpx-application-package-system.md) — Application package system and manifests.
- [`rpx-publishing.md`](rpx-publishing.md) — Publishing packages with RPX.
- [`sdk-local-authoring.md`](sdk-local-authoring.md) — Local SDK authoring workflow.
- [`sdk-package-system.md`](sdk-package-system.md) — SDK package manifest and component validation.
- [`sdk-project-activation.md`](sdk-project-activation.md) — Activating an SDK toolchain in a project.
- [`cloud-node.md`](cloud-node.md) — Standalone Cloud Node deployment (`setting.cn.json`), signing keys, and sync.
- [`cloud-node-local-sync.md`](cloud-node-local-sync.md) — Local sync behavior and crash recovery.
- [`cloud-node-supabase-registry.md`](cloud-node-supabase-registry.md) — Supabase registry ingest integration.

## Diagnostics & Error Codes

- [`error-codes/`](error-codes/README.md) — RBE Error Code Book: stable diagnostic namespaces (`REL`, `RELC`, `RBE`, `SVC`, `CNT`), explanations, and repair guidance.

## Internal & Crate Documentation

- [`internal/README.md`](internal/README.md) — Full index of internal architecture, security, build, and design docs.
- [`internal/crates.md`](internal/crates.md) — Fact-checked inventory of all 58 Cargo packages (64 manifests including 6 workspace roots) with direct source links.
- [`internal/crate-naming-audit.md`](internal/crate-naming-audit.md) — Applied crate reconstruction ledger.
- [`internal/lib-exe-plan.md`](internal/lib-exe-plan.md) — Internal `lib.exe` (`engine-lib`) component-host plan.
- Component READMEs: [`package/project/README.md`](../package/project/README.md) · [`les/executor/README.md`](../les/executor/README.md) · [`todo.md`](../todo.md)

## Documentation Rules

1. **REL grammar is global; capabilities are scoped.** Shared grammar does not give `.route`, `.module`, `.service`, and `server.server` the same authority.
2. **Implemented, partial, and planned behavior stay separate.** Runtime behavior wins over older design text.
3. **`doc/` is the sole canonical documentation directory.** Public docs live directly under `doc/`; internal crate/architecture specs live under `doc/internal/`; historical notes live under `doc/archive/`. Never create a `docs/` directory.
4. **Stable error codes are part of the public diagnostic contract.** Released codes are never recycled.

## Repository health and architecture notes

- [`crate-usage-audit.md`](crate-usage-audit.md) — historical Cargo manifest/build-graph audit (snapshot from 2026-12-01).
- [`playground-architecture.md`](playground-architecture.md) — PlayGround resource-pool and warm-worker architecture proposal; proposed, not implemented.
