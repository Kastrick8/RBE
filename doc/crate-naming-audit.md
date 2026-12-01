# RBE crate responsibility and naming audit

**Source inspected:** `Kastrick8/RBE` `main`, commit `623a750f65b6a27c006dc6bcfea8a170bbcee0cd` (2026-12-01).
**Scope:** every Cargo manifest in the repository. 59 `Cargo.toml` files were found: 4 virtual workspace roots and 55 package manifests. The 55 package manifests were inspected alongside their crate entrypoints / library roots where present, and the repository's architecture documents and build component registry were checked.
**Status:** audit and proposed names only. No crate has been renamed or moved by this document.

## Naming rules to adopt

Names should describe the responsibility and boundary of the code, not its directory or the developer's guess about its lifecycle.

- **`*-client`**: code that initiates requests to, or consumes a contract provided by, a distinct service/server. It does not own that server's implementation.
- **`*-server`**: code that provides a service/API/protocol to clients. Use this only when the crate really owns the serving side.
- **No client/server suffix** for internal algorithms, data models, shared primitives, planners, controllers, protocol definitions, and implementation libraries that are neither a client nor a server.
- **`*-controller`**: owns lifecycle, process coordination, admission, scheduling, or supervision. Do not call a controller a runtime merely because it manages runtime processes.
- **`*-cli`**: a user-facing command-line application. A CLI is not a backend service.
- **`*-engine`**: actual language/compiler/execution engine, not a generic collection of backend helpers.
- Executable names and Cargo package/library names are separate decisions. Keep stable executable names where they are already part of the deployment contract unless a specific rename is planned.

The proposals below are candidate names for a coordinated reconstruction. They are not permission to mechanically rename everything. A name marked **keep** is already descriptive enough under the current evidence.

## Repository-wide findings

1. The naming problem is not limited to a few crates: generic names (`core-lib`, `config`, `api`, `security`, `supervisor`, `environments`, `execution-engine`) hide the actual responsibility.
2. Several names claim more than the crate does. `rbe-library-installer` is explicitly source-only planning code; `rbe-library-registry` is a source-only adapter with no network I/O; `rbe-package-manager` is a source-only presentation/planning layer.
3. Some names hide a process boundary. `rbe-logger` contains both a shared client library and a sibling daemon binary; the client/server roles should be explicit in the crate/library and binary target names.
4. `service-runtime` is a lifecycle/controller implementation: it owns Service Mother, worker lifecycle, restart controls, authenticated IPC, and Service process coordination. The proposed name is **`engine-service-controller`**.
5. The install subsystem has a dependency-boundary conflict. The current `rbe-install-runtime` depends directly on `rbe-library-resolver` and `rbe-library-registry`, while the intended ownership places the resolver in `backend` and install execution in `lib.exe`. This needs an interface split, not just a package rename.
6. The repository has two distinct RPX Cargo packages: `rpx` under `engine/crates/rpx` and `rbe-rpx-cli` at the repository root. Their responsibilities differ and their names currently make that relationship harder to understand.
7. The `backend` Cargo package defines three executable targets: `backend`, `service`, and `deployment-worker`. Their process boundaries are distinct even though they share a package manifest. Audit whether that package-level dependency surface is intentional before changing its package structure.
8. Four `Cargo.toml` files are virtual workspace roots, not crates: `engine/Cargo.toml`, `container/Cargo.toml`, `les/Cargo.toml`, and `package/Cargo.toml`.

## Complete package inventory (55 packages)

### Shared repository-level crates

| Current package | What it actually does | Naming assessment / proposed name |
|---|---|---|
| `atomic-io` | Shared atomic file I/O library. Implements atomic full-file replacement and in-process locked append/read; it is linked into multiple processes and workspaces. It is not a daemon. | **Keep `atomic-io`**. Name is accurate. Moving its only implementation into `lib.exe` would require replacing existing direct library calls with an IPC contract. |
| `error-client` | Lightweight issue-report queue writer used by independent processes. It intentionally absorbs its own reporting failures and does not depend on the backend daemon being alive to enqueue an issue. | **Keep `error-client`**. Correct client boundary; link it into every process that needs to report errors. |
| `rbe-group-memory` | Shared anonymous/file-backed memory mapping primitives and leases for cooperating processes. It does not own a process hierarchy. | **Keep `rbe-group-memory`**. Internal shared primitive; no client/server suffix. |
| `runtime-paths` | Resolves per-process binary-relative data/cache paths so processes do not accidentally depend on their current working directory. | **Rename candidate: `rbe-runtime-paths`** for repository namespace consistency; responsibility itself is clear. |
| `storage-sync-journal` | Small durable on-disk intent contract connecting capability-bound storage writes to Cloud Node ingest. It deliberately knows nothing about REL, providers, or tunnels. | **Keep `storage-sync-journal`**. Internal shared contract, not a client/server. |
| `vault` | Credential-store implementation with ACL checks, audit logging, OS keyring support, and encrypted fallback storage. | **Rename candidate: `vault-core`**. Internal implementation used by the Vault process; avoid calling this a server until its serving boundary is actually in this crate. |
| `vault-process` | Owns the child Vault daemon lifecycle and exposes a `VaultClient` API, including startup, recovery, refresh, and IPC request handling. | **Rename candidate: `vault-client`** if the public contract is the client facade; alternatively `vault-controller` if lifecycle/recovery ownership is the primary API. It is not the credential store itself. |

