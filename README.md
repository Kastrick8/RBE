# RBE — Rust Backend Engine

![Version](https://img.shields.io/badge/RBE-0.1.0-7c3aed?style=flat-square) ![Rust](https://img.shields.io/badge/Rust-2021-orange?style=flat-square&logo=rust) ![Python Build](https://img.shields.io/badge/Build%20Studio-Python%203%20%2B%20Rich-3776ab?style=flat-square&logo=python&logoColor=white) [![Docs](https://img.shields.io/badge/Docs-kastrick--docs.vercel.app%2Frbe-0ea5e9?style=flat-square)](https://kastrick-docs.vercel.app/rbe)

**RBE (Rust Backend Engine)** is a Rust runtime backend engine and custom **REL (Runtime Engine Language)** platform with compiled immutable Runtime Images, isolated `.service` workers, a standalone sandboxed Container runtime, Vault secret isolation, Cloud Node sync, and a pure-Python Rich TUI build system.

Full public documentation: **[kastrick-docs.vercel.app/rbe](https://kastrick-docs.vercel.app/rbe)** · Repository docs: **[`doc/`](doc/README.md)** · Internal crate docs: **[`doc/internal/`](doc/internal/README.md)**

## Architecture at a Glance

```text
settings.json + server.server + *.route + *.module + *.service
                              |
                             RELC (engine-rel)
                              |
                              v
                    immutable Runtime Image
                              |
               +--------------+--------------+
               |              |              |
         HTTP / Module    Service Fabric   Container
         (engine-server)  (service/*)      (container/*)
```

| Workspace / Directory | Role | Manifest |
|---|---|---|
| `engine/` | Main backend server (`backend`), REL compiler/runtime (`engine-rel`), HTTP API (`engine-server`), LSP (`engine-server-lsp`), Cloud Node (`cloud-node`), SDK CLI (`engine-sdk`), and core subsystems | [`engine/Cargo.toml`](engine/Cargo.toml) |
| `service/` | Split `.service` compiler/runtime core (`service-core`) and Service Mother/worker lifecycle controller (`service-controller`) | [`service/Cargo.toml`](service/Cargo.toml) |
| `container/` | Standalone sandboxed Container runtime (`container`, `container-controller`, `container-environment`, `container-execute`, `container-ipc`, integration crates) | [`container/Cargo.toml`](container/Cargo.toml) |
| `global/` | Shared global workspace: zero-plaintext encrypted IPC (`ipc-global`), process manager (`pm-global` / `process_manager_global`), binary-relative paths (`paths-global`), and async task supervisor (`supervisor-global`) | [`global/Cargo.toml`](global/Cargo.toml) |
| `vault/` | Isolated credential store (`vault-core`) and daemon/client facade (`vault-client`) | [`vault/core/Cargo.toml`](vault/core/Cargo.toml) · [`vault/client/Cargo.toml`](vault/client/Cargo.toml) |
| `package/` | Package server (`rbe-package-server`), registry client (`package-client`), machine identity (`engine-global-idtid`), downloader, resolver, installer/manager/registry planners | [`package/Cargo.toml`](package/Cargo.toml) |
| `les/` | Language Executor System (`les-core`, `les-scripter`, `rbe-install-*`) | [`les/Cargo.toml`](les/Cargo.toml) |
| `lib/` | Internal `lib.exe` host (`engine-lib`, never on PATH) | [`lib/Cargo.toml`](lib/Cargo.toml) |
| `rpx/` | Standalone installable `rpx` CLI (`rbe-rpx-cli`) | [`rpx/Cargo.toml`](rpx/Cargo.toml) |
| `sdk/` | Public Native Rust SDK (`rbe-sdk`), JS/TS, and Python bindings | [`sdk/rbe-sdk/Cargo.toml`](sdk/rbe-sdk/Cargo.toml) |

See [`doc/internal/crates.md`](doc/internal/crates.md) for all 58 packages with direct source links.

## Quickstart

```bash
# Interactive Build Studio TUI (Windows / Linux / macOS)
python3 build.py

# Run targeted workspace checks
cargo check --manifest-path engine/Cargo.toml --workspace
cargo check --manifest-path global/Cargo.toml --workspace
cargo check --manifest-path service/Cargo.toml --workspace
cargo check --manifest-path container/Cargo.toml --workspace
cargo check --manifest-path package/Cargo.toml --workspace
cargo check --manifest-path les/Cargo.toml --workspace

# Run the built-in test runner
python3 build.py --test
```

## Documentation Map

- **Public Docs ([`doc/README.md`](doc/README.md)):** [REL Language](doc/rel.md) · [`.route`](doc/x.route/README.md) · [`.module`](doc/x.module/README.md) · [`.service`](doc/x.service/README.md) · [`server.server`](doc/server.server/README.md) · [Package Server](doc/package-host.md) · [Cloud Node](doc/cloud-node.md) · [RPX](doc/rpx-standalone.md) · [Error Codes](doc/error-codes/README.md)
- **Internal Docs ([`doc/internal/README.md`](doc/internal/README.md)):** [All 56 Crates](doc/internal/crates.md) · [Crate Naming Audit](doc/internal/crate-naming-audit.md) · [`lib.exe` Host Plan](doc/internal/lib-exe-plan.md) · [Runtime Image](doc/internal/runtime-image.md) · [Container Integrity](doc/internal/container-integrity.md) · [Linux & Cross-Builds](doc/internal/linux-builds.md)

## License

See [`LICENSE`](LICENSE).
