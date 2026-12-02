# lib.exe Component Host Plan

**Status:** planning document reconciled to current branch crate names (`engine-lib`, `engine-server-lsp`, `engine-sdk`, `package-registry`). Component host consolidation into `lib.exe` is still planned and not yet implemented.
**Source baseline:** `main` at `623a750f65b6a27c006dc6bcfea8a170bbcee0cd`.
**Related audit:** [Crate responsibility and naming audit](crate-naming-audit.md).

## Purpose

`lib.exe` is RBE's internal component host. It consolidates selected internal capabilities behind one executable so RBE does not need to ship a separate executable for every internal tool. It is not a replacement for the main backend, Container, Service, Cloud Node, or RPX processes.

The executable remains an internal dependency (currently documented as `dep/lib.exe`) and is not installed on the user's PATH.

## Process boundary: what stays separate

| Executable | Boundary | Decision |
|---|---|---|
| `backend.exe` | Main backend HTTP/runtime host and owner of package/library resolution | Remains separate |
| `container.exe` | Container Controller and sandbox execution service | Remains separate |
| `service.exe` | Service Mother and Service REL worker process image | Remains separate |
| `cloud_node.exe` | Standalone Cloud Node deployment; copy the executable with its preferred adjacent `setting.cn.json` config (legacy `setting.node.cn.json` is supported) | **Remains separate; never a lib.exe component** |
| `rpx.exe` | Independent installable/user-facing RPX CLI | **Remains separate; never a lib.exe component** |
| `lib.exe` | Internal component host | Hosts only the explicitly selected components below |

## Component set

### Publicly invokable components

These are components users/operators may invoke through `lib.exe` when included in the build.

| Command | Component | Current source | Planned direction |
|---|---|---|---|
| `package-server` | Package Server | `package/core/server` (`rbe-package-server`) | Link server implementation into lib.exe; expose `lib.exe package-server ...`. |
| `lsp` | REL Language Server | `engine/crates/rel-lsp` (`engine-server-lsp`) | Host the LSP server through `lib.exe lsp`; stop requiring a separate `rel-lsp.exe` distribution. |
| `sdk` | SDK toolchain/activation CLI | `engine/crates/sdk-backend` (`engine-sdk`) | Package renamed to `engine-sdk`; next step is exposing `lib.exe sdk ...`. |

### Internal components

These are not ordinary user-facing installed tools. They are started or called by RBE processes through lib.exe.

| Internal component | Intended caller | Current source | Boundary notes |
|---|---|---|---|
| Logger | `backend.exe` and other RBE processes | `engine/crates/logger` (`rbe-logger`) | Keep the existing component unchanged and expose it through the internal `lib.exe logger` command. Do not rename, split, or reclassify it. Do not conflate logging with error reporting. |
| Atomic I/O | Backend, Container, Vault, and other current direct callers | `atomic-io` | Intended to be included under lib.exe, but the current crate is a shared library linked directly into multiple processes. Exclusive process ownership requires an IPC service and migration of every caller. This is a design gate, not a simple relocation. |
| Install request contracts | Install host / backend boundary | `les/request` (`rbe-install-request`) | Shared request/serialization contract. No network or process side effects. |
| Install executor | Install host | `les/executor` (`rbe-install-executor`) | Owns trusted execution/security contracts and bounded worker execution. |
| Install orchestrator | Install host | `les/orchestrator` (`rbe-install-orchestrator`) | Owns install plan/session orchestration. |
| Install client | Backend-facing install request / host-side package preparation | `les/runtime` (`rbe-install-runtime`, intentionally kept untouched until the backend-resolver IPC split) | Performs bounded network/staging and activation work. Must not own the backend's dependency solver after the interface split. |

## Backend-owned functionality

`rbe-library-resolver` remains in `backend.exe`. Backend owns package/library resolution and supplies a validated, serializable plan to the lib-hosted install components.

The current dependency graph does not yet satisfy this boundary:
- `rbe-install-runtime` depends on `rbe-library-resolver` and `package-registry`.
- `package-registry` depends on the resolver.
- `backend` currently links both the install runtime and resolver directly.