### Container workspace

| Current package | What it actually does | Naming assessment / proposed name |
|---|---|---|
| `container-bin` | Standalone Container executable. Owns the Container Controller, Environment/process scheduling, worker execution, and authenticated control socket. | **Rename candidate: `container-controller`**. Keep the shipped executable name `container.exe` / `container` unless separately approved. |
| `container-runtime-core` | Trusted control-plane primitives, Environment storage boundaries, Swamp/Worker scheduling, execution records, task cache, and capability enforcement support. | **Rename candidate: `container-controller-core`**. The current name is too generic for a control-plane library. |
| `environments` | Six sandboxed Environment definitions and their health/resource-abuse policy, including the encrypted payment environment. It explicitly does not perform OS-level sandboxing itself. | **Rename candidate: `container-environment-policy`**. Current name does not say which environments or which layer. |
| `execution-engine` | Wasmtime-based WASM worker execution with bounded fuel, memory, output, and a restricted host capability ABI. | **Rename candidate: `wasm-execution-engine`**. The current name is too broad. |
| `ipc-protocol` | Authenticated control-plane and worker IPC message/frame definitions for the standalone Container process. | **Rename candidate: `container-ipc-protocol`**. The protocol is Container-specific, not a repository-wide generic protocol. |
| `resource-limits` | Resource limit models and Linux cgroup-v2 enforcement helpers. | **Keep `resource-limits`**. Responsibility is clear; consider a Container prefix only if it becomes ambiguous outside this workspace. |
| `sandbox-primitives` | Deny-by-default sandbox policy and OS launcher hooks, including Linux namespaces, Landlock, no-new-privileges, and seccomp policy. | **Keep `sandbox-primitives`**. Clear internal primitive name. |
| `container-backend-integration` | Backend-facing integration that coordinates Container, LES configuration/auto-enable, and service startup hydration. | **Rename candidate: `backend-container-integration`**. Current word order hides the primary consumer. |
| `container-les-integration` | Bridges LES config, built-in script dispatch, and language-cache planning into Container. | **Keep `container-les-integration`**. Both sides and the integration role are explicit. |
| `container-service-integration` | Binds `.service` / `.module` units to Container script dispatch and language-cache plans. | **Keep `container-service-integration`**. Responsibility is explicit. |

### Engine workspace

