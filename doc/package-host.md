# RBE Package Workspace, Self-Hosting (`package.host`), `IDTID`, and Immutable Storage

All RBE package management, downloading, and self-hosted registry code is consolidated under [`package/`](../package/README.md).

## 1. Dual-Port Server Architecture (`package/core/server`)

Self-hosted package servers are configured via a single JSON file (`package.host`) and split traffic into two isolated ports:

| Plane | Port | Default Bind | Purpose |
| --- | --- | --- | --- |
| **Distribution Plane** | `port` (e.g. `8080`) | `127.0.0.1` (local) or `0.0.0.0` (domain) | Read-only `GET /api/rpx/index`, resumable `Range` downloads (`GET /api/rpx/artifacts/{sha256}`), and SSE push (`GET /api/rpx/events`). |
| **Control Gateway** | `port + 1` (e.g. `8081`) | **`127.0.0.1` ONLY** | Package publish (with automatic SHA-256 sealing), version yank, IP/`IDTID` ACLs, DNS sync, and Account Management under `/rbe/control/*`. |

Binding the Control Gateway to a non-loopback address fails validation unless `controlGateway.allowRemoteAdmin: true` is explicitly set.

## 2. Immutable, Process-Locked Storage (`rbe.sys.pkg-server.*`)

Backed by RBE's `atomic-io` crate, OS-level exclusive process locks (`fs2`), read-only filesystem attributes, and Ed25519 cryptographic sealing:

- **`rbe.sys.pkg-server.am`** (`<dataDir>/pkg-server/am/`):
  - Holds an exclusive OS process lock (`am.lock`) for the entire lifetime of the server process.
  - Stores all accounts and permissions inside a single signed, read-only ledger (`accounts.am.sealed`).
  - Fails closed (`TamperDetected`) if anyone drops a rogue `.account` file into the directory or modifies `accounts.am.sealed` on disk.
- **`rbe.sys.pkg-server.pkg_d`** (`<dataDir>/pkg-server/pkg_d/`):
  - Holds an exclusive OS process lock (`pkg_d.lock`).
  - Stores every published release as an immutable, read-only, no-clobber pair under `<package>/<version>/`:
    - `<package>.rbe.zip`
    - `<package>.manifest` (Ed25519-signed over archive SHA-256, size, package, version, and revision)
  - On load/reload, both the manifest signature and archive SHA-256 are re-verified; any on-disk tweak fails closed.

## 3. Hardcoded `AuthN → AuthZ` Account Management & `TRUSTED-USER` Elevation

Protected Control Gateway and private Distribution Plane actions enforce two strict stages:

1. **Authentication (`AuthN`)**: Verifies the salted bearer token, account enabled flag, and optional `IDTID` machine pin.
2. **Authorization (`AuthZ`)**: Verifies compile-time hardcoded permission bitflags (`PKG_READ`, `PKG_PUBLISH`, `PKG_YANK`, `NET_ACL`, `DNS_MANAGE`, `AM_MANAGE`, `TRUSTED_INTERNAL`) mapped to built-in roles (`TrustedUser`, `RootAdmin`, `Maintainer`, `Publisher`, `Reader`, `CiBot`).
3. **`TRUSTED-USER` Elevation**: `RolePreset::TrustedUser` is RBE's internal system privilege level (similar to Windows `TrustedInstaller`). Even the default `RootAdmin` account must explicitly log in via `POST /rbe/control/am/elevate-trusted` to obtain a `TRUSTED-USER` session before creating accounts or mutating `rbe.sys.pkg-server.am`.

## 4. Permanent Machine Identity (`IDTID` / `package/core/idtid`)

Every machine using RBE generates one permanent `IDTID` (`idtid_<32-hex>`) + sealed Ed25519 keypair on first boot. It is persisted once and never regenerated unless the OS installation is wiped.

- **Used everywhere**: Both the Global Registry and Private self-hosted servers use `IDTID` so SSE streams, chunk sizing, and private machine authorization stay consistent.
- **Telemetry carried**: `ipv4`, `ipv6`, `networkRouteHint`, `recordedOsBandwidthBps`, `os`, `arch`.
- **TLS-first rule**: `IDTID` headers (`x-package-intruder`, `-ts`, `-sig`, `-meta`) are **never** transmitted over plaintext HTTP to remote domains. Clients must establish an encrypted HTTPS/TLS connection first (explicit loopback-only opt-in exists solely for `127.0.0.1`/`localhost`/`::1` local development).

## 5. Custom Domain Linking & Cloudflare DNS API

- **Manual DNS (`dnsProvider: "manual"`)**: `POST /rbe/control/dns/plan` generates the exact `A`/`AAAA` and `_rbe-pkg-verify.<hostname>` `TXT` records to configure at any DNS registrar.
- **Cloudflare API (`dnsProvider: "cloudflare"`)**: Reads a scoped `Zone:DNS:Edit` token from `domain.cloudflare.apiTokenEnv` (never stored in `package.host`) and syncs `A`/`AAAA` + `_acme-challenge.<hostname>` `TXT` records via `POST /zones/{zone_id}/dns_records`.