Before moving the install client into lib.exe, define the backend-to-lib request/response contract, decide which side owns registry-index validation/catalog construction, and remove the install client's direct dependency on the backend resolver. Do not solve this by duplicating the resolver in lib.exe.

## CLI behaviour

Running `lib.exe` with no arguments should show:
1. The components actually compiled into this build.
2. The command used to invoke each public component.
3. Internal components in a separate clearly marked section.
4. Components omitted from this build should not be advertised as available.

Expected command examples:

```text
lib.exe
lib.exe --components
lib.exe --help
lib.exe --version

lib.exe package-server -h
lib.exe lsp
lib.exe sdk

lib.exe logger -config
```

The logger command is internal. It should be shown under an **Internal Components** section, not alongside ordinary user-installed commands.

Component flags are scoped to the selected component. For example, `lib.exe package-server -h` should show Package Server help rather than generic lib-host help.

## Build Studio / Build.py selection

Add a dedicated `lib.exe` group to the component selection UI. The selection should be driven by explicit build metadata, not inferred from executable names.

Illustrative layout:

```text
lib.exe
    Include Package Server component?       [✓]
    Include REL Language Server?             [✓]
    Include SDK component?                   [✓]

    Internal Components
        Include Logger Component?            [✓]
        Include Atomic I/O component?         [✓]
        Include Install Client components?   [✓]
```

Cloud Node must remain its own top-level component outside this group. RPX remains a separate top-level installable CLI. Backend, Container, and Service remain separate top-level processes.

The final build configuration should distinguish:
- component source/package selection;
- whether the component is linked into `lib.exe`;
- whether it is a public or internal command;
- whether it requires a backend IPC contract;
- its component-specific features/dependencies;
- its help/description metadata.

## Existing state on main

- [`lib/Cargo.toml`](../../lib/Cargo.toml) defines the `engine-lib` package and `lib` binary.
- `lib/src/main.rs` currently supports `--pkg-server` and `--idtid` modes.
- Package Server implementation is already a dependency of lib.exe.
- `build.py` currently has separate component entries for `cloud-node`, `rel-lsp`, `sdk-backend`, `package-server`, `logger`, and `lib`.
- The build script stages `cloud_node` separately, and its selection must remain separate.
- The current plan changes the packaging/command boundary for Package Server, LSP, SDK, and the existing Logger component; it does not move Cloud Node or RPX into lib.exe.

## Implementation sequence

1. Finalize the repository-wide crate naming audit and approve names.
2. Integrate the existing `rbe-logger` component into the internal `lib.exe logger` command without renaming or splitting its crate. The release packaging target can then be switched to the internal lib component.
3. Define the backend ↔ lib IPC contract for install requests and resolver-produced plans.
4. Decide whether Atomic I/O is a true lib-hosted IPC service or a shared linked library. Do not claim exclusive lib ownership while direct callers remain.
5. Refactor the Package Server, REL LSP, and SDK entrypoints into callable component functions; preserve their command-specific argument/help behaviour.
6. Add a declarative component registry used by the CLI help, `--components`, and Build.py selection.
7. Update build/release staging so the selected components are linked into `lib.exe`; remove obsolete standalone staging only after the replacement is verified.
8. Test every component-enabled/disabled combination that the build UI supports, then verify the packaged process tree.

## Acceptance criteria

- `cloud_node.exe` is still emitted and staged independently with its own configuration; it is never linked as a lib component.
- `rpx.exe`, `backend.exe`, `container.exe`, and `service.exe` remain separate.
- A build's `lib.exe` accurately reports only the components compiled into it.
- Public commands and internal components are visibly distinct.
- The existing `rbe-logger` component is invoked through `lib.exe logger`; preserve producer-side integration.
- Error reporting remains separate: every process that needs it can link `error-client` directly; backend is not a mandatory relay for error reports.
- Install client components execute validated backend-produced plans without linking the backend resolver implementation.
- Atomic I/O ownership is explicitly decided and every caller follows that decision.
- No component is reported as moved until packaged startup and integration checks pass.

## Verification limits

This is a planning document based on source/manifests/docs on GitHub `main`. No Cargo build, test, or runtime packaging test was executed in this session.