| Current package | What it actually does | Naming assessment / proposed name |
|---|---|---|
| `api` | Axum HTTP API route registration, health/admin routes, middleware composition, and dashboard integration. | **Rename candidate: `engine-api-server`**. It is the server-side HTTP API layer, not a generic API model crate. |
| `backend` | Main backend process and shared package containing the `backend`, `service`, and `deployment-worker` executable targets. Main backend owns Runtime Image, HTTP listener, application state, and child-process supervision. | **Keep executable `backend`; audit package split.** Three distinct processes in one package should be an explicit choice, not an accidental package boundary. |
| `cloud-node` | Standalone Cloud Node program and reusable primitives for local storage, signing, registry ingest, provider synchronization, and upstream sync. The binary loads its own settings and has its own CLI. | **Keep separate as `cloud-node`**. It is not a `lib.exe` component. Deploy it by copying its executable with the preferred adjacent `setting.cn.json` file (legacy `setting.node.cn.json` remains supported); signing-key/environment requirements remain part of its deployment contract. |
| `config` | Typed, validated `settings.json` configuration schema and defaults used by engine components. | **Rename candidate: `engine-config`**. Current name is too generic. |
| `core-lib` | Transport-independent backend state/business logic, Container client, network/DNS/public-HTTPS brokers, metrics, Library Host/session/wire support, and Video Manager integration. | **Rename candidate: `engine-core`**. `core-lib` says almost nothing about its responsibility. |
| `rbe-logger` | Shared Rust logging client API plus the sibling daemon executable. Client side emits bounded NDJSON frames; daemon reads stdin and renders dynamic terminal output. | **Split naming at the target boundary:** library `rbe-logger-client`; daemon binary `rbe-logger-server` (or `rbe-logger-daemon`). The client library and server process are not the same role. |
| `logging` | Engine terminal/tracing setup and a thin `Logger` facade. It is separate from the out-of-process issue-report client and dynamic-frame logger. | **Rename candidate: `engine-logging`**. Internal engine logging integration; no client/server suffix. |
| `rel-lsp` | REL Language Server Protocol server over stdio, providing editor diagnostics/completion and related LSP behavior. | **Rename candidate: `rel-lsp-server`**. It is explicitly a server. |
| `route-engine` | REL/RELC frontend and runtime infrastructure: shared lexer/parser/evaluator, source-role analysis, compilation/linking, Runtime Image lowering, and execution-related primitives. It is not merely a route handler. | **Rename candidate: `rel-engine`**. The current name incorrectly narrows it to routes. |
| `rpx` (under `engine/crates/rpx`) | Reusable RPX authoring/project contracts, compiler/install plans, registry/publisher clients and commands, and toolchain abstractions. | **Rename candidate: `rpx-core`** or `rpx-authoring`. Distinguish it from the separate root `rbe-rpx-cli` package. |
| `sdk-backend` | SDK toolchain activation/installation and project SDK management CLI. It is not a backend server. | **Rename candidate: `rbe-sdk-cli`**; planned executable command is `sdk`, not `sdk-backend`. |
| `sdk-package` | Authoring model and validation for RBE SDK package manifests/components. | **Rename candidate: `rbe-sdk-package`** for consistent namespace. It is an internal/package model, not a client or server. |
| `security` | Axum/Tower request middleware: security headers, IP strike/ban tracking, rate limits, real-IP extraction, request timing, and correlation IDs. | **Rename candidate: `engine-http-security`**. Current name is overly broad. |
| `service-runtime` | Service Mother/worker lifecycle, process management, authenticated IPC, restart authority/directives, service snapshots, and Service runtime/compiler primitives. | **Rename to `engine-service-controller`**. It owns the controller/lifecycle boundary; it is not simply a runtime. |
| `supervisor` | In-process Tokio task supervisor and backend lifecycle state. It explicitly does not supervise user `.service` OS processes; those belong to the Service controller. | **Rename candidate: `engine-task-supervisor`**. Avoid confusion with process/service supervision. |
| `video-manager` | Video Manager control/data plane: download, probe, FFmpeg normalization, database promotion, job state, and lazy live workers. | **Keep or rename to `engine-video-manager`** for namespace consistency. “Manager” is accurate here. |

### LES workspace

| Current package | What it actually does | Naming assessment / proposed name |
|---|---|---|
| `les-core` | Pure LES runtime identity catalog, host/architecture compatibility checks, cache path planning, and admission policies. No network or filesystem side effects. | **Rename candidate: `les-runtime-catalog`**. “Core” is generic; the catalog/policy responsibility is concrete. |
| `rbe-install-executor` | Trusted install execution contracts and bounded execution of package/runtime/source work, including worker launch and hydration paths. | **Keep `rbe-install-executor`**. Executor is a meaningful role and distinct from the planner/client. |
| `rbe-install-orchestrator` | Installation plan/session orchestration and delta/state handling. | **Keep `rbe-install-orchestrator`**. The role is accurately named. |
| `rbe-install-request` | Source-only request grammar, registry contract types, and external-index discovery plans. It performs no downloads or process execution. | **Keep `rbe-install-request`**. This is an internal contract/model, not a client/server. |
| `rbe-install-runtime` | Trusted host-side install client path: bounded network/staging I/O, package preparation/activation, registry handling, and worker coordination. Current dependency graph includes the library resolver. | **Rename exactly as requested: `rbe-install-client`**. Before relocation, split resolver ownership from install execution so this crate no longer owns/links the backend's resolver. |
| `les-scripter` | Validates `.sh`, `.bat`, and `.ps1` requests and emits a serializable execution plan; it does not spawn the shell/process itself. | **Rename candidate: `les-script-planner`**. “Scripter” can imply execution, which this crate deliberately does not perform. |

### Internal library host and Package workspace

