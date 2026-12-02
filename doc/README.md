# RBE Documentation

This directory is the authoritative user-facing documentation for the current RBE/REL architecture. It documents **what the engine on `main` actually does today** and labels partial/planned work instead of treating parser recognition as a finished runtime feature.

## Start here

- [`crate-usage-audit.md`](crate-usage-audit.md) — Rust package inventory, Cargo dependency/build graph findings, and the staged unused-dependency audit.
- [`playground-architecture.md`](playground-architecture.md) — proposed PlayGround resource pools, warm WASM workers, RELC `.croute` linking, and structured telemetry.
- [`rbe.md`](rbe.md) — RBE's current architecture and why the runtime is structured this way.
- [`runtime.md`](runtime.md) — process boundaries, Runtime Image ownership, Service/Container/Vault supervision, CONTROL ER, and the Control Room.
- [`runtime-image.md`](runtime-image.md) — the Runtime Image data contract, cryptographic identity, capability binding, and atomic activation model.
- [`rel.md`](rel.md) — REL (Runtime Engine Language), shared grammar, capabilities, ENV, embedded sources, and recursion rules.
- [`rel-builtins.md`](rel-builtins.md) — bounded password work, structured logging, complete HTTP deadlines, and Service memory/filter allocation limits.
- [`relc.md`](relc.md) — the implemented RELC compilation/link pipeline and Runtime Image format.
- [`rel-lsp.md`](rel-lsp.md) — REL Language Server (`rel-lsp --stdio`), `rpx lsp` SDK entrypoint, diagnostics, completion, and editor setup.
- [`hot-reload.md`](hot-reload.md) — Sub-second dev-mode hot reload (`ArcSwap` + `notify` 75 ms debounce + incremental `SymbolDependencyGraph`).
- [`binary-updates.md`](binary-updates.md) — first-run admin setup, binary-only version tags, verified downloads and opt-in standalone updates.
- [`linux-builds.md`](linux-builds.md) — Linux build prerequisites, Windows/MSVC cross-builds through cargo-xwin, LLVM archiver/linker defaults, `--check-tools`, corrupt rustup cache recovery, and the build-tool CI contract.
- [`rbe-sys-runtimes.md`](rbe-sys-runtimes.md) — **LES (Language Executor System)** managed runtimes (`les/`), OS/hardware-gated Node.js/Bun.js, Python/PyPy/Codon, and `LES -> S` Scripter (`.sh`, `.bat`, `.ps1`).
- [`../todo.md`](../todo.md) — Active backlog including `.rbe.docker` + `settings.json` Admin-gated container/VM isolation.
- [`library-system.md`](library-system.md) — external libraries and the current project package/install architecture, including `package.rbe.yaml`, lockfile activation, managed `rbe.sys.*` tools, package attestation, durable install sessions, and controlled dependency hydration.
- [`library-host.md`](library-host.md) — Library Host purpose, trust boundary, and the internal `container --library-worker-proxy` execution mode.
- [`oid-compiler-cache.md`](oid-compiler-cache.md) — OID address space, one-index layout, RPX bindings, native Service assembly, diagnostics, and Vault-attested cache security.
- [`library-host-web-build.md`](library-host-web-build.md) — verified Library Host worker launch, sealed launch proofs, Container worker proxy/sandbox behavior, managed Bun/npm web builds, and the required authority boundary for external multi-instance build coordinators.
- [`../project-package/README.md`](../project-package/README.md) — concise project package state, cache layout, lockfile activation boundary, and build-dependency cache locations.
- [`../install-executor/README.md`](../install-executor/README.md) — package acquisition/build execution security contracts, managed tool boundary, dependency hydration rules, receipts, and offline build transition.
- [`error-codes/`](error-codes/) — RBE Error Code Book: stable diagnostic namespaces, long-form explanations, repair guidance, and machine-readable lookup catalog.
- [`source-security.md`](source-security.md) — source integrity, Runtime ENV hardening, process/capability boundaries, and sealed deployment.
- [`compatibility.md`](compatibility.md) — current cross-file capability/runtime matrix.
- [`quickdb.md`](quickdb.md) — Service-only probabilistic membership/indexing through `quickDB`.
- [`request-time-capabilities.md`](request-time-capabilities.md) — bounded local ZIP operations, `workspace.run`, and the remaining signer/CAS migration boundary.
- [`storage.md`](storage.md) — Environment Storage, unified `storage.write(...)`, frozen `$$/` ProjectRoot semantics, encoding, and Data-Level status.
- [`field-manager.md`](field-manager.md) — first-class `.field` sources, typed query-field IR, deterministic helpers, and current runtime boundary.
- [`video-manager.md`](video-manager.md) — Video Manager media pipeline, hardware normalization, and live-session control.
- [`container-integrity.md`](container-integrity.md) — container dependency integrity, release layout, signing keys, and crash supervision.
- [`module-language.md`](module-language.md) — full `.module` language specification, exports, caching, and error isolation.
- [`route-language.md`](route-language.md) — full `.route` language specification, built-in tables, and compiler pipeline.
- [`service-runtime.md`](service-runtime.md) — `.service` runtime supervision, lifecycle classes, CONTROL ER recovery, and Vault child recovery.

## Proposed language evolution

- [`rel-roadmap.md`](rel-roadmap.md) — standalone REL feature/use-case table, implementation stages and design decisions, with linked syntax, async, built-in security, small-backend and SDK/versioning proposals. These documents distinguish current foundations from features that still need implementation.

