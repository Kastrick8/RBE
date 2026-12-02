# RBE Crate Responsibility & Naming Audit

![Status](https://img.shields.io/badge/Status-Applied%20%2858%20Packages%29-brightgreen?style=flat-square) ![Workspaces](https://img.shields.io/badge/Workspaces-6-blue?style=flat-square)

**Scope:** Every Cargo manifest in the repository after the reconstruction: **6 virtual workspace roots** (`engine/Cargo.toml`, `container/Cargo.toml`, `service/Cargo.toml`, `global/Cargo.toml`, `les/Cargo.toml`, `package/Cargo.toml`) and **58 package manifests**.
**Live inventory:** See [`crates.md`](crates.md) for direct links to every manifest and entrypoint.

## What was applied in this reconstruction

- **Vault reconstructed under [`vault/`](../../vault/):** `vault` → `vault-core` ([`vault/core/`](../../vault/core/Cargo.toml)) and `vault-process` → `vault-client` ([`vault/client/`](../../vault/client/Cargo.toml)).
- **Container reconstructed under [`container/`](../../container/):** split into `container` ([`container/bin/`](../../container/bin/Cargo.toml)), `container-controller` ([`container/controller/`](../../container/controller/Cargo.toml)), `container-environment` ([`container/environment/`](../../container/environment/Cargo.toml)), `container-execute` ([`container/execute/`](../../container/execute/Cargo.toml)), `container-ipc` ([`container/ipc/`](../../container/ipc/Cargo.toml)), and `container-integration-engine` ([`container/integration/engine/`](../../container/integration/engine/Cargo.toml)).
- **Service split under [`service/`](../../service/Cargo.toml):** `engine/crates/service-runtime` split cleanly into `service-core` ([`service/core/`](../../service/core/Cargo.toml), `.service` compiler/catalog/memory/IPC/executor primitives) and `service-controller` ([`service/controller/`](../../service/controller/Cargo.toml), Service Mother & worker lifecycle manager).
- **Engine crates renamed in place:** `api` → `engine-server`, `config` → `engine-global-config`, `core-lib` → `engine-core`, `logging` → `engine-global-logger`, `rel-lsp` → `engine-server-lsp`, `route-engine` → `engine-rel`, `sdk-backend` → `engine-sdk`, `sdk-package` → `engine-sdk-package`, `security` → `engine-server-security`, `supervisor` → `supervisor-global`, `video-manager` → `engine-server-video-assist`.
- **Lib, Package & Root crates renamed in place:** `rbe-lib` → `engine-lib`, `rbe-package-client` → `package-client`, `rbe-package-idtid` → `engine-global-idtid`, `rbe-library-installer` → `package-installer`, `rbe-package-manager` → `package-manager`, `rbe-library-registry` → `package-registry`, `runtime-paths` → `paths-global`.
- **Intentionally kept unchanged:**
	- **All `les/*` crates** (`les-core`, `les-scripter`, `rbe-install-request`, `rbe-install-executor`, `rbe-install-orchestrator`, `rbe-install-runtime`) — intentionally deferred from renaming/reconstruction until the backend-resolver vs `lib.exe` install IPC boundary is split.
	- **Both RPX packages** (`rpx` under [`engine/crates/rpx/`](../../engine/crates/rpx/Cargo.toml) and `rbe-rpx-cli` under [`rpx/`](../../rpx/Cargo.toml)).
	- **`rbe-logger`**, **`backend`**, **`cloud-node`**, **`atomic-io`**, **`error-client`**, **`rbe-group-memory`**, **`storage-sync-journal`**, **`rbe-sdk`**, **`resource-limits`**, **`sandbox-primitives`**, **`container-les-integration`**, **`container-service-integration`**, **`rbe-package-attestation`**, **`rbe-package-downloader`**, **`rbe-package-server`**, **`rbe-library-package`**, **`rbe-library-lock`**, **`rbe-project-package`**, **`rbe-library-resolver`**, and **`rbe-library-transaction`**.
	- **Shipped executable (`[[bin]]`) names** remain stable (`backend`, `service`, `deployment-worker`, `cloud_node`, `container-bin`, `rel-lsp`, `rpx`, `sdk-backend`, `lib`) to avoid breaking release staging.

## Complete applied rename ledger

| Previous package | Previous path | Current package | Current path |
|---|---|---|---|
| `vault` | `vault/` | `vault-core` | [`vault/core/`](../../vault/core/Cargo.toml) |
| `vault-process` | `vault-process/` | `vault-client` | [`vault/client/`](../../vault/client/Cargo.toml) |
| `container-bin` | `container/crates/container-bin/` | `container` | [`container/bin/`](../../container/bin/Cargo.toml) |
| `container-runtime-core` | `container/crates/container-runtime-core/` | `container-controller` | [`container/controller/`](../../container/controller/Cargo.toml) |
| `environments` | `container/crates/environments/` | `container-environment` | [`container/environment/`](../../container/environment/Cargo.toml) |
| `execution-engine` | `container/crates/execution-engine/` | `container-execute` | [`container/execute/`](../../container/execute/Cargo.toml) |
| `ipc-protocol` | `container/crates/ipc-protocol/` | `container-ipc` | [`container/ipc/`](../../container/ipc/Cargo.toml) |
| `container-backend-integration` | `container/integrate/backend/i/` | `container-integration-engine` | [`container/integration/engine/`](../../container/integration/engine/Cargo.toml) |
| `service-runtime` | `engine/crates/service-runtime/` | `service-core` + `service-controller` | [`service/core/`](../../service/core/Cargo.toml), [`service/controller/`](../../service/controller/Cargo.toml) |
| `api` | `engine/crates/api/` | `engine-server` | [`engine/crates/api/`](../../engine/crates/api/Cargo.toml) |
| `config` | `engine/crates/config/` | `engine-global-config` | [`engine/crates/config/`](../../engine/crates/config/Cargo.toml) |
| `core-lib` | `engine/crates/core/` | `engine-core` | [`engine/crates/core/`](../../engine/crates/core/Cargo.toml) |
| `logging` | `engine/crates/logging/` | `engine-global-logger` | [`engine/crates/logging/`](../../engine/crates/logging/Cargo.toml) |
| `rel-lsp` | `engine/crates/rel-lsp/` | `engine-server-lsp` | [`engine/crates/rel-lsp/`](../../engine/crates/rel-lsp/Cargo.toml) |
| `route-engine` | `engine/crates/route-engine/` | `engine-rel` | [`engine/crates/route-engine/`](../../engine/crates/route-engine/Cargo.toml) |
| `sdk-backend` | `engine/crates/sdk-backend/` | `engine-sdk` | [`engine/crates/sdk-backend/`](../../engine/crates/sdk-backend/Cargo.toml) |
| `sdk-package` | `engine/crates/sdk-package/` | `engine-sdk-package` | [`engine/crates/sdk-package/`](../../engine/crates/sdk-package/Cargo.toml) |
| `security` | `engine/crates/security/` | `engine-server-security` | [`engine/crates/security/`](../../engine/crates/security/Cargo.toml) |
| `supervisor` | `engine/crates/supervisor/` | `supervisor-global` | [`global/supervisor/`](../../global/supervisor/Cargo.toml) |
| `video-manager` | `engine/crates/video-manager/` | `engine-server-video-assist` | [`engine/crates/video-manager/`](../../engine/crates/video-manager/Cargo.toml) |
| `rbe-lib` | `lib/` | `engine-lib` | [`lib/`](../../lib/Cargo.toml) |
| `rbe-package-client` | `package/core/client/` | `package-client` | [`package/core/client/`](../../package/core/client/Cargo.toml) |
| `rbe-package-idtid` | `package/core/idtid/` | `engine-global-idtid` | [`package/core/idtid/`](../../package/core/idtid/Cargo.toml) |
| `rbe-library-installer` | `package/installer/` | `package-installer` | [`package/installer/`](../../package/installer/Cargo.toml) |
| `rbe-package-manager` | `package/manager/` | `package-manager` | [`package/manager/`](../../package/manager/Cargo.toml) |
| `rbe-library-registry` | `package/registry/` | `package-registry` | [`package/registry/`](../../package/registry/Cargo.toml) |
| `runtime-paths` | `runtime-paths/` | `paths-global` | [`global/paths/`](../../global/paths/Cargo.toml) |

## Remaining architectural follow-ups (not part of this naming pass)

1. **Install client vs backend resolver boundary:** `les/runtime` (`rbe-install-runtime`) still links `rbe-library-resolver` and `package-registry`. Keep LES crate names unchanged until the backend-to-`lib.exe` install IPC contract is defined.
2. **`atomic-io` ownership:** Currently linked directly as a shared library by engine, container, vault, and storage crates; moving it into a single-owner `lib.exe` service remains an open design decision.
3. **`lib.exe` component host consolidation:** See [`lib-exe-plan.md`](lib-exe-plan.md) for the planned consolidation of `package-server`, `lsp`, `sdk`, and internal `logger` entrypoints into `engine-lib` (`lib.exe`).