| Current package | What it actually does | Naming assessment / proposed name |
|---|---|---|
| `rbe-lib` (under `lib/`) | Internal `lib.exe` host, currently providing package-server hosting and IDTID-related operations; not placed on PATH and operated by other RBE processes. | **Rename candidate: `rbe-lib-host`** as the Cargo package; keep the executable name `lib`. Its component registry/help output should describe exactly what was compiled in. |
| `rbe-package-attestation` | Package/source/binary attestation policy and evidence primitives: digest pins, publisher verification, reproducible-build checks, and failure-report contracts. | **Keep `rbe-package-attestation`**. Accurate internal contract name. |
| `rbe-package-client` | Client-side package registry configuration, TLS-first IDTID registry requests, and SSE catalog event subscription. | **Rename candidate: `rbe-package-registry-client`**. Explicitly identify which service it consumes. |
| `rbe-package-downloader` | Resumable, SHA-256-verified package downloader with range requests, staged cache promotion, and progress events. | **Keep `rbe-package-downloader`**. Clear responsibility. |
| `rbe-package-idtid` | Permanent per-OS-install machine identity, sealed key material, network telemetry, and TLS-first signed request handshake. | **Rename candidate: `rbe-machine-identity`**. It is not specifically a package component; IDTID is a shared machine identity contract. |
| `rbe-package-server` | Self-hosted package registry server: distribution plane, control gateway, publishing, authorization, IDTID enforcement, storage, and SSE. | **Keep `rbe-package-server`**. Correct server boundary. Its implementation should be linked as the planned `lib.exe package-server` component rather than confused with an unrelated standalone host executable. |
| `rbe-library-package` | Parses/validates external library manifests and inspects package archives. | **Keep `rbe-library-package`**. Clear package model/format crate. |
| `rbe-library-installer` | Source-only install planner: resolves manifest requirements, host targets, versions, paths, registry endpoints, and build steps. It does not download or execute. | **Rename candidate: `rbe-library-install-plan`**. “Installer” is materially misleading. |
| `rbe-library-lock` | Deterministic `rbe.lock` data model and project layout/path rules. | **Keep `rbe-library-lock`**. Clear. |
| `rbe-package-manager` | Source-only CLI presentation/event rendering and managed Python/SDK tooling plans. It does not download, spawn processes, mutate PATH, or install machine-wide. | **Rename candidate: `rbe-library-manager`**. The package is specifically about library/tooling management, not a complete package manager service. |
| `rbe-project-package` | Project package manifest, lockfile, root-scoped dependency graph, and cache layout model. | **Keep `rbe-project-package`**. Accurate. |
| `rbe-library-registry` | Source-only adapter translating validated registry wire contracts into the deterministic resolver catalog. It performs no network I/O. | **Rename candidate: `rbe-library-registry-adapter`**. Do not call it a registry client or server. |
| `rbe-library-resolver` | Deterministic source-only dependency solver, including scoped private transitive graphs. | **Keep `rbe-library-resolver`**. This is the resolver intended to remain owned by `backend`. |
| `rbe-library-transaction` | Pure state machine for a single external-library installation transaction; no network, filesystem mutation, process execution, or binary production. | **Keep `rbe-library-transaction`**. Accurate internal model. |

### Standalone RPX and SDK packages

| Current package | What it actually does | Naming assessment / proposed name |
|---|---|---|
| `rbe-rpx-cli` (repository-root `rpx/`) | Standalone RPX CLI for machine-wide RBE acquisition/install, registry client/download flows, and RPX commands. | **Keep `rbe-rpx-cli`**. This is the independent installable `rpx.exe`; it must not be absorbed into `lib.exe`. |
| `rbe-sdk` | Stable public SDK contract/ABI for external Rust native libraries, including the HostBridge boundary. | **Keep `rbe-sdk`**. Clear public SDK crate. |

## lib.exe planning decisions to preserve

The intended `lib.exe` is an internal host executable, not a replacement for all RBE processes.

### Remain independent

- `cloud_node.exe`: standalone, self-contained deployment unit; copied with its own `.cn.json` configuration. **Never add it as a `lib.exe` component.**
- `rpx.exe`: independent installable/user-facing CLI. **Never add it as a `lib.exe` component.**
- `backend.exe`, `container.exe`, and `service.exe`: remain separate processes and executables.

### Planned lib.exe components