## File-type documentation

- [`server.server/`](server.server/) — Server REL: root composition, policy, Runtime ENV defaults/FORCE values, middleware, and embedded REL files.
- [`x.route/`](x.route/) — Route REL (`*.route`) HTTP entrypoints.
- [`x.module/`](x.module/) — Module REL (`*.module`) reusable in-process backend logic.
- [`x.service/`](x.service/) — Service REL (`*.service`) isolated managed service programs.

## Current architecture in one picture

```text
settings.json + server.server + *.route + *.module + *.service
                              |
                             RELC
                              |
                              v
                    immutable Runtime Image
                              |
               +--------------+--------------+
               |              |              |
          HTTP/Module      Service         Container
            runtime         Fabric          runtime
                              |              |
                        service process   Environment
                           workers          processes
                                             |
                                      disposable WASM worker
```

The active Runtime Image carries resolved ServerPolicy, typed Runtime ENV, middleware plan, source/symbol/dependency metadata, executable REL program snapshots, route-WASM artifacts/fallback reasons, service assignments, and capability metadata.

The current `sourceHash` and `imageId` are deterministic SHA-256 identities. `imageId` is the authority identity used when binding Container capability manifests to an exact linked application image; see [`runtime-image.md`](runtime-image.md).

## Package/install architecture in one picture

```text
package.rbe.yaml
      |
      v
resolve exact package graph
      |
      v
package.lock.rbe.yaml candidate
      |
      +--> .cache/library/<artifact-sha256>/
      +--> .cache/rbe/sys/<managed-runtime>/...
      +--> .cache/rbe/build-deps/<ecosystem>/<lock-sha256>/
      |
      v
bounded download + safe extraction + source identity
      |
      v
controlled dependency hydration
      |
      v
NETWORK OFF package build
      |
      v
attestation/quarantine gates
      |
      v
package.lock.rbe.yaml.next
      |
      v
atomic lockfile swap = graph activation
```

The base package/install contracts remain documented in [`library-system.md`](library-system.md). Verified Library Host launch and managed web-build execution now have an implemented path through the current sealed worker proof + Container Library Host mode/sandbox work; external product schedulers/preview queues remain separate coordination systems and do not become package trust authority. See [`library-host-web-build.md`](library-host-web-build.md) for the current boundary.

## Documentation rules

1. **REL grammar is global.** Ordinary language features belong to REL rather than to one file extension.
2. **Capabilities are scoped.** Shared grammar does not mean `.route`, `.module`, `.service`, and `server.server` receive the same authority.
3. **Physical and embedded sources retain their role.** An embedded module is Module REL; an embedded route is Route REL.
4. **Implemented, partial, and planned behavior are separate.** A parsed name, source-only plan, or lowered contract is not automatically a fully wired runtime/CLI feature.
5. **Runtime behavior wins over old design text.** If implementation and an old document disagree, update this tree to match implementation.
6. **`doc/` is the sole canonical documentation directory.** Never create or write to a legacy `docs/` directory; all documentation lives under `doc/`.
7. **Security boundaries must describe authority, not vibes.** Document who owns a capability, how it is authenticated, and what happens on failure/restart.
8. **Stable error codes are part of the public diagnostic contract.** Add/update the Error Code Book in the same change that introduces a new code; released codes are never recycled for a different meaning.
9. **Caches are never authority by location alone.** Package, runtime, and dependency caches remain reconstructible/untrusted state until the relevant pinned identity and policy checks succeed.
10. **Activation boundaries must be explicit.** For the project package graph, `package.lock.rbe.yaml` is the active lock; candidate preparation does not silently activate a partial graph.
11. **Scheduling authority is not package authority.** External queues, leases, preview services, and CI dispatchers may choose when work is attempted, but they do not replace verified package roots, sealed worker proofs, tool/source identity checks, or activation gates.

## Naming

- **RBE** — Rust Backend Engine.
- **REL** — Runtime Engine Language.
- **RELC** — Runtime Engine Language Compiler.
- **Runtime Image** — the immutable validated application snapshot produced by RELC and activated by RBE.
- **Runtime Image ID** — lowercase 64-character SHA-256 identity of the linked source/settings/compiler-ABI inputs.
- **Service Mother** — the canonical Service runtime supervisor process that owns Service REL worker creation/recovery.
- **Container Controller** — the standalone Container runtime control process that owns Environment execution infrastructure.
- **CONTROL ER** — the recovery-authority mode of the Error Reporter; it can authorize bounded recovery decisions but does not gain arbitrary process-spawn authority.
- **Project package manifest** — `package.rbe.yaml`, the human-edited desired package state.
- **Project package lock** — `package.lock.rbe.yaml`, the exact resolved package graph and activation boundary.
- **RBE system runtime** — an internal managed tool such as `rbe.sys.python`, `rbe.sys.nodejs`, `rbe.sys.bunjs`, or `rbe.sys.rust`; it is not a PATH/global installation.
- **Hydration receipt** — `hydration.rbe.json`, evidence that dependency hydration used the pinned lock, managed tool, bounded policy, and restricted network contract before the package build transitioned back to network-dead execution.
- **Container Library Host mode** — the internal `container --library-worker-proxy` path that re-verifies sealed library worker launch inputs and establishes the bounded sandbox. `LibraryWorkerProxy*` remains the internal IPC protocol naming; there is no separate packaged proxy executable.
- **External build coordinator** — a host/application scheduler that may queue/lease build attempts but does not gain RBE package/runtime/source trust authority.
