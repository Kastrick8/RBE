# RBE Crate Inventory (Fact-Checked)

![Crates](https://img.shields.io/badge/Cargo%20Packages-58-blue?style=flat-square) ![Workspaces](https://img.shields.io/badge/Workspaces-6-brightgreen?style=flat-square)

Generated directly from every `[package]` manifest on the current branch. All links point directly to the live source manifests and entrypoints.

## Engine workspace & standalone engine tools (`engine/`)

| Cargo package | Path | Binaries | Source |
|---|---|---|---|
| `engine-server` | [`engine/crates/api/Cargo.toml`](../../engine/crates/api/Cargo.toml) | *(lib)* | [`lib.rs`](../../engine/crates/api/src/lib.rs) |
| `backend` | [`engine/crates/backend/Cargo.toml`](../../engine/crates/backend/Cargo.toml) | `backend`, `service`, `deployment-worker` | [`main.rs`](../../engine/crates/backend/src/main.rs) |
| `cloud-node` | [`engine/crates/cloud-node/Cargo.toml`](../../engine/crates/cloud-node/Cargo.toml) | `cloud_node` | [`lib.rs`](../../engine/crates/cloud-node/src/lib.rs) |
| `engine-global-config` | [`engine/crates/config/Cargo.toml`](../../engine/crates/config/Cargo.toml) | *(lib)* | [`lib.rs`](../../engine/crates/config/src/lib.rs) |
| `engine-core` | [`engine/crates/core/Cargo.toml`](../../engine/crates/core/Cargo.toml) | *(lib)* | [`lib.rs`](../../engine/crates/core/src/lib.rs) |
| `rbe-logger` | [`engine/crates/logger/Cargo.toml`](../../engine/crates/logger/Cargo.toml) | *(lib)* | [`lib.rs`](../../engine/crates/logger/src/lib.rs) |
| `engine-global-logger` | [`engine/crates/logging/Cargo.toml`](../../engine/crates/logging/Cargo.toml) | *(lib)* | [`lib.rs`](../../engine/crates/logging/src/lib.rs) |
| `engine-server-lsp` | [`engine/crates/rel-lsp/Cargo.toml`](../../engine/crates/rel-lsp/Cargo.toml) | `rel-lsp` | [`lib.rs`](../../engine/crates/rel-lsp/src/lib.rs) |
| `engine-rel` | [`engine/crates/route-engine/Cargo.toml`](../../engine/crates/route-engine/Cargo.toml) | *(lib)* | [`lib.rs`](../../engine/crates/route-engine/src/lib.rs) |
| `rpx` | [`engine/crates/rpx/Cargo.toml`](../../engine/crates/rpx/Cargo.toml) | `rpx` | [`lib.rs`](../../engine/crates/rpx/src/lib.rs) |
| `engine-sdk` | [`engine/crates/sdk-backend/Cargo.toml`](../../engine/crates/sdk-backend/Cargo.toml) | `sdk-backend` | [`main.rs`](../../engine/crates/sdk-backend/src/main.rs) |
| `engine-sdk-package` | [`engine/crates/sdk-package/Cargo.toml`](../../engine/crates/sdk-package/Cargo.toml) | *(lib)* | [`lib.rs`](../../engine/crates/sdk-package/src/lib.rs) |
| `engine-server-security` | [`engine/crates/security/Cargo.toml`](../../engine/crates/security/Cargo.toml) | *(lib)* | [`lib.rs`](../../engine/crates/security/src/lib.rs) |
| `engine-server-video-assist` | [`engine/crates/video-manager/Cargo.toml`](../../engine/crates/video-manager/Cargo.toml) | *(lib)* | [`lib.rs`](../../engine/crates/video-manager/src/lib.rs) |

## Global shared workspace (`global/`)

| Cargo package | Path | Binaries | Source |
|---|---|---|---|
| `ipc-global` | [`global/ipc/Cargo.toml`](../../global/ipc/Cargo.toml) | *(lib)* | [`lib.rs`](../../global/ipc/src/lib.rs) |
| `paths-global` | [`global/paths/Cargo.toml`](../../global/paths/Cargo.toml) | *(lib)* | [`lib.rs`](../../global/paths/src/lib.rs) |
| `pm-global` | [`global/pm/Cargo.toml`](../../global/pm/Cargo.toml) | *(lib)* | [`lib.rs`](../../global/pm/src/lib.rs) |
| `supervisor-global` | [`global/supervisor/Cargo.toml`](../../global/supervisor/Cargo.toml) | *(lib)* | [`lib.rs`](../../global/supervisor/src/lib.rs) |

## Service workspace (`service/`)

| Cargo package | Path | Binaries | Source |
|---|---|---|---|
| `service-controller` | [`service/controller/Cargo.toml`](../../service/controller/Cargo.toml) | *(lib)* | [`lib.rs`](../../service/controller/src/lib.rs) |
| `service-core` | [`service/core/Cargo.toml`](../../service/core/Cargo.toml) | *(lib)* | [`lib.rs`](../../service/core/src/lib.rs) |

## Container workspace (`container/`)

| Cargo package | Path | Binaries | Source |
|---|---|---|---|
| `container` | [`container/bin/Cargo.toml`](../../container/bin/Cargo.toml) | `container-bin` | [`main.rs`](../../container/bin/src/main.rs) |
| `container-controller` | [`container/controller/Cargo.toml`](../../container/controller/Cargo.toml) | *(lib)* | [`lib.rs`](../../container/controller/src/lib.rs) |
| `resource-limits` | [`container/crates/resource-limits/Cargo.toml`](../../container/crates/resource-limits/Cargo.toml) | *(lib)* | [`lib.rs`](../../container/crates/resource-limits/src/lib.rs) |
| `sandbox-primitives` | [`container/crates/sandbox-primitives/Cargo.toml`](../../container/crates/sandbox-primitives/Cargo.toml) | *(lib)* | [`lib.rs`](../../container/crates/sandbox-primitives/src/lib.rs) |
| `container-environment` | [`container/environment/Cargo.toml`](../../container/environment/Cargo.toml) | *(lib)* | [`lib.rs`](../../container/environment/src/lib.rs) |
| `container-execute` | [`container/execute/Cargo.toml`](../../container/execute/Cargo.toml) | *(lib)* | [`lib.rs`](../../container/execute/src/lib.rs) |
| `container-les-integration` | [`container/integrate/les/i/Cargo.toml`](../../container/integrate/les/i/Cargo.toml) | *(lib)* | [`lib.rs`](../../container/integrate/les/i/src/lib.rs) |
| `container-service-integration` | [`container/integrate/service/i/Cargo.toml`](../../container/integrate/service/i/Cargo.toml) | *(lib)* | [`lib.rs`](../../container/integrate/service/i/src/lib.rs) |
| `container-integration-engine` | [`container/integration/engine/Cargo.toml`](../../container/integration/engine/Cargo.toml) | *(lib)* | [`lib.rs`](../../container/integration/engine/src/lib.rs) |
| `container-ipc` | [`container/ipc/Cargo.toml`](../../container/ipc/Cargo.toml) | *(lib)* | [`lib.rs`](../../container/ipc/src/lib.rs) |

## Vault crates (`vault/`)

| Cargo package | Path | Binaries | Source |
|---|---|---|---|
| `vault-client` | [`vault/client/Cargo.toml`](../../vault/client/Cargo.toml) | *(lib)* | [`lib.rs`](../../vault/client/src/lib.rs) |
| `vault-core` | [`vault/core/Cargo.toml`](../../vault/core/Cargo.toml) | *(lib)* | [`lib.rs`](../../vault/core/src/lib.rs) |

## Package workspace (`package/`)

| Cargo package | Path | Binaries | Source |
|---|---|---|---|
| `rbe-package-attestation` | [`package/attestation/Cargo.toml`](../../package/attestation/Cargo.toml) | *(lib)* | [`lib.rs`](../../package/attestation/src/lib.rs) |
| `package-client` | [`package/core/client/Cargo.toml`](../../package/core/client/Cargo.toml) | *(lib)* | [`lib.rs`](../../package/core/client/src/lib.rs) |
| `rbe-package-downloader` | [`package/core/downloader/Cargo.toml`](../../package/core/downloader/Cargo.toml) | *(lib)* | [`lib.rs`](../../package/core/downloader/src/lib.rs) |
| `engine-global-idtid` | [`package/core/idtid/Cargo.toml`](../../package/core/idtid/Cargo.toml) | *(lib)* | [`lib.rs`](../../package/core/idtid/src/lib.rs) |
| `rbe-package-server` | [`package/core/server/Cargo.toml`](../../package/core/server/Cargo.toml) | *(lib)* | [`lib.rs`](../../package/core/server/src/lib.rs) |
| `rbe-library-package` | [`package/format/Cargo.toml`](../../package/format/Cargo.toml) | *(lib)* | [`lib.rs`](../../package/format/src/lib.rs) |
| `package-installer` | [`package/installer/Cargo.toml`](../../package/installer/Cargo.toml) | *(lib)* | [`lib.rs`](../../package/installer/src/lib.rs) |
| `rbe-library-lock` | [`package/lock/Cargo.toml`](../../package/lock/Cargo.toml) | *(lib)* | [`lib.rs`](../../package/lock/src/lib.rs) |
| `package-manager` | [`package/manager/Cargo.toml`](../../package/manager/Cargo.toml) | *(lib)* | [`lib.rs`](../../package/manager/src/lib.rs) |
| `rbe-project-package` | [`package/project/Cargo.toml`](../../package/project/Cargo.toml) | *(lib)* | [`lib.rs`](../../package/project/src/lib.rs) |
| `package-registry` | [`package/registry/Cargo.toml`](../../package/registry/Cargo.toml) | *(lib)* | [`lib.rs`](../../package/registry/src/lib.rs) |
| `rbe-library-resolver` | [`package/resolver/Cargo.toml`](../../package/resolver/Cargo.toml) | *(lib)* | [`lib.rs`](../../package/resolver/src/lib.rs) |
| `rbe-library-transaction` | [`package/transaction/Cargo.toml`](../../package/transaction/Cargo.toml) | *(lib)* | [`lib.rs`](../../package/transaction/src/lib.rs) |

## LES workspace (`les/`)

| Cargo package | Path | Binaries | Source |
|---|---|---|---|
| `les-core` | [`les/core/Cargo.toml`](../../les/core/Cargo.toml) | *(lib)* | [`lib.rs`](../../les/core/src/lib.rs) |
| `rbe-install-executor` | [`les/executor/Cargo.toml`](../../les/executor/Cargo.toml) | *(lib)* | [`lib.rs`](../../les/executor/src/lib.rs) |
| `rbe-install-orchestrator` | [`les/orchestrator/Cargo.toml`](../../les/orchestrator/Cargo.toml) | *(lib)* | [`lib.rs`](../../les/orchestrator/src/lib.rs) |
| `rbe-install-request` | [`les/request/Cargo.toml`](../../les/request/Cargo.toml) | *(lib)* | [`lib.rs`](../../les/request/src/lib.rs) |
| `rbe-install-runtime` | [`les/runtime/Cargo.toml`](../../les/runtime/Cargo.toml) | *(lib)* | [`lib.rs`](../../les/runtime/src/lib.rs) |
| `les-scripter` | [`les/scripter/Cargo.toml`](../../les/scripter/Cargo.toml) | *(lib)* | [`lib.rs`](../../les/scripter/src/lib.rs) |

## Internal library host (`lib/`)

| Cargo package | Path | Binaries | Source |
|---|---|---|---|
| `engine-lib` | [`lib/Cargo.toml`](../../lib/Cargo.toml) | `lib` | [`main.rs`](../../lib/src/main.rs) |

## Standalone RPX CLI (`rpx/`)

| Cargo package | Path | Binaries | Source |
|---|---|---|---|
| `rbe-rpx-cli` | [`rpx/Cargo.toml`](../../rpx/Cargo.toml) | `rpx` | [`lib.rs`](../../rpx/src/lib.rs) |

## Public Native SDK (`sdk/`)

| Cargo package | Path | Binaries | Source |
|---|---|---|---|
| `rbe-sdk` | [`sdk/rbe-sdk/Cargo.toml`](../../sdk/rbe-sdk/Cargo.toml) | *(lib)* | [`lib.rs`](../../sdk/rbe-sdk/src/lib.rs) |

## Shared root crates

| Cargo package | Path | Binaries | Source |
|---|---|---|---|
| `atomic-io` | [`atomic-io/Cargo.toml`](../../atomic-io/Cargo.toml) | *(lib)* | [`lib.rs`](../../atomic-io/src/lib.rs) |
| `error-client` | [`error-client/Cargo.toml`](../../error-client/Cargo.toml) | *(lib)* | [`lib.rs`](../../error-client/src/lib.rs) |
| `rbe-group-memory` | [`group-memory/Cargo.toml`](../../group-memory/Cargo.toml) | *(lib)* | [`lib.rs`](../../group-memory/src/lib.rs) |
| `storage-sync-journal` | [`storage-sync-journal/Cargo.toml`](../../storage-sync-journal/Cargo.toml) | *(lib)* | [`lib.rs`](../../storage-sync-journal/src/lib.rs) |