| Component / command | Intended placement | Notes |
|---|---|---|
| Package Server / `package-server` | Public lib component | Link the package-server library into `lib.exe`; do not treat the server as a separate RBE host process in the new packaging model. |
| REL Language Server / `lsp` | Public lib component | Replace the separate `rel-lsp.exe` distribution with a `lib.exe lsp` entrypoint. |
| SDK / `sdk` | Public lib component | Replace the `sdk-backend.exe` naming/entrypoint with `lib.exe sdk`; the internal crate should be renamed away from “backend”. |
| Logger | Internal lib component | Logger daemon is internal and started by `backend.exe` through `lib.exe`; it must not be presented as an ordinary standalone user-installed executable. Preserve a lightweight logger client API for each process that emits frames. |
| Atomic I/O | Internal lib component (intended) | Current implementation is a shared library directly linked by several processes. A true single-owner lib service requires an explicit IPC API and caller migration; it cannot be moved by changing Cargo paths alone. |
| `rbe-install-*` | Internal lib components (intended) | Install request/executor/orchestrator/client responsibilities are to be hosted by `lib.exe`. Keep the dependency solver in backend and pass resolved/validated plans across a narrow interface. |

### Intended CLI/help behaviour

- Running `lib.exe` with no arguments displays the components included in that build, how to invoke them, and which are internal-only.
- Provide component listing/help/version flags (including `--components`, `--help`, and `--version`).
- Public component examples: `lib.exe package-server -h`, `lib.exe lsp`, `lib.exe sdk`.
- Internal logger example: `lib.exe logger -config`; it is not listed as a normal user-installed tool.
- Build Studio / Build.py should expose a `lib.exe` group with component inclusion checkboxes. Logger belongs under **Internal Components**.
- Build metadata/help must be generated from the actual component set compiled into the binary; do not advertise a component omitted from a build.

## Dependency and ownership conflicts to resolve before implementation

### Install client vs backend resolver

Current dependency facts:
- `les/runtime` (`rbe-install-runtime`) depends on `rbe-library-resolver` and `rbe-library-registry`.
- `rbe-library-registry` depends on the resolver and install request wire-contract crate.
- `backend` currently depends directly on install request, install runtime, and library resolver.

Intended boundary:
- Backend owns `rbe-library-resolver` and package/library resolution.
- lib.exe owns install execution/client responsibilities.
- Therefore backend should produce a validated, serializable install plan/request and lib should execute that plan without linking the resolver implementation. The registry adapter must be split or moved to the side that owns catalog construction. Define and version the IPC contract before renaming/moving crates.

### Atomic I/O

Current direct callers include engine, Container, Vault, and storage/journal components. The crate is a reusable library, not a server. If it is to be *exclusively* hosted in lib.exe, define the request/response protocol, failure semantics, atomicity guarantees, caller authentication, and offline/bootstrap behaviour first. Otherwise keep the shared implementation crate linked into each process and expose it as an internal build component only in the sense of shared code—not a single process-owned service. This choice is still open.

### Logger

Current design has two roles in one Cargo package:
- the `rbe_logger` library API / `LoggerClient`, linked into producer processes;
- the `rbe-logger` sibling daemon executable, which reads stdin and renders frames.

The target naming should make those roles explicit. The new lib-hosted daemon mode should call a library entrypoint rather than try to link one binary's `main.rs` as a dependency. Do not route all error reporting through this logger; `error-client` is a separate shared error-report queue client.

### Cloud Node

Cloud Node is a separate deployment product. Its binary has its own command parser, config discovery/loading, local store, signing-key loading, provider client, and sync operations. Its Cargo dependencies (including `atomic-io` and `storage-sync-journal`) are linked at build time; they do not imply that Cloud Node should be hosted by lib.exe. Its external node config and signing-key requirements must remain documented as part of standalone deployment.

## Recommended implementation order

1. Approve the naming rules and the proposed names in this audit.
2. Resolve the three process-boundary decisions: install resolver IPC, atomic-io ownership, and logger daemon embedding.
3. Rename the most misleading packages first: `service-runtime`, `rbe-install-runtime`, `rbe-library-installer`, `rbe-library-registry`, `rbe-package-manager`, `sdk-backend`, `route-engine`, `core-lib`, and the logger client/server targets.
4. Update Cargo package names, Rust crate imports, workspace membership/dependency aliases, CI workflows, build.py component registry, release artifact names, docs, and tests as one dependency-aware change set.
5. Only then implement the `lib.exe` component host and Build.py UI. Keep Cloud Node and RPX separate throughout.
6. Run focused checks for each workspace and each independent package; do not claim the reconstruction is complete until cross-workspace builds, packaged artifact names, and process startup are verified.

## Verification limits

This is a source/manifests/documentation audit from GitHub `main`. The repository tree was not cloned locally in this session, so Cargo metadata, builds, tests, dependency-usage scans, and runtime deployment were **not run**. The role descriptions above are based on manifest declarations, crate docs, entrypoints, and the repository's architecture documentation. Proposed names are review candidates, not code changes.
